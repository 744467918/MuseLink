//! 应用内自动更新与同步更新日志模块。
//!
//! 安全与行为约束：
//! - 正式构建直接使用 `tauri.conf.json` 中编译期固化的 Minisign 公钥与 HTTPS 端点，
//!   不接受运行时环境变量覆盖，防止环境污染劫持更新来源。
//! - Windows NSIS 安装版（`/P /UPDATE /R` 被动静默安装）与 Linux AppImage（运行时通过
//!   `APPIMAGE` 环境变量识别，验签替换后调用 `app.restart()` 自动重启）支持应用内下载安装；
//!   Windows 便携版 ZIP、Linux `.deb` / 非 AppImage 构建、macOS 与开发模式仅支持版本检查与
//!   更新日志同步，由用户按需前往 Releases 下载。
//! - 下载与签名校验期间保持现有连接不断流；校验通过后先停止隧道、本地 API、命令执行与
//!   托管 Everything 索引进程，再执行安装或替换；若安装阶段失败则自动尝试恢复服务。

use crate::core::audit::Audit;
use crate::profile::{Language, RuntimeProfile};
use crate::service::ServiceController;
use serde::Serialize;
use std::collections::HashMap;
#[cfg(any(target_os = "windows", target_os = "linux", test))]
use std::path::Path;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::{Error as UpdaterError, Update, UpdaterExt};

pub const RELEASES_PAGE_URL: &str = "https://github.com/Aenvo/MuseLink/releases/latest";
const DEFAULT_MANIFEST_URL: &str =
    "https://github.com/Aenvo/MuseLink/releases/latest/download/latest.json";
const CHANGELOG_RAW_ZH_URL: &str =
    "https://raw.githubusercontent.com/Aenvo/MuseLink/main/CHANGELOG.md";
const CHANGELOG_RAW_EN_URL: &str =
    "https://raw.githubusercontent.com/Aenvo/MuseLink/main/CHANGELOG.en.md";
const CHANGELOG_RAW_JA_URL: &str =
    "https://raw.githubusercontent.com/Aenvo/MuseLink/main/CHANGELOG.ja.md";
const CHANGELOG_RAW_KO_URL: &str =
    "https://raw.githubusercontent.com/Aenvo/MuseLink/main/CHANGELOG.ko.md";
const CHANGELOG_WEB_ZH_URL: &str = "https://github.com/Aenvo/MuseLink/blob/main/CHANGELOG.md";
const CHANGELOG_WEB_EN_URL: &str = "https://github.com/Aenvo/MuseLink/blob/main/CHANGELOG.en.md";
const CHANGELOG_WEB_JA_URL: &str = "https://github.com/Aenvo/MuseLink/blob/main/CHANGELOG.ja.md";
const CHANGELOG_WEB_KO_URL: &str = "https://github.com/Aenvo/MuseLink/blob/main/CHANGELOG.ko.md";

const BUNDLED_CHANGELOG_ZH: &str = include_str!("../../../CHANGELOG.md");
const BUNDLED_CHANGELOG_EN: &str = include_str!("../../../CHANGELOG.en.md");
const BUNDLED_CHANGELOG_JA: &str = include_str!("../../../CHANGELOG.ja.md");
const BUNDLED_CHANGELOG_KO: &str = include_str!("../../../CHANGELOG.ko.md");

const CHECK_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(20 * 60);
const CHANGELOG_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_CHANGELOG_BYTES: usize = 512 * 1024;
const MAX_MANIFEST_BYTES: usize = 256 * 1024;
const PROGRESS_EMIT_STEP_BYTES: u64 = 64 * 1024;
const PROGRESS_EVENT: &str = "update-progress";
const UPDATE_STATUS_EVENT: &str = "update-status-changed";
const UPDATE_OPEN_PROMPT_EVENT: &str = "update-open-prompt";
pub const UPDATE_NOTIFICATION_ID: i32 = 2001;
const BACKGROUND_INITIAL_DELAY: Duration = Duration::from_secs(15);
const BACKGROUND_CHECK_INTERVAL: Duration = Duration::from_secs(8 * 60 * 60);
const BACKGROUND_RETRY_INTERVAL: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum InstallKind {
    Nsis,
    AppImage,
    Portable,
    Linux,
    Development,
    Unsupported,
}

