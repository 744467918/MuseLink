//! 跨平台桌面系统通知封装：
//! - Windows：通过 `tauri-winrt-notification` 发送原生 WinRT Toast，按来源动态挂载左侧透明大图标（`appLogoOverride`），
//!   对单色/浅色品牌图标根据 `SystemUsesLightTheme` 自动切换深浅反色，并在 `HKCU\Software\Classes\AppUserModelId`
//!   注册 MuseLink 应用名与顶栏小图标，保证安装版、便携版与开发态表现一致；
//! - Linux：向 `tauri-plugin-notification` 传入对应来源的本地 PNG 图标路径（Freedesktop D-Bus 规范）；
//! - macOS：沿用 `tauri-plugin-notification`（系统自动使用 `.app` 图标）。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::core::agent_tasks::model::{
    AgentTaskStatus, MuseResultOutcome, TaskApprovalView, TaskDetailView, TaskDirection,
    TaskEndpoint,
};
use crate::profile::{Language, RuntimeProfile};

const NOTIFICATION_ICONS_SUBDIR: &str = "notification-icons";
const PROD_AUMID: &str = "io.github.aenvo.muselink";
const DEV_AUMID: &str = "io.github.aenvo.muselink.dev";

const ICON_MUSELINK: &[u8] = include_bytes!("../icons/128x128.png");
const ICON_MUSE: &[u8] = include_bytes!("../icons/notifications/muse.png");
const ICON_CLAUDE: &[u8] = include_bytes!("../icons/notifications/claude.png");
const ICON_ANTIGRAVITY: &[u8] = include_bytes!("../icons/notifications/antigravity.png");
const ICON_GEMINI: &[u8] = include_bytes!("../icons/notifications/gemini.png");
const ICON_DEEPSEEK: &[u8] = include_bytes!("../icons/notifications/deepseek.png");
const ICON_MINIMAX: &[u8] = include_bytes!("../icons/notifications/minimax.png");
const ICON_QWEN: &[u8] = include_bytes!("../icons/notifications/qwen.png");
const ICON_OPENAI_DARK: &[u8] = include_bytes!("../icons/notifications/openai-dark.png");
const ICON_OPENAI_LIGHT: &[u8] = include_bytes!("../icons/notifications/openai-light.png");
const ICON_CURSOR_DARK: &[u8] = include_bytes!("../icons/notifications/cursor-dark.png");
const ICON_CURSOR_LIGHT: &[u8] = include_bytes!("../icons/notifications/cursor-light.png");
const ICON_KIMI_DARK: &[u8] = include_bytes!("../icons/notifications/kimi-dark.png");
const ICON_KIMI_LIGHT: &[u8] = include_bytes!("../icons/notifications/kimi-light.png");
const ICON_OPENCODE_DARK: &[u8] = include_bytes!("../icons/notifications/opencode-dark.png");
const ICON_OPENCODE_LIGHT: &[u8] = include_bytes!("../icons/notifications/opencode-light.png");
const ICON_COPILOT_DARK: &[u8] = include_bytes!("../icons/notifications/copilot-dark.png");
const ICON_COPILOT_LIGHT: &[u8] = include_bytes!("../icons/notifications/copilot-light.png");
const ICON_MCP_DARK: &[u8] = include_bytes!("../icons/notifications/mcp-dark.png");
const ICON_MCP_LIGHT: &[u8] = include_bytes!("../icons/notifications/mcp-light.png");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotificationAvatar {
    MuseLink,
    Muse,
    Claude,
    OpenAi,
    Antigravity,
    Cursor,
    Gemini,
    DeepSeek,
    Kimi,
    MiniMax,
    Qwen,
    OpenCode,
    Copilot,
    Mcp,
}

impl NotificationAvatar {
    /// 与前端 `brand-logos.tsx::resolveAgentBrand` 对齐的品牌匹配规则：
    /// 优先匹配具体客户端/IDE，短标识（`agy`、`gpt`）走词元边界匹配防误伤。
    pub(crate) fn from_agent(worker_kind: Option<&str>, worker_name: Option<&str>) -> Self {
        let raw = format!(
            "{} {}",
            worker_kind.unwrap_or_default(),
            worker_name.unwrap_or_default()
        )
        .trim()
        .to_ascii_lowercase();
        if raw.is_empty() {
            return Self::Mcp;
        }
        let tokens: Vec<&str> = raw
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|t| !t.is_empty())
            .collect();
        let has_token = |needle: &str| tokens.contains(&needle);
        let compact: String = tokens.concat();

        if raw.contains("claude") {
            return Self::Claude;
        }
        if raw.contains("codex")
            || raw.contains("openai")
            || raw.contains("chatgpt")
            || has_token("gpt")
        {
            return Self::OpenAi;
        }
        if raw.contains("antigravity") || has_token("agy") {
            return Self::Antigravity;
        }
        if raw.contains("cursor") {
            return Self::Cursor;
        }
        if compact.contains("opencode") {
            return Self::OpenCode;
        }
        if raw.contains("copilot") {
            return Self::Copilot;
        }
        if raw.contains("gemini") {
            return Self::Gemini;
        }
        if raw.contains("deepseek") || has_token("dsh") {
            return Self::DeepSeek;
        }
        if raw.contains("kimi") || raw.contains("moonshot") {
            return Self::Kimi;
        }
        if raw.contains("minimax") || has_token("mcode") {
            return Self::MiniMax;
        }
        if raw.contains("qwen") || raw.contains("tongyi") {
            return Self::Qwen;
        }
        Self::Mcp
    }

    #[cfg(any(not(target_os = "macos"), test))]
    fn asset(self, light_theme: bool) -> (&'static str, &'static [u8]) {
        match self {
            Self::MuseLink => ("muselink.png", ICON_MUSELINK),
            Self::Muse => ("muse.png", ICON_MUSE),
            Self::Claude => ("claude.png", ICON_CLAUDE),
            Self::Antigravity => ("antigravity.png", ICON_ANTIGRAVITY),
            Self::Gemini => ("gemini.png", ICON_GEMINI),
            Self::DeepSeek => ("deepseek.png", ICON_DEEPSEEK),
            Self::MiniMax => ("minimax.png", ICON_MINIMAX),
            Self::Qwen => ("qwen.png", ICON_QWEN),
            Self::OpenAi if light_theme => ("openai-light.png", ICON_OPENAI_LIGHT),
            Self::OpenAi => ("openai-dark.png", ICON_OPENAI_DARK),
            Self::Cursor if light_theme => ("cursor-light.png", ICON_CURSOR_LIGHT),
            Self::Cursor => ("cursor-dark.png", ICON_CURSOR_DARK),
            Self::Kimi if light_theme => ("kimi-light.png", ICON_KIMI_LIGHT),
            Self::Kimi => ("kimi-dark.png", ICON_KIMI_DARK),
            Self::OpenCode if light_theme => ("opencode-light.png", ICON_OPENCODE_LIGHT),
            Self::OpenCode => ("opencode-dark.png", ICON_OPENCODE_DARK),
            Self::Copilot if light_theme => ("copilot-light.png", ICON_COPILOT_LIGHT),
            Self::Copilot => ("copilot-dark.png", ICON_COPILOT_DARK),
            Self::Mcp if light_theme => ("mcp-light.png", ICON_MCP_LIGHT),
            Self::Mcp => ("mcp-dark.png", ICON_MCP_DARK),
        }
    }

    #[cfg(windows)]
    fn alt_text(self) -> &'static str {
        match self {
            Self::MuseLink => "MuseLink",
            Self::Muse => "Muse",
            Self::Claude => "Claude Code",
            Self::OpenAi => "Codex",
            Self::Antigravity => "Antigravity",
            Self::Cursor => "Cursor",
            Self::Gemini => "Gemini",
            Self::DeepSeek => "DeepSeek",
            Self::Kimi => "Kimi",
            Self::MiniMax => "MiniMax",
            Self::Qwen => "Qwen",
            Self::OpenCode => "OpenCode",
            Self::Copilot => "Copilot",
            Self::Mcp => "Agent",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NotificationAction {
    FocusMain,
    OpenTasks { task_id: Option<String> },
    OpenUpdatePrompt,
}

#[derive(Debug, Clone)]
pub(crate) struct NotificationPayload {
    pub id: i32,
    pub title: String,
    pub body: String,
    pub detail: Option<String>,
    pub avatar: NotificationAvatar,
    pub long_duration: bool,
    pub action: NotificationAction,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PendingTaskFocus {
    pub task_id: Option<String>,
    pub nonce: u64,
}

#[derive(Debug, Clone)]
struct NotificationConfig {
    #[allow(dead_code)]
    icons_dir: PathBuf,
    #[cfg(windows)]
    app_id: String,
}

static CONFIG: OnceLock<NotificationConfig> = OnceLock::new();
static FOCUS_NONCE: AtomicU64 = AtomicU64::new(1);
static PENDING_TASK_FOCUS: Mutex<Option<PendingTaskFocus>> = Mutex::new(None);

/// 在应用启动阶段初始化通知资源：
/// 1. 准备 `<profile.home>/notification-icons` 目录并落盘 MuseLink 主图标；
/// 2. 在 Windows 上写入当前用户 HKCU AUMID（无需管理员权限），确保安装版、便携版与开发态顶栏均显示 MuseLink 图标与名称。
pub(crate) fn init(profile: &RuntimeProfile) {
    let icons_dir = profile.home.join(NOTIFICATION_ICONS_SUBDIR);
    #[cfg(windows)]
    let app_id = {
        let aumid = windows_aumid(profile.is_development()).to_owned();
        let display_name = if profile.is_development() {
            "MuseLink (Dev)"
        } else {
            "MuseLink"
        };
        if let Ok(path) = materialize_asset(&icons_dir, "muselink.png", ICON_MUSELINK) {
            let _ = register_hkcu_aumid(&aumid, display_name, &path);
        }
        aumid
    };
    let _ = CONFIG.set(NotificationConfig {
        icons_dir,
        #[cfg(windows)]
        app_id,
    });
}

/// 若主窗口当前可见且已获得焦点，返回 `true`（协作类通知用于前景免打扰）。
pub(crate) fn is_main_window_focused(app: &AppHandle) -> bool {
    app.get_webview_window("main").is_some_and(|window| {
        window.is_visible().unwrap_or(false) && window.is_focused().unwrap_or(false)
    })
}

pub(crate) fn take_pending_task_focus() -> Option<PendingTaskFocus> {
    PENDING_TASK_FOCUS
        .lock()
        .ok()
        .and_then(|mut guard| guard.take())
}

fn record_pending_task_focus(task_id: Option<String>) -> PendingTaskFocus {
    let focus = PendingTaskFocus {
        task_id,
        nonce: FOCUS_NONCE.fetch_add(1, Ordering::Relaxed),
    };
    if let Ok(mut guard) = PENDING_TASK_FOCUS.lock() {
        *guard = Some(focus.clone());
    }
    focus
}

#[cfg(any(windows, test))]
fn windows_aumid(is_development: bool) -> &'static str {
    if is_development {
        DEV_AUMID
    } else {
        PROD_AUMID
    }
}

/// 去除 Windows `\\?\` 扩展路径前缀，避免 WinRT Toast XML `file:///` 无法加载图标。
fn normalize_toast_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(raw) = path.to_str()
            && let Some(stripped) = raw.strip_prefix(r"\\?\")
            && !stripped.starts_with("UNC\\")
        {
            return PathBuf::from(stripped);
        }
    }
    path
}