impl InstallKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Nsis => "nsis",
            Self::AppImage => "appimage",
            Self::Portable => "portable",
            Self::Linux => "linux",
            Self::Development => "development",
            Self::Unsupported => "unsupported",
        }
    }

    pub fn can_install_in_app(self) -> bool {
        matches!(self, Self::Nsis | Self::AppImage)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateCheckResult {
    pub configured: bool,
    pub available: bool,
    pub current_version: String,
    pub version: Option<String>,
    pub notes: Option<String>,
    pub date: Option<String>,
    pub can_install_in_app: bool,
    pub install_kind: String,
    pub releases_url: String,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateProgress {
    pub stage: String,
    pub downloaded: u64,
    pub total: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChangelogResponse {
    pub markdown: String,
    pub source: String,
    pub synced_at: Option<String>,
    pub remote_url: String,
}

#[derive(Debug, Clone)]
struct CachedChangelog {
    markdown: String,
    synced_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateStateSnapshot {
    pub result: Option<UpdateCheckResult>,
    pub open_prompt: bool,
}

#[derive(Default)]
pub struct UpdaterRuntime {
    pending: Mutex<Option<Update>>,
    changelogs: Mutex<HashMap<&'static str, CachedChangelog>>,
    latest_result: Mutex<Option<UpdateCheckResult>>,
    /// 仅在当前进程驻留期间按版本号去重：防止后台周期复查对同一版本重复打扰；
    /// 关闭程序或重启电脑后重新打开 MuseLink 时会清空并再次通过系统通知提醒。
    notified_version: Mutex<Option<String>>,
    pending_open_prompt: AtomicBool,
    check_lock: tokio::sync::Mutex<()>,
}

impl UpdaterRuntime {
    pub fn available_version(&self) -> Option<String> {
        let guard = self.latest_result.lock().ok()?;
        cached_available_version(guard.as_ref())
    }

    pub fn latest_result(&self) -> Option<UpdateCheckResult> {
        self.latest_result.lock().ok().and_then(|g| g.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DebugOverride {
    endpoint: String,
    pubkey: Option<String>,
}

fn debug_install_qa_enabled() -> bool {
    #[cfg(debug_assertions)]
    {
        std::env::var("MUSE_CONNECTOR_UPDATE_QA").ok().as_deref() == Some("1")
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}

pub fn install_kind(profile: &RuntimeProfile) -> InstallKind {
    if profile.is_development() {
        if cfg!(target_os = "windows") && debug_install_qa_enabled() {
            return InstallKind::Nsis;
        }
        return InstallKind::Development;
    }
    #[cfg(target_os = "windows")]
    {
        let installed = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(has_nsis_uninstaller))
            .unwrap_or(false);
        if installed {
            InstallKind::Nsis
        } else {
            InstallKind::Portable
        }
    }
    #[cfg(target_os = "linux")]
    {
        let running_appimage = std::env::var_os("APPIMAGE")
            .is_some_and(|path| !path.is_empty() && Path::new(&path).is_file());
        if running_appimage {
            InstallKind::AppImage
        } else {
            InstallKind::Linux
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        InstallKind::Unsupported
    }
}

#[cfg(any(target_os = "windows", test))]
fn has_nsis_uninstaller(install_dir: &Path) -> bool {
    install_dir.join("uninstall.exe").is_file()
}

pub fn is_configured() -> bool {
    true
}

pub fn debug_auto_check_enabled() -> bool {
    #[cfg(debug_assertions)]
    {
        debug_override().is_some() || debug_install_qa_enabled()
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}

#[cfg(any(debug_assertions, test))]
fn is_loopback_http(parsed: &reqwest::Url) -> bool {
    parsed.scheme() == "http"
        && matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "::1"))
}

#[cfg(any(debug_assertions, test))]
fn parse_debug_override(endpoint: String, key: Option<String>) -> Option<DebugOverride> {
    let pubkey = match key {
        Some(value) if value.trim().is_empty() => return None,
        Some(value) => Some(value),
        None => None,
    };
    let parsed = reqwest::Url::parse(&endpoint).ok()?;
    let scheme_ok = parsed.scheme() == "https" || is_loopback_http(&parsed);
    if !scheme_ok || !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    Some(DebugOverride { endpoint, pubkey })
}

fn debug_override() -> Option<DebugOverride> {
    #[cfg(debug_assertions)]
    {
        let endpoint = std::env::var("MUSE_CONNECTOR_UPDATE_ENDPOINT").ok()?;
        let key = std::env::var("MUSE_CONNECTOR_UPDATE_PUBLIC_KEY").ok();
        parse_debug_override(endpoint, key)
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

fn build_updater(app: &AppHandle) -> Result<tauri_plugin_updater::Updater, String> {
    let mut builder = app.updater_builder().timeout(CHECK_TIMEOUT);
    if let Some(override_cfg) = debug_override() {
        let parsed = override_cfg.endpoint.parse().map_err(|_| {
            crate::profile::msg(
                "更新源地址无效",
                "The update source address is invalid",
                "更新ソースのアドレスが無効です",
                "업데이트 소스 주소가 올바르지 않습니다",
            )
        })?;
        if let Some(pubkey) = override_cfg.pubkey {
            builder = builder.pubkey(pubkey);
        }
        builder = builder.endpoints(vec![parsed]).map_err(|_| {
            crate::profile::msg(
                "更新源必须使用 HTTPS",
                "The update source must use HTTPS",
                "更新ソースは HTTPS を使用する必要があります",
                "업데이트 소스는 HTTPS를 사용해야 합니다",
            )
        })?;
    }
    builder.build().map_err(|_| {
        crate::profile::msg(
            "更新配置无效，请稍后重试",
            "The update configuration is invalid; try again later",
            "更新設定が無効です。しばらくしてから再試行してください",
            "업데이트 구성이 올바르지 않습니다. 잠시 후 다시 시도하세요",
        )
    })
}

fn check_error_message(error: &UpdaterError) -> String {
    match error {
        UpdaterError::Reqwest(_) | UpdaterError::Network(_) => crate::profile::msg(
            "更新检查失败，请检查网络连接后重试",
            "The update check failed; check the network connection and try again",
            "更新確認に失敗しました。ネットワーク接続を確認してから再試行してください",
            "업데이트 확인에 실패했습니다. 네트워크 연결을 확인한 뒤 다시 시도하세요",
        ),
        _ => crate::profile::msg(
            "更新检查暂时不可用，请稍后重试",
            "The update check is temporarily unavailable; try again later",
            "更新確認を一時的に利用できません。しばらくしてから再試行してください",
            "업데이트 확인을 일시적으로 사용할 수 없습니다. 잠시 후 다시 시도하세요",
        ),
    }
}

fn install_error_message(error: &UpdaterError) -> String {
    match error {
        UpdaterError::Minisign(_) => crate::profile::msg(
            "更新包签名校验失败，已停止安装；当前连接保持原状态",
            "Update package signature verification failed; installation was stopped and the current connection is unchanged",
            "更新パッケージの署名検証に失敗したためインストールを中止しました。現在の接続状態はそのまま維持されます",
            "업데이트 패키지 서명 검증에 실패해 설치를 중단했습니다. 현재 연결 상태는 그대로 유지됩니다",
        ),
        UpdaterError::Reqwest(_) | UpdaterError::Network(_) => crate::profile::msg(
            "更新下载失败，请检查网络后重试；当前连接保持原状态",
            "The update download failed; check the network and try again. The current connection is unchanged",
            "更新のダウンロードに失敗しました。ネットワークを確認して再試行してください。現在の接続状態はそのまま維持されます",
            "업데이트 다운로드에 실패했습니다. 네트워크를 확인한 뒤 다시 시도하세요. 현재 연결 상태는 그대로 유지됩니다",
        ),
        _ => crate::profile::msg(
            "更新下载或校验失败，当前连接保持原状态",
            "The update download or verification failed; the current connection is unchanged",
            "更新のダウンロードまたは検証に失敗しました。現在の接続状態はそのまま維持されます",
            "업데이트 다운로드 또는 검증에 실패했습니다. 현재 연결 상태는 그대로 유지됩니다",
        ),
    }
}

fn changelog_urls(language: Language) -> (&'static str, &'static str, &'static str, &'static str) {
    match language {
        Language::Chinese => (
            "zh-CN",
            BUNDLED_CHANGELOG_ZH,
            CHANGELOG_RAW_ZH_URL,
            CHANGELOG_WEB_ZH_URL,
        ),
        Language::English => (
            "en",
            BUNDLED_CHANGELOG_EN,
            CHANGELOG_RAW_EN_URL,
            CHANGELOG_WEB_EN_URL,
        ),
        Language::Japanese => (
            "ja",
            BUNDLED_CHANGELOG_JA,
            CHANGELOG_RAW_JA_URL,
            CHANGELOG_WEB_JA_URL,
        ),
        Language::Korean => (
            "ko",
            BUNDLED_CHANGELOG_KO,
            CHANGELOG_RAW_KO_URL,
            CHANGELOG_WEB_KO_URL,
        ),
    }
}

#[tauri::command]
pub fn get_bundled_changelog(
    language: Language,
    runtime: State<'_, UpdaterRuntime>,
) -> ChangelogResponse {
    let (key, bundled, _, web_url) = changelog_urls(language);
    if let Ok(cache) = runtime.changelogs.lock()
        && let Some(cached) = cache.get(key)
    {
        return ChangelogResponse {
            markdown: cached.markdown.clone(),
            source: "remote".into(),
            synced_at: Some(cached.synced_at.clone()),
            remote_url: web_url.into(),
        };
    }
    ChangelogResponse {
        markdown: bundled.to_owned(),
        source: "bundled".into(),
        synced_at: None,
        remote_url: web_url.into(),
    }
}

#[tauri::command]
pub async fn fetch_remote_changelog(
    language: Language,
    runtime: State<'_, UpdaterRuntime>,
) -> Result<ChangelogResponse, String> {
    let (key, _, raw_url, web_url) = changelog_urls(language);
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(CHANGELOG_TIMEOUT)
        .user_agent(concat!("MuseLink/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| {
            crate::profile::msg(
                "无法初始化更新日志请求客户端",
                "Could not initialize the changelog request client",
                "変更履歴リクエストクライアントを初期化できませんでした",
                "변경 로그 요청 클라이언트를 초기화하지 못했습니다",
            )
        })?;
    let mut response = client.get(raw_url).send().await.map_err(|_| {
        crate::profile::msg(
            "无法连接 GitHub 同步更新日志",
            "Could not connect to GitHub to sync the changelog",
            "GitHub に接続して変更履歴を同期できませんでした",
            "GitHub에 연결해 변경 로그를 동기화하지 못했습니다",
        )
    })?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(crate::profile::msg(
            "暂时无法获取最新更新日志",
            "The latest changelog is temporarily unavailable",
            "最新の変更履歴を一時的に取得できません",
            "최신 변경 로그를 일시적으로 가져올 수 없습니다",
        ));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| {
        crate::profile::msg(
            "更新日志读取中断",
            "Reading the changelog was interrupted",
            "変更履歴の読み取りが中断されました",
            "변경 로그 읽기가 중단되었습니다",
        )
    })? {
        if bytes.len() + chunk.len() > MAX_CHANGELOG_BYTES {
            return Err(crate::profile::msg(
                "更新日志内容超出允许大小",
                "The changelog content exceeds the allowed size",
                "変更履歴の内容が許可サイズを超えています",
                "변경 로그 내용이 허용 크기를 초과했습니다",
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    let markdown = String::from_utf8(bytes).map_err(|_| {
        crate::profile::msg(
            "更新日志编码无效",
            "The changelog encoding is invalid",
            "変更履歴のエンコーディングが無効です",
            "변경 로그 인코딩이 올바르지 않습니다",
        )
    })?;
    if !markdown.contains("## [") {
        return Err(crate::profile::msg(
            "更新日志格式异常",
            "The changelog format is invalid",
            "変更履歴の形式が無効です",
            "변경 로그 형식이 올바르지 않습니다",
        ));
    }
    let synced_at = chrono::Utc::now().to_rfc3339();
    if let Ok(mut cache) = runtime.changelogs.lock() {
        cache.insert(
            key,
            CachedChangelog {
                markdown: markdown.clone(),
                synced_at: synced_at.clone(),
            },
        );
    }
    Ok(ChangelogResponse {
        markdown,
        source: "remote".into(),
        synced_at: Some(synced_at),
        remote_url: web_url.into(),
    })
}

#[derive(Debug, serde::Deserialize)]
struct StaticReleaseManifest {
    version: String,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    pub_date: Option<String>,
}

fn parse_semver_triple(version: &str) -> Option<(u64, u64, u64, bool)> {
    let trimmed = version.trim().trim_start_matches(['v', 'V']);
    let (core, is_prerelease) = match trimmed.split_once('-') {
        Some((c, _)) => (c, true),
        None => (trimmed, false),
    };
    let core = core.split_once('+').map_or(core, |(c, _)| c);
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch, is_prerelease))
}

fn is_newer_version(current: &str, remote: &str) -> bool {
    let (Some((cmaj, cmin, cpat, cpre)), Some((rmaj, rmin, rpat, rpre))) =
        (parse_semver_triple(current), parse_semver_triple(remote))
    else {
        return false;
    };
    match (rmaj, rmin, rpat).cmp(&(cmaj, cmin, cpat)) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        // 同主次修订号时，正式版高于预发布版
        std::cmp::Ordering::Equal => cpre && !rpre,
    }
}

async fn check_static_manifest(
    current_version: String,
    kind: InstallKind,
    logs: &Audit,
) -> Result<UpdateCheckResult, String> {
    let endpoint = debug_override()
        .map(|cfg| cfg.endpoint)
        .unwrap_or_else(|| DEFAULT_MANIFEST_URL.to_owned());
    check_static_manifest_from_endpoint(&endpoint, current_version, kind, logs).await
}

async fn check_static_manifest_from_endpoint(
    endpoint: &str,
    current_version: String,
    kind: InstallKind,
    logs: &Audit,
) -> Result<UpdateCheckResult, String> {
    // Snapshot the language once: a check spans several network awaits,
    // and re-reading the global cell per message could mix languages
    // inside one check (or race a language change mid-flight).
    let lang = crate::profile::current_language();
    let _ = rustls::crypto::ring::default_provider().install_default();
    #[cfg_attr(not(any(debug_assertions, test)), allow(unused_mut))]
    let mut client_builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.stop();
            }
            let url = attempt.url();
            let allowed = url.scheme() == "https"
                || cfg!(debug_assertions)
                    && url.scheme() == "http"
                    && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "::1"));
            if allowed {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .timeout(CHECK_TIMEOUT)
        .user_agent(concat!("MuseLink/", env!("CARGO_PKG_VERSION")));
    #[cfg(any(debug_assertions, test))]
    if reqwest::Url::parse(endpoint)
        .ok()
        .is_some_and(|url| is_loopback_http(&url))
    {
        // 开发/测试本地回环 Mock 不走系统代理，避免被本机 HTTP 代理拦截返回 502。
        client_builder = client_builder.no_proxy();
    }
    let client = client_builder.build().map_err(|_| {
        crate::profile::msg_for(
            lang,
            "更新检查暂时不可用，请稍后重试",
            "The update check is temporarily unavailable; try again later",
            "更新確認を一時的に利用できません。しばらくしてから再試行してください",
            "업데이트 확인을 일시적으로 사용할 수 없습니다. 잠시 후 다시 시도하세요",
        )
    })?;
    let mut response = client.get(endpoint).send().await.map_err(|error| {
        logs.runtime_entry(
            "warning",
            &crate::profile::msgf(
                "更新检查失败：{}",
                "Update check failed: {}",
                "更新確認に失敗しました: {}",
                "업데이트 확인에 실패했습니다: {}",
                &[&error],
            ),
        );
        crate::profile::msg_for(
            lang,
            "更新检查失败，请检查网络连接后重试",
            "The update check failed; check the network connection and try again",
            "更新確認に失敗しました。ネットワーク接続を確認してから再試行してください",
            "업데이트 확인에 실패했습니다. 네트워크 연결을 확인한 뒤 다시 시도하세요",
        )
    })?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        logs.runtime_entry(
            "info",
            &crate::profile::msg_for(
                lang,
                "更新源尚无可用更新清单，按已是最新版本处理",
                "The update source has no manifest yet; treating this as the latest version",
                "更新ソースにまだ利用可能なマニフェストがないため、最新バージョンとして扱います",
                "업데이트 소스에 아직 사용 가능한 매니페스트가 없어 최신 버전으로 처리합니다",
            ),
        );
        return Ok(UpdateCheckResult {
            configured: true,
            available: false,
            current_version,
            version: None,
            notes: None,
            date: None,
            can_install_in_app: false,
            install_kind: kind.as_str().into(),
            releases_url: RELEASES_PAGE_URL.into(),
            message: Some(crate::profile::msg_for(
                lang,
                "当前已是最新版本",
                "You are on the latest version",
                "現在最新バージョンです",
                "현재 최신 버전입니다",
            )),
        });
    }
    if response.status() != reqwest::StatusCode::OK {
        logs.runtime_entry(
            "warning",
            &crate::profile::msgf_for(
                lang,
                "更新检查返回异常状态码：{}",
                "The update check returned an unexpected status code: {}",
                "更新確認で予期しないステータスコードが返されました: {}",
                "업데이트 확인에서 예기치 않은 상태 코드를 반환했습니다: {}",
                &[&response.status()],
            ),
        );
        return Err(crate::profile::msg_for(
            lang,
            "更新检查暂时不可用，请稍后重试",
            "The update check is temporarily unavailable; try again later",
            "更新確認を一時的に利用できません。しばらくしてから再試行してください",
            "업데이트 확인을 일시적으로 사용할 수 없습니다. 잠시 후 다시 시도하세요",
        ));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        logs.runtime_entry(
            "warning",
            &crate::profile::msgf_for(
                lang,
                "更新清单读取中断：{}",
                "Reading the update manifest was interrupted: {}",
                "更新マニフェストの読み取りが中断されました: {}",
                "업데이트 매니페스트 읽기가 중단되었습니다: {}",
                &[&error],
            ),
        );
        crate::profile::msg_for(
            lang,
            "更新检查失败，请检查网络连接后重试",
            "The update check failed; check the network connection and try again",
            "更新確認に失敗しました。ネットワーク接続を確認してから再試行してください",
            "업데이트 확인에 실패했습니다. 네트워크 연결을 확인한 뒤 다시 시도하세요",
        )
    })? {
        if bytes.len() + chunk.len() > MAX_MANIFEST_BYTES {
            logs.runtime_entry(
                "warning",
                &crate::profile::msg_for(
                    lang,
                    "更新清单响应超出允许大小",
                    "The update manifest response exceeds the allowed size",
                    "更新マニフェストの応答が許可サイズを超えています",
                    "업데이트 매니페스트 응답이 허용 크기를 초과했습니다",
                ),
            );
            return Err(crate::profile::msg_for(
                lang,
                "更新检查暂时不可用，请稍后重试",
                "The update check is temporarily unavailable; try again later",
                "更新確認を一時的に利用できません。しばらくしてから再試行してください",
                "업데이트 확인을 일시적으로 사용할 수 없습니다. 잠시 후 다시 시도하세요",
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    let manifest: StaticReleaseManifest = serde_json::from_slice(&bytes).map_err(|error| {
        logs.runtime_entry(
            "warning",
            &crate::profile::msgf_for(
                lang,
                "更新清单解析失败：{}",
                "Parsing the update manifest failed: {}",
                "更新マニフェストの解析に失敗しました: {}",
                "업데이트 매니페스트를 구문 분석하지 못했습니다: {}",
                &[&error],
            ),
        );
        crate::profile::msg_for(
            lang,
            "更新检查暂时不可用，请稍后重试",
            "The update check is temporarily unavailable; try again later",
            "更新確認を一時的に利用できません。しばらくしてから再試行してください",
            "업데이트 확인을 일시적으로 사용할 수 없습니다. 잠시 후 다시 시도하세요",
        )
    })?;
    let remote_version = manifest
        .version
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_owned();
    if is_newer_version(&current_version, &remote_version) {
        logs.runtime_entry(
            "info",
            &crate::profile::msgf(
                "发现新版本 v{}",
                "Found a new version v{}",
                "新しいバージョン v{} が見つかりました",
                "새 버전 v{}을(를) 발견했습니다",
                &[&remote_version],
            ),
        );
        Ok(UpdateCheckResult {
            configured: true,
            available: true,
            current_version,
            version: Some(remote_version),
            notes: manifest.notes,
            date: manifest.pub_date,
            can_install_in_app: false,
            install_kind: kind.as_str().into(),
            releases_url: RELEASES_PAGE_URL.into(),
            message: None,
        })
    } else {
        Ok(UpdateCheckResult {
            configured: true,
            available: false,
            current_version,
            version: None,
            notes: None,
            date: None,
            can_install_in_app: false,
            install_kind: kind.as_str().into(),
            releases_url: RELEASES_PAGE_URL.into(),
            message: Some(crate::profile::msg_for(
                lang,
                "当前已是最新版本",
                "You are on the latest version",
                "現在最新バージョンです",
                "현재 최신 버전입니다",
            )),
        })
    }
}

fn cached_available_version(result: Option<&UpdateCheckResult>) -> Option<String> {
    result
        .filter(|item| item.available)
        .and_then(|item| item.version.as_deref())
        .map(str::trim)
        .filter(|version| !version.is_empty())
        .map(str::to_owned)
}

fn should_notify_update<'a>(
    notifications_enabled: bool,
    last_notified: Option<&str>,
    result: &'a UpdateCheckResult,
) -> Option<&'a str> {
    if !notifications_enabled || !result.available {
        return None;
    }
    let version = result.version.as_deref()?.trim();
    if version.is_empty() || last_notified == Some(version) {
        return None;
    }
    Some(version)
}

fn update_notification_copy(
    language: Language,
    version: &str,
    can_install_in_app: bool,
) -> (String, String) {
    let title = crate::profile::msgf_for(
        language,
        "MuseLink 发现新版本 v{}",
        "MuseLink v{} available",
        "MuseLink 新バージョン v{}",
        "MuseLink 새 버전 v{}",
        &[&version],
    );
    let body = if can_install_in_app {
        language.text(
            "点击托盘菜单或打开主窗口即可立即更新或查看更新详情。",
            "Open MuseLink from the tray to install the update or view release notes.",
            "トレイメニューまたはメインウィンドウから今すぐ更新またはリリースノートを確認できます。",
            "트레이 메뉴 또는 메인 창에서 바로 업데이트하거나 상세 내용을 확인할 수 있습니다.",
        )
    } else {
        language.text(
            "点击托盘菜单或打开主窗口即可查看更新详情并前往下载。",
            "Open MuseLink from the tray to view release notes and download.",
            "トレイメニューまたはメインウィンドウからリリースノートとダウンロードページを開けます。",
            "트레이 메뉴 또는 메인 창에서 업데이트 상세 내용을 확인하고 다운로드하세요.",
        )
    };
    (title, body.to_owned())
}

fn send_update_notification(
    app: &AppHandle,
    language: Language,
    version: &str,
    can_install_in_app: bool,
) {
    let (title, body) = update_notification_copy(language, version, can_install_in_app);
    crate::notifications::send(
        app,
        crate::notifications::NotificationPayload {
            id: UPDATE_NOTIFICATION_ID,
            title,
            body,
            detail: None,
            avatar: crate::notifications::NotificationAvatar::MuseLink,
            long_duration: false,
            action: crate::notifications::NotificationAction::OpenUpdatePrompt,
        },
    );
}

pub fn open_update_prompt(app: &AppHandle) {
    if let Some(runtime) = app.try_state::<UpdaterRuntime>() {
        runtime.pending_open_prompt.store(true, Ordering::SeqCst);
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let _ = crate::tray::open_main(&handle);
        let _ = handle.emit(UPDATE_OPEN_PROMPT_EVENT, ());
    });
}

pub fn spawn_background_checker(app: AppHandle, state: Arc<ServiceController>) {
    if state.profile.is_development() && !debug_auto_check_enabled() {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let initial_delay = if debug_override().is_some() {
            Duration::from_secs(3)
        } else {
            BACKGROUND_INITIAL_DELAY
        };
        tokio::time::sleep(initial_delay).await;
        loop {
            if state.exiting.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            let runtime = app.state::<UpdaterRuntime>();
            let outcome = run_update_check(&app, &state, runtime.inner(), true).await;
            let wait = if outcome.is_ok() {
                BACKGROUND_CHECK_INTERVAL
            } else {
                BACKGROUND_RETRY_INTERVAL
            };
            tokio::time::sleep(wait).await;
        }
    });
}

async fn run_update_check(
    app: &AppHandle,
    service: &Arc<ServiceController>,
    runtime: &UpdaterRuntime,
    notify_if_new: bool,
) -> Result<UpdateCheckResult, String> {
    let _guard = runtime.check_lock.lock().await;
    let kind = install_kind(&service.profile);
    let current_version = app.package_info().version.to_string();
    // 便携版、Linux .deb/源码构建等形态不需要匹配特定平台安装器，直接读取同一份静态
    // latest.json 比对语义化版本，确保新版本提醒与更新详情不漏报。
    let result = if !kind.can_install_in_app() {
        if let Ok(mut pending) = runtime.pending.lock() {
            *pending = None;
        }
        check_static_manifest(current_version, kind, service.logs.as_ref()).await
    } else {
        let updater = build_updater(app)?;
        match updater.check().await {
            Ok(Some(update)) => {
                let version = update.version.clone();
                let notes = update.body.clone();
                let date = update.date.map(|d| d.to_string());
                if let Ok(mut pending) = runtime.pending.lock() {
                    *pending = Some(update);
                }
                service.logs.runtime_entry(
                    "info",
                    &crate::profile::msgf(
                        "发现新版本 v{}",
                        "Found a new version v{}",
                        "新しいバージョン v{} が見つかりました",
                        "새 버전 v{}을(를) 발견했습니다",
                        &[&version],
                    ),
                );
                Ok(UpdateCheckResult {
                    configured: true,
                    available: true,
                    current_version,
                    version: Some(version),
                    notes,
                    date,
                    can_install_in_app: kind.can_install_in_app(),
                    install_kind: kind.as_str().into(),
                    releases_url: RELEASES_PAGE_URL.into(),
                    message: None,
                })
            }
            Ok(None) => {
                if let Ok(mut pending) = runtime.pending.lock() {
                    *pending = None;
                }
                Ok(UpdateCheckResult {
                    configured: true,
                    available: false,
                    current_version,
                    version: None,
                    notes: None,
                    date: None,
                    can_install_in_app: kind.can_install_in_app(),
                    install_kind: kind.as_str().into(),
                    releases_url: RELEASES_PAGE_URL.into(),
                    message: Some(crate::profile::msg(
                        "当前已是最新版本",
                        "You are on the latest version",
                        "現在最新バージョンです",
                        "현재 최신 버전입니다",
                    )),
                })
            }
            Err(UpdaterError::ReleaseNotFound) => {
                if let Ok(mut pending) = runtime.pending.lock() {
                    *pending = None;
                }
                service
                    .logs
                    .runtime_entry("info", &crate::profile::msg(
                "更新源尚无可用更新清单，按已是最新版本处理",
                "The update source has no manifest yet; treating this as the latest version",
                "更新ソースにまだ利用可能なマニフェストがないため、最新バージョンとして扱います",
                "업데이트 소스에 아직 사용 가능한 매니페스트가 없어 최신 버전으로 처리합니다",
            ));
                Ok(UpdateCheckResult {
                    configured: true,
                    available: false,
                    current_version,
                    version: None,
                    notes: None,
                    date: None,
                    can_install_in_app: kind.can_install_in_app(),
                    install_kind: kind.as_str().into(),
                    releases_url: RELEASES_PAGE_URL.into(),
                    message: Some(crate::profile::msg(
                        "当前已是最新版本",
                        "You are on the latest version",
                        "現在最新バージョンです",
                        "현재 최신 버전입니다",
                    )),
                })
            }
            Err(error) => {
                service.logs.runtime_entry(
                    "warning",
                    &crate::profile::msgf(
                        "更新检查失败：{}",
                        "Update check failed: {}",
                        "更新確認に失敗しました: {}",
                        "업데이트 확인에 실패했습니다: {}",
                        &[&error],
                    ),
                );
                Err(check_error_message(&error))
            }
        }
    };

    if let Ok(checked) = &result {
        if let Ok(mut latest) = runtime.latest_result.lock() {
            *latest = Some(checked.clone());
        }
        crate::tray::refresh(app);
        let _ = app.emit(UPDATE_STATUS_EVENT, checked);
        if notify_if_new {
            let desktop = service.desktop_state();
            let version_to_notify = runtime.notified_version.lock().ok().and_then(|mut seen| {
                let target = should_notify_update(
                    desktop.update_notifications_enabled,
                    seen.as_deref(),
                    checked,
                )?
                .to_owned();
                *seen = Some(target.clone());
                Some(target)
            });
            if let Some(version) = version_to_notify {
                send_update_notification(
                    app,
                    desktop.language,
                    &version,
                    checked.can_install_in_app,
                );
            }
        }
    }
    result
}

#[tauri::command]
pub fn get_update_state(
    consume_prompt: Option<bool>,
    runtime: State<'_, UpdaterRuntime>,
) -> UpdateStateSnapshot {
    let open_prompt = if consume_prompt == Some(true) {
        runtime.pending_open_prompt.swap(false, Ordering::SeqCst)
    } else {
        runtime.pending_open_prompt.load(Ordering::SeqCst)
    };
    UpdateStateSnapshot {
        result: runtime.latest_result(),
        open_prompt,
    }
}

#[tauri::command]
pub async fn check_updates(
    app: AppHandle,
    state: State<'_, Arc<ServiceController>>,
    runtime: State<'_, UpdaterRuntime>,
) -> Result<UpdateCheckResult, String> {
    run_update_check(&app, state.inner(), runtime.inner(), false).await
}

#[tauri::command]
pub async fn install_update(
    app: AppHandle,
    state: State<'_, Arc<ServiceController>>,
    runtime: State<'_, UpdaterRuntime>,
) -> Result<(), String> {
    if !debug_install_qa_enabled() {
        state.profile.require_production()?;
    }
    let kind = install_kind(&state.profile);
    if !kind.can_install_in_app() {
        return Err(crate::profile::msg(
            "当前版本不支持应用内覆盖安装，请前往 GitHub Releases 下载新版",
            "This version does not support in-app update installation; download the new version from GitHub Releases",
            "このバージョンはアプリ内上書き更新に対応していません。GitHub Releases から最新版をダウンロードしてください",
            "이 버전은 앱 내 덮어쓰기 설치를 지원하지 않습니다. GitHub Releases에서 새 버전을 다운로드하세요",
        ));
    }
    let mut update = match runtime.pending.lock().ok().and_then(|mut slot| slot.take()) {
        Some(cached) => cached,
        None => {
            let updater = build_updater(&app)?;
            updater
                .check()
                .await
                .map_err(|error| check_error_message(&error))?
                .ok_or_else(|| {
                    crate::profile::msg(
                        "当前已是最新版本",
                        "You are on the latest version",
                        "現在最新バージョンです",
                        "현재 최신 버전입니다",
                    )
                })?
        }
    };
    let target_version = update.version.clone();
    update.timeout = Some(DOWNLOAD_TIMEOUT);

    state.logs.runtime_entry(
        "info",
        &crate::profile::msgf(
            "开始下载更新 v{}",
            "Starting the update download v{}",
            "更新 v{} のダウンロードを開始します",
            "업데이트 v{} 다운로드를 시작합니다",
            &[&target_version],
        ),
    );
    let _ = app.emit(
        PROGRESS_EVENT,
        UpdateProgress {
            stage: "downloading".into(),
            downloaded: 0,
            total: None,
        },
    );

    let downloaded = Arc::new(AtomicU64::new(0));
    let last_emitted = Arc::new(AtomicU64::new(0));
    let last_total = Arc::new(Mutex::new(None::<u64>));
    let last_tick = Arc::new(Mutex::new(Instant::now()));

    let chunk_app = app.clone();
    let chunk_downloaded = Arc::clone(&downloaded);
    let chunk_last_emitted = Arc::clone(&last_emitted);
    let chunk_last_total = Arc::clone(&last_total);
    let chunk_last_tick = Arc::clone(&last_tick);

    let finish_app = app.clone();
    let finish_downloaded = Arc::clone(&downloaded);
    let finish_total = Arc::clone(&last_total);

    let bytes = match update
        .download(
            move |chunk_length, content_length| {
                let current = chunk_downloaded.fetch_add(chunk_length as u64, Ordering::Relaxed)
                    + chunk_length as u64;
                if let Ok(mut total_slot) = chunk_last_total.lock() {
                    *total_slot = content_length;
                }
                let prev = chunk_last_emitted.load(Ordering::Relaxed);
                let elapsed_ok = chunk_last_tick
                    .lock()
                    .map(|t| t.elapsed() >= Duration::from_millis(120))
                    .unwrap_or(false);
                if current.saturating_sub(prev) >= PROGRESS_EMIT_STEP_BYTES
                    || elapsed_ok
                    || content_length.is_some_and(|total| current >= total)
                {
                    chunk_last_emitted.store(current, Ordering::Relaxed);
                    if let Ok(mut tick) = chunk_last_tick.lock() {
                        *tick = Instant::now();
                    }
                    let _ = chunk_app.emit(
                        PROGRESS_EVENT,
                        UpdateProgress {
                            stage: "downloading".into(),
                            downloaded: current,
                            total: content_length,
                        },
                    );
                }
            },
            move || {
                let current = finish_downloaded.load(Ordering::Relaxed);
                let total = finish_total.lock().ok().and_then(|v| *v).or(Some(current));
                let _ = finish_app.emit(
                    PROGRESS_EVENT,
                    UpdateProgress {
                        stage: "verifying".into(),
                        downloaded: current,
                        total,
                    },
                );
            },
        )
        .await
    {
        Ok(bytes) => bytes,
        Err(error) => {
            state.logs.runtime_entry(
                "warning",
                &crate::profile::msgf(
                    "更新下载或校验失败：{}",
                    "The update download or verification failed: {}",
                    "更新のダウンロードまたは検証に失敗しました: {}",
                    "업데이트 다운로드 또는 검증에 실패했습니다: {}",
                    &[&error],
                ),
            );
            return Err(install_error_message(&error));
        }
    };

    let final_bytes = downloaded.load(Ordering::Relaxed).max(bytes.len() as u64);
    let _ = app.emit(
        PROGRESS_EVENT,
        UpdateProgress {
            stage: "installing".into(),
            downloaded: final_bytes,
            total: Some(final_bytes),
        },
    );

    if let Err(error) = state.suspend_for_update().await {
        state.logs.runtime_entry(
            "warning",
            &crate::profile::msgf(
                "更新前停服失败：{}",
                "Stopping the service before the update failed: {}",
                "更新前のサービス停止に失敗しました: {}",
                "업데이트 전 서비스 중지에 실패했습니다: {}",
                &[&error],
            ),
        );
        return Err(crate::profile::msg(
            "更新前停止本地服务失败，请稍后重试",
            "Stopping the local service before the update failed; try again later",
            "更新前のローカルサービス停止に失敗しました。しばらくしてから再試行してください",
            "업데이트 전 로컬 서비스 중지에 실패했습니다. 잠시 후 다시 시도하세요",
        ));
    }

    // Windows 上 update.install 会拉起被动模式 NSIS（/P /UPDATE /R）并退出主进程；
    // Linux AppImage 上 update.install 替换文件后会返回 Ok(())，需显式重启进入新版。
    // 提前置位 exiting 避免 ExitRequested 再次进入 20 秒异步关停流程。
    state.exiting.store(true, Ordering::SeqCst);
    match update.install(bytes) {
        Ok(()) => {
            #[cfg(not(target_os = "windows"))]
            {
                app.restart();
            }
            #[cfg(target_os = "windows")]
            {
                Ok(())
            }
        }
        Err(error) => {
            state.exiting.store(false, Ordering::SeqCst);
            state.logs.runtime_entry(
                "warning",
                &crate::profile::msgf(
                    "更新安装器启动失败：{}",
                    "Starting the update installer failed: {}",
                    "更新インストーラーの起動に失敗しました: {}",
                    "업데이트 설치 프로그램을 시작하지 못했습니다: {}",
                    &[&error],
                ),
            );
            state.resume_after_update_failure().await;
            Err(crate::profile::msg(
                "更新安装失败，已尝试恢复原连接；也可前往 GitHub Releases 手动更新",
                "The update installation failed; restoring the original connection was attempted. You can also update manually from GitHub Releases",
                "更新のインストールに失敗したため元の接続の復元を試みました。GitHub Releases から手動で更新することもできます",
                "업데이트 설치에 실패해 원래 연결 복원을 시도했습니다. GitHub Releases에서 수동으로 업데이트할 수도 있습니다",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn debug_override_and_release_metadata_fail_closed() {
        assert!(
            parse_debug_override("http://example.com/update".into(), Some("key".into())).is_none()
        );
        assert!(parse_debug_override("http://127.0.0.1:18899/latest.json".into(), None).is_some());
        assert!(
            parse_debug_override(
                "https://user:secret@example.com/update".into(),
                Some("key".into())
            )
            .is_none()
        );
        assert!(
            parse_debug_override("https://example.com/update".into(), Some(" ".into())).is_none()
        );
        assert!(
            parse_debug_override("https://example.com/update".into(), Some("key".into())).is_some()
        );

        let valid = json!({
            "version": "v0.2.2",
            "platforms": {
                "windows-x86_64": {
                    "url": "https://github.com/Aenvo/MuseLink/releases/download/v0.2.2/MuseLink-0.2.2-windows-x64-setup.exe",
                    "signature": "disposable-invalid-signature"
                }
            }
        });
        let parsed: tauri_plugin_updater::RemoteRelease = serde_json::from_value(valid).unwrap();
        assert_eq!(parsed.version.to_string(), "0.2.2");
        assert!(parsed.download_url("windows-aarch64").is_err());
        assert!(
            serde_json::from_value::<tauri_plugin_updater::RemoteRelease>(
                json!({"version": "invalid"})
            )
            .is_err()
        );
        assert!(
            serde_json::from_value::<tauri_plugin_updater::RemoteRelease>(
                json!({"version": "0.2.2", "url": "https://example.com/update.exe"})
            )
            .is_err()
        );
    }

    #[test]
    fn bundled_changelogs_are_embedded_and_non_empty() {
        assert!(BUNDLED_CHANGELOG_ZH.contains("## [v0.2."));
        assert!(BUNDLED_CHANGELOG_EN.contains("## [v0.2."));
        assert!(BUNDLED_CHANGELOG_JA.contains("## [v0.2."));
        assert!(BUNDLED_CHANGELOG_KO.contains("## [v0.2."));
        assert_eq!(
            changelog_urls(Language::Japanese),
            (
                "ja",
                BUNDLED_CHANGELOG_JA,
                CHANGELOG_RAW_JA_URL,
                CHANGELOG_WEB_JA_URL,
            )
        );
        assert_eq!(
            changelog_urls(Language::Korean),
            (
                "ko",
                BUNDLED_CHANGELOG_KO,
                CHANGELOG_RAW_KO_URL,
                CHANGELOG_WEB_KO_URL,
            )
        );
    }

    #[test]
    fn nsis_uninstaller_detection_distinguishes_installed_and_portable() {
        let dir = std::env::temp_dir().join(format!(
            "muselink-updater-kind-{}",
            crate::core::token::generate()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!has_nsis_uninstaller(&dir));
        std::fs::write(dir.join("uninstall.exe"), b"stub").unwrap();
        assert!(has_nsis_uninstaller(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn semver_comparison_handles_v_prefix_and_prereleases() {
        assert!(is_newer_version("0.2.2", "0.2.3"));
        assert!(is_newer_version("0.2.2", "v0.3.0"));
        assert!(is_newer_version("0.2.3-rc.1", "0.2.3"));
        assert!(!is_newer_version("0.2.3", "0.2.3"));
        assert!(!is_newer_version("0.2.3", "0.2.2"));
        assert!(!is_newer_version("0.2.3", "0.2.3-rc.1"));
        assert!(!is_newer_version("0.2.3", "invalid"));
    }

    #[tokio::test]
    async fn static_manifest_check_handles_new_version_404_and_logs_failures() {
        use axum::{Router, http::StatusCode, routing::get};

        let app = Router::new()
            .route(
                "/newer.json",
                get(|| async {
                    (
                        StatusCode::OK,
                        r#"{"version":"v9.9.9","pub_date":"2026-11-28T00:00:00Z","notes":"release notes"}"#,
                    )
                }),
            )
            .route("/missing.json", get(|| async { StatusCode::NOT_FOUND }))
            .route(
                "/unavailable.json",
                get(|| async { StatusCode::SERVICE_UNAVAILABLE }),
            )
            .route(
                "/corrupt.json",
                get(|| async { (StatusCode::OK, "{not-valid-json") }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let dir = std::env::temp_dir().join(format!(
            "muselink-updater-manifest-{}",
            crate::core::token::generate()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("server.log");
        let logs = Audit::runtime(log_path.clone());
        crate::profile::set_current_language(crate::profile::Language::Chinese);

        let newer = check_static_manifest_from_endpoint(
            &format!("http://{addr}/newer.json"),
            "0.3.1".into(),
            InstallKind::Unsupported,
            &logs,
        )
        .await
        .unwrap();
        assert!(newer.available);
        assert_eq!(newer.version.as_deref(), Some("9.9.9"));
        assert!(!newer.can_install_in_app);

        let missing = check_static_manifest_from_endpoint(
            &format!("http://{addr}/missing.json"),
            "0.3.1".into(),
            InstallKind::Unsupported,
            &logs,
        )
        .await
        .unwrap();
        assert!(!missing.available);

        let err_503 = check_static_manifest_from_endpoint(
            &format!("http://{addr}/unavailable.json"),
            "0.3.1".into(),
            InstallKind::Unsupported,
            &logs,
        )
        .await
        .unwrap_err();
        assert!(err_503.contains("暂时不可用"));

        let err_json = check_static_manifest_from_endpoint(
            &format!("http://{addr}/corrupt.json"),
            "0.3.1".into(),
            InstallKind::Unsupported,
            &logs,
        )
        .await
        .unwrap_err();
        assert!(err_json.contains("暂时不可用"));

        let written = std::fs::read_to_string(&log_path).unwrap();
        assert!(written.contains("发现新版本 v9.9.9"));
        assert!(written.contains("更新检查返回异常状态码：503"));
        assert!(written.contains("更新清单解析失败："));
        assert!(written.contains("\"level\":\"warning\""));
        assert!(!written.contains("\"level\":\"warn\""));

        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_notification_deduplication_respects_toggle_and_version() {
        let up_to_date = UpdateCheckResult {
            configured: true,
            available: false,
            current_version: "0.5.1".into(),
            version: None,
            notes: None,
            date: None,
            can_install_in_app: true,
            install_kind: "nsis".into(),
            releases_url: RELEASES_PAGE_URL.into(),
            message: None,
        };
        let v052 = UpdateCheckResult {
            available: true,
            version: Some("0.5.2".into()),
            ..up_to_date.clone()
        };
        let v053 = UpdateCheckResult {
            available: true,
            version: Some("0.5.3".into()),
            ..up_to_date.clone()
        };

        assert_eq!(should_notify_update(true, None, &up_to_date), None);
        assert_eq!(should_notify_update(false, None, &v052), None);
        assert_eq!(should_notify_update(true, None, &v052), Some("0.5.2"));
        assert_eq!(should_notify_update(true, Some("0.5.2"), &v052), None);
        assert_eq!(
            should_notify_update(true, Some("0.5.2"), &v053),
            Some("0.5.3")
        );
        // 模拟退出/关机后重新启动：新的 UpdaterRuntime 内存去重状态为空，下次打开会再次提醒。
        let restarted_runtime = UpdaterRuntime::default();
        let restarted_last = restarted_runtime.notified_version.lock().unwrap().clone();
        assert_eq!(
            should_notify_update(true, restarted_last.as_deref(), &v052),
            Some("0.5.2")
        );
        assert_eq!(cached_available_version(Some(&up_to_date)), None);
        assert_eq!(
            cached_available_version(Some(&v052)).as_deref(),
            Some("0.5.2")
        );

        for lang in [
            Language::Chinese,
            Language::English,
            Language::Japanese,
            Language::Korean,
        ] {
            let (title, body) = update_notification_copy(lang, "0.5.2", true);
            assert!(title.contains("0.5.2"));
            assert!(!body.is_empty());
        }
    }
}