#[cfg(any(not(target_os = "macos"), test))]
fn materialize_asset(dir: &Path, filename: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let target = normalize_toast_path(dir.join(filename));
    if let Ok(existing) = std::fs::read(&target)
        && existing == bytes
    {
        return Ok(target);
    }
    let tmp = dir.join(format!("{filename}.tmp"));
    std::fs::write(&tmp, bytes)?;
    if let Err(err) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(&target, bytes).map_err(|_| err)?;
    }
    Ok(target)
}

#[cfg(not(target_os = "macos"))]
fn resolve_avatar_path(avatar: NotificationAvatar, light_theme: bool) -> Option<PathBuf> {
    let dir = CONFIG
        .get()
        .map(|cfg| cfg.icons_dir.clone())
        .unwrap_or_else(|| {
            std::env::temp_dir()
                .join("muselink")
                .join(NOTIFICATION_ICONS_SUBDIR)
        });
    let (filename, bytes) = avatar.asset(light_theme);
    materialize_asset(&dir, filename, bytes).ok()
}

pub(crate) fn dispatch_action(app: &AppHandle, action: &NotificationAction) {
    match action {
        NotificationAction::FocusMain => focus_main_window(app),
        NotificationAction::OpenTasks { task_id } => {
            let pending = record_pending_task_focus(task_id.clone());
            focus_main_window(app);
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                if let Some(window) = handle.get_webview_window("main") {
                    let _ = window.emit("navigate-to-tasks", pending);
                }
            });
        }
        NotificationAction::OpenUpdatePrompt => {
            crate::updater::open_update_prompt(app);
        }
    }
}

fn focus_main_window(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            // 若此前处于全屏 Space，先清除 CanJoinAllSpaces 让 macOS 在激活时自动切回主窗口所在桌面
            if let Some(window) = handle.get_webview_window("main") {
                let _ = window.set_visible_on_all_workspaces(false);
            }
            let _ = crate::tray::open_main(&handle);
        });
    }
    #[cfg(not(target_os = "macos"))]
    {
        crate::tray::show_main(app);
    }
}

pub(crate) fn send(app: &AppHandle, payload: NotificationPayload) {
    #[cfg(windows)]
    {
        send_windows(app, payload);
    }
    #[cfg(not(windows))]
    {
        send_plugin(app, &payload);
    }
}

fn format_plugin_body(body: &str, detail: Option<&str>) -> String {
    match detail.map(str::trim).filter(|s| !s.is_empty()) {
        Some(extra) if !body.trim().is_empty() => format!("{body}\n{extra}"),
        Some(extra) => extra.to_owned(),
        None => body.to_owned(),
    }
}

fn send_plugin(app: &AppHandle, payload: &NotificationPayload) {
    let combined_body = format_plugin_body(&payload.body, payload.detail.as_deref());
    #[allow(unused_mut)]
    let mut builder = app
        .notification()
        .builder()
        .id(payload.id)
        .title(&payload.title)
        .body(&combined_body);
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(icon_path) = resolve_avatar_path(payload.avatar, false)
        && let Some(path_str) = icon_path.to_str()
    {
        builder = builder.icon(path_str);
    }
    let _ = builder.show();
}

#[cfg(windows)]
fn send_windows(app: &AppHandle, payload: NotificationPayload) {
    let app_handle = app.clone();
    let app_id = CONFIG
        .get()
        .map(|cfg| cfg.app_id.clone())
        .unwrap_or_else(|| PROD_AUMID.to_owned());

    tauri::async_runtime::spawn_blocking(move || {
        use tauri_winrt_notification::{Duration, IconCrop, Sound, Toast};

        let light_theme = windows_shell_is_light_theme();
        let icon_path = resolve_avatar_path(payload.avatar, light_theme);

        let mut toast = Toast::new(&app_id)
            .title(&payload.title)
            .text1(&payload.body)
            .sound(Some(Sound::Default))
            .duration(if payload.long_duration {
                Duration::Long
            } else {
                Duration::Short
            });

        if let Some(detail) = payload
            .detail
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            toast = toast.text2(detail);
        }

        if let Some(path) = icon_path.as_deref() {
            toast = toast.icon(path, IconCrop::Square, payload.avatar.alt_text());
        }

        let click_handle = app_handle.clone();
        let click_action = payload.action.clone();
        toast = toast.on_activated(move |_| {
            dispatch_action(&click_handle, &click_action);
            Ok(())
        });

        if toast.show().is_err() {
            // 若 WinRT Toast 异常失败，静默回退至 Tauri 插件兜底，不丢失通知
            send_plugin(&app_handle, &payload);
        }
    });
}

/// 读取 Windows 系统外壳主题（任务栏与通知中心跟随 `SystemUsesLightTheme`）：
/// `1` 为浅色，`0` 或读取失败时按深色处理。
#[cfg(windows)]
fn windows_shell_is_light_theme() -> bool {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};

    let subkey: Vec<u16> =
        OsStr::new(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
    let value_name: Vec<u16> = OsStr::new("SystemUsesLightTheme")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut data: u32 = 0;
    let mut data_len: u32 = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value_name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut data as *mut u32).cast::<std::ffi::c_void>(),
            &mut data_len,
        )
    };
    status == 0 && data != 0
}

#[cfg(windows)]
fn register_hkcu_aumid(aumid: &str, display_name: &str, icon_path: &Path) -> Result<(), u32> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
        RegCreateKeyExW, RegSetValueExW,
    };

    fn to_wide_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    unsafe fn set_reg_sz(hkey: HKEY, name: &str, value: &OsStr) -> Result<(), u32> {
        let wide_name = to_wide_null(OsStr::new(name));
        let wide_val = to_wide_null(value);
        let byte_len = u32::try_from(wide_val.len() * std::mem::size_of::<u16>()).unwrap_or(0);
        let status = unsafe {
            RegSetValueExW(
                hkey,
                wide_name.as_ptr(),
                0,
                REG_SZ,
                wide_val.as_ptr().cast::<u8>(),
                byte_len,
            )
        };
        if status == 0 { Ok(()) } else { Err(status) }
    }

    let subkey = format!(r"Software\Classes\AppUserModelId\{aumid}");
    let wide_subkey = to_wide_null(OsStr::new(&subkey));
    let mut hkey: HKEY = std::ptr::null_mut();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            wide_subkey.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        )
    };
    if status != 0 {
        return Err(status);
    }

    let result = unsafe {
        set_reg_sz(hkey, "DisplayName", OsStr::new(display_name))
            .and_then(|_| set_reg_sz(hkey, "IconUri", icon_path.as_os_str()))
            .and_then(|_| set_reg_sz(hkey, "IconBackgroundColor", OsStr::new("0")))
    };
    unsafe {
        RegCloseKey(hkey);
    }
    result
}

pub(crate) const AGENT_TASK_NOTIFICATION_ID: i32 = 2004;

fn single_line_preview(raw: &str, max_chars: usize) -> String {
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let collapsed: String = first_line.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut iter = collapsed.char_indices();
    let Some((cut, _)) = iter.nth(max_chars) else {
        return collapsed;
    };
    format!("{}…", &collapsed[..cut])
}

fn with_short_code(short_code: Option<&str>, heading: &str) -> String {
    match short_code.map(str::trim).filter(|s| !s.is_empty()) {
        Some(code) => format!("{code} {heading}"),
        None => heading.to_owned(),
    }
}

fn join_meta_parts(parts: &[Option<&str>]) -> Option<String> {
    let kept: Vec<&str> = parts
        .iter()
        .flatten()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if kept.is_empty() {
        None
    } else {
        Some(kept.join(" · "))
    }
}

fn endpoint_agent_info(endpoint: &TaskEndpoint) -> (Option<&str>, Option<&str>) {
    match endpoint {
        TaskEndpoint::Agent {
            worker_kind, label, ..
        } => (worker_kind.as_deref(), label.as_deref()),
        _ => (None, None),
    }
}

fn avatar_for_task_worker(
    task: &TaskDetailView,
    fallback: NotificationAvatar,
) -> NotificationAvatar {
    if let Some(worker) = task.worker.as_ref() {
        return NotificationAvatar::from_agent(
            Some(worker.worker_kind.as_str()),
            worker.worker_name.as_deref(),
        );
    }
    let (from_kind, from_label) = endpoint_agent_info(&task.from);
    if from_kind.is_some() || from_label.is_some() {
        return NotificationAvatar::from_agent(from_kind, from_label);
    }
    let (to_kind, to_label) = endpoint_agent_info(&task.to);
    if to_kind.is_some() || to_label.is_some() {
        return NotificationAvatar::from_agent(to_kind, to_label);
    }
    fallback
}

fn worker_display_label(task: &TaskDetailView) -> Option<&str> {
    task.worker
        .as_ref()
        .and_then(|w| {
            w.worker_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    let kind = w.worker_kind.trim();
                    (!kind.is_empty()).then_some(kind)
                })
        })
        .or_else(|| {
            let (kind, label) = endpoint_agent_info(&task.from);
            label
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| kind.map(str::trim).filter(|s| !s.is_empty()))
        })
}

/// 构造入箱审批系统通知：区分正/反向交接，匹配来源头像（Muse 或发起方 Agent）并补齐短编号与工作区元信息。
pub(crate) fn build_approval_notification(
    lang: Language,
    approval: &TaskApprovalView,
) -> NotificationPayload {
    let is_reverse = approval.direction == TaskDirection::AgentToMuse;
    let heading = if is_reverse {
        lang.text(
            "请求向 Muse 发送交接",
            "Handoff to Muse waiting for approval",
            "Muse への引き継ぎが承認待ちです",
            "Muse로 보낼 인계가 승인 대기 중입니다",
        )
    } else {
        lang.text(
            "Muse 派来新任务",
            "New task from Muse",
            "Muse から新しいタスクが届きました",
            "Muse에서 새 작업이 도착했습니다",
        )
    };
    let title = with_short_code(approval.short_code.as_deref(), heading);
    let body = single_line_preview(&approval.title, 120);
    let (avatar, detail) = if is_reverse {
        let (kind, label) = endpoint_agent_info(&approval.from);
        let agent_name = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| kind.map(str::trim).filter(|s| !s.is_empty()));
        let target = approval.token_label.trim();
        let detail = match (agent_name, !target.is_empty()) {
            (Some(a), true) => Some(format!("{a} → {target}")),
            (Some(a), false) => Some(a.to_owned()),
            (None, true) => Some(target.to_owned()),
            (None, false) => None,
        };
        (NotificationAvatar::from_agent(kind, label), detail)
    } else {
        let detail = join_meta_parts(&[Some(&approval.token_label), Some(&approval.root)]);
        (NotificationAvatar::Muse, detail)
    };

    NotificationPayload {
        id: AGENT_TASK_NOTIFICATION_ID,
        title,
        body,
        detail,
        avatar,
        long_duration: true,
        action: NotificationAction::OpenTasks {
            task_id: Some(approval.task_id.clone()),
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TaskNotifyFingerprint {
    status: AgentTaskStatus,
    muse_result_at: Option<String>,
    unanswered_clarification_id: Option<String>,
}

fn fingerprint_of(task: &TaskDetailView) -> TaskNotifyFingerprint {
    let unanswered_clarification_id = task
        .clarifications
        .iter()
        .rev()
        .find(|q| q.answer.is_none())
        .map(|q| q.id.clone());
    TaskNotifyFingerprint {
        status: task.status,
        muse_result_at: task.muse_result.as_ref().map(|r| r.submitted_at.clone()),
        unanswered_clarification_id,
    }
}

/// 桌面壳层协作任务状态跃迁跟踪器：
/// - 启动时先 `seed()` 建立基线，绝不重弹历史旧任务；
/// - 每次任务变更仅对真实状态跃迁或新结果到达产出一次通知，天然去重防刷屏。
#[derive(Debug, Default)]
pub(crate) struct TaskNotificationTracker {
    seen: HashMap<String, TaskNotifyFingerprint>,
}

impl TaskNotificationTracker {
    pub(crate) fn seed(&mut self, tasks: &[TaskDetailView]) {
        self.seen.clear();
        for task in tasks {
            self.seen.insert(task.task_id.clone(), fingerprint_of(task));
        }
    }

    pub(crate) fn collect_transitions(
        &mut self,
        lang: Language,
        tasks: &[TaskDetailView],
    ) -> Vec<NotificationPayload> {
        let mut live_ids = HashSet::with_capacity(tasks.len());
        let mut notifications = Vec::new();

        for task in tasks {
            live_ids.insert(task.task_id.clone());
            let next = fingerprint_of(task);
            let prev = self.seen.insert(task.task_id.clone(), next.clone());
            if task.archived {
                continue;
            }

            // 1. 反向交接：Muse 首次交回结果（或结果更新）
            let muse_result_arrived = next.muse_result_at.is_some()
                && prev.as_ref().and_then(|p| p.muse_result_at.as_deref())
                    != next.muse_result_at.as_deref();
            if muse_result_arrived && let Some(result) = task.muse_result.as_ref() {
                let heading = match result.outcome {
                    MuseResultOutcome::Completed => lang.text(
                        "Muse 已返回结果",
                        "Muse returned a result",
                        "Muse から結果が届きました",
                        "Muse가 결과를 반환했습니다",
                    ),
                    MuseResultOutcome::Failed => lang.text(
                        "Muse 返回失败结果",
                        "Muse reported a failure",
                        "Muse から失敗結果が届きました",
                        "Muse가 실패 결과를 반환했습니다",
                    ),
                };
                let summary = single_line_preview(&result.summary, 100);
                let detail = if summary.is_empty() {
                    join_meta_parts(&[Some(&task.token_label)])
                } else {
                    Some(summary)
                };
                notifications.push(NotificationPayload {
                    id: AGENT_TASK_NOTIFICATION_ID,
                    title: with_short_code(task.short_code.as_deref(), heading),
                    body: single_line_preview(&task.spec.title, 120),
                    detail,
                    avatar: NotificationAvatar::Muse,
                    long_duration: true,
                    action: NotificationAction::OpenTasks {
                        task_id: Some(task.task_id.clone()),
                    },
                });
                continue;
            }

            let status_changed = prev.as_ref().is_none_or(|p| p.status != next.status);
            let new_clarification = next.status == AgentTaskStatus::NeedsInput
                && next.unanswered_clarification_id.is_some()
                && prev
                    .as_ref()
                    .and_then(|p| p.unanswered_clarification_id.as_deref())
                    != next.unanswered_clarification_id.as_deref();

            if !status_changed && !new_clarification {
                continue;
            }

            match next.status {
                AgentTaskStatus::AwaitingPlanReview => {
                    let heading = lang.text(
                        "执行方案等待确认",
                        "Execution plan waiting for approval",
                        "実行プランが承認待ちです",
                        "실행 계획이 승인 대기 중입니다",
                    );
                    notifications.push(NotificationPayload {
                        id: AGENT_TASK_NOTIFICATION_ID,
                        title: with_short_code(task.short_code.as_deref(), heading),
                        body: single_line_preview(&task.spec.title, 120),
                        detail: join_meta_parts(&[
                            worker_display_label(task),
                            Some(&task.spec.root),
                        ]),
                        avatar: avatar_for_task_worker(task, NotificationAvatar::Mcp),
                        long_duration: true,
                        action: NotificationAction::OpenTasks {
                            task_id: Some(task.task_id.clone()),
                        },
                    });
                }
                AgentTaskStatus::NeedsInput => {
                    let heading = lang.text(
                        "需要你确认问题",
                        "Agent is waiting for your reply",
                        "エージェントが回答を待っています",
                        "에이전트가 답변을 기다리고 있습니다",
                    );
                    let question = task
                        .clarifications
                        .iter()
                        .rev()
                        .find(|q| q.answer.is_none())
                        .map(|q| single_line_preview(&q.question, 120))
                        .filter(|s| !s.is_empty());
                    let (body, detail) = match question {
                        Some(q) => (q, Some(single_line_preview(&task.spec.title, 100))),
                        None => (
                            single_line_preview(&task.spec.title, 120),
                            join_meta_parts(&[worker_display_label(task)]),
                        ),
                    };
                    notifications.push(NotificationPayload {
                        id: AGENT_TASK_NOTIFICATION_ID,
                        title: with_short_code(task.short_code.as_deref(), heading),
                        body,
                        detail,
                        avatar: avatar_for_task_worker(task, NotificationAvatar::Mcp),
                        long_duration: true,
                        action: NotificationAction::OpenTasks {
                            task_id: Some(task.task_id.clone()),
                        },
                    });
                }
                AgentTaskStatus::AwaitingReview => {
                    let heading = lang.text(
                        "已完成，等待验收",
                        "Ready for your review",
                        "作業が完了し、検収待ちです",
                        "작업이 완료되어 검수 대기 중입니다",
                    );
                    notifications.push(NotificationPayload {
                        id: AGENT_TASK_NOTIFICATION_ID,
                        title: with_short_code(task.short_code.as_deref(), heading),
                        body: single_line_preview(&task.spec.title, 120),
                        detail: join_meta_parts(&[
                            worker_display_label(task),
                            Some(&task.spec.root),
                        ]),
                        avatar: avatar_for_task_worker(task, NotificationAvatar::Mcp),
                        long_duration: true,
                        action: NotificationAction::OpenTasks {
                            task_id: Some(task.task_id.clone()),
                        },
                    });
                }
                AgentTaskStatus::EscalatedToUser
                | AgentTaskStatus::Failed
                | AgentTaskStatus::TimedOut => {
                    let heading = match next.status {
                        AgentTaskStatus::EscalatedToUser => lang.text(
                            "执行暂停，需要人工介入",
                            "Paused — needs your attention",
                            "一時停止しました（手動確認が必要）",
                            "일시 중지됨 — 수동 확인 필요",
                        ),
                        AgentTaskStatus::TimedOut => lang.text(
                            "执行超时",
                            "Task timed out",
                            "タスクがタイムアウトしました",
                            "작업 시간이 초과되었습니다",
                        ),
                        _ => lang.text(
                            "执行失败",
                            "Task failed",
                            "タスクの実行に失敗しました",
                            "작업 실행에 실패했습니다",
                        ),
                    };
                    let reason = task
                        .terminal_reason
                        .as_deref()
                        .map(|r| single_line_preview(r, 100))
                        .filter(|s| !s.is_empty());
                    let detail = reason.or_else(|| join_meta_parts(&[worker_display_label(task)]));
                    notifications.push(NotificationPayload {
                        id: AGENT_TASK_NOTIFICATION_ID,
                        title: with_short_code(task.short_code.as_deref(), heading),
                        body: single_line_preview(&task.spec.title, 120),
                        detail,
                        avatar: avatar_for_task_worker(task, NotificationAvatar::MuseLink),
                        long_duration: true,
                        action: NotificationAction::OpenTasks {
                            task_id: Some(task.task_id.clone()),
                        },
                    });
                }
                _ => {}
            }
        }

        self.seen.retain(|id, _| live_ids.contains(id));
        notifications
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avatar_resolution_matches_brand_and_theme_variants() {
        assert_eq!(
            NotificationAvatar::from_agent(Some("claude-code"), None),
            NotificationAvatar::Claude
        );
        assert_eq!(
            NotificationAvatar::from_agent(Some("codex"), None),
            NotificationAvatar::OpenAi
        );
        assert_eq!(
            NotificationAvatar::from_agent(Some("agy"), None),
            NotificationAvatar::Antigravity
        );
        assert_eq!(
            NotificationAvatar::from_agent(None, Some("Cursor IDE")),
            NotificationAvatar::Cursor
        );
        assert_eq!(
            NotificationAvatar::from_agent(Some("custom-mcp"), None),
            NotificationAvatar::Mcp
        );

        // Colored logos stay identical across dark/light themes.
        assert_eq!(
            NotificationAvatar::Muse.asset(false).0,
            NotificationAvatar::Muse.asset(true).0
        );
        assert_eq!(
            NotificationAvatar::Claude.asset(false).0,
            NotificationAvatar::Claude.asset(true).0
        );
        assert_eq!(
            NotificationAvatar::Antigravity.asset(false).0,
            NotificationAvatar::Antigravity.asset(true).0
        );

        // Monochrome logos flip between dark-shell and light-shell assets.
        assert_eq!(NotificationAvatar::OpenAi.asset(false).0, "openai-dark.png");
        assert_eq!(NotificationAvatar::OpenAi.asset(true).0, "openai-light.png");
        assert_eq!(NotificationAvatar::Cursor.asset(false).0, "cursor-dark.png");
        assert_eq!(NotificationAvatar::Cursor.asset(true).0, "cursor-light.png");
        assert_eq!(NotificationAvatar::Mcp.asset(false).0, "mcp-dark.png");
        assert_eq!(NotificationAvatar::Mcp.asset(true).0, "mcp-light.png");
    }

    #[test]
    fn materialize_asset_writes_and_refreshes_embedded_png() {
        let dir = std::env::temp_dir().join(format!(
            "muselink-notif-icon-{}",
            crate::core::token::generate()
        ));
        let (name, bytes) = NotificationAvatar::Muse.asset(false);
        let path = materialize_asset(&dir, name, bytes).expect("should write icon");
        assert!(path.is_file());
        assert_eq!(std::fs::read(&path).unwrap(), ICON_MUSE);
        assert!(
            !path.to_string_lossy().starts_with(r"\\?\"),
            "toast icon path must not keep verbatim prefix"
        );

        std::fs::write(&path, b"stale").unwrap();
        let refreshed = materialize_asset(&dir, name, bytes).expect("should refresh stale icon");
        assert_eq!(refreshed, path);
        assert_eq!(std::fs::read(&path).unwrap(), ICON_MUSE);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn windows_aumid_separates_prod_and_dev_profiles() {
        assert_eq!(windows_aumid(false), PROD_AUMID);
        assert_eq!(windows_aumid(true), DEV_AUMID);
        assert_ne!(windows_aumid(false), windows_aumid(true));
    }

    #[test]
    fn format_plugin_body_combines_optional_detail_cleanly() {
        assert_eq!(format_plugin_body("Title", None), "Title");
        assert_eq!(format_plugin_body("Title", Some("   ")), "Title");
        assert_eq!(
            format_plugin_body("Title", Some("Muse · repo")),
            "Title\nMuse · repo"
        );
    }

    #[test]
    fn tracker_seeds_without_spam_and_emits_avatar_per_lifecycle_transition() {
        use crate::core::agent_tasks::model::{
            ClarificationQuestion, MuseResult, TaskDiskUsage, TaskSpec, WorkerIdentity,
            WorkspaceMode,
        };

        let make_task = |id: &str, status: AgentTaskStatus| TaskDetailView {
            previous_attempt: None,
            short_code: Some("#7".into()),
            failed_attempts: vec![],
            failed_attempts_dropped: 0,
            side_effects: vec![],
            side_effects_dropped: 0,
            irreversible_side_effects_dropped: 0,
            handoff_count: 0,
            max_handoffs: 4,
            host_restarted_stale: false,
            direction: TaskDirection::MuseToAgent,
            from: TaskEndpoint::Muse {
                token_id: "tok_1".into(),
                label: "Muse-Main".into(),
            },
            to: TaskEndpoint::Agent {
                worker_kind: Some("claude".into()),
                worker_id: None,
                label: Some("Claude Code".into()),
            },
            messages: vec![],
            last_change_seq: 1,
            muse_ack_note: None,
            muse_acked_at: None,
            muse_result: None,
            inherited_from_task_id: None,
            task_id: id.into(),
            space_id: "default".into(),
            token_id: "tok_1".into(),
            token_label: "Muse-Main".into(),
            spec: TaskSpec {
                title: "Add notification icons".into(),
                goal: "Ship avatar icons".into(),
                root: "muselink".into(),
                cwd: ".".into(),
                acceptance_criteria: vec![],
                out_of_scope: vec![],
                scope_paths: vec![],
                context_refs: vec![],
                instructions: None,
                require_plan_review: false,
                workspace_mode: None,
                space: None,
                parent_task_id: None,
                depends_on: vec![],
                timeout_sec: 1800,
                max_revisions: 3,
                idempotency_key: "k1".into(),
            },
            spec_hash: "h".into(),
            status,
            workspace_mode: WorkspaceMode::ManagedWorktree,
            source_cwd: ".".into(),
            effective_cwd: ".".into(),
            handoff_dir: String::new(),
            handoff_files: vec![],
            worktree_branch: None,
            worktree_merged: false,
            worktree_cleaned: false,
            worktree_has_unmerged: false,
            archived: false,
            archived_at: None,
            disk_usage: TaskDiskUsage::default(),
            worker: Some(WorkerIdentity {
                worker_kind: "antigravity".into(),
                worker_id: "w1".into(),
                worker_name: Some("Antigravity".into()),
                worker_session_id: None,
                external_ref: None,
                identity_verified: true,
                identity_source: "mcp".into(),
            }),
            revision: 1,
            event_seq: 1,
            approved_by: None,
            plan: None,
            clarifications: vec![],
            revisions: vec![],
            latest_result: None,
            terminal_reason: None,
            events: vec![],
            created_at: "2026-12-22T00:00:00Z".into(),
            updated_at: "2026-12-22T00:00:00Z".into(),
        };

        let mut tracker = TaskNotificationTracker::default();
        let mut t1 = make_task("tsk_1", AgentTaskStatus::AwaitingReview);
        tracker.seed(std::slice::from_ref(&t1));

        // Re-evaluating unchanged seeded state emits nothing.
        assert!(
            tracker
                .collect_transitions(Language::Chinese, std::slice::from_ref(&t1))
                .is_empty()
        );

        // Transition to NeedsInput emits Antigravity avatar + question body.
        t1.status = AgentTaskStatus::NeedsInput;
        t1.clarifications.push(ClarificationQuestion {
            id: "q1".into(),
            question: "Should dark mode invert monochrome logos?".into(),
            options: vec![],
            recommended_index: None,
            asked_at: "2026-12-22T00:01:00Z".into(),
            answer: None,
            answered_by: None,
            answered_at: None,
        });
        let emitted = tracker.collect_transitions(Language::Chinese, std::slice::from_ref(&t1));
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].avatar, NotificationAvatar::Antigravity);
        assert!(emitted[0].title.starts_with("#7 "));
        assert_eq!(emitted[0].body, "Should dark mode invert monochrome logos?");
        assert_eq!(
            emitted[0].action,
            NotificationAction::OpenTasks {
                task_id: Some("tsk_1".into())
            }
        );

        // Same state again is deduplicated.
        assert!(
            tracker
                .collect_transitions(Language::Chinese, std::slice::from_ref(&t1))
                .is_empty()
        );

        // Muse result arrival emits Muse avatar regardless of task worker.
        t1.muse_result = Some(MuseResult {
            outcome: MuseResultOutcome::Completed,
            summary: "All checks passed.\nSecond line ignored".into(),
            submitted_by: "muse".into(),
            submitted_at: "2026-12-22T00:02:00Z".into(),
        });
        let emitted = tracker.collect_transitions(Language::English, std::slice::from_ref(&t1));
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].avatar, NotificationAvatar::Muse);
        assert_eq!(emitted[0].detail.as_deref(), Some("All checks passed."));
    }

    #[cfg(windows)]
    #[test]
    fn normalize_toast_path_strips_verbatim_drive_prefix_only() {
        assert_eq!(
            normalize_toast_path(PathBuf::from(r"\\?\C:\Users\Alice\icon.png")),
            PathBuf::from(r"C:\Users\Alice\icon.png")
        );
        assert_eq!(
            normalize_toast_path(PathBuf::from(r"C:\Users\Alice\icon.png")),
            PathBuf::from(r"C:\Users\Alice\icon.png")
        );
    }
}
