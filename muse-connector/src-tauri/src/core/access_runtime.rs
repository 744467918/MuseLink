use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, RwLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;

use super::access::{
    AccessPolicy, ERR_NOT_AUTHORIZED, GrantScope, Operation, ScopeMode, fixed_local_roots,
    protected_path, reject_reparse_ancestors,
};
use super::agent_tokens::{
    self, AGENT_TOKENS_FILE, AgentPrincipal, AgentTaskRole, AgentTokenDraft, AgentTokenRecord,
    AgentTokenUpdate, AgentTokenView, ClientIdentityResult, IdentityRateLimiter,
    IdentityUpdateError, IssuedAgentToken, LEGACY_AGENT_TOKEN_FILE, LoadedAgentToken,
    MAX_AGENT_TOKENS,
};
use super::audit::now_iso;
use super::config::BridgeConfig;
use super::search::{SearchError, SearchIndex, SearchRequest, SearchResponse};
use super::token;
use crate::profile::RuntimeProfile;

const VERSION: u32 = 1;
const INDEX_MARKER: &str = "search-index-state";
const LAST_USED_FLUSH_INTERVAL: Duration = Duration::from_secs(60);
const HEALTH_PROBE_TTL: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
enum IndexPhase {
    Waiting,
    Indexing,
    Ready,
    DirectorySearch,
    Unavailable,
    Clearing,
    Cleared,
    ClearFailed,
}

impl IndexPhase {
    fn suspended(self) -> bool {
        matches!(self, Self::Clearing | Self::Cleared | Self::ClearFailed)
    }
}

#[derive(Clone, Serialize)]
pub(crate) struct IndexStatus {
    state: IndexPhase,
    bytes: Option<u64>,
}

#[derive(Default)]
struct IndexLifecycle {
    prewarm_cancel: Arc<AtomicBool>,
    stopped: bool,
}

#[derive(Serialize, Deserialize)]
struct AccessSettings {
    version: u32,
    policy: AccessPolicy,
    #[serde(default)]
    preserve_legacy_read_only: bool,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    folder_network_aliases: BTreeSet<String>,
}

struct ActiveAccess {
    policy: Option<AccessPolicy>,
    folder_network_aliases: BTreeSet<String>,
    cached_network_aliases: Vec<String>,
    preserve_legacy_read_only: bool,
    tokens: Vec<LoadedAgentToken>,
    tokens_version: u64,
    store_state: &'static str,
    blocked: bool,
    cancel: Arc<AtomicBool>,
}

pub(crate) struct HealthProbeGuard {
    access: Arc<AccessRuntime>,
    digest: [u8; 32],
}

impl Drop for HealthProbeGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.access.health_probe.lock()
            && guard.as_ref().is_some_and(|(d, _)| *d == self.digest)
        {
            *guard = None;
        }
    }
}

#[derive(Debug)]
pub(crate) enum AgentSearchError {
    Unauthorized,
    Forbidden,
    Search(SearchError),
    WorkerFailed,
}

#[derive(Serialize)]
pub(crate) struct AgentDesktopLocation {
    pub root: String,
    pub path: String,
    pub absolute_path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuthorizedFolderNode {
    pub name: String,
    pub alias: String,
    pub relative: String,
    pub scope: String,
    pub path: String,
    pub has_children: bool,
}

#[derive(Default)]
struct DynamicWriteProtected {
    enqueue_hooks: Vec<PathBuf>,
    search: Vec<PathBuf>,
    cli: Vec<PathBuf>,
}

impl DynamicWriteProtected {
    fn is_empty(&self) -> bool {
        self.search.is_empty() && self.cli.is_empty() && self.enqueue_hooks.is_empty()
    }

    fn len(&self) -> usize {
        self.search.len() + self.cli.len() + self.enqueue_hooks.len()
    }

    fn contains(&self, path: &Path) -> bool {
        protected_path(path, &self.search)
            || protected_path(path, &self.cli)
            || protected_path(path, &self.enqueue_hooks)
    }
}

pub(crate) struct AccessRuntime {
    settings_path: PathBuf,
    agent_tokens_path: PathBuf,
    protected: Vec<PathBuf>,
    write_protected: Vec<PathBuf>,
    dynamic_write_protected: RwLock<DynamicWriteProtected>,
    search_excluded: Vec<PathBuf>,
    development_home: Option<PathBuf>,
    active: RwLock<ActiveAccess>,
    last_used_flush: Mutex<Option<Instant>>,
    health_probe: Mutex<Option<([u8; 32], Instant)>>,
    identity_rate: Mutex<IdentityRateLimiter>,
    migrated_legacy_secret: Mutex<Option<String>>,
    pending_secrets: Mutex<HashMap<String, String>>,
    load_warnings: Mutex<Vec<String>>,
    runtime_logs: std::sync::OnceLock<Arc<super::audit::Audit>>,
    search_backend: RwLock<crate::profile::SearchBackendSettings>,
    external_search_logger: super::external_search::ExternalSearchLogger,
    index: Arc<SearchIndex>,
    scoped_indexes: Mutex<VecDeque<(PathBuf, Arc<SearchIndex>)>>,
    mixed_pages: super::search::mixed::Pages,
    scoped_cache: PathBuf,
    index_home: PathBuf,
    index_phase: RwLock<IndexPhase>,
    index_lifecycle: Arc<Mutex<IndexLifecycle>>,
    #[cfg(windows)]
    everything: Option<super::everything::Everything>,
    #[cfg(target_os = "macos")]
    spotlight: Option<super::spotlight::Spotlight>,
    search_slot: Arc<Semaphore>,
    pub(crate) legacy_requests: RwLock<()>,
}

impl AccessRuntime {
    pub(crate) fn index_home(&self) -> &Path {
        &self.index_home
    }

    pub(crate) fn attach_runtime_logs(&self, logs: Arc<super::audit::Audit>) {
        let _ = self.runtime_logs.set(logs.clone());
        if let Ok(warnings) = self.load_warnings.lock() {
            for warning in warnings.iter() {
                logs.runtime_entry("warning", warning);
            }
        }
        #[cfg(windows)]
        if let Some(everything) = &self.everything {
            everything.attach_runtime_logs(logs);
        }
        #[cfg(not(windows))]
        let _ = logs;
    }

    pub(crate) fn load_warnings_snapshot(&self) -> Vec<String> {
        self.load_warnings
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    #[cfg(all(test, windows))]
    pub(super) fn with_test_engine(
        profile: &RuntimeProfile,
        engine: super::everything::Everything,
    ) -> Arc<Self> {
        let (mut access, error) = Self::open(profile);
        assert!(error.is_none());
        Arc::get_mut(&mut access).unwrap().everything = Some(engine);
        access
    }

    pub(crate) fn open(profile: &RuntimeProfile) -> (Arc<Self>, Option<String>) {
        let settings_path = profile.home.join("file-access.json");
        let cache_path = profile.home.join("file-name-index.json");
        let agent_tokens_path = profile.home.join(AGENT_TOKENS_FILE);
        let legacy_agent_token_path = profile.home.join(LEGACY_AGENT_TOKEN_FILE);
        let mut store_missing = false;
        let (tokens, migrated_legacy_secret, credential_error) = match agent_tokens::load_store(
            &agent_tokens_path,
        ) {
            Ok(loaded) => (loaded, None, None),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                match agent_tokens::load_legacy_token(&legacy_agent_token_path) {
                    Ok(legacy_secret) => {
                        let migrated = agent_tokens::migrate_legacy_record(&legacy_secret);
                        let list = vec![migrated];
                        match agent_tokens::save_store(&agent_tokens_path, &list) {
                                Ok(()) => {
                                    let _ = std::fs::remove_file(&legacy_agent_token_path);
                                    (list, Some(legacy_secret), None)
                                }
                                Err(_) => (
                                    Vec::new(),
                                    None,
                                    Some(
                                        crate::profile::msg(
                                    "无法迁移旧版 Agent 令牌，请检查凭证文件和目录权限",
                                    "Could not migrate the legacy Agent token; check the credential file and directory permissions",
                                    "旧エージェントトークンを移行できませんでした。資格情報ファイルとディレクトリの権限を確認してください",
                                    "기존 에이전트 토큰을 마이그레이션할 수 없습니다. 자격 증명 파일과 디렉터리 권한을 확인하세요",
                                )
                                            .to_string(),
                                    ),
                                ),
                            }
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        store_missing = true;
                        (Vec::new(), None, None)
                    }
                    Err(_) => (
                        Vec::new(),
                        None,
                        Some(crate::profile::msg(
                            "无法安全读取 Agent 令牌，请检查凭证文件和目录权限",
                            "Could not read the Agent token safely; check the credential file and directory permissions",
                            "エージェントトークンを安全に読み取れませんでした。資格情報ファイルとディレクトリの権限を確認してください",
                            "에이전트 토큰을 안전하게 읽을 수 없습니다. 자격 증명 파일과 디렉터리 권한을 확인하세요",
                        )),
                    ),
                }
            }
            Err(_) => (
                Vec::new(),
                None,
                Some(crate::profile::msg(
                    "无法安全读取 Agent 令牌，请检查凭证文件和目录权限",
                    "Could not read the Agent token safely; check the credential file and directory permissions",
                    "エージェントトークンを安全に読み取れませんでした。資格情報ファイルとディレクトリの権限を確認してください",
                    "에이전트 토큰을 안전하게 읽을 수 없습니다. 자격 증명 파일과 디렉터리 권한을 확인하세요",
                )),
            ),
        };
        let development_home = profile.is_development().then(|| profile.home.clone());
        let (protected, write_protected, search_excluded) = if development_home.is_some() {
            let protected: Vec<PathBuf> = [
                "config.json",
                "token",
                LEGACY_AGENT_TOKEN_FILE,
                AGENT_TOKENS_FILE,
                super::remote_approval::REMOTE_APPROVAL_FILE,
                "desktop-state.json",
                "scheduled-grants.json",
                "scheduled-grants.key",
                "scheduled-grants.key.dpapi",
                "file-access.json",
                "file-name-index.json",
                "search-indexes",
                INDEX_MARKER,
                "everything",
                "audit.log",
                "server.log",
            ]
            .into_iter()
            .map(|item| profile.home.join(item))
            .map(normalize_protected)
            .collect();
            (protected.clone(), protected, Vec::new())
        } else {
            let sensitive = SensitiveRoots::from_host(&profile.home);
            let (protected, write_protected) = production_protection(&sensitive);
            (
                protected,
                write_protected,
                production_search_excluded(sensitive.user_home.as_deref()),
            )
        };
        let mut load_warnings = Vec::new();
        let (policy, folder_network_aliases, preserve_legacy_read_only, error) =
            match Self::load_settings(&settings_path) {
                Ok(mut settings) => {
                    for root in settings
                        .policy
                        .roots
                        .values_mut()
                        .chain(settings.policy.network_roots.values_mut())
                    {
                        let normalized = super::config::normalize_host_home_prefix(root.clone());
                        *root = if super::access::is_network_path(&normalized) {
                            super::access::normalize_network_root(&normalized)
                        } else {
                            normalized
                        };
                    }
                    match settings.policy.sanitize_loaded_with_known_network(
                        &protected,
                        development_home.as_deref(),
                        &settings.folder_network_aliases,
                    ) {
                        Ok(removed) => {
                            for issue in removed {
                                let display_path = clean_display_path(&issue.path);
                                load_warnings.push(crate::profile::msgf(
                                    "已跳过失效或无效的授权目录 {}（{}）：{}；其余授权继续生效，请在「文件权限」页修复保存",
                                    "Skipped stale or invalid authorized folder {} ({}): {}; remaining permissions stay active — repair and save on the File Access page",
                                    "無効または利用できない許可フォルダー {}（{}）をスキップしました: {}。残りの権限は引き続き有効です。「ファイル権限」ページで修復して保存してください",
                                    "만료되었거나 올바르지 않은 승인 폴더 {}({})을(를) 건너뛰었습니다: {}. 나머지 권한은 계속 유지되며 '파일 권한' 페이지에서 복구 후 저장하세요",
                                    &[&issue.alias, &display_path, &issue.reason],
                                ));
                            }
                            let known_net = compute_folder_network_aliases(
                                &settings.policy,
                                None,
                                &settings.folder_network_aliases,
                            );
                            (
                                Some(settings.policy),
                                known_net,
                                settings.preserve_legacy_read_only,
                                None,
                            )
                        }
                        Err(error) => (
                            None,
                            BTreeSet::new(),
                            false,
                            Some(crate::profile::msgf(
                                "文件授权配置需要修复：{}",
                                "The file authorization configuration needs repair: {}",
                                "ファイル認可設定の修復が必要です: {}",
                                "파일 권한 구성을 복구해야 합니다: {}",
                                &[&error],
                            )),
                        ),
                    }
                }

                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    (None, BTreeSet::new(), false, None)
                }
                Err(_) => (
                    None,
                    BTreeSet::new(),
                    false,
                    Some(crate::profile::msg(
                        "无法读取本机文件授权配置",
                        "Could not read the local file authorization configuration",
                        "ローカルファイルの認可設定を読み取れませんでした",
                        "로컬 파일 권한 구성을 읽을 수 없습니다",
                    )),
                ),
            };
        let store_state = if credential_error.is_some() {
            "invalid"
        } else if store_missing {
            "missing"
        } else {
            "loaded"
        };
        let error = error.or(credential_error);
        let initial_version = if tokens.is_empty() { 0 } else { 1 };
        (
            Arc::new(Self {
                settings_path,
                agent_tokens_path,
                protected,
                write_protected,
                dynamic_write_protected: RwLock::new(DynamicWriteProtected::default()),
                search_excluded,
                development_home,
                active: RwLock::new(ActiveAccess {
                    cached_network_aliases: compute_network_root_aliases(
                        policy.as_ref(),
                        &folder_network_aliases,
                    ),
                    policy,
                    folder_network_aliases,
                    preserve_legacy_read_only,
                    tokens,
                    tokens_version: initial_version,
                    store_state,
                    blocked: error.is_some(),
                    cancel: Arc::new(AtomicBool::new(false)),
                }),
                last_used_flush: Mutex::new(None),
                health_probe: Mutex::new(None),
                identity_rate: Mutex::new(IdentityRateLimiter::default()),
                migrated_legacy_secret: Mutex::new(migrated_legacy_secret),
                pending_secrets: Mutex::new(HashMap::new()),
                load_warnings: Mutex::new(load_warnings),
                runtime_logs: std::sync::OnceLock::new(),
                search_backend: RwLock::new(crate::profile::SearchBackendSettings::default()),
                external_search_logger: super::external_search::ExternalSearchLogger::default(),
                index: Arc::new(SearchIndex::new(cache_path)),
                scoped_indexes: Mutex::new(VecDeque::new()),
                mixed_pages: super::search::mixed::Pages::default(),
                scoped_cache: profile.home.join("search-indexes"),
                index_home: profile.home.clone(),
                index_phase: RwLock::new(match std::fs::read(profile.home.join(INDEX_MARKER)) {
                    Ok(value) if value == b"cleared" => IndexPhase::Cleared,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => IndexPhase::Waiting,
                    _ => IndexPhase::ClearFailed,
                }),
                index_lifecycle: Arc::new(Mutex::new(IndexLifecycle::default())),
                #[cfg(windows)]
                everything: super::everything::Everything::discover(
                    &profile.home,
                    !profile.is_development(),
                ),
                #[cfg(target_os = "macos")]
                spotlight: super::spotlight::Spotlight::discover(&profile.home),
                search_slot: Arc::new(Semaphore::new(1)),
                legacy_requests: RwLock::new(()),
            }),
            error,
        )
    }

    pub(crate) fn take_migrated_legacy_secret(&self) -> Option<String> {
        self.migrated_legacy_secret.lock().unwrap().take()
    }

    fn load_settings(path: &Path) -> io::Result<AccessSettings> {
        let raw = std::fs::read_to_string(path)?;
        let settings: AccessSettings =
            serde_json::from_str(raw.trim_start_matches('\u{feff}')).map_err(io::Error::other)?;
        if settings.version != VERSION {
            return Err(io::Error::other(crate::profile::msg(
                "不支持此文件授权配置版本",
                "This file authorization configuration version is not supported",
                "このファイル認可設定のバージョンはサポートされていません",
                "이 파일 권한 구성 버전은 지원되지 않습니다",
            )));
        }
        Ok(settings)
    }

    pub(crate) fn policy(&self) -> Option<AccessPolicy> {
        self.active.read().unwrap().policy.clone()
    }

    pub(crate) fn agent_enabled(&self) -> bool {
        !self.active.read().unwrap().tokens.is_empty()
    }

    pub(crate) fn agent_ready(&self) -> bool {
        let active = self.active.read().unwrap();
        let Some(policy) = active.policy.as_ref() else {
            return false;
        };
        if !has_agent_grant(policy) {
            return false;
        }
        active.tokens.iter().any(|item| {
            item.record.enabled && self.token_has_effective_grant_locked(&active, &item.record)
        })
    }

    #[cfg(test)]
    pub(crate) fn agent_tokens_path(&self) -> &Path {
        &self.agent_tokens_path
    }

    pub(crate) fn token_store_state(&self) -> &'static str {
        self.active.read().unwrap().store_state
    }

    /// Snapshot the active token store metadata without holding `active` across disk I/O,
    /// then verify the on-disk token file matches memory.
    ///
    /// - `"invalid"` or `blocked`: always fail closed (`false`).
    /// - `"loaded"`: disk store must load cleanly and match in-memory token IDs/digests/scopes/roots.
    /// - `"missing"` with zero active tokens (fresh install or v0.6.4 upgrade after revoking all tokens):
    ///   allowed only if the on-disk file is still genuinely `NotFound` (not corrupt or replaced).
    fn verify_token_store_snapshot(
        &self,
        store_state: &'static str,
        blocked: bool,
        expected: &[(
            String,
            [u8; 32],
            bool,
            agent_tokens::AgentTokenScopes,
            Option<BTreeSet<String>>,
        )],
    ) -> bool {
        if blocked || store_state == "invalid" {
            return false;
        }
        match agent_tokens::load_store(&self.agent_tokens_path) {
            Ok(disk) => {
                store_state == "loaded"
                    && disk.len() == expected.len()
                    && disk
                        .iter()
                        .zip(expected)
                        .all(|(a, (id, digest, enabled, scopes, roots))| {
                            &a.record.id == id
                                && &a.digest == digest
                                && a.record.enabled == *enabled
                                && a.record.scopes == *scopes
                                && &a.record.roots == roots
                        })
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                store_state == "missing" && expected.is_empty()
            }
            Err(_) => false,
        }
    }

    fn capture_token_store_verification(
        &self,
    ) -> (
        &'static str,
        bool,
        u64,
        Arc<AtomicBool>,
        Vec<(
            String,
            [u8; 32],
            bool,
            agent_tokens::AgentTokenScopes,
            Option<BTreeSet<String>>,
        )>,
    ) {
        let active = self.active.read().unwrap();
        let expected = active
            .tokens
            .iter()
            .map(|t| {
                (
                    t.record.id.clone(),
                    t.digest,
                    t.record.enabled,
                    t.record.scopes,
                    t.record.roots.clone(),
                )
            })
            .collect();
        (
            active.store_state,
            active.blocked,
            active.tokens_version,
            active.cancel.clone(),
            expected,
        )
    }

    pub(crate) fn can_prune_audit(&self) -> bool {
        let (store_state, blocked, _, _, expected) = self.capture_token_store_verification();
        self.verify_token_store_snapshot(store_state, blocked, &expected)
    }

    pub(crate) fn prune_audit(&self, audit: &super::audit::Audit) -> Result<usize, String> {
        self.prune_audit_checked(audit, || {})
    }

    fn prune_audit_checked(
        &self,
        audit: &super::audit::Audit,
        before_commit: impl FnOnce(),
    ) -> Result<usize, String> {
        let unavailable = || {
            crate::profile::msg(
                "无法核实令牌列表或权限已变化，请刷新后重试。",
                "Could not verify tokens or permissions changed. Refresh and retry.",
                "トークンを確認できないか、権限が変更されました。更新して再試行してください。",
                "토큰을 확인할 수 없거나 권한이 변경되었습니다. 새로 고침 후 다시 시도하세요.",
            )
        };
        let (store_state, blocked, version, cancel, expected) =
            self.capture_token_store_verification();
        if !self.verify_token_store_snapshot(store_state, blocked, &expected) {
            return Err(unavailable());
        }
        let ids: std::collections::HashSet<String> =
            expected.iter().map(|(id, ..)| id.clone()).collect();
        audit.prune_deleted_muse_entries(&ids, || {
            before_commit();
            let (cur_state, cur_blocked, cur_version, _, cur_expected) =
                self.capture_token_store_verification();
            if cancel.load(Ordering::Acquire)
                || cur_version != version
                || !self.verify_token_store_snapshot(cur_state, cur_blocked, &cur_expected)
            {
                return Err(unavailable());
            }
            Ok(())
        })
    }

    pub(crate) fn agent_token_version(&self) -> Option<String> {
        let active = self.active.read().unwrap();
        if active.tokens.is_empty() {
            return None;
        }
        let enabled_count = active.tokens.iter().filter(|t| t.record.enabled).count();
        Some(format!(
            "{}:{}:{enabled_count}",
            active.tokens_version,
            active.tokens.len()
        ))
    }

    pub(crate) fn agent_token_views(&self, global_exec_enabled: bool) -> Vec<AgentTokenView> {
        let active = self.active.read().unwrap();
        active
            .tokens
            .iter()
            .map(|item| self.build_token_view(&active, &item.record, global_exec_enabled))
            .collect()
    }

    /// Stable fingerprint of a token's effective executable scope (`token_hash` + local
    /// executable `(alias, path)` roots). Returns `None` when the token cannot currently
    /// execute commands. Used by `ExecRuntime::reconcile_access` so expanding or altering
    /// authorized roots revokes existing timed grants instead of silently widening them.
    pub(crate) fn exec_scope_fingerprint(&self, token_id: &str) -> Option<String> {
        use sha2::{Digest, Sha256};
        if !super::sandbox::platform_exec_supported() {
            return None;
        }
        let active = self.active.read().unwrap();
        let policy = active.policy.as_ref()?;
        let record = active
            .tokens
            .iter()
            .find(|item| item.record.id == token_id)
            .map(|item| &item.record)?;
        if !record.enabled {
            return None;
        }
        let principal = AgentPrincipal::from_record(record);
        if !principal.allows_exec() {
            return None;
        }
        let read_roots = self
            .roots_for_policy_and_principal(&active, &principal, Operation::Read)
            .unwrap_or_default();
        let write_roots = self
            .roots_for_policy_and_principal(&active, &principal, Operation::Write)
            .unwrap_or_default();
        let mut hasher = Sha256::new();
        let mut push_field = |bytes: &[u8]| {
            hasher.update((bytes.len() as u64).to_le_bytes());
            hasher.update(bytes);
        };
        push_field(record.id.as_bytes());
        push_field(record.token_hash.as_bytes());
        let mut local_count = 0usize;
        for (alias, path) in &write_roots {
            let is_known_net = active.folder_network_aliases.contains(alias);
            if !is_known_net
                && !policy.is_network_root_entry(alias, path)
                && read_roots.get(alias) == Some(path)
            {
                push_field(alias.as_bytes());
                push_field(path.as_os_str().as_encoded_bytes());
                local_count += 1;
            }
        }
        if local_count == 0 {
            return None;
        }
        Some(format!("{:x}", hasher.finalize()))
    }

    fn build_token_view(
        &self,
        active: &ActiveAccess,
        record: &AgentTokenRecord,
        global_exec_enabled: bool,
    ) -> AgentTokenView {
        let principal = AgentPrincipal::from_record(record);
        let policy = active.policy.as_ref();
        let search_roots = self
            .roots_for_policy_and_principal(active, &principal, Operation::Search)
            .unwrap_or_default();
        let read_roots = self
            .roots_for_policy_and_principal(active, &principal, Operation::Read)
            .unwrap_or_default();
        let write_roots = self
            .roots_for_policy_and_principal(active, &principal, Operation::Write)
            .unwrap_or_default();
        let effective_search = !search_roots.is_empty();
        let effective_read = !read_roots.is_empty();
        let effective_write = !write_roots.is_empty();
        let effective_exec = super::sandbox::platform_exec_supported()
            && global_exec_enabled
            && record.enabled
            && principal.allows_exec()
            && write_roots.iter().any(|(alias, path)| {
                !policy.is_some_and(|p| p.is_network_root_entry(alias, path))
                    && read_roots.get(alias) == Some(path)
            });
        let effective_agent_tasks = record.enabled
            && principal.allows_agent_tasks()
            && if record.agent_task_role == AgentTaskRole::AssistantOnly {
                read_roots.iter().any(|(alias, path)| {
                    !policy.is_some_and(|p| p.is_network_root_entry(alias, path))
                })
            } else {
                write_roots.iter().any(|(alias, path)| {
                    !policy.is_some_and(|p| p.is_network_root_entry(alias, path))
                        && read_roots.get(alias) == Some(path)
                })
            };
        let mut union = BTreeSet::new();
        for alias in search_roots
            .keys()
            .chain(read_roots.keys())
            .chain(write_roots.keys())
        {
            union.insert(alias.clone());
        }
        let has_effective_grant = effective_search || effective_read || effective_write;
        let has_pending_secret = self
            .pending_secrets
            .lock()
            .unwrap()
            .contains_key(&record.id);
        // Opaque per-target fingerprint for timed-grant confirmations. Changes to
        // credentials, label/note, or local executable roots require fresh consent,
        // while last_used_at and unrelated tokens do not disturb it.
        use sha2::{Digest, Sha256};
        static GRANT_SALT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        let mut version = Sha256::new();
        version.update(GRANT_SALT.get_or_init(super::token::generate).as_bytes());
        let mut push_field = |bytes: &[u8]| {
            version.update((bytes.len() as u64).to_le_bytes());
            version.update(bytes);
        };
        push_field(record.id.as_bytes());
        push_field(record.token_hash.as_bytes());
        push_field(record.muse_name.as_deref().unwrap_or_default().as_bytes());
        push_field(record.note.as_bytes());
        for (alias, path) in &write_roots {
            if !policy.is_some_and(|p| p.is_network_root_entry(alias, path))
                && read_roots.get(alias) == Some(path)
            {
                push_field(alias.as_bytes());
                push_field(path.as_os_str().as_encoded_bytes());
            }
        }
        AgentTokenView {
            grant_version: format!("{:x}", version.finalize()),
            id: record.id.clone(),
            muse_name: record.muse_name.clone(),
            previous_muse_name: record.previous_muse_name.clone(),
            muse_name_updated_at: record.muse_name_updated_at.clone(),
            note: record.note.clone(),
            token_hint: record.token_hint.clone(),
            enabled: record.enabled,
            scopes: record.scopes,
            agent_task_inbox_mode: record.agent_task_inbox_mode,
            agent_task_role: record.agent_task_role,
            require_task_approval: record.require_task_approval,
            roots: record
                .roots
                .as_ref()
                .map(|set| set.iter().cloned().collect()),
            created_at: record.created_at.clone(),
            last_used_at: record.last_used_at.clone(),
            effective_search,
            effective_read,
            effective_write,
            effective_exec,
            effective_agent_tasks,
            effective_roots: union.into_iter().collect(),
            has_effective_grant,
            has_pending_secret,
        }
    }

    fn token_has_effective_grant_locked(
        &self,
        active: &ActiveAccess,
        record: &AgentTokenRecord,
    ) -> bool {
        let principal = AgentPrincipal::from_record(record);
        [Operation::Search, Operation::Read, Operation::Write]
            .into_iter()
            .any(|op| {
                self.roots_for_policy_and_principal(active, &principal, op)
                    .is_some_and(|roots| !roots.is_empty())
            })
    }

    pub(crate) fn authenticate_agent_readonly(
        &self,
        header: Option<&str>,
    ) -> Option<AgentPrincipal> {
        let active = self.active.read().unwrap();
        let idx = agent_tokens::authenticate_index(&active.tokens, header)?;
        Some(AgentPrincipal::from_record(&active.tokens[idx].record))
    }

    #[cfg(test)]
    pub(crate) fn authenticate_agent(&self, header: Option<&str>) -> Option<AgentPrincipal> {
        self.authenticate_agent_with_first_use(header)
            .map(|(principal, _)| principal)
    }

    pub(crate) fn authenticate_agent_with_first_use(
        &self,
        header: Option<&str>,
    ) -> Option<(AgentPrincipal, bool)> {
        let principal = self.authenticate_agent_readonly(header)?;
        let first_use = self.touch_token_last_used(&principal.token_id);
        Some((principal, first_use))
    }

    fn touch_token_last_used(&self, token_id: &str) -> bool {
        self.pending_secrets.lock().unwrap().remove(token_id);
        let now_str = now_iso();
        let mut active = self.active.write().unwrap();
        let Some(item) = active.tokens.iter_mut().find(|t| t.record.id == token_id) else {
            return false;
        };
        let previous = item.record.last_used_at.clone();
        let first_use = previous.is_none();
        item.record.last_used_at = Some(now_str);
        let should_flush = first_use || {
            let mut flush = self.last_used_flush.lock().unwrap();
            let now = Instant::now();
            if flush.is_none_or(|prev| now.duration_since(prev) >= LAST_USED_FLUSH_INTERVAL) {
                *flush = Some(now);
                true
            } else {
                false
            }
        };
        if should_flush
            && agent_tokens::save_store(&self.agent_tokens_path, &active.tokens).is_err()
        {
            // Keep memory state updated even if periodic last_used_at flush hits transient I/O.
            let _ = previous;
        }
        first_use
    }

    pub(crate) fn flush_token_metadata(&self) {
        let active = self.active.read().unwrap();
        if !active.tokens.is_empty() && !active.blocked {
            let _ = agent_tokens::save_store(&self.agent_tokens_path, &active.tokens);
        }
    }

    #[cfg(test)]
    pub(crate) fn agent_auth(&self, header: Option<&str>) -> bool {
        self.authenticate_agent_readonly(header).is_some()
    }

    pub(crate) fn begin_health_probe(self: &Arc<Self>) -> (String, HealthProbeGuard) {
        let (secret, _, digest, _) = agent_tokens::generate_secret();
        *self.health_probe.lock().unwrap() = Some((digest, Instant::now() + HEALTH_PROBE_TTL));
        (
            secret,
            HealthProbeGuard {
                access: Arc::clone(self),
                digest,
            },
        )
    }

    pub(crate) fn authenticate_health_probe(&self, header: Option<&str>) -> bool {
        let Some(raw) = agent_tokens::extract_bearer(header) else {
            return false;
        };
        let (digest, _) = agent_tokens::hash_secret(raw);
        let mut guard = self.health_probe.lock().unwrap();
        let Some((expected, expires_at)) = *guard else {
            return false;
        };
        if Instant::now() > expires_at {
            *guard = None;
            return false;
        }
        expected.ct_eq(&digest).unwrap_u8() == 1
    }

    pub(crate) fn agent_search_generation(&self) -> Arc<AtomicBool> {
        self.active.read().unwrap().cancel.clone()
    }

    fn validate_token_role_invariants(
        scopes: super::agent_tokens::AgentTokenScopes,
        role: AgentTaskRole,
        require_task_approval: bool,
    ) -> Result<(), String> {
        if role == AgentTaskRole::AssistantOnly && (scopes.write || scopes.exec) {
            return Err(crate::profile::msg(
                "只读协作令牌不可同时开启文件写入或命令执行权限",
                "Read-only collaboration tokens cannot enable file write or command execution",
                "読み取り専用協業トークンではファイル書き込みやコマンド実行を有効にできません",
                "읽기 전용 협업 토큰에서는 파일 쓰기 또는 명령 실행 권한을 켤 수 없습니다",
            ));
        }
        if role == AgentTaskRole::DispatchOnly && !require_task_approval {
            return Err(crate::profile::msg(
                "需人工确认的协作令牌必须保持审批与验收确认锁开启",
                "Dispatch-only collaboration tokens must keep the human approval lock enabled",
                "承認確認が必要な協業トークンでは承認・検収ロックをオンのままにする必要があります",
                "수동 확인 협업 토큰은 승인 및 검수 잠금을 켜 두어야 합니다",
            ));
        }
        Ok(())
    }

    pub(crate) fn token_requires_human_confirmation(&self, token_id: &str) -> bool {
        let active = self.active.read().unwrap();
        match active.tokens.iter().find(|t| t.record.id == token_id) {
            Some(entry) => {
                !entry.record.enabled
                    || entry.record.require_task_approval
                    || !entry.record.agent_task_role.allows_decisions()
            }
            // Fail closed whenever a real token store is present/corrupt/blocked;
            // only fall back to the persisted task snapshot when no token store exists yet (synthetic unit tests).
            None => active.store_state != "missing" || !active.tokens.is_empty(),
        }
    }

    pub(crate) fn create_agent_token(
        &self,
        draft: AgentTokenDraft,
        global_exec_enabled: bool,
        protect: impl FnOnce(&str),
    ) -> Result<IssuedAgentToken, String> {
        let note = agent_tokens::sanitize_note(&draft.note)?;
        let roots = agent_tokens::sanitize_roots(draft.roots)?;
        if !draft.scopes.any_enabled() {
            return Err(crate::profile::msg(
                "请至少勾选一项令牌权限",
                "Select at least one token permission",
                "トークンの権限を少なくとも1つ選択してください",
                "토큰 권한을 하나 이상 선택하세요",
            ));
        }
        Self::validate_token_role_invariants(
            draft.scopes,
            draft.agent_task_role,
            draft.require_task_approval,
        )?;
        let _requests = self.legacy_requests.write().unwrap();
        let mut active = self.active.write().unwrap();
        if !active.policy.as_ref().is_some_and(has_agent_grant) {
            return Err(crate::profile::msg(
                "请先保存至少一项文件权限",
                "Save at least one file permission first",
                "先にファイル権限を少なくとも1つ保存してください",
                "먼저 파일 권한을 하나 이상 저장하세요",
            ));
        }
        if active.tokens.len() >= MAX_AGENT_TOKENS {
            return Err(crate::profile::msgf(
                "最多只能创建 {} 个 Muse 专用令牌",
                "At most {} Muse tokens can be created",
                "作成できる Muse トークンは最大 {} 個です",
                "Muse 토큰은 최대 {}개까지 만들 수 있습니다",
                &[&MAX_AGENT_TOKENS],
            ));
        }
        let (secret, token_hash, digest, token_hint) = agent_tokens::generate_secret();
        let id = agent_tokens::generate_token_id();
        let record = AgentTokenRecord {
            id,
            muse_name: None,
            previous_muse_name: None,
            muse_name_updated_at: None,
            note,
            token_hash,
            token_hint,
            enabled: true,
            scopes: draft.scopes,
            agent_task_inbox_mode: draft.agent_task_inbox_mode,
            agent_task_role: draft.agent_task_role,
            require_task_approval: draft.require_task_approval,
            roots,
            created_at: now_iso(),
            last_used_at: None,
            rotation_epoch: 0,
        };
        let mut next = active.tokens.clone();
        next.push(LoadedAgentToken {
            record: record.clone(),
            digest,
        });
        agent_tokens::save_store(&self.agent_tokens_path, &next).map_err(|_| {
            crate::profile::msg(
                "无法保存 Agent 令牌，原配置仍有效",
                "Could not save the Agent token; the original configuration is still valid",
                "エージェントトークンを保存できませんでした。元の設定は引き続き有効です",
                "에이전트 토큰을 저장할 수 없습니다. 원래 구성은 계속 유효합니다",
            )
        })?;
        protect(&secret);
        self.pending_secrets
            .lock()
            .unwrap()
            .insert(record.id.clone(), secret.clone());
        active.tokens = next;
        active.store_state = "loaded";
        active.tokens_version = active.tokens_version.wrapping_add(1);
        let view = self.build_token_view(&active, &record, global_exec_enabled);
        Ok(IssuedAgentToken {
            token: view,
            secret,
        })
    }

    pub(crate) fn update_agent_token_and_reconcile(
        &self,
        id: &str,
        update: AgentTokenUpdate,
        global_exec_enabled: bool,
        on_committed: impl FnOnce(),
    ) -> Result<AgentTokenView, String> {
        let note = agent_tokens::sanitize_note(&update.note)?;
        let roots = agent_tokens::sanitize_roots(update.roots)?;
        if !update.scopes.any_enabled() {
            return Err(crate::profile::msg(
                "请至少勾选一项令牌权限",
                "Select at least one token permission",
                "トークンの権限を少なくとも1つ選択してください",
                "토큰 권한을 하나 이상 선택하세요",
            ));
        }
        Self::validate_token_role_invariants(
            update.scopes,
            update.agent_task_role,
            update.require_task_approval,
        )?;
        let _requests = self.legacy_requests.write().unwrap();
        let view = {
            let mut active = self.active.write().unwrap();
            let mut next = active.tokens.clone();
            let Some(entry) = next.iter_mut().find(|item| item.record.id == id) else {
                return Err(crate::profile::msg(
                    "未找到指定的 Muse 专用令牌",
                    "The specified Muse token was not found",
                    "指定された Muse トークンが見つかりませんでした",
                    "지정한 Muse 토큰을 찾을 수 없습니다",
                ));
            };
            let search_affected = entry.record.enabled != update.enabled
                || entry.record.scopes.search != update.scopes.search
                || entry.record.roots != roots;
            entry.record.note = note;
            entry.record.enabled = update.enabled;
            entry.record.scopes = update.scopes;
            entry.record.agent_task_inbox_mode = update.agent_task_inbox_mode;
            entry.record.agent_task_role = update.agent_task_role;
            entry.record.require_task_approval = update.require_task_approval;
            entry.record.roots = roots;
            let updated_record = entry.record.clone();
            agent_tokens::save_store(&self.agent_tokens_path, &next)
                .map_err(|_| crate::profile::msg("无法保存 Agent 令牌配置，原配置仍有效", "Could not save the Agent token configuration; the original configuration is still valid", "エージェントトークンの設定を保存できませんでした。元の設定は引き続き有効です", "에이전트 토큰 구성을 저장할 수 없습니다. 원래 구성은 계속 유효합니다"))?;
            active.tokens = next;
            active.store_state = "loaded";
            active.tokens_version = active.tokens_version.wrapping_add(1);
            if search_affected {
                self.invalidate_search(&mut active);
            }
            self.build_token_view(&active, &updated_record, global_exec_enabled)
        };
        on_committed();
        Ok(view)
    }

    /// L1 紧急停用单个 Muse 专用令牌（不修改其目录或能力范围，仅立即设为禁用）。
    pub(crate) fn disable_agent_token_and_reconcile(
        &self,
        id: &str,
        on_committed: impl FnOnce(),
    ) -> Result<Option<String>, String> {
        let _requests = self.legacy_requests.write().unwrap();
        let label = {
            let mut active = self.active.write().unwrap();
            let mut next = active.tokens.clone();
            let Some(entry) = next.iter_mut().find(|item| item.record.id == id) else {
                return Err(crate::profile::msg(
                    "未找到指定的 Muse 专用令牌",
                    "The specified Muse token was not found",
                    "指定された Muse トークンが見つかりませんでした",
                    "지정한 Muse 토큰을 찾을 수 없습니다",
                ));
            };
            let label = entry
                .record
                .muse_name
                .clone()
                .filter(|s| !s.is_empty())
                .or_else(|| (!entry.record.note.is_empty()).then(|| entry.record.note.clone()))
                .unwrap_or_else(|| entry.record.id.clone());
            if !entry.record.enabled {
                return Ok(None);
            }
            entry.record.enabled = false;
            agent_tokens::save_store(&self.agent_tokens_path, &next).map_err(|_| {
                crate::profile::msg(
                    "无法停用该 Muse 专用令牌，原配置仍有效",
                    "Could not disable this Muse token; the original configuration is still valid",
                    "この Muse トークンを無効化できませんでした。元の設定は引き続き有効です",
                    "이 Muse 토큰을 비활성화할 수 없습니다. 원래 구성은 계속 유효합니다",
                )
            })?;
            active.tokens = next;
            active.store_state = "loaded";
            active.tokens_version = active.tokens_version.wrapping_add(1);
            self.invalidate_search(&mut active);
            label
        };
        on_committed();
        Ok(Some(label))
    }

    #[cfg(test)]
    pub(crate) fn rotate_agent_token(
        &self,
        id: &str,
        global_exec_enabled: bool,
        protect: impl FnOnce(&str),
    ) -> Result<IssuedAgentToken, String> {
        self.rotate_agent_token_and_reconcile(id, global_exec_enabled, protect, |_| {})
    }

    pub(crate) fn rotate_agent_token_and_reconcile(
        &self,
        id: &str,
        global_exec_enabled: bool,
        protect: impl FnOnce(&str),
        on_committed: impl FnOnce(u64),
    ) -> Result<IssuedAgentToken, String> {
        let _requests = self.legacy_requests.write().unwrap();
        let (issued, new_rotation_epoch) = {
            let mut active = self.active.write().unwrap();
            let mut next = active.tokens.clone();
            let Some(entry) = next.iter_mut().find(|item| item.record.id == id) else {
                return Err(crate::profile::msg(
                    "未找到指定的 Muse 专用令牌",
                    "The specified Muse token was not found",
                    "指定された Muse トークンが見つかりませんでした",
                    "지정한 Muse 토큰을 찾을 수 없습니다",
                ));
            };
            let (secret, token_hash, digest, token_hint) = agent_tokens::generate_secret();
            entry.record.token_hash = token_hash;
            entry.record.token_hint = token_hint;
            entry.record.rotation_epoch = entry.record.rotation_epoch.saturating_add(1);
            entry.digest = digest;
            let updated_record = entry.record.clone();
            let new_rotation_epoch = updated_record.rotation_epoch;
            agent_tokens::save_store(&self.agent_tokens_path, &next).map_err(|_| {
                crate::profile::msg(
                    "无法轮换 Agent 令牌，原令牌仍有效",
                    "Could not rotate the Agent token; the original token is still valid",
                    "エージェントトークンをローテーションできませんでした。元のトークンは引き続き有効です",
                    "에이전트 토큰을 교체할 수 없습니다. 원래 토큰은 계속 유효합니다",
                )
            })?;
            protect(&secret);
            self.pending_secrets
                .lock()
                .unwrap()
                .insert(updated_record.id.clone(), secret.clone());
            active.tokens = next;
            active.store_state = "loaded";
            active.tokens_version = active.tokens_version.wrapping_add(1);
            self.invalidate_search(&mut active);
            let view = self.build_token_view(&active, &updated_record, global_exec_enabled);
            (
                IssuedAgentToken {
                    token: view,
                    secret,
                },
                new_rotation_epoch,
            )
        };
        on_committed(new_rotation_epoch);
        Ok(issued)
    }

    pub(crate) fn pending_agent_token_secret(&self, id: &str) -> Option<String> {
        self.pending_secrets.lock().unwrap().get(id).cloned()
    }

    pub(crate) fn clear_pending_secrets(&self) {
        self.pending_secrets.lock().unwrap().clear();
    }

    pub(crate) fn revoke_agent_token_and_reconcile(
        &self,
        id: &str,
        on_committed: impl FnOnce(),
    ) -> Result<bool, String> {
        let _requests = self.legacy_requests.write().unwrap();
        {
            let mut active = self.active.write().unwrap();
            let mut next = active.tokens.clone();
            let before = next.len();
            next.retain(|item| item.record.id != id);
            if next.len() == before {
                return Ok(false);
            }
            agent_tokens::save_store(&self.agent_tokens_path, &next).map_err(|_| {
                crate::profile::msg(
                    "无法撤销 Agent 令牌，原令牌仍有效",
                    "Could not revoke the Agent token; the original token is still valid",
                    "エージェントトークンを取り消せませんでした。元のトークンは引き続き有効です",
                    "에이전트 토큰을 취소할 수 없습니다. 원래 토큰은 계속 유효합니다",
                )
            })?;
            self.pending_secrets.lock().unwrap().remove(id);
            active.tokens = next;
            active.store_state = "loaded";
            active.tokens_version = active.tokens_version.wrapping_add(1);
            self.invalidate_search(&mut active);
        }
        on_committed();
        Ok(true)
    }

    #[cfg(test)]
    pub(crate) fn revoke_all_agent_tokens(&self) -> Result<(), String> {
        self.revoke_all_agent_tokens_and_reconcile(|| {})
    }

    pub(crate) fn revoke_all_agent_tokens_and_reconcile(
        &self,
        on_committed: impl FnOnce(),
    ) -> Result<(), String> {
        let _requests = self.legacy_requests.write().unwrap();
        {
            let mut active = self.active.write().unwrap();
            agent_tokens::save_store(&self.agent_tokens_path, &[]).map_err(|_| {
                crate::profile::msg(
                    "无法撤销 Agent 令牌，原令牌仍有效",
                    "Could not revoke the Agent token; the original token is still valid",
                    "エージェントトークンを取り消せませんでした。元のトークンは引き続き有効です",
                    "에이전트 토큰을 취소할 수 없습니다. 원래 토큰은 계속 유효합니다",
                )
            })?;
            self.pending_secrets.lock().unwrap().clear();
            active.tokens.clear();
            if !active.blocked {
                active.store_state = "loaded";
            }
            active.tokens_version = active.tokens_version.wrapping_add(1);
            self.invalidate_search(&mut active);
        }
        on_committed();
        Ok(())
    }

    pub(crate) fn update_client_identity(
        &self,
        token_id: &str,
        raw_name: &str,
    ) -> Result<ClientIdentityResult, IdentityUpdateError> {
        let name =
            agent_tokens::sanitize_muse_name(raw_name).map_err(IdentityUpdateError::Invalid)?;
        if !self
            .identity_rate
            .lock()
            .unwrap()
            .check(token_id, Instant::now())
        {
            return Err(IdentityUpdateError::RateLimited);
        }
        let _requests = self.legacy_requests.write().unwrap();
        let mut active = self.active.write().unwrap();
        let mut next = active.tokens.clone();
        let Some(entry) = next.iter_mut().find(|item| item.record.id == token_id) else {
            return Err(IdentityUpdateError::NotFound);
        };
        let previous = entry.record.muse_name.clone();
        if previous.as_deref() == Some(name.as_str()) {
            return Ok(ClientIdentityResult {
                name,
                previous_name: previous,
                changed: false,
            });
        }
        if let Some(prev) = previous.clone() {
            entry.record.previous_muse_name = Some(prev);
        }
        entry.record.muse_name = Some(name.clone());
        entry.record.muse_name_updated_at = Some(now_iso());
        agent_tokens::save_store(&self.agent_tokens_path, &next)
            .map_err(|_| IdentityUpdateError::SaveFailed)?;
        active.tokens = next;
        active.tokens_version = active.tokens_version.wrapping_add(1);
        Ok(ClientIdentityResult {
            name,
            previous_name: previous,
            changed: true,
        })
    }

    // Called under `legacy_requests.read()`. Recomputes only the selected target's
    // grant version from the same policy snapshot as `effective_exec`.
    pub(crate) fn principal_for_grant(
        &self,
        token_id: &str,
        version: &str,
    ) -> Option<AgentPrincipal> {
        let active = self.active.read().unwrap();
        let item = active
            .tokens
            .iter()
            .find(|item| item.record.enabled && item.record.id == token_id)?;
        let view = self.build_token_view(&active, &item.record, true);
        (view.effective_exec && view.grant_version == version)
            .then(|| AgentPrincipal::from_record(&item.record))
    }

    pub(crate) fn principal_by_id(&self, token_id: &str) -> Option<AgentPrincipal> {
        let active = self.active.read().unwrap();
        active
            .tokens
            .iter()
            .find(|item| item.record.enabled && item.record.id == token_id)
            .map(|item| AgentPrincipal::from_record(&item.record))
    }

    pub(crate) fn token_rotation_epoch(&self, token_id: &str) -> u64 {
        let active = self.active.read().unwrap();
        active
            .tokens
            .iter()
            .find(|item| item.record.id == token_id)
            .map(|item| item.record.rotation_epoch)
            .unwrap_or(0)
    }

    /// 检查给定 `token_id` 当前是否已丧失协作任务活跃资格（已撤销、已停用、或已关闭读写/协作权限）。
    /// 当令牌库损坏或处于阻断态时返回 `None`，避免因配置读取失败误取消合法任务。
    pub(crate) fn token_task_revocation_reason(&self, token_id: &str) -> Option<&'static str> {
        self.token_task_revocation_reason_for_epoch(token_id, None)
    }

    /// 检查归属于 `token_id` 且创建于 `task_rotation_epoch` 的任务当前是否应撤销（包含令牌轮换代次落后）。
    /// 当令牌库损坏或处于阻断态时返回 `None`，避免因配置读取失败误取消合法任务。
    pub(crate) fn token_task_revocation_reason_for_task(
        &self,
        token_id: &str,
        task_rotation_epoch: u64,
    ) -> Option<&'static str> {
        self.token_task_revocation_reason_for_epoch(token_id, Some(task_rotation_epoch))
    }

    fn token_task_revocation_reason_for_epoch(
        &self,
        token_id: &str,
        task_rotation_epoch: Option<u64>,
    ) -> Option<&'static str> {
        let active = self.active.read().unwrap();
        if active.blocked || active.store_state == "invalid" {
            return None;
        }
        let Some(item) = active.tokens.iter().find(|item| item.record.id == token_id) else {
            return Some("token revoked");
        };
        if !item.record.enabled {
            return Some("token disabled");
        }
        if !(item.record.scopes.read && item.record.scopes.write) {
            return Some("read/write scope disabled");
        }
        if !item.record.scopes.agent_tasks {
            return Some("agent_tasks scope disabled");
        }
        if let Some(task_epoch) = task_rotation_epoch
            && task_epoch < item.record.rotation_epoch
        {
            return Some("token rotated");
        }
        None
    }

    #[cfg(test)]
    pub(crate) fn issue_agent_token(&self, protect: impl FnOnce(&str)) -> Result<String, String> {
        let issued = self.create_agent_token(AgentTokenDraft::default(), false, protect)?;
        Ok(issued.secret)
    }

    fn resolve_scoped_subdir(&self, base: &Path, sub: &str, op: Operation) -> Option<PathBuf> {
        let candidate = base.join(sub.replace('/', std::path::MAIN_SEPARATOR_STR));
        if super::access::is_network_path(base) {
            super::access::reject_network_target_reparse(base, &candidate).ok()?;
        } else {
            reject_reparse_ancestors(&candidate).ok()?;
        }
        let canonical_base = super::access::canonicalize_direct(base)?;
        let canonical = super::access::canonicalize_direct(&candidate)?;
        if !canonical.is_dir() || !inside(&canonical, &canonical_base) {
            return None;
        }
        if !self.agent_listing_entry_allowed(&canonical) {
            return None;
        }
        if op == Operation::Write && self.is_write_protected_path(&canonical) {
            return None;
        }
        Some(canonical)
    }

    // Filter before expanding subfolder scopes. A local directory at the mount
    // point must not make an offline token look usable or executable.
    // On macOS, inspect the kernel mount table via `getfsstat(MNT_NOWAIT)` rather
    // than calling blocking `statfs(2)` under `self.active.read()`, so a stalled
    // SMB/NFS/WebDAV server cannot block UI snapshots or config saves.
    fn live_roots(
        &self,
        active: &ActiveAccess,
        op: Operation,
    ) -> Option<BTreeMap<String, PathBuf>> {
        let policy = active.policy.as_ref()?;
        let local = self.operation_roots(policy, op);
        let mut roots = policy.roots_for(op, &local)?;
        #[cfg(target_os = "macos")]
        {
            let has_known_network = roots.keys().any(|alias| {
                policy.network_roots.contains_key(alias)
                    || active.folder_network_aliases.contains(alias)
            });
            if has_known_network {
                let mounts = mount_table_entries();
                roots.retain(|alias, path| {
                    if !(policy.network_roots.contains_key(alias)
                        || active.folder_network_aliases.contains(alias))
                    {
                        return true;
                    }
                    let normalized = super::access::macos_alias_spelling(path);
                    let candidate = normalized.as_deref().unwrap_or(path);
                    mounts
                        .as_deref()
                        .is_some_and(|entries| path_is_on_network_mount(candidate, entries))
                });
            }
        }
        #[cfg(not(target_os = "macos"))]
        roots.retain(|alias, path| {
            !(policy.network_roots.contains_key(alias)
                || active.folder_network_aliases.contains(alias))
                || super::access::is_network_path(path)
        });
        Some(roots)
    }

    fn roots_for_policy_and_principal(
        &self,
        active: &ActiveAccess,
        principal: &AgentPrincipal,
        op: Operation,
    ) -> Option<BTreeMap<String, PathBuf>> {
        if !principal.allows_operation(op) {
            return None;
        }
        let mut roots = self.live_roots(active, op)?;
        let Some(entries) = principal.scope_entries() else {
            roots.retain(|_, path| self.agent_listing_entry_allowed(path));
            return (!roots.is_empty()).then_some(roots);
        };
        let mut scoped = BTreeMap::new();
        for entry in entries {
            let (alias, sub) = agent_tokens::split_root_scope(entry);
            let Some(base) = roots.get(alias) else {
                continue;
            };
            match sub {
                None => {
                    if self.agent_listing_entry_allowed(base) {
                        scoped.insert(alias.to_owned(), base.clone());
                    }
                }
                Some(rel) => {
                    if let Some(sub_path) = self.resolve_scoped_subdir(base, rel, op) {
                        scoped.insert(entry.clone(), sub_path);
                    }
                }
            }
        }
        (!scoped.is_empty()).then_some(scoped)
    }

    pub(crate) fn agent_roots(&self, op: Operation) -> Option<BTreeMap<String, PathBuf>> {
        let active = self.active.read().unwrap();
        let mut roots = self.live_roots(&active, op)?;
        roots.retain(|_, path| self.agent_listing_entry_allowed(path));
        Some(roots)
    }

    pub(crate) fn agent_roots_for(
        &self,
        principal: &AgentPrincipal,
        op: Operation,
    ) -> Option<BTreeMap<String, PathBuf>> {
        let active = self.active.read().unwrap();
        self.roots_for_policy_and_principal(&active, principal, op)
    }

    pub(crate) fn principal_can_exec(&self, principal: &AgentPrincipal) -> bool {
        if !principal.allows_exec() {
            return false;
        }
        let (policy, folder_network_aliases) = {
            let active = self.active.read().unwrap();
            (active.policy.clone(), active.folder_network_aliases.clone())
        };
        let read = self
            .agent_roots_for(principal, Operation::Read)
            .unwrap_or_default();
        self.agent_roots_for(principal, Operation::Write)
            .unwrap_or_default()
            .iter()
            .any(|(alias, path)| {
                !folder_network_aliases.contains(alias)
                    && !policy
                        .as_ref()
                        .is_some_and(|p| p.is_network_root_entry(alias, path))
                    && read.get(alias) == Some(path)
            })
    }

    pub(crate) fn is_network_root_alias(&self, alias: &str) -> bool {
        let (root_alias, _) = agent_tokens::split_root_scope(alias);
        let active = self.active.read().unwrap();
        active.folder_network_aliases.contains(root_alias)
            || active.policy.as_ref().is_some_and(|p| {
                p.network_roots.contains_key(root_alias)
                    || p.roots
                        .get(root_alias)
                        .is_some_and(|path| super::access::is_network_path(path))
            })
    }

    pub(crate) fn network_root_aliases(&self) -> Vec<String> {
        self.active.read().unwrap().cached_network_aliases.clone()
    }

    /// Return `(exec_cwd_required_roots, network_roots)` visible to `principal` so
    /// `/agent/v1/roots` can inform clients which aliases are drive/system roots
    /// (requiring a non-empty project subfolder in `cwd` for `exec`) and which are
    /// SMB/UNC network roots (file access only, no `exec`).
    pub(crate) fn agent_root_hints_for(
        &self,
        principal: &AgentPrincipal,
    ) -> (Vec<String>, Vec<String>) {
        let (policy, folder_network_aliases) = {
            let active = self.active.read().unwrap();
            (active.policy.clone(), active.folder_network_aliases.clone())
        };
        let mut combined = BTreeMap::new();
        for op in [Operation::Search, Operation::Read, Operation::Write] {
            if let Some(roots) = self.agent_roots_for(principal, op) {
                for (alias, path) in roots {
                    combined.entry(alias).or_insert(path);
                }
            }
        }
        let mut drive_roots = Vec::new();
        let mut network_roots = Vec::new();
        for (alias, path) in combined {
            if folder_network_aliases.contains(&alias)
                || policy
                    .as_ref()
                    .is_some_and(|p| p.is_network_root_entry(&alias, &path))
            {
                network_roots.push(alias);
            } else if super::access::is_drive_root(&path) {
                drive_roots.push(alias);
            }
        }
        (drive_roots, network_roots)
    }

    pub(crate) fn resolve_agent_target(
        &self,
        op: Operation,
        alias: &str,
        relative: &str,
    ) -> Result<PathBuf, &'static str> {
        self.resolve_agent_file(op, alias, relative)
            .map(|resolved| resolved.path)
    }

    fn write_protected_paths(&self) -> Vec<PathBuf> {
        let extra = self.dynamic_write_protected.read().unwrap();
        if extra.is_empty() {
            return self.write_protected.clone();
        }
        let mut combined = Vec::with_capacity(self.write_protected.len() + extra.len());
        combined.extend(self.write_protected.iter().cloned());
        combined.extend(extra.search.iter().cloned());
        combined.extend(extra.cli.iter().cloned());
        combined.extend(extra.enqueue_hooks.iter().cloned());
        combined
    }

    pub(crate) fn resolve_agent_file(
        &self,
        op: Operation,
        alias: &str,
        relative: &str,
    ) -> Result<super::path_guard::Resolved, &'static str> {
        let active = self.active.read().unwrap();
        let policy = active.policy.as_ref().ok_or(ERR_NOT_AUTHORIZED)?;
        // Fail closed if a registered network root (disk-mode `network_roots` or
        // folder-mode `folder_network_aliases`) is currently unmounted or impersonated
        // by an ordinary local directory at the same path.
        if let Some(root) = policy.network_roots.get(alias).or_else(|| {
            active
                .folder_network_aliases
                .contains(alias)
                .then(|| policy.roots.get(alias))
                .flatten()
        }) && !super::access::is_network_path(root)
        {
            return Err(ERR_NOT_AUTHORIZED);
        }
        let roots = self.operation_roots(policy, op);
        match op {
            Operation::Write => {
                let protected = self.write_protected_paths();
                policy.resolve_file(op, &roots, &protected, alias, relative)
            }
            Operation::Search | Operation::Read => {
                policy.resolve_file(op, &roots, &self.protected, alias, relative)
            }
        }
    }

    pub(crate) fn resolve_agent_file_for(
        &self,
        principal: &AgentPrincipal,
        op: Operation,
        alias: &str,
        relative: &str,
    ) -> Result<super::path_guard::Resolved, &'static str> {
        if !principal.allows_operation(op) {
            return Err(ERR_NOT_AUTHORIZED);
        }
        if relative.len() > super::path_guard::MAX_RELATIVE_PATH_BYTES {
            return Err(super::path_guard::ERR_INVALID);
        }
        let Some(entries) = principal.scope_entries() else {
            return self.resolve_agent_file(op, alias, relative);
        };
        if entries.contains(alias) {
            let (root_alias, prefix) = agent_tokens::split_root_scope(alias);
            let trimmed_rel = relative.trim_start_matches(['/', '\\']);
            let combined = match prefix {
                Some(prefix) if trimmed_rel.is_empty() => prefix.to_owned(),
                Some(prefix) => format!("{prefix}/{trimmed_rel}"),
                None => relative.to_owned(),
            };
            return self.resolve_agent_file(op, root_alias, &combined);
        }
        let norm_rel = relative.replace('\\', "/");
        let norm_trimmed = norm_rel.trim_matches('/');
        if norm_trimmed.is_empty()
            || norm_trimmed
                .split('/')
                .any(|seg| seg.is_empty() || seg == "." || seg == "..")
        {
            return Err(ERR_NOT_AUTHORIZED);
        }
        let allowed_under_sub = entries.iter().any(|entry| {
            let (root_alias, sub) = agent_tokens::split_root_scope(entry);
            root_alias == alias
                && sub.is_some_and(|prefix| {
                    norm_trimmed == prefix
                        || norm_trimmed
                            .strip_prefix(prefix)
                            .is_some_and(|rest| rest.starts_with('/'))
                })
        });
        if !allowed_under_sub {
            return Err(ERR_NOT_AUTHORIZED);
        }
        self.resolve_agent_file(op, alias, relative)
    }

    /// 校验本机 Agent 反向交接引用的本地源文件路径：
    /// 仅允许位于当前已授权可读根目录或系统临时目录内，严禁网络路径、重解析点/符号链接与受保护目录。
    pub(crate) fn resolve_local_handoff_source(
        &self,
        raw_path: &str,
    ) -> Result<super::path_guard::Resolved, &'static str> {
        self.resolve_local_handoff_source_with_temp_dir(raw_path, &std::env::temp_dir())
    }

    fn resolve_local_handoff_source_with_temp_dir(
        &self,
        raw_path: &str,
        temp_dir: &Path,
    ) -> Result<super::path_guard::Resolved, &'static str> {
        let trimmed = raw_path.trim();
        if trimmed.is_empty()
            || trimmed.contains('\0')
            || trimmed.chars().any(char::is_control)
            || trimmed.len() > super::path_guard::MAX_RELATIVE_PATH_BYTES
        {
            return Err(super::path_guard::ERR_INVALID);
        }
        let candidate = PathBuf::from(trimmed);
        if !candidate.is_absolute() {
            return Err(super::path_guard::ERR_INVALID);
        }
        if super::access::is_network_path(&candidate) {
            return Err(ERR_NOT_AUTHORIZED);
        }
        reject_reparse_ancestors(&candidate).map_err(|_| super::access::ERR_REPARSE)?;
        let canonical =
            std::fs::canonicalize(&candidate).map_err(|_| super::path_guard::ERR_INVALID)?;
        if super::access::is_network_path(&canonical) {
            return Err(ERR_NOT_AUTHORIZED);
        }
        let task_artifact_base = resolve_managed_task_artifact_base(&canonical, &self.index_home);
        if task_artifact_base.is_none() && protected_path(&canonical, &self.protected) {
            return Err(super::access::ERR_PROTECTED);
        }

        let active = self.active.read().unwrap();
        // A local disk, parent folder or temporary directory may also cover a
        // saved mount point. Never use those grants to hand off a shadow file.
        if let Some(policy) = &active.policy {
            let folders = active
                .folder_network_aliases
                .iter()
                .filter_map(|alias| policy.roots.get(alias));
            if policy.network_roots.values().chain(folders).any(|root| {
                #[cfg(target_os = "macos")]
                let normalized = super::access::macos_alias_spelling(root);
                #[cfg(target_os = "macos")]
                let root = normalized.as_ref().unwrap_or(root);
                super::access::within(&candidate, root) || super::access::within(&canonical, root)
            }) {
                return Err(ERR_NOT_AUTHORIZED);
            }
        }
        let mut allowed_bases: Vec<PathBuf> = self
            .live_roots(&active, Operation::Read)
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, p)| {
                !super::access::is_network_path(p) && self.agent_listing_entry_allowed(p)
            })
            .map(|(_, p)| p)
            .collect();
        drop(active);
        if let Some(base) = task_artifact_base {
            allowed_bases.push(base);
        }
        allowed_bases.push(temp_dir.to_path_buf());

        for base in allowed_bases {
            let Ok(canon_base) = std::fs::canonicalize(&base) else {
                continue;
            };
            if let Ok(rel) = canonical.strip_prefix(&canon_base) {
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                if rel_str.is_empty() {
                    return Err(super::path_guard::ERR_INVALID);
                }
                let mut resolved = super::path_guard::resolve(
                    &BTreeMap::from([("src".to_owned(), canon_base)]),
                    "src",
                    &rel_str,
                )?;
                resolved.reject_reparse = true;
                return Ok(resolved);
            }
        }
        Err(ERR_NOT_AUTHORIZED)
    }

    fn all_global_authorized_roots(&self) -> BTreeMap<String, PathBuf> {
        let mut combined = BTreeMap::new();
        for op in [Operation::Read, Operation::Search, Operation::Write] {
            if let Some(roots) = self.agent_roots(op) {
                for (alias, path) in roots {
                    combined.entry(alias).or_insert(path);
                }
            }
        }
        combined
    }

    fn dir_has_visible_subdirs(&self, dir: &Path) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        for entry in entries.flatten().take(64) {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() || ft.is_symlink() {
                continue;
            }
            let path = entry.path();
            if self.agent_listing_entry_allowed(&path) {
                return true;
            }
        }
        false
    }

    pub(crate) fn list_authorized_roots(&self) -> Vec<AuthorizedFolderNode> {
        self.all_global_authorized_roots()
            .into_iter()
            .map(|(alias, path)| {
                // Avoid synchronous SMB directory probing when rendering the root picker;
                // subfolders are fetched lazily on expand.
                let has_children = if super::access::is_network_path(&path) {
                    true
                } else {
                    self.dir_has_visible_subdirs(&path)
                };
                let display = clean_display_path(&path);
                AuthorizedFolderNode {
                    name: alias.clone(),
                    scope: alias.clone(),
                    alias,
                    relative: String::new(),
                    path: display,
                    has_children,
                }
            })
            .collect()
    }

    pub(crate) fn list_authorized_subfolders(
        &self,
        alias: &str,
        relative: Option<&str>,
    ) -> Result<Vec<AuthorizedFolderNode>, String> {
        const MAX_SUBFOLDERS: usize = 200;
        let roots = self.all_global_authorized_roots();
        let Some(base) = roots.get(alias) else {
            return Err(crate::profile::msg(
                "未找到对应的已授权目录",
                "The corresponding authorized folder was not found",
                "対応する認可済みフォルダーが見つかりませんでした",
                "해당하는 권한 부여 폴더를 찾을 수 없습니다",
            ));
        };
        let norm_parent = relative
            .map(|r| r.replace('\\', "/"))
            .unwrap_or_default()
            .trim_matches('/')
            .to_owned();
        let target = if norm_parent.is_empty() {
            base.clone()
        } else {
            if norm_parent
                .split('/')
                .any(|seg| seg.is_empty() || seg == "." || seg == "..")
            {
                return Err(crate::profile::msg(
                    "子目录路径无效",
                    "The subfolder path is invalid",
                    "サブフォルダーのパスが無効です",
                    "하위 폴더 경로가 올바르지 않습니다",
                ));
            }
            self.resolve_scoped_subdir(base, &norm_parent, Operation::Read)
                .ok_or_else(|| {
                    crate::profile::msg(
                        "无法访问该子目录",
                        "Could not access this subfolder",
                        "このサブフォルダーにアクセスできませんでした",
                        "이 하위 폴더에 접근할 수 없습니다",
                    )
                })?
        };
        let read_dir = std::fs::read_dir(&target).map_err(|_| {
            crate::profile::msg(
                "无法读取该目录的子文件夹",
                "Could not read the subfolders of this folder",
                "このフォルダーのサブフォルダーを読み取れませんでした",
                "이 폴더의 하위 폴더를 읽을 수 없습니다",
            )
        })?;
        let mut children = Vec::new();
        for entry in read_dir.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() || ft.is_symlink() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name.is_empty() || name.contains(['/', '\\', ':']) {
                continue;
            }
            let path = entry.path();
            let reparse_ok = if super::access::is_network_path(base) {
                super::access::reject_network_target_reparse(base, &path).is_ok()
            } else {
                reject_reparse_ancestors(&path).is_ok()
            };
            if !reparse_ok || !self.agent_listing_entry_allowed(&path) {
                continue;
            }
            let child_rel = if norm_parent.is_empty() {
                name.clone()
            } else {
                format!("{norm_parent}/{name}")
            };
            let scope = format!("{alias}/{child_rel}");
            let has_children = self.dir_has_visible_subdirs(&path);
            let display = clean_display_path(&path);
            children.push(AuthorizedFolderNode {
                name,
                alias: alias.to_owned(),
                relative: child_rel,
                scope,
                path: display,
                has_children,
            });
            if children.len() >= MAX_SUBFOLDERS {
                break;
            }
        }
        children.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Ok(children)
    }

    pub(crate) fn validate_openable_folder(
        &self,
        raw: &str,
        extra_allowed: &[PathBuf],
    ) -> Result<PathBuf, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(crate::profile::msg(
                "目录路径为空",
                "The folder path is empty",
                "フォルダーのパスが空です",
                "폴더 경로가 비어 있습니다",
            ));
        }
        let target = super::config::normalize_host_home_prefix(PathBuf::from(trimmed));
        reject_reparse_ancestors(&target).map_err(|_| {
            crate::profile::msg(
                "该目录包含受限链接，无法打开",
                "This folder contains a restricted link and cannot be opened",
                "このフォルダーには制限付きリンクが含まれているため開けません",
                "이 폴더에는 제한된 링크가 포함되어 있어 열 수 없습니다",
            )
        })?;

        let canonical = super::access::canonicalize_direct(&target)
            .filter(|p| p.is_dir())
            .ok_or_else(|| {
                crate::profile::msg(
                    "目录不存在或无法访问",
                    "The folder does not exist or cannot be accessed",
                    "フォルダーが存在しないか、アクセスできません",
                    "폴더가 존재하지 않거나 접근할 수 없습니다",
                )
            })?;
        if self.is_protected_path(&canonical) {
            return Err(crate::profile::msg(
                "受保护目录不允许直接打开",
                "Protected folders cannot be opened directly",
                "保護されたフォルダーは直接開けません",
                "보호된 폴더는 직접 열 수 없습니다",
            ));
        }
        let in_authorized = self
            .all_global_authorized_roots()
            .values()
            .filter_map(|root| super::access::canonicalize_direct(root))
            .any(|root| inside(&canonical, &root));
        let in_extra = extra_allowed
            .iter()
            .filter_map(|p| super::access::canonicalize_direct(p))
            .any(|allowed| inside(&canonical, &allowed));
        if !in_authorized && !in_extra {
            return Err(crate::profile::msg(
                "仅支持打开已授权目录",
                "Only authorized folders can be opened",
                "開けるのは認可済みフォルダーのみです",
                "권한이 부여된 폴더만 열 수 있습니다",
            ));
        }
        Ok(canonical)
    }
}

fn clean_display_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    #[cfg(windows)]
    {
        if let Some(stripped) = raw.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{stripped}");
        }
        if let Some(stripped) = raw.strip_prefix(r"\\?\") {
            return stripped.to_owned();
        }
    }
    raw.into_owned()
}

impl AccessRuntime {
    pub(crate) fn is_protected_path(&self, path: &Path) -> bool {
        protected_path(path, &self.protected)
    }

    pub(crate) fn is_write_protected_path(&self, path: &Path) -> bool {
        if protected_path(path, &self.write_protected) {
            return true;
        }
        let extra = self.dynamic_write_protected.read().unwrap();
        extra.contains(path)
    }

    pub(crate) fn apply_hook_write_protection(&self, paths: Vec<PathBuf>) {
        self.dynamic_write_protected.write().unwrap().enqueue_hooks = paths;
    }

    pub(crate) fn is_inside_writable_root(&self, path: &Path) -> bool {
        let active = self.active.read().unwrap();
        let Some(policy) = active.policy.as_ref() else {
            return false;
        };
        let mut writable_roots: Vec<PathBuf> = Vec::new();
        for (_, root) in policy
            .roots_for(Operation::Write, &fixed_local_roots())
            .unwrap_or_default()
        {
            if let Ok(canon) = std::fs::canonicalize(&root) {
                writable_roots.push(canon);
            }
            writable_roots.push(root);
        }
        if writable_roots.is_empty() {
            return false;
        }
        if protected_path(path, &writable_roots) {
            return true;
        }
        std::fs::canonicalize(path)
            .is_ok_and(|canonical| protected_path(&canonical, &writable_roots))
    }

    pub(crate) fn apply_cli_write_protection(&self, paths: Vec<PathBuf>) {
        self.dynamic_write_protected.write().unwrap().cli = paths;
    }

    pub(crate) fn agent_listing_entry_allowed(&self, path: &Path) -> bool {
        if protected_path(path, &self.protected) {
            return false;
        }
        if super::access::is_network_path(path) {
            // Avoid synchronous SMB round-trips during root/token view enumeration;
            // live file requests still perform full handle and reparse validation.
            return true;
        }
        super::access::canonicalize_direct(path)
            .is_some_and(|canonical| !protected_path(&canonical, &self.protected))
    }

    #[cfg(test)]
    pub(crate) fn agent_desktop(&self) -> Option<AgentDesktopLocation> {
        self.agent_desktop_inner(None)
    }

    pub(crate) fn agent_desktop_for(
        &self,
        principal: &AgentPrincipal,
    ) -> Option<AgentDesktopLocation> {
        self.agent_desktop_inner(Some(principal))
    }

    fn agent_desktop_inner(
        &self,
        principal: Option<&AgentPrincipal>,
    ) -> Option<AgentDesktopLocation> {
        let path = match &self.development_home {
            Some(home) => home.join("files"),
            None => super::config::normalize_host_home_prefix(dirs::desktop_dir()?),
        };
        reject_reparse_ancestors(&path).ok()?;
        let desktop = std::fs::canonicalize(&path)
            .ok()
            .filter(|path| path.is_dir())?;
        let absolute_path = path.to_str()?.to_owned();
        for op in [Operation::Read, Operation::Search] {
            let roots = match principal {
                Some(p) => self.agent_roots_for(p, op),
                None => self.agent_roots(op),
            };
            let Some(roots) = roots else {
                continue;
            };
            for (root, base) in roots {
                if super::access::is_network_path(&base) {
                    continue;
                }
                let Ok(base) = std::fs::canonicalize(&base) else {
                    continue;
                };
                if !protected_path(&desktop, &[base.clone()]) {
                    continue;
                }
                let relative: PathBuf = desktop
                    .components()
                    .skip(base.components().count())
                    .collect();
                let Some(relative) = relative.to_str().map(|value| value.replace('\\', "/")) else {
                    continue;
                };
                let resolved = match principal {
                    Some(p) => self
                        .resolve_agent_file_for(p, op, &root, &relative)
                        .map(|r| r.path),
                    None => self.resolve_agent_target(op, &root, &relative),
                };
                if resolved.is_ok_and(|resolved| same_path(&resolved, &desktop)) {
                    return Some(AgentDesktopLocation {
                        root,
                        path: relative,
                        absolute_path,
                    });
                }
            }
        }
        None
    }

    #[cfg(test)]
    pub(crate) fn validate(&self, policy: &AccessPolicy) -> Result<(), String> {
        self.validate_with_saved(policy, None)
    }

    pub(crate) fn validate_with_saved(
        &self,
        policy: &AccessPolicy,
        saved: Option<&AccessPolicy>,
    ) -> Result<(), String> {
        let known_network_aliases = self.active.read().unwrap().folder_network_aliases.clone();
        policy.validate_with_saved_known_network(
            &self.protected,
            self.development_home.as_deref(),
            saved,
            Some(&known_network_aliases),
        )?;
        let mut seen_ids = std::collections::BTreeSet::new();
        let mut seen_network_paths = std::collections::BTreeSet::new();
        for (alias, path) in policy.roots.iter().chain(policy.network_roots.iter()) {
            let is_known_net =
                policy.network_roots.contains_key(alias) || known_network_aliases.contains(alias);
            if is_known_net || super::access::is_network_path(path) {
                let preserved = super::access::is_preserved_network_path(
                    path,
                    saved,
                    Some(&known_network_aliases),
                );
                let key = if preserved {
                    clean_display_path(path).to_lowercase()
                } else {
                    super::handle::open_directory(path).map_err(|_| {
                        crate::profile::msg(
                            "无法访问网络文件夹，请确认共享在线且当前账户有权访问",
                            "Could not access the network folder; check that the share is online and accessible to this account",
                            "ネットワークフォルダーにアクセスできませんでした。共有がオンラインで現在のアカウントからアクセス可能か確認してください",
                            "네트워크 폴더에 접근할 수 없습니다. 공유가 온라인 상태이고 현재 계정에 접근 권한이 있는지 확인하세요",
                        )
                    })?;
                    let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
                    clean_display_path(&canon).to_lowercase()
                };
                if !seen_network_paths.insert(key) {
                    return Err(crate::profile::msg(
                        "目录已添加",
                        "The folder was already added",
                        "このフォルダーはすでに追加されています",
                        "이 폴더는 이미 추가되어 있습니다",
                    ));
                }
                continue;
            }
            let id = super::handle::directory_id(path).map_err(|_| {
                crate::profile::msg(
                    "根目录必须是已存在的绝对目录",
                    "A root must be an existing absolute directory",
                    "ルートは存在する絶対パスのディレクトリでなければなりません",
                    "루트는 존재하는 절대 경로 디렉터리여야 합니다",
                )
            })?;
            if !seen_ids.insert(id) {
                return Err(crate::profile::msg(
                    "目录已添加",
                    "The folder was already added",
                    "このフォルダーはすでに追加されています",
                    "이 폴더는 이미 추가되어 있습니다",
                ));
            }
        }
        let normalized_write_protected = self.write_protected_paths();
        if policy.write == GrantScope::Folders {
            for (alias, path) in &policy.roots {
                if !policy.permits_folder(alias, Operation::Write) {
                    continue;
                }
                let canonical =
                    super::path_guard::canonical_non_strict(path).unwrap_or_else(|_| path.clone());
                if protected_path(path, &normalized_write_protected)
                    || protected_path(&canonical, &normalized_write_protected)
                {
                    return Err(super::access::ERR_PROTECTED.into());
                }
            }
        }
        if policy.write == GrantScope::AllLocal {
            for path in policy.network_roots.values() {
                let canonical =
                    super::path_guard::canonical_non_strict(path).unwrap_or_else(|_| path.clone());
                if protected_path(path, &normalized_write_protected)
                    || protected_path(&canonical, &normalized_write_protected)
                {
                    return Err(super::access::ERR_PROTECTED.into());
                }
            }
        }
        let uses_all_local =
            [policy.search, policy.read, policy.write].contains(&GrantScope::AllLocal);
        if uses_all_local {
            let local = self.local_roots();
            if local.is_empty() {
                return Err(crate::profile::msg(
                    "当前没有可用的本机磁盘",
                    "No local disk is currently available",
                    "現在利用できるローカルディスクがありません",
                    "현재 사용할 수 있는 로컬 디스크가 없습니다",
                ));
            }
            if let Some(disks) = &policy.disks
                && disks.iter().any(|alias| !local.contains_key(alias))
            {
                return Err(crate::profile::msg(
                    "所选磁盘当前不可用，请重新选择",
                    "The selected disk is currently unavailable; select it again",
                    "選択したディスクは現在利用できません。もう一度選択してください",
                    "선택한 디스크를 현재 사용할 수 없습니다. 다시 선택하세요",
                ));
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn save(&self, policy: AccessPolicy, legacy_read_only: bool) -> Result<(), String> {
        self.save_and_reconcile(policy, legacy_read_only, || {})
    }

    pub(crate) fn save_and_reconcile(
        &self,
        policy: AccessPolicy,
        legacy_read_only: bool,
        reconcile: impl FnOnce(),
    ) -> Result<(), String> {
        let lifecycle = self.index_lifecycle.lock().unwrap();
        let _requests = self.legacy_requests.write().unwrap();
        let mut access = self.active.write().unwrap();
        let preserve_legacy_read_only =
            access.preserve_legacy_read_only || access.policy.is_none() && legacy_read_only;
        let next_folder_network_aliases = compute_folder_network_aliases(
            &policy,
            access.policy.as_ref(),
            &access.folder_network_aliases,
        );
        let bytes = serde_json::to_vec_pretty(&AccessSettings {
            version: VERSION,
            policy: policy.clone(),
            preserve_legacy_read_only,
            folder_network_aliases: next_folder_network_aliases.clone(),
        })
        .map_err(|_| {
            crate::profile::msg(
                "无法编码文件授权配置",
                "Could not encode the file authorization configuration",
                "ファイル認可設定をエンコードできませんでした",
                "파일 권한 구성을 인코딩할 수 없습니다",
            )
        })?;
        super::storage::atomic_write(&self.settings_path, &bytes).map_err(|_| {
            crate::profile::msg(
                "保存文件授权失败，原授权仍有效",
                "Saving the file authorization failed; the original authorization is still valid",
                "ファイル認可の保存に失敗しました。元の認可は引き続き有効です",
                "파일 권한 저장에 실패했습니다. 원래 권한은 계속 유효합니다",
            )
        })?;
        let search_changed = access.policy.as_ref().is_none_or(|previous| {
            let local = self.local_roots();
            previous.roots_for(Operation::Search, &local)
                != policy.roots_for(Operation::Search, &local)
        });
        let next_network_aliases =
            compute_network_root_aliases(Some(&policy), &next_folder_network_aliases);
        self.invalidate_search(&mut access);
        access.policy = Some(policy);
        access.folder_network_aliases = next_folder_network_aliases;
        access.cached_network_aliases = next_network_aliases;
        access.preserve_legacy_read_only = preserve_legacy_read_only;
        access.blocked = false;
        drop(access);
        if let Ok(mut warnings) = self.load_warnings.lock() {
            warnings.clear();
        }
        reconcile();
        drop(_requests);
        if search_changed {
            lifecycle.prewarm_cancel.store(true, Ordering::Release);
            self.stop_search_engine();
            let mut phase = self.index_phase.write().unwrap();
            if !phase.suspended() {
                *phase = IndexPhase::Waiting;
            }
        }
        Ok(())
    }

    fn local_search_roots(&self) -> BTreeMap<String, PathBuf> {
        let active = self.active.read().unwrap();
        let Some(policy) = active.policy.as_ref() else {
            return BTreeMap::new();
        };
        let local = self.operation_roots(policy, Operation::Search);
        let mut roots = policy
            .roots_for(Operation::Search, &local)
            .unwrap_or_default();
        // Never crawl a network root, including a local shadow of a saved folder.
        roots.retain(|alias, path| {
            !active.folder_network_aliases.contains(alias)
                && !policy.is_network_root_entry(alias, path)
        });
        roots
    }

    pub(crate) fn prewarm_search(&self) {
        let backend_mode = self.search_backend.read().unwrap().mode;
        if backend_mode == crate::profile::SearchBackendMode::ExternalCommand {
            let phase = *self.index_phase.read().unwrap();
            if !phase.suspended() {
                *self.index_phase.write().unwrap() = IndexPhase::Ready;
            }
            return;
        }
        let (roots, cancel) = {
            let mut lifecycle = self.index_lifecycle.lock().unwrap();
            if lifecycle.stopped || self.index_phase.read().unwrap().suspended() {
                return;
            }
            let roots = self.local_search_roots();
            if roots.is_empty() {
                return;
            }
            lifecycle.prewarm_cancel.store(true, Ordering::Release);
            lifecycle.prewarm_cancel = Arc::new(AtomicBool::new(false));
            (roots, lifecycle.prewarm_cancel.clone())
        };
        let authorized: Vec<_> = roots.values().cloned().collect();
        #[cfg(target_os = "macos")]
        if self.development_home.is_none() {
            prime_macos_priority_folders(&authorized, &cancel);
        }
        let request = SearchRequest {
            name: format!("MuseIndex-{}", token::generate()),
            limit: Some(1),
            ..Default::default()
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(600);
        loop {
            let result = {
                let _lifecycle = self.index_lifecycle.lock().unwrap();
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                let result = self.run_index_search(
                    &self.index,
                    None,
                    &roots,
                    &authorized,
                    &request,
                    &cancel,
                    &|_, _| false,
                );
                match &result {
                    Ok((response, _)) => self.record_index_result(response),
                    Err(_) => *self.index_phase.write().unwrap() = IndexPhase::Unavailable,
                }
                result
            };
            if !result.is_ok_and(|(response, _)| response.scanning) {
                return;
            }
            if std::time::Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    pub(crate) fn index_status(&self) -> IndexStatus {
        IndexStatus {
            state: *self.index_phase.read().unwrap(),
            bytes: super::index_storage::bytes(&self.index_home),
        }
    }

    pub(crate) fn clear_index(&self) -> Result<(), String> {
        let lifecycle = self.index_lifecycle.lock().unwrap();
        super::storage::atomic_write(&self.index_home.join(INDEX_MARKER), b"clearing").map_err(
            |error| {
                crate::profile::msgf(
                    "无法保存索引清除状态：{}",
                    "Could not save the index-cleared state: {}",
                    "インデックスクリア状態を保存できませんでした: {}",
                    "인덱스 초기화 상태를 저장할 수 없습니다: {}",
                    &[&error],
                )
            },
        )?;
        *self.index_phase.write().unwrap() = IndexPhase::Clearing;
        lifecycle.prewarm_cancel.store(true, Ordering::Release);
        self.cancel_search();
        self.stop_search_engine();
        self.index.reset();
        self.scoped_indexes.lock().unwrap().clear();
        self.mixed_pages.clear();
        let result = super::index_storage::clear(&self.index_home).and_then(|()| {
            super::storage::atomic_write(&self.index_home.join(INDEX_MARKER), b"cleared")
        });
        *self.index_phase.write().unwrap() = if result.is_ok() {
            IndexPhase::Cleared
        } else {
            IndexPhase::ClearFailed
        };
        result.map_err(|error| {
            crate::profile::msgf(
                "清除本机索引失败，请重试：{}",
                "Clearing the local index failed; try again: {}",
                "ローカルインデックスのクリアに失敗しました。再試行してください: {}",
                "로컬 인덱스 초기화에 실패했습니다. 다시 시도하세요: {}",
                &[&error],
            )
        })
    }

    pub(crate) fn resume_index(&self) -> Result<(), String> {
        let _lifecycle = self.index_lifecycle.lock().unwrap();
        let mut phase = self.index_phase.write().unwrap();
        if *phase == IndexPhase::ClearFailed {
            return Err(crate::profile::msg(
                "请先重试清除本机索引",
                "Retry clearing the local index first",
                "先にローカルインデックスのクリアを再試行してください",
                "먼저 로컬 인덱스 초기화를 다시 시도하세요",
            ));
        }
        if *phase == IndexPhase::Cleared {
            std::fs::remove_file(self.index_home.join(INDEX_MARKER)).map_err(|error| {
                crate::profile::msgf(
                    "无法恢复自动建库：{}",
                    "Could not resume automatic indexing: {}",
                    "自動インデックスを再開できませんでした: {}",
                    "자동 인덱싱을 재개할 수 없습니다: {}",
                    &[&error],
                )
            })?;
            *phase = IndexPhase::Waiting;
        }
        Ok(())
    }

    fn record_index_result(&self, result: &SearchResponse) {
        *self.index_phase.write().unwrap() = if result.scanning {
            IndexPhase::Indexing
        } else if !result.complete {
            IndexPhase::Unavailable
        } else if matches!(
            result.backend,
            "everything_ntfs" | "everything_mixed" | "spotlight" | "external"
        ) {
            IndexPhase::Ready
        } else {
            IndexPhase::DirectorySearch
        };
    }

    pub(crate) fn shutdown_index(&self) {
        let mut lifecycle = self.index_lifecycle.lock().unwrap();
        lifecycle.stopped = true;
        lifecycle.prewarm_cancel.store(true, Ordering::Release);
        self.stop_search_engine();
    }

    /// 供应用内更新前临时停止托管索引进程（释放 Everything.exe 文件锁），
    /// 不将索引生命周期永久标记为 stopped，以便安装失败时可恢复预热。
    pub(crate) fn suspend_index_for_update(&self) {
        let lifecycle = self.index_lifecycle.lock().unwrap();
        lifecycle.prewarm_cancel.store(true, Ordering::Release);
        self.stop_search_engine();
    }

    pub(crate) fn everything_bundled(&self) -> bool {
        #[cfg(windows)]
        {
            self.everything.is_some()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    pub(crate) fn search_backend(&self) -> crate::profile::SearchBackendSettings {
        self.search_backend.read().unwrap().clone()
    }

    pub(crate) fn apply_search_backend(
        &self,
        settings: crate::profile::SearchBackendSettings,
        strict: bool,
    ) -> Result<crate::profile::SearchBackendSettings, String> {
        let normalized = match settings.mode {
            crate::profile::SearchBackendMode::ExternalCommand => {
                match super::external_search::normalize_and_validate_config(&settings.external) {
                    Ok(valid) => crate::profile::SearchBackendSettings {
                        mode: crate::profile::SearchBackendMode::ExternalCommand,
                        external: valid,
                    },
                    Err(err) if strict => return Err(err),
                    Err(err) => {
                        self.external_search_logger
                            .log_warning(self.runtime_logs.get(), &err);
                        settings
                    }
                }
            }
            crate::profile::SearchBackendMode::Auto
            | crate::profile::SearchBackendMode::BuiltIn => crate::profile::SearchBackendSettings {
                mode: settings.mode,
                external: crate::profile::ExternalSearchConfig {
                    executable: settings.external.executable.trim().to_string(),
                    args: settings.external.args,
                    fallback_to_built_in: settings.external.fallback_to_built_in,
                },
            },
        };

        let protected = if normalized.mode == crate::profile::SearchBackendMode::ExternalCommand {
            super::external_search::protected_write_paths(&normalized.external)
        } else {
            Vec::new()
        };

        if normalized.mode != crate::profile::SearchBackendMode::Auto {
            // 立即停掉并回收托管 Everything / Spotlight 后台进程以释放内存。
            self.stop_search_engine();
        }
        self.dynamic_write_protected.write().unwrap().search = protected;
        *self.search_backend.write().unwrap() = normalized.clone();
        self.index.clear_external_pages();
        self.mixed_pages.clear();

        let phase = *self.index_phase.read().unwrap();
        if !phase.suspended() {
            *self.index_phase.write().unwrap() = match normalized.mode {
                crate::profile::SearchBackendMode::Auto => IndexPhase::Waiting,
                crate::profile::SearchBackendMode::BuiltIn => IndexPhase::DirectorySearch,
                crate::profile::SearchBackendMode::ExternalCommand => IndexPhase::Ready,
            };
        }

        Ok(normalized)
    }

    pub(crate) fn test_external_search(
        &self,
        external: &crate::profile::ExternalSearchConfig,
        query_text: Option<&str>,
    ) -> super::external_search::ExternalSearchTestResult {
        let query_str = query_text
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("test");

        let local_roots = self.local_search_roots();
        let root_paths: Vec<PathBuf> = local_roots
            .values()
            .map(|path| super::access::canonicalize_direct(path).unwrap_or_else(|| path.clone()))
            .collect();
        let cancel = AtomicBool::new(false);
        match super::external_search::query(
            external,
            &root_paths,
            query_str,
            &[],
            64,
            super::external_search::TEST_QUERY_TIMEOUT,
            &cancel,
        ) {
            Ok(candidates) => {
                let raw_count = candidates.paths.len();
                let (matched_count, sample_paths) = if local_roots.is_empty() {
                    let samples = candidates
                        .paths
                        .iter()
                        .take(5)
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect();
                    (raw_count, samples)
                } else {
                    let excluded = self.search_exclusions_for(&local_roots);
                    let matched = SearchIndex::filter_external_candidates(
                        &local_roots,
                        &excluded,
                        &candidates.paths,
                        &|_, _| true,
                    );
                    let count = matched.len();
                    (count, matched.into_iter().take(5).collect())
                };
                super::external_search::ExternalSearchTestResult {
                    ok: true,
                    duration_ms: candidates.duration_ms,
                    raw_count,
                    matched_count,
                    complete: candidates.complete,
                    sample_paths,
                    error: None,
                }
            }
            Err(error) => super::external_search::ExternalSearchTestResult {
                ok: false,
                duration_ms: 0,
                raw_count: 0,
                matched_count: 0,
                complete: false,
                sample_paths: Vec::new(),
                error: Some(error),
            },
        }
    }

    pub(crate) fn ntfs_search_service(&self) -> Option<bool> {
        #[cfg(windows)]
        if self.search_backend.read().unwrap().mode == crate::profile::SearchBackendMode::Auto
            && self.everything.is_some()
        {
            return Some(self.development_home.is_none() && super::everything::service_running());
        }
        None
    }

    pub(crate) fn stop_search_engine(&self) {
        #[cfg(windows)]
        if let Some(engine) = &self.everything {
            engine.stop_managed();
        }
        #[cfg(target_os = "macos")]
        if let Some(engine) = &self.spotlight {
            engine.clear_cache();
            engine.stop_managed();
        }
    }

    pub(crate) fn cancel_search(&self) {
        let mut access = self.active.write().unwrap();
        self.invalidate_search(&mut access);
    }

    fn invalidate_search(&self, access: &mut ActiveAccess) {
        access.cancel.store(true, Ordering::Release);
        access.cancel = Arc::new(AtomicBool::new(false));
        self.mixed_pages.clear();
        self.changed_files();
    }

    pub(crate) fn changed_files(&self) {
        self.mixed_pages.clear();
        self.index.mark_dirty();
        for (_, index) in self.scoped_indexes.lock().unwrap().iter() {
            index.mark_dirty();
        }
    }

    fn scoped_index(
        &self,
        roots: &BTreeMap<String, PathBuf>,
        root: Option<&str>,
    ) -> Arc<SearchIndex> {
        let Some(root) = root else {
            return self.index.clone();
        };
        let mut hash = DefaultHasher::new();
        root.hash(&mut hash);
        roots.hash(&mut hash);
        let cache = self
            .scoped_cache
            .join(format!("{:016x}.json", hash.finish()));
        let mut indexes = self.scoped_indexes.lock().unwrap();
        let position = indexes.iter().position(|(path, _)| *path == cache);
        let index = position
            .and_then(|position| indexes.remove(position))
            .map(|(_, index)| index)
            .unwrap_or_else(|| Arc::new(SearchIndex::new(cache.clone())));
        indexes.push_back((cache, index.clone()));
        if indexes.len() > 6 {
            indexes.pop_front();
        }
        index
    }

    pub(crate) fn legacy_view(&self, mut config: BridgeConfig) -> BridgeConfig {
        let active = self.active.read().unwrap();
        if active.blocked {
            config.roots.clear();
            config.read_only = true;
            return config;
        }
        let Some(policy) = active.policy.as_ref() else {
            return config;
        };
        match policy.read {
            GrantScope::Off => config.roots.clear(),
            GrantScope::Folders if policy.mode == ScopeMode::Folders => {
                // This mode was explicitly selected for the existing file integration.
                config.roots.clone_from(&policy.roots);
                config
                    .roots
                    .retain(|name, _| policy.permits_folder(name, Operation::Read));
            }
            GrantScope::Folders => config.roots.retain(|name, path| {
                policy.permits_folder(name, Operation::Read)
                    && policy
                        .roots
                        .get(name)
                        .is_some_and(|granted| same_path(path, granted))
            }),
            GrantScope::AllLocal => {
                let fixed: Vec<_> = policy
                    .roots_for(Operation::Read, &self.local_roots())
                    .unwrap_or_default()
                    .into_values()
                    .collect();
                config.roots.retain(|_, path| {
                    protected_path(path, &fixed)
                        || super::access::canonicalize_direct(path)
                            .is_some_and(|canonical| protected_path(&canonical, &fixed))
                });
            }
        }
        config
            .roots
            .retain(|_, path| !protected_path(path, &self.protected));
        config.read_only = (active.preserve_legacy_read_only && config.read_only)
            || match policy.write {
                GrantScope::Off => true,
                GrantScope::Folders if policy.mode == ScopeMode::Folders => !config
                    .roots
                    .keys()
                    .any(|alias| policy.permits_folder(alias, Operation::Write)),
                GrantScope::Folders | GrantScope::AllLocal => config.read_only,
            };
        config
    }

    pub(crate) fn permits_legacy(&self, target: &Path, writing: bool) -> bool {
        if writing {
            if self.is_write_protected_path(target) {
                return false;
            }
        } else if protected_path(target, &self.protected) {
            return false;
        }
        let access = self.active.read().unwrap();
        if access.blocked {
            return false;
        }
        let Some(policy) = access.policy.as_ref() else {
            return true;
        };
        if policy.disks.is_some() {
            let operation = if writing {
                Operation::Write
            } else {
                Operation::Read
            };
            return policy
                .roots_for(operation, &self.local_roots())
                .is_some_and(|roots| roots.values().any(|root| inside(target, root)));
        }
        if !writing {
            return true;
        }
        match access.policy.as_ref().map(|policy| policy.write) {
            Some(GrantScope::Off) => false,
            Some(GrantScope::Folders) => access.policy.as_ref().is_some_and(|policy| {
                policy.roots.iter().any(|(alias, root)| {
                    policy.permits_folder(alias, Operation::Write) && inside(target, root)
                })
            }),
            Some(GrantScope::AllLocal) => {
                self.local_roots().values().any(|root| inside(target, root))
            }
            _ => true,
        }
    }

    pub(crate) fn verify_legacy_path(
        &self,
        root: &Path,
        relative: &str,
    ) -> Result<bool, &'static str> {
        if self.active.read().unwrap().policy.is_none() {
            return Ok(false);
        }
        let lexical = root.join(relative.replace('\\', "/"));
        super::access::reject_reparse_ancestors(&lexical)?;
        Ok(true)
    }

    fn local_roots(&self) -> BTreeMap<String, PathBuf> {
        if let Some(home) = &self.development_home {
            let fixture = home.join("files");
            return super::access::canonicalize_direct(&fixture)
                .into_iter()
                .map(|path| ("test-disk".into(), path))
                .collect();
        }
        fixed_local_roots()
    }

    pub(crate) fn local_disk_aliases(&self) -> Vec<String> {
        self.local_roots().into_keys().collect()
    }

    fn operation_roots(
        &self,
        policy: &AccessPolicy,
        operation: Operation,
    ) -> BTreeMap<String, PathBuf> {
        if policy.grant(operation) == GrantScope::AllLocal {
            self.local_roots()
        } else {
            BTreeMap::new()
        }
    }

    pub(crate) fn preserve_folder_access(
        &self,
        saved: &AccessPolicy,
        mut policy: AccessPolicy,
        lang: crate::profile::Language,
    ) -> Result<AccessPolicy, String> {
        use super::access::{FolderGrant, canonicalize_direct};

        let operations = [Operation::Search, Operation::Read, Operation::Write];
        let local_roots = self.local_roots();
        let authorized = operations.map(|operation| {
            saved
                .roots_for(operation, &local_roots)
                .into_iter()
                .flatten()
                .filter_map(|(_, root)| {
                    if super::access::is_network_path(&root) {
                        Some(canonicalize_direct(&root).unwrap_or(root))
                    } else {
                        canonicalize_direct(&root)
                    }
                })
                .collect::<Vec<_>>()
        });
        let grants = policy
            .roots
            .iter()
            .map(|(alias, path)| {
                let path = if super::access::is_network_path(path) {
                    canonicalize_direct(path).unwrap_or_else(|| path.clone())
                } else {
                    canonicalize_direct(path).ok_or(crate::profile::msg_for(
                        lang,
                        "无法访问目录",
                        "Could not access the directory",
                        "ディレクトリにアクセスできませんでした",
                        "디렉터리에 접근할 수 없습니다",
                    ))?
                };
                let [search, read, write] = std::array::from_fn(|index| {
                    let operation = operations[index];
                    policy.grant(operation) == GrantScope::Folders
                        && policy.permits_folder(alias, operation)
                        && protected_path(&path, &authorized[index])
                        && (saved.grant(operation) != GrantScope::Folders
                            || !saved.roots.iter().any(|(alias, root)| {
                                !saved.permits_folder(alias, operation) && same_path(&path, root)
                            }))
                });
                Ok((
                    alias.clone(),
                    FolderGrant {
                        search,
                        read,
                        write,
                    },
                ))
            })
            .collect::<Result<BTreeMap<_, _>, String>>()?;
        policy.folder_grants = Some(grants);
        if !has_agent_grant(&policy) {
            return Err(crate::profile::msg_for(
                lang,
                "所选文件夹没有可保留的权限。请选择已授权的文件夹，或确认启用全部操作。",
                "The selected folders have no permissions to keep. Choose authorized folders, or confirm enabling all operations.",
                "選択したフォルダーには保持できる権限がありません。許可済みフォルダーを選択するか、すべての操作を有効にしてください。",
                "선택한 폴더에 유지할 수 있는 권한이 없습니다. 허용된 폴더를 선택하거나 모든 작업을 활성화하세요.",
            ));
        }
        Ok(policy)
    }

    pub(crate) async fn search_local(
        self: Arc<Self>,
        request: SearchRequest,
    ) -> Result<SearchResponse, String> {
        self.search(request, None)
            .await
            .map_err(|error| match error {
                AgentSearchError::Unauthorized | AgentSearchError::Forbidden => {
                    crate::profile::msg(
                        "尚未允许搜索本机文件",
                        "Searching local files is not allowed yet",
                        "ローカルファイルの検索はまだ許可されていません",
                        "아직 로컬 파일 검색이 허용되지 않았습니다",
                    )
                }
                AgentSearchError::Search(error) => error.to_string(),
                AgentSearchError::WorkerFailed => crate::profile::msg(
                    "本机文件搜索未完成",
                    "The local file search did not complete",
                    "ローカルファイルの検索が完了しませんでした",
                    "로컬 파일 검색이 완료되지 않았습니다",
                ),
            })
    }

    pub(crate) async fn search_agent(
        self: Arc<Self>,
        header: &str,
        request: SearchRequest,
    ) -> Result<SearchResponse, AgentSearchError> {
        if self.authenticate_agent_readonly(Some(header)).is_none() {
            return Err(AgentSearchError::Unauthorized);
        }
        self.search(request, Some(header.to_owned())).await
    }

    async fn search(
        self: Arc<Self>,
        request: SearchRequest,
        agent_header: Option<String>,
    ) -> Result<SearchResponse, AgentSearchError> {
        let slot = self
            .search_slot
            .clone()
            .try_acquire_owned()
            .map_err(|_| AgentSearchError::Search(SearchError::Busy))?;
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            let lifecycle = self.index_lifecycle.lock().unwrap();
            let (policy, folder_network_aliases, principal, cancel) = {
                let active = self.active.read().unwrap();
                let principal = match agent_header.as_deref() {
                    Some(header) => {
                        let idx = agent_tokens::authenticate_index(&active.tokens, Some(header))
                            .ok_or(AgentSearchError::Unauthorized)?;
                        Some(AgentPrincipal::from_record(&active.tokens[idx].record))
                    }
                    None => None,
                };
                let policy = active.policy.clone().ok_or(AgentSearchError::Forbidden)?;
                (
                    policy,
                    active.folder_network_aliases.clone(),
                    principal,
                    active.cancel.clone(),
                )
            };
            if principal
                .as_ref()
                .is_some_and(|p| !p.allows_operation(Operation::Search))
            {
                return Err(AgentSearchError::Forbidden);
            }
            let local_roots = self.operation_roots(&policy, Operation::Search);
            let global_roots = policy
                .roots_for(Operation::Search, &local_roots)
                .filter(|roots| !roots.is_empty())
                .ok_or(AgentSearchError::Forbidden)?;
            let mut roots = global_roots.clone();
            if let Some(p) = principal.as_ref() {
                roots.retain(|alias, _| p.allows_root(alias));
                if roots.is_empty() {
                    return Err(AgentSearchError::Forbidden);
                }
            }
            // Exclude registered network roots whose mountpoint is currently offline
            // or impersonated by an ordinary local directory.
            roots.retain(|alias, path| {
                let registered_network = policy.network_roots.contains_key(alias)
                    || folder_network_aliases.contains(alias);
                !registered_network || super::access::is_network_path(path)
            });
            if roots.is_empty() {
                return Err(AgentSearchError::Forbidden);
            }
            let full_global_scope = roots.len() == global_roots.len();
            let authorized_roots: Vec<_> = roots.values().cloned().collect();
            if let Some(root) = request.root.as_ref() {
                let path = roots
                    .remove(root)
                    .ok_or(AgentSearchError::Search(SearchError::Invalid))?;
                roots = BTreeMap::from([(root.clone(), path)]);
            }
            if self.index_phase.read().unwrap().suspended() {
                return Err(AgentSearchError::Search(SearchError::IndexCleared));
            }
            if lifecycle.stopped {
                return Err(AgentSearchError::Search(SearchError::Cancelled));
            }
            let index_scope_key = request
                .root
                .as_deref()
                .or((!full_global_scope).then_some("__scoped_token__"));
            let index = self.scoped_index(&roots, index_scope_key);
            let allows = |alias: &str, relative: &str| {
                !cancel.load(Ordering::Acquire)
                    && principal
                        .as_ref()
                        .is_none_or(|p| p.allows_relative_path(alias, relative))
                    && policy
                        .resolve(
                            Operation::Search,
                            &local_roots,
                            &self.protected,
                            alias,
                            relative,
                        )
                        .ok()
                        .is_some_and(|path| path.exists())
            };
            let search_outcome = self.run_index_search(
                &index,
                principal.as_ref().map(|p| p.token_id.as_str()),
                &roots,
                &authorized_roots,
                &request,
                &cancel,
                &allows,
            );
            let _requests = self.legacy_requests.read().unwrap();
            if let Some(header) = agent_header.as_deref() {
                let Some(current) = self.authenticate_agent_readonly(Some(header)) else {
                    return Err(AgentSearchError::Unauthorized);
                };
                if !current.allows_operation(Operation::Search) {
                    return Err(AgentSearchError::Forbidden);
                }
            }
            if cancel.load(Ordering::Acquire) {
                return Err(AgentSearchError::Search(SearchError::Cancelled));
            }
            let (result, pending_scan_indexes) =
                search_outcome.map_err(AgentSearchError::Search)?;
            if full_global_scope
                && request.root.is_none()
                && request.cursor.is_none()
                && (result.complete || result.scanning)
            {
                self.record_index_result(&result);
            }
            if result.scanning && !pending_scan_indexes.is_empty() {
                let mut workers = Vec::new();
                for scan_index in pending_scan_indexes {
                    if let Some(worker) = scan_index.claim_pending_scan(&cancel) {
                        workers.push((scan_index, worker));
                    }
                }
                if !workers.is_empty() {
                    drop(_requests);
                    for (scan_index, worker) in workers {
                        let lifecycle = self.index_lifecycle.clone();
                        let cancel = cancel.clone();
                        tokio::task::spawn_blocking(move || {
                            loop {
                                {
                                    let lifecycle = lifecycle.lock().unwrap();
                                    if lifecycle.stopped
                                        || !scan_index.advance_pending_scan(&worker, &cancel)
                                    {
                                        break;
                                    }
                                }
                                // Leave the index lock available to queries while the scan progresses.
                                std::thread::sleep(Duration::from_millis(15));
                            }
                        });
                    }
                }
            }
            Ok(result)
        })
        .await
        .map_err(|_| AgentSearchError::WorkerFailed)?
    }

    fn search_exclusions_for(&self, roots: &BTreeMap<String, PathBuf>) -> Vec<PathBuf> {
        let mut excluded = self.protected.clone();
        if self.development_home.is_some() {
            return excluded;
        }
        let canonical_roots: Vec<_> = roots
            .values()
            .map(|path| super::access::canonicalize_direct(path).unwrap_or_else(|| path.clone()))
            .collect();
        for path in self
            .search_excluded
            .iter()
            .cloned()
            .chain(dynamic_search_excluded())
        {
            // Only skip OS virtual/duplicate subtrees underneath the searched roots; never hide
            // an ancestor of an explicitly granted folder root.
            let covers_root = canonical_roots
                .iter()
                .any(|root| protected_path(root, std::slice::from_ref(&path)));
            if !covers_root {
                push_unique(&mut excluded, path);
            }
        }
        excluded
    }

    fn run_local_search(
        &self,
        index: &Arc<SearchIndex>,
        local_roots: &BTreeMap<String, PathBuf>,
        authorized_roots: &[PathBuf],
        request: &SearchRequest,
        cancel: &AtomicBool,
        allows: &impl Fn(&str, &str) -> bool,
    ) -> Result<(SearchResponse, Option<Arc<SearchIndex>>), SearchError> {
        let excluded = self.search_exclusions_for(local_roots);
        let backend = self.search_backend.read().unwrap().clone();
        match backend.mode {
            crate::profile::SearchBackendMode::Auto => {
                #[cfg(windows)]
                if let Some(engine) = &self.everything {
                    let local_authorized: Vec<PathBuf> = authorized_roots
                        .iter()
                        .filter(|p| !super::access::is_network_path(p))
                        .cloned()
                        .collect();
                    if let Some(response) = index.search_everything(
                        engine,
                        local_roots,
                        &local_authorized,
                        &excluded,
                        request,
                        cancel,
                        allows,
                    )? {
                        return Ok((response, None));
                    }
                }
                #[cfg(target_os = "macos")]
                if let Some(engine) = &self.spotlight
                    && let Some(response) = index.search_spotlight(
                        engine,
                        local_roots,
                        authorized_roots,
                        &excluded,
                        request,
                        cancel,
                        allows,
                    )?
                {
                    return Ok((response, None));
                }
            }
            crate::profile::SearchBackendMode::BuiltIn => {
                #[cfg(not(any(windows, target_os = "macos")))]
                let _ = authorized_roots;
            }
            crate::profile::SearchBackendMode::ExternalCommand => {
                #[cfg(not(any(windows, target_os = "macos")))]
                let _ = authorized_roots;
                match index.search_external_command(
                    &backend.external,
                    local_roots,
                    &excluded,
                    request,
                    cancel,
                    allows,
                )? {
                    Ok(Some(response)) => return Ok((response, None)),
                    Ok(None) => {}
                    Err(error) => {
                        let detail = if backend.external.fallback_to_built_in {
                            crate::profile::msgf(
                                "外部搜索命令失败，已自动回退内置索引：{}",
                                "External search command failed; fell back to the built-in index: {}",
                                "外部検索コマンドに失敗したため、内蔵インデックスへフォールバックしました：{}",
                                "외부 검색 명령이 실패해 내장 인덱스로 대체했습니다: {}",
                                &[&error],
                            )
                        } else {
                            crate::profile::msgf(
                                "外部搜索命令失败：{}",
                                "External search command failed: {}",
                                "外部検索コマンドに失敗しました：{}",
                                "외부 검색 명령이 실패했습니다: {}",
                                &[&error],
                            )
                        };
                        self.external_search_logger
                            .log_warning(self.runtime_logs.get(), &detail);
                        if !backend.external.fallback_to_built_in {
                            return Err(SearchError::ExternalUnavailable);
                        }
                    }
                }
            }
        }
        let response = index.search(local_roots, &excluded, request, cancel, allows)?;
        let pending = (response.backend == "built_in" && response.scanning).then(|| index.clone());
        Ok((response, pending))
    }

    fn run_index_search(
        &self,
        index: &Arc<SearchIndex>,
        principal_id: Option<&str>,
        roots: &BTreeMap<String, PathBuf>,
        authorized_roots: &[PathBuf],
        request: &SearchRequest,
        cancel: &AtomicBool,
        allows: &impl Fn(&str, &str) -> bool,
    ) -> Result<(SearchResponse, Vec<Arc<SearchIndex>>), SearchError> {
        let (network_roots, local_roots): (BTreeMap<_, _>, BTreeMap<_, _>) = roots
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .partition(|(_, p)| super::access::is_network_path(p));

        if !local_roots.is_empty() && !network_roots.is_empty() {
            // Always run network roots in their own scoped index so they never starve
            // behind a full-disk built-in scan (and local drives stay on Everything/Spotlight
            // whenever available), with stateful cursor-backed merge pagination across both.
            let net_index = self.scoped_index(&network_roots, Some("__network_roots__"));
            let net_excluded = self.search_exclusions_for(&network_roots);
            // Capture generations BEFORE fetching either stream so mid-fetch invalidations
            // invalidate any cursor returned from this page.
            let binding = super::search::mixed::Binding::new(
                principal_id,
                request,
                roots,
                index.generation(),
                net_index.generation(),
            )?;
            let mut pending = Vec::new();
            let merged = self.mixed_pages.page(
                request,
                binding,
                cancel,
                |stream, sub_request| {
                    if stream == 0 {
                        let (response, pending_local) = self.run_local_search(
                            index,
                            &local_roots,
                            authorized_roots,
                            sub_request,
                            cancel,
                            allows,
                        )?;
                        if let Some(local_idx) = pending_local {
                            pending.push(local_idx);
                        }
                        Ok(response)
                    } else {
                        let response = net_index.search(
                            &network_roots,
                            &net_excluded,
                            sub_request,
                            cancel,
                            allows,
                        )?;
                        if response.scanning {
                            pending.push(net_index.clone());
                        }
                        Ok(response)
                    }
                },
                || (index.generation(), net_index.generation()),
                |hit| allows(&hit.root, &hit.path),
            )?;
            return Ok((merged, pending));
        }

        if request
            .cursor
            .as_deref()
            .is_some_and(|cursor| cursor.starts_with(super::search::mixed::PREFIX))
        {
            return Err(SearchError::CursorExpired);
        }

        if network_roots.is_empty() {
            let (response, pending) = self.run_local_search(
                index,
                &local_roots,
                authorized_roots,
                request,
                cancel,
                allows,
            )?;
            return Ok((response, pending.into_iter().collect()));
        }

        let excluded = self.search_exclusions_for(roots);
        let response = index.search(roots, &excluded, request, cancel, allows)?;
        let pending = (response.backend == "built_in" && response.scanning)
            .then(|| index.clone())
            .into_iter()
            .collect();
        Ok((response, pending))
    }
}

fn normalize_protected(path: PathBuf) -> PathBuf {
    super::path_guard::canonical_non_strict(&path).unwrap_or(path)
}

fn production_search_excluded(user_home: Option<&Path>) -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        // Avoid crawling APFS duplicate mounts (/System/Volumes/Data), OS/app bundles,
        // virtual device filesystems, and macOS hidden Library/TCC-protected containers
        // (iCloud Drive Mobile Documents, CloudStorage, Containers, Photos library, Caches).
        // Direct read/list requests into non-protected paths still work when requested explicitly.
        let mut excluded = Vec::new();
        for path in [
            "/System",
            "/Library",
            "/Applications",
            "/usr",
            "/bin",
            "/sbin",
            "/private",
            "/dev",
            "/cores",
            "/.vol",
            "/.nofollow",
            "/.resolve",
        ] {
            push_unique(&mut excluded, PathBuf::from(path));
        }
        if let Some(home) = user_home {
            push_unique(&mut excluded, home.join("Library"));
            push_unique(
                &mut excluded,
                home.join("Pictures/Photos Library.photoslibrary"),
            );
        }
        excluded
    }
    #[cfg(target_os = "linux")]
    {
        let _ = user_home;
        let mut excluded = Vec::new();
        for path in ["/proc", "/sys", "/dev", "/run", "/lost+found"] {
            push_unique(&mut excluded, PathBuf::from(path));
        }
        excluded
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = user_home;
        Vec::new()
    }
}

#[cfg(target_os = "macos")]
fn prime_macos_priority_folders(authorized: &[PathBuf], cancel: &AtomicBool) {
    // Touch Desktop, Documents, and Downloads upfront before recursive scanning so any
    // macOS TCC folder prompts appear immediately and back-to-back instead of straggling
    // behind full directory tree scans. When Full Disk Access is granted, this takes <1ms.
    for dir in [
        dirs::desktop_dir(),
        dirs::document_dir(),
        dirs::download_dir(),
    ]
    .into_iter()
    .flatten()
    {
        if cancel.load(Ordering::Acquire) {
            return;
        }
        if protected_path(&dir, authorized)
            && reject_reparse_ancestors(&dir).is_ok()
            && dir.is_dir()
        {
            let _ = std::fs::read_dir(&dir);
        }
    }
}

#[cfg(target_os = "macos")]
fn mount_table() -> Option<Vec<libc::statfs>> {
    // SAFETY: passing null/0 queries the number of mounted filesystems.
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    if count <= 0 {
        return None;
    }
    let capacity = count as usize + 4;
    let mut stats = vec![unsafe { std::mem::zeroed::<libc::statfs>() }; capacity];
    let bytes = match i32::try_from(stats.len() * std::mem::size_of::<libc::statfs>()) {
        Ok(value) => value,
        Err(_) => return None,
    };
    // SAFETY: `stats` holds `bytes` bytes of writable `statfs` storage.
    let written = unsafe { libc::getfsstat(stats.as_mut_ptr(), bytes, libc::MNT_NOWAIT) };
    if written <= 0 {
        return None;
    }
    stats.truncate(written as usize);
    Some(stats)
}

#[cfg(target_os = "macos")]
fn mount_path(stat: &libc::statfs) -> PathBuf {
    use std::ffi::{CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: getfsstat writes a NUL-terminated mount point.
    let mount = unsafe { CStr::from_ptr(stat.f_mntonname.as_ptr()) };
    PathBuf::from(OsStr::from_bytes(mount.to_bytes()))
}

#[cfg(target_os = "macos")]
fn mount_table_entries() -> Option<Vec<(PathBuf, String, u32)>> {
    Some(
        mount_table()?
            .into_iter()
            .map(|stat| {
                let path = mount_path(&stat);
                let kind = super::access::macos_mount_type(&stat);
                (path, kind, stat.f_flags)
            })
            .collect(),
    )
}

/// Pure deepest-mount resolver over a non-blocking `getfsstat(MNT_NOWAIT)` snapshot.
/// Fails closed (`false`) if no mount matches or if the deepest mount is local.
#[cfg(any(target_os = "macos", test))]
fn path_is_on_network_mount(candidate: &Path, mounts: &[(PathBuf, String, u32)]) -> bool {
    let mut best: Option<(usize, &str, u32)> = None;
    for (mount, kind, flags) in mounts {
        if super::access::within(candidate, mount) {
            let depth = mount.components().count();
            if best.is_none_or(|(best_depth, _, _)| depth > best_depth) {
                best = Some((depth, kind.as_str(), *flags));
            }
        }
    }
    best.is_some_and(|(_, kind, flags)| super::access::is_macos_network_fstype(kind, flags))
}

// UI snapshot only. Never read f_mntfromname (it can contain account details).
// Access checks still validate the chosen directory against its live filesystem.
#[cfg(target_os = "macos")]
pub(crate) fn network_mounts() -> Option<Vec<(String, String)>> {
    let mut volumes = Vec::new();
    for stat in mount_table()? {
        let kind = super::access::macos_mount_type(&stat);
        if super::access::is_macos_network_fstype(&kind, stat.f_flags) {
            if let Some(path) = mount_path(&stat).to_str() {
                volumes.push((path.to_owned(), kind));
            }
        }
    }
    volumes.sort();
    volumes.dedup();
    Some(volumes)
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn network_picker_reads_mount_points_without_server_urls() {
    let rows = network_mounts().expect("read kernel mount table");
    for (path, kind) in rows {
        assert!(Path::new(&path).is_absolute());
        assert!(!kind.is_empty());
        assert!(!path.starts_with("smb://"));
    }
}

#[cfg(target_os = "macos")]
fn dynamic_search_excluded() -> Vec<PathBuf> {
    let mut excluded = Vec::new();
    for stat in mount_table().unwrap_or_default() {
        let path = mount_path(&stat);
        if path.parent() != Some(Path::new("/Volumes")) {
            continue;
        }
        let is_local = (stat.f_flags & (libc::MNT_LOCAL as u32)) != 0;
        let is_hidden = (stat.f_flags & (libc::MNT_DONTBROWSE as u32)) != 0;
        if !is_local || is_hidden {
            push_unique(&mut excluded, path);
        }
    }
    excluded
}

#[cfg(not(target_os = "macos"))]
fn dynamic_search_excluded() -> Vec<PathBuf> {
    Vec::new()
}

fn macos_app_bundle(exe: &Path) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name()? != "MacOS" {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name()? != "Contents" {
        return None;
    }
    let bundle = contents_dir.parent()?;
    (bundle.extension().and_then(|ext| ext.to_str()) == Some("app")).then(|| bundle.to_path_buf())
}

struct SensitiveRoots {
    profile_home: PathBuf,
    user_home: Option<PathBuf>,
    roaming_app_data: Option<PathBuf>,
    local_app_data: Option<PathBuf>,
    documents: Option<PathBuf>,
    desktop: Option<PathBuf>,
    downloads: Option<PathBuf>,
    program_data: Option<PathBuf>,
    system_root: Option<PathBuf>,
    program_files: Vec<PathBuf>,
    current_exe: Option<PathBuf>,
}

impl SensitiveRoots {
    fn from_host(profile_home: &Path) -> Self {
        let env_path = |key: &str| {
            std::env::var_os(key)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let program_files = ["ProgramFiles", "ProgramFiles(x86)"]
            .into_iter()
            .filter_map(env_path)
            .collect();
        Self {
            profile_home: profile_home.to_path_buf(),
            user_home: dirs::home_dir(),
            roaming_app_data: dirs::config_dir(),
            local_app_data: dirs::data_local_dir(),
            documents: dirs::document_dir(),
            desktop: dirs::desktop_dir(),
            downloads: dirs::download_dir(),
            program_data: env_path("ProgramData"),
            system_root: env_path("SystemRoot"),
            program_files,
            current_exe: std::env::current_exe().ok(),
        }
    }
}

fn push_unique(list: &mut Vec<PathBuf>, path: PathBuf) {
    let normalized = normalize_protected(path);
    if !list.iter().any(|existing| existing == &normalized) {
        list.push(normalized);
    }
}

fn production_protection(env: &SensitiveRoots) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut protected = Vec::new();
    push_unique(&mut protected, env.profile_home.clone());
    if let Some(home) = &env.user_home {
        for dir in [".ssh", ".aws", ".gnupg", ".docker", ".kube", ".azure"] {
            push_unique(&mut protected, home.join(dir));
        }
        // gcloud credentials (standard location; Windows also uses Roaming, see below).
        push_unique(&mut protected, home.join(".config").join("gcloud"));
        // Package-manager config files can embed auth tokens: block reads and
        // searches too, not just writes.
        for file in [".npmrc", ".pypirc"] {
            push_unique(&mut protected, home.join(file));
        }
        // Firefox credentials on Linux (logins.json / key4.db in the profile store).
        #[cfg(target_os = "linux")]
        push_unique(&mut protected, home.join(".mozilla").join("firefox"));
        // macOS Keychain store.
        #[cfg(target_os = "macos")]
        push_unique(&mut protected, home.join("Library").join("Keychains"));
    }
    // Browser credential stores follow each platform's config / local-data
    // layout (dirs::config_dir / dirs::data_local_dir), so non-Windows hosts
    // never carry Windows-only paths.
    #[cfg(windows)]
    if let Some(roaming) = &env.roaming_app_data {
        // gcloud credentials on Windows live under %APPDATA%\gcloud.
        push_unique(&mut protected, roaming.join("gcloud"));
        // Firefox credentials (logins.json / key4.db inside each profile).
        // Profile directory names are arbitrary, so protect the container.
        push_unique(
            &mut protected,
            roaming.join("Mozilla").join("Firefox").join("Profiles"),
        );
    }
    #[cfg(windows)]
    if let Some(local) = &env.local_app_data {
        // Chromium credential stores: the Local State encryption key plus each
        // profile's Login Data / Web Data / Network\Cookies. Profile directory
        // names are arbitrary, so protect the whole User Data container.
        push_unique(
            &mut protected,
            local.join("Google").join("Chrome").join("User Data"),
        );
        push_unique(
            &mut protected,
            local.join("Microsoft").join("Edge").join("User Data"),
        );
    }
    #[cfg(target_os = "macos")]
    if let Some(roaming) = &env.roaming_app_data {
        // roaming_app_data resolves to ~/Library/Application Support on macOS,
        // where Chromium profiles have no "User Data" level.
        push_unique(&mut protected, roaming.join("Google").join("Chrome"));
        push_unique(&mut protected, roaming.join("Microsoft Edge"));
        push_unique(&mut protected, roaming.join("Firefox").join("Profiles"));
    }
    #[cfg(target_os = "linux")]
    if let Some(roaming) = &env.roaming_app_data {
        // roaming_app_data resolves to ~/.config on Linux.
        for dir in ["google-chrome", "chromium", "microsoft-edge"] {
            push_unique(&mut protected, roaming.join(dir));
        }
    }

    let mut write_protected = protected.clone();
    if let Some(roaming) = &env.roaming_app_data {
        push_unique(
            &mut write_protected,
            roaming.join(r"Microsoft\Windows\Start Menu\Programs\Startup"),
        );
    }
    if let Some(program_data) = &env.program_data {
        push_unique(
            &mut write_protected,
            program_data.join(r"Microsoft\Windows\Start Menu\Programs\StartUp"),
        );
    }
    if let Some(system_root) = &env.system_root {
        push_unique(&mut write_protected, system_root.clone());
    }
    for dir in &env.program_files {
        push_unique(&mut write_protected, dir.clone());
    }
    if let Some(local) = &env.local_app_data {
        push_unique(&mut write_protected, local.join("Programs"));
    }
    if let Some(documents) = &env.documents {
        for dir in ["PowerShell", "WindowsPowerShell"] {
            push_unique(&mut write_protected, documents.join(dir));
        }
    }
    if let Some(home) = &env.user_home {
        for file in [
            ".gitconfig",
            ".bashrc",
            ".bash_profile",
            ".zshrc",
            ".zprofile",
            ".zshenv",
            ".profile",
        ] {
            push_unique(&mut write_protected, home.join(file));
        }
        #[cfg(target_os = "macos")]
        push_unique(&mut write_protected, home.join("Library/LaunchAgents"));
        #[cfg(target_os = "linux")]
        {
            push_unique(&mut write_protected, home.join(".config/autostart"));
            push_unique(&mut write_protected, home.join(".config/systemd/user"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        for dir in [
            "/System",
            "/Library",
            "/Applications",
            "/usr",
            "/bin",
            "/sbin",
            "/etc",
            "/private/etc",
            "/private/var/db",
        ] {
            push_unique(&mut write_protected, PathBuf::from(dir));
        }
    }
    #[cfg(target_os = "linux")]
    {
        for dir in [
            "/usr", "/bin", "/sbin", "/lib", "/lib64", "/etc", "/boot", "/sys", "/proc", "/dev",
        ] {
            push_unique(&mut write_protected, PathBuf::from(dir));
        }
    }
    if let Some(exe) = &env.current_exe
        && let Some(exe_dir) = exe.parent()
    {
        if let Some(bundle) = macos_app_bundle(exe) {
            push_unique(&mut write_protected, bundle);
        } else {
            let shared_roots = [
                env.user_home.as_deref(),
                env.desktop.as_deref(),
                env.downloads.as_deref(),
                env.documents.as_deref(),
            ];
            let is_shared_dir = super::access::is_drive_root(exe_dir)
                || shared_roots
                    .into_iter()
                    .flatten()
                    .any(|shared| same_path(exe_dir, shared));
            if is_shared_dir {
                push_unique(&mut write_protected, exe.clone());
                push_unique(&mut write_protected, exe_dir.join("everything"));
            } else {
                push_unique(&mut write_protected, exe_dir.to_path_buf());
            }
        }
    }

    (protected, write_protected)
}

fn has_agent_grant(policy: &AccessPolicy) -> bool {
    [Operation::Search, Operation::Read, Operation::Write]
        .into_iter()
        .any(|operation| match policy.grant(operation) {
            GrantScope::Off => false,
            GrantScope::Folders => policy
                .roots
                .keys()
                .any(|alias| policy.permits_folder(alias, operation)),
            GrantScope::AllLocal => policy.mode == ScopeMode::Full,
        })
}

fn same_path(a: &Path, b: &Path) -> bool {
    super::path_guard::canonical_non_strict(a)
        .ok()
        .is_some_and(|a| super::path_guard::canonical_non_strict(b).is_ok_and(|b| a == b))
}

fn inside(path: &Path, root: &Path) -> bool {
    super::path_guard::canonical_non_strict(root)
        .is_ok_and(|canon_root| super::access::within(path, &canon_root))
}

/// 仅对 MuseLink 自管的任务副本（`<home>/worktrees/<task_id>/...`，排除 `.git`）与
/// 任务交接目录（`<home>/agent-tasks/tasks/<task_id>/handoff/...`）返回允许的只读根路径，
/// 避免与受保护的根级凭证/配置文件混淆。
fn compute_folder_network_aliases(
    policy: &AccessPolicy,
    previous_policy: Option<&AccessPolicy>,
    previous: &BTreeSet<String>,
) -> BTreeSet<String> {
    let mut next = BTreeSet::new();
    for (alias, path) in &policy.roots {
        // Preserve origin by path on mode switches and alias edits, and by
        // the persisted alias when loading the settings for the first time.
        if super::access::is_network_path(path)
            || (previous_policy.is_none() && previous.contains(alias))
            || super::access::is_preserved_network_path(path, previous_policy, Some(previous))
        {
            next.insert(alias.clone());
        }
    }
    next
}

fn compute_network_root_aliases(
    policy: Option<&AccessPolicy>,
    folder_network_aliases: &BTreeSet<String>,
) -> Vec<String> {
    let Some(policy) = policy else {
        return Vec::new();
    };
    let mut aliases: BTreeSet<String> = policy.network_roots.keys().cloned().collect();
    for alias in folder_network_aliases {
        if policy.roots.contains_key(alias) {
            aliases.insert(alias.clone());
        }
    }
    for (alias, path) in &policy.roots {
        if super::access::is_network_path(path) {
            aliases.insert(alias.clone());
        }
    }
    aliases.into_iter().collect()
}

fn resolve_managed_task_artifact_base(canonical: &Path, bridge_home: &Path) -> Option<PathBuf> {
    if let Ok(canon_wt) = std::fs::canonicalize(bridge_home.join("worktrees"))
        && let Ok(rel) = canonical.strip_prefix(&canon_wt)
    {
        let mut comps = rel.components();
        if let Some(std::path::Component::Normal(task_id)) = comps.next() {
            let rest: Vec<_> = comps.collect();
            let has_git_segment = rest.iter().any(|c| {
                matches!(
                    c,
                    std::path::Component::Normal(seg) if seg.eq_ignore_ascii_case(".git")
                )
            });
            if !rest.is_empty() && !has_git_segment {
                return Some(canon_wt.join(task_id));
            }
        }
    }

    if let Ok(canon_tasks) = std::fs::canonicalize(bridge_home.join("agent-tasks").join("tasks"))
        && let Ok(rel) = canonical.strip_prefix(&canon_tasks)
    {
        let mut comps = rel.components();
        if let (
            Some(std::path::Component::Normal(task_id)),
            Some(std::path::Component::Normal(sub)),
            Some(_),
        ) = (comps.next(), comps.next(), comps.next())
            && sub.eq_ignore_ascii_case("handoff")
        {
            return Some(canon_tasks.join(task_id).join(sub));
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::super::agent_tokens::AgentTokenScopes;
    use super::*;
    use crate::profile::ProfileKind;

    struct Fixture(RuntimeProfile);

    impl Fixture {
        fn new() -> Self {
            let home =
                std::env::temp_dir().join(format!("muse-agent-access-test-{}", token::generate()));
            let profile = RuntimeProfile {
                kind: ProfileKind::Development,
                home,
                onboarding_qa: true,
            };
            profile.initialize_development().unwrap();
            Self(profile)
        }

        fn open(&self) -> Arc<AccessRuntime> {
            let (runtime, error) = AccessRuntime::open(&self.0);
            assert!(error.is_none());
            runtime
        }

        fn full_search() -> AccessPolicy {
            AccessPolicy {
                mode: ScopeMode::Full,
                search: GrantScope::AllLocal,
                ..AccessPolicy::default()
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0.home);
        }
    }

    #[test]
    fn directory_grants_follow_volume_case_semantics() {
        crate::profile::set_current_language(crate::profile::Language::Chinese);
        let fixture = Fixture::new();
        let upper = fixture.0.home.join("Project");
        let lower = fixture.0.home.join("project");
        std::fs::create_dir(&upper).unwrap();
        let distinct = match std::fs::create_dir(&lower) {
            Ok(()) => true,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
            Err(e) => panic!("{e}"),
        };
        assert_eq!(
            super::super::handle::directory_id(&upper).unwrap()
                != super::super::handle::directory_id(&lower).unwrap(),
            distinct
        );
        let grant = super::super::access::FolderGrant {
            search: false,
            read: true,
            write: false,
        };
        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            roots: [("upper".into(), upper), ("lower".into(), lower)].into(),
            folder_grants: Some(
                [
                    ("upper".into(), grant),
                    (
                        "lower".into(),
                        super::super::access::FolderGrant {
                            write: true,
                            ..grant
                        },
                    ),
                ]
                .into(),
            ),
            ..Default::default()
        };
        let access = fixture.open();
        if distinct {
            access.validate(&policy).unwrap();
            access.save(policy, false).unwrap();
            let reopened = fixture.open();
            assert!(
                reopened
                    .resolve_agent_file(Operation::Write, "upper", "check")
                    .is_err()
            );
            assert!(
                reopened
                    .resolve_agent_file(Operation::Write, "lower", "check")
                    .is_ok()
            );
        } else {
            assert_eq!(access.validate(&policy).unwrap_err(), "目录已添加");
        }
    }

    #[tokio::test]
    async fn cleared_index_stays_cleared_on_restart_and_policy_change() {
        let fixture = Fixture::new();
        #[cfg_attr(not(any(windows, target_os = "macos")), allow(unused_mut))]
        let mut access = fixture.open();
        #[cfg(windows)]
        {
            Arc::get_mut(&mut access).unwrap().everything = None;
        }
        #[cfg(target_os = "macos")]
        {
            Arc::get_mut(&mut access).unwrap().spotlight = None;
        }
        access.save(Fixture::full_search(), false).unwrap();
        let secret = access.issue_agent_token(|_| {}).unwrap();
        let author = format!("Bearer {secret}");
        let path = fixture.0.home.join("file-name-index.json");
        access.prewarm_search();
        assert!(path.is_file());
        assert_eq!(access.index_status().state, IndexPhase::DirectorySearch);

        let scoped = fixture.0.home.join("search-indexes");
        std::fs::create_dir(&scoped).unwrap();
        let managed = scoped.join("1234567890abcdef.json");
        let owned = scoped.join("unrelated.json");
        std::fs::write(&managed, "managed").unwrap();
        std::fs::write(&owned, "sample to preserve").unwrap();
        access.clear_index().unwrap();
        assert!(!path.exists() && !managed.exists() && owned.is_file());
        assert_eq!(access.index_status().bytes, Some(0));
        drop(access);

        #[cfg_attr(not(any(windows, target_os = "macos")), allow(unused_mut))]
        let mut access = fixture.open();
        #[cfg(windows)]
        {
            Arc::get_mut(&mut access).unwrap().everything = None;
        }
        #[cfg(target_os = "macos")]
        {
            Arc::get_mut(&mut access).unwrap().spotlight = None;
        }
        assert_eq!(access.index_status().state, IndexPhase::Cleared);
        access.save(Fixture::full_search(), false).unwrap();
        access.prewarm_search();
        let request = SearchRequest {
            name: "hello.txt".into(),
            ..SearchRequest::default()
        };
        assert!(matches!(
            access.clone().search_agent(&author, request.clone()).await,
            Err(AgentSearchError::Search(SearchError::IndexCleared))
        ));
        assert!(!path.exists());

        access.resume_index().unwrap();
        access.prewarm_search();
        assert!(path.is_file());
        let answer = access.search_agent(&author, request).await.unwrap();
        assert_eq!(answer.hits[0].path, "hello.txt");
    }

    #[test]
    fn agent_credential_is_explicit_separate_persistent_and_revocable() {
        let fixture = Fixture::new();
        let runtime = fixture.open();
        assert!(runtime.issue_agent_token(|_| panic!("no grant")).is_err());
        runtime.save(Fixture::full_search(), false).unwrap();
        assert!(!runtime.agent_ready());
        assert!(!fixture.open().agent_enabled());
        let mut redaction = String::new();
        let issued = runtime
            .create_agent_token(
                AgentTokenDraft {
                    note: "backend".into(),
                    scopes: AgentTokenScopes::default(),
                    roots: None,
                    agent_task_inbox_mode: Default::default(),
                    ..Default::default()
                },
                false,
                |secret| redaction = secret.into(),
            )
            .unwrap();
        let first = format!("Bearer {redaction}");
        assert!(runtime.agent_ready());
        assert!(runtime.agent_auth(Some(&first)));
        assert!(fixture.open().agent_auth(Some(&first)));
        assert!(!runtime.agent_auth(Some(&format!("Bearer {}", token::generate()))));
        // Store must never contain plaintext secret on disk
        let raw_store = std::fs::read_to_string(runtime.agent_tokens_path()).unwrap();
        assert!(!raw_store.contains(&redaction));
        let generation = runtime.agent_search_generation();
        let rotated = runtime
            .rotate_agent_token(&issued.token.id, false, |_| {})
            .unwrap();
        assert!(generation.load(Ordering::Acquire));
        assert!(!runtime.agent_auth(Some(&first)));
        let second = format!("Bearer {}", rotated.secret);
        assert!(fixture.open().agent_auth(Some(&second)));
        runtime.revoke_all_agent_tokens().unwrap();
        assert!(!runtime.agent_enabled());
        assert!(!runtime.agent_auth(Some(&second)));
        assert!(!fixture.open().agent_enabled());
    }

    #[test]
    fn legacy_plaintext_agent_token_migrates_to_hashed_store_and_deletes_old_file() {
        let fixture = Fixture::new();
        let legacy_secret = format!("mfa_{}", token::generate());
        let legacy_path = fixture.0.home.join(LEGACY_AGENT_TOKEN_FILE);
        token::save(&legacy_path, &legacy_secret).unwrap();

        let runtime = fixture.open();
        assert!(
            !legacy_path.exists(),
            "old plaintext file should be removed"
        );
        assert!(runtime.agent_tokens_path().is_file());
        assert_eq!(
            runtime.take_migrated_legacy_secret().as_deref(),
            Some(legacy_secret.as_str())
        );
        assert!(runtime.take_migrated_legacy_secret().is_none());

        let raw_store = std::fs::read_to_string(runtime.agent_tokens_path()).unwrap();
        assert!(!raw_store.contains(&legacy_secret));
        let header = format!("Bearer {legacy_secret}");
        let principal = runtime.authenticate_agent_readonly(Some(&header)).unwrap();
        assert_eq!(principal.token_id, "legacy-default");

        // Reopening loads hashed store without needing legacy file
        let reopened = fixture.open();
        assert!(reopened.take_migrated_legacy_secret().is_none());
        assert!(
            reopened
                .authenticate_agent_readonly(Some(&header))
                .is_some()
        );
    }

    #[tokio::test]
    async fn search_cannot_grant_content_access_and_revoke_invalidates_it() {
        let fixture = Fixture::new();
        let runtime = fixture.open();
        runtime.save(Fixture::full_search(), false).unwrap();
        let secret = runtime.issue_agent_token(|_| {}).unwrap();
        let header = format!("Bearer {secret}");
        assert!(runtime.agent_roots(Operation::Read).is_none());
        assert!(runtime.agent_roots(Operation::Write).is_none());
        assert_eq!(
            runtime.resolve_agent_target(Operation::Read, "test-disk", "hello.txt"),
            Err(ERR_NOT_AUTHORIZED)
        );
        let desktop = runtime.agent_desktop().unwrap();
        assert_eq!(desktop.root, "test-disk");
        assert!(desktop.path.is_empty());
        assert!(same_path(
            Path::new(&desktop.absolute_path),
            &fixture.0.home.join("files")
        ));
        let request = SearchRequest {
            name: "hello.txt".into(),
            ..Default::default()
        };
        let result = runtime
            .clone()
            .search_agent(&header, request.clone())
            .await
            .unwrap();
        assert_eq!(result.hits.len(), 1);
        assert_eq!(result.hits[0].path, "hello.txt");
        runtime.save(AccessPolicy::default(), false).unwrap();
        assert!(runtime.agent_enabled());
        assert!(!runtime.agent_ready());
        assert!(runtime.agent_desktop().is_none());
        assert!(matches!(
            runtime.clone().search_agent(&header, request.clone()).await,
            Err(AgentSearchError::Forbidden)
        ));
        runtime.revoke_all_agent_tokens().unwrap();
        assert!(matches!(
            runtime.clone().search_agent(&header, request).await,
            Err(AgentSearchError::Unauthorized)
        ));
    }

    #[tokio::test]
    async fn selected_search_root_has_a_separate_index_and_coverage() {
        let fixture = Fixture::new();
        let work = fixture.0.home.join("files");
        let other = fixture.0.home.join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("hello.txt"), "other scope").unwrap();
        let runtime = fixture.open();
        runtime
            .save(
                AccessPolicy {
                    roots: BTreeMap::from([("work".into(), work), ("other".into(), other)]),
                    search: GrantScope::Folders,
                    ..Default::default()
                },
                false,
            )
            .unwrap();
        let response = runtime
            .clone()
            .search_local(SearchRequest {
                root: Some("work".into()),
                name: "hello.txt".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(response.complete);
        assert_eq!(response.scopes.len(), 1);
        assert_eq!(response.scopes[0].root, "work");
        assert_eq!(response.hits.len(), 1);
        assert_eq!(response.hits[0].root, "work");
        assert!(!fixture.0.home.join("file-name-index.json").exists());
    }

    #[test]
    fn agent_credential_file_is_hidden_even_with_parent_grant() {
        let fixture = Fixture::new();
        let runtime = fixture.open();
        let policy = AccessPolicy {
            roots: [("profile".into(), fixture.0.home.clone())].into(),
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..AccessPolicy::default()
        };
        runtime.validate(&policy).unwrap();
        runtime.save(policy, false).unwrap();
        runtime.issue_agent_token(|_| {}).unwrap();
        assert!(!runtime.agent_listing_entry_allowed(runtime.agent_tokens_path()));
        for file in [AGENT_TOKENS_FILE, LEGACY_AGENT_TOKEN_FILE] {
            for operation in [Operation::Read, Operation::Write] {
                assert_eq!(
                    runtime.resolve_agent_target(operation, "profile", file),
                    Err(super::super::access::ERR_PROTECTED)
                );
            }
        }
    }

    #[test]
    fn production_protection_blocks_credentials_and_sensitive_writes_only() {
        let raw_root =
            std::env::temp_dir().join(format!("muse-sensitive-test-{}", token::generate()));
        std::fs::create_dir_all(&raw_root).unwrap();
        // GitHub Actions windows-latest 的 %TEMP% 含 8.3 短路径（RUNNER~1）；先规范化再构造预期路径。
        let root = std::fs::canonicalize(&raw_root).unwrap();
        let home = root.join("Users/Alice");
        let documents = home.join("Documents");
        let desktop = home.join("Desktop");
        let downloads = home.join("Downloads");
        let roaming = home.join("AppData/Roaming");
        let local = home.join("AppData/Local");
        let startup = roaming.join(r"Microsoft\Windows\Start Menu\Programs\Startup");
        let ps_profile = documents.join("PowerShell");
        let ssh = home.join(".ssh");
        let app_dir = root.join("Portable/MuseLink");
        let project = desktop.join("MyProject");
        for dir in [
            &home,
            &documents,
            &desktop,
            &downloads,
            &startup,
            &ps_profile,
            &ssh,
            &app_dir,
            &project,
            &local,
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let exe = app_dir.join("muse-connector.exe");
        std::fs::write(&exe, b"bin").unwrap();

        let env = SensitiveRoots {
            profile_home: home.join(".muse-bridge"),
            user_home: Some(home.clone()),
            roaming_app_data: Some(roaming.clone()),
            local_app_data: Some(local.clone()),
            documents: Some(documents.clone()),
            desktop: Some(desktop.clone()),
            downloads: Some(downloads.clone()),
            program_data: Some(root.join("ProgramData")),
            system_root: Some(root.join("Windows")),
            program_files: vec![root.join("Program Files")],
            current_exe: Some(exe.clone()),
        };
        let (protected, write_protected) = production_protection(&env);

        // 凭证私钥目录：读写搜全部保护
        assert!(protected_path(&ssh.join("id_ed25519"), &protected));
        assert!(protected_path(&ssh.join("id_ed25519"), &write_protected));

        // 云与包管理凭证：目录型（.docker/.kube/.azure/gcloud）与文件型（.npmrc/.pypirc）读写搜全部保护
        for target in [
            home.join(".docker").join("config.json"),
            home.join(".kube").join("config"),
            home.join(".azure").join("accessTokens.json"),
            home.join(".config").join("gcloud").join("credentials.db"),
            home.join(".npmrc"),
            home.join(".pypirc"),
        ] {
            assert!(protected_path(&target, &protected));
            assert!(protected_path(&target, &write_protected));
        }

        // 浏览器凭证库（Windows）：gcloud 的 Roaming 位置、Chromium 的 User Data 容器与 Firefox 的 Profiles 容器整体保护
        #[cfg(windows)]
        for target in [
            roaming.join("gcloud").join("credentials.db"),
            local
                .join("Google")
                .join("Chrome")
                .join("User Data")
                .join("Local State"),
            local
                .join("Google")
                .join("Chrome")
                .join("User Data")
                .join("Default")
                .join("Login Data"),
            local
                .join("Microsoft")
                .join("Edge")
                .join("User Data")
                .join("Default")
                .join("Login Data"),
            roaming
                .join("Mozilla")
                .join("Firefox")
                .join("Profiles")
                .join("abcd1234.default-release")
                .join("logins.json"),
            roaming
                .join("Mozilla")
                .join("Firefox")
                .join("Profiles")
                .join("abcd1234.default-release")
                .join("key4.db"),
        ] {
            assert!(protected_path(&target, &protected));
            assert!(protected_path(&target, &write_protected));
        }

        // 浏览器凭证库（macOS）：Application Support 下的 Chrome / Edge / Firefox 容器与 Keychains 整体保护
        #[cfg(target_os = "macos")]
        for target in [
            roaming.join("Google").join("Chrome").join("Local State"),
            roaming
                .join("Google")
                .join("Chrome")
                .join("Default")
                .join("Login Data"),
            roaming
                .join("Microsoft Edge")
                .join("Default")
                .join("Login Data"),
            roaming
                .join("Firefox")
                .join("Profiles")
                .join("abcd1234.default-release")
                .join("logins.json"),
            home.join("Library")
                .join("Keychains")
                .join("login.keychain-db"),
        ] {
            assert!(protected_path(&target, &protected));
            assert!(protected_path(&target, &write_protected));
        }

        // 浏览器凭证库（Linux）：~/.config 下的 Chrome / Chromium / Edge 容器与 ~/.mozilla/firefox 整体保护
        #[cfg(target_os = "linux")]
        for target in [
            roaming
                .join("google-chrome")
                .join("Default")
                .join("Login Data"),
            roaming.join("chromium").join("Default").join("Login Data"),
            roaming
                .join("microsoft-edge")
                .join("Default")
                .join("Login Data"),
            home.join(".mozilla")
                .join("firefox")
                .join("abcd1234.default-release")
                .join("logins.json"),
        ] {
            assert!(protected_path(&target, &protected));
            assert!(protected_path(&target, &write_protected));
        }

        // 保护范围外的相邻路径不误伤：.config 下的普通应用配置可正常读写
        let target = home.join(".config").join("someapp").join("settings.json");
        assert!(!protected_path(&target, &protected));
        assert!(!protected_path(&target, &write_protected));

        // Firefox 的 profiles.ini 位于 Profiles 容器之外，不误伤
        #[cfg(windows)]
        {
            let target = roaming.join("Mozilla").join("Firefox").join("profiles.ini");
            assert!(!protected_path(&target, &protected));
            assert!(!protected_path(&target, &write_protected));
        }
        #[cfg(target_os = "macos")]
        {
            let target = roaming.join("Firefox").join("profiles.ini");
            assert!(!protected_path(&target, &protected));
            assert!(!protected_path(&target, &write_protected));
        }

        // 启动项、PowerShell Profile、.gitconfig 与程序目录：允许读，但禁止写
        for target in [
            startup.join("evil.bat"),
            ps_profile.join("Microsoft.PowerShell_profile.ps1"),
            home.join(".gitconfig"),
            app_dir.join("version.dll"),
        ] {
            assert!(!protected_path(&target, &protected));
            assert!(protected_path(&target, &write_protected));
        }

        // 普通项目目录与文档根目录自身可正常读写
        assert!(!protected_path(&project.join("main.rs"), &write_protected));
        assert!(!protected_path(
            &documents.join("notes.txt"),
            &write_protected
        ));

        // 便携 exe 裸放在桌面时，不误把整个桌面标成只读，仍保护 exe 自身与 everything/
        let loose_exe = desktop.join("muse-connector.exe");
        std::fs::write(&loose_exe, b"bin").unwrap();
        let loose_env = SensitiveRoots {
            current_exe: Some(loose_exe.clone()),
            ..env
        };
        let (_, loose_write_protected) = production_protection(&loose_env);
        assert!(!protected_path(
            &project.join("main.rs"),
            &loose_write_protected
        ));
        assert!(protected_path(&loose_exe, &loose_write_protected));
        assert!(protected_path(
            &desktop.join("everything/Everything.exe"),
            &loose_write_protected
        ));

        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(not(windows))]
    #[test]
    fn production_full_mode_exposes_unix_root_and_operates_via_handle() {
        use std::io::Read;

        let base = std::env::temp_dir().join(format!("muse-prod-full-{}", token::generate()));
        let profile_home = base.join("profile");
        let work_dir = base.join("work");
        std::fs::create_dir_all(&profile_home).unwrap();
        std::fs::create_dir_all(&work_dir).unwrap();
        std::fs::write(work_dir.join("hello.txt"), b"hello mac").unwrap();

        let profile = RuntimeProfile {
            kind: ProfileKind::Production,
            home: profile_home,
            onboarding_qa: false,
        };
        let (runtime, error) = AccessRuntime::open(&profile);
        assert!(error.is_none());
        assert_eq!(runtime.local_disk_aliases(), vec!["root".to_owned()]);

        let wrong_disk = AccessPolicy {
            mode: ScopeMode::Full,
            disks: Some(["drive-c".into()].into()),
            search: GrantScope::AllLocal,
            read: GrantScope::AllLocal,
            write: GrantScope::AllLocal,
            ..Default::default()
        };
        assert!(runtime.validate(&wrong_disk).is_err());

        let policy = AccessPolicy {
            mode: ScopeMode::Full,
            disks: None,
            search: GrantScope::AllLocal,
            read: GrantScope::AllLocal,
            write: GrantScope::AllLocal,
            ..Default::default()
        };
        runtime.validate(&policy).unwrap();
        runtime.save(policy, false).unwrap();

        assert_eq!(
            runtime.agent_roots(Operation::Read),
            Some(BTreeMap::from([("root".to_owned(), PathBuf::from("/"))]))
        );

        let canonical_work = std::fs::canonicalize(&work_dir).unwrap();
        let rel_dir = canonical_work
            .strip_prefix("/")
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let read_target = runtime
            .resolve_agent_file(Operation::Read, "root", &format!("{rel_dir}/hello.txt"))
            .unwrap();
        let mut content = String::new();
        super::super::handle::read(&read_target)
            .unwrap()
            .read_to_string(&mut content)
            .unwrap();
        assert_eq!(content, "hello mac");

        let write_target = runtime
            .resolve_agent_file(Operation::Write, "root", &format!("{rel_dir}/written.txt"))
            .unwrap();
        super::super::handle::write(&write_target, b"ok").unwrap();
        assert_eq!(std::fs::read(work_dir.join("written.txt")).unwrap(), b"ok");

        let mut listed = Vec::new();
        let dir_target = runtime
            .resolve_agent_file(Operation::Read, "root", &rel_dir)
            .unwrap();
        super::super::handle::list(&dir_target, |entry| listed.push(entry.name)).unwrap();
        assert!(listed.iter().any(|name| name == "hello.txt"));

        if let Some(desktop_dir) = dirs::desktop_dir()
            && reject_reparse_ancestors(&desktop_dir).is_ok()
            && std::fs::canonicalize(&desktop_dir).is_ok_and(|path| path.is_dir())
        {
            let desktop = runtime
                .agent_desktop()
                .expect("desktop should resolve under unix root in full mode");
            assert_eq!(desktop.root, "root");
            assert!(!desktop.path.is_empty());
        }

        let root_exclusions =
            runtime.search_exclusions_for(&BTreeMap::from([("root".into(), PathBuf::from("/"))]));
        #[cfg(target_os = "macos")]
        {
            assert!(root_exclusions.contains(&PathBuf::from("/System")));
            assert!(root_exclusions.contains(&PathBuf::from("/Library")));
            assert!(root_exclusions.contains(&PathBuf::from("/Applications")));
            assert!(root_exclusions.contains(&PathBuf::from("/dev")));
            if let Some(home) = dirs::home_dir() {
                assert!(root_exclusions.contains(&normalize_protected(home.join("Library"))));
            }
        }
        #[cfg(target_os = "linux")]
        {
            assert!(root_exclusions.contains(&PathBuf::from("/proc")));
            assert!(root_exclusions.contains(&PathBuf::from("/sys")));
        }

        let folder_exclusions = runtime
            .search_exclusions_for(&BTreeMap::from([("work".into(), canonical_work.clone())]));
        assert!(
            !folder_exclusions
                .iter()
                .any(|excluded| protected_path(&canonical_work, std::slice::from_ref(excluded)))
        );

        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_production_protection_guards_keychains_system_and_app_bundle() {
        let raw_root =
            std::env::temp_dir().join(format!("muse-macos-sensitive-{}", token::generate()));
        std::fs::create_dir_all(&raw_root).unwrap();
        let root = std::fs::canonicalize(&raw_root).unwrap();
        let home = root.join("Users/Alice");
        let desktop = home.join("Desktop");
        let keychains = home.join("Library/Keychains");
        let launch_agents = home.join("Library/LaunchAgents");
        let bundle = root.join("Apps/MuseLink.app");
        let exe = bundle.join("Contents/MacOS/muse-connector");
        let project = desktop.join("MyProject");
        for dir in [
            &desktop,
            &keychains,
            &launch_agents,
            exe.parent().unwrap(),
            &project,
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(&exe, b"bin").unwrap();

        let env = SensitiveRoots {
            profile_home: home.join(".muse-connector"),
            user_home: Some(home.clone()),
            roaming_app_data: None,
            local_app_data: None,
            documents: Some(home.join("Documents")),
            desktop: Some(desktop.clone()),
            downloads: Some(home.join("Downloads")),
            program_data: None,
            system_root: None,
            program_files: Vec::new(),
            current_exe: Some(exe),
        };
        let (protected, write_protected) = production_protection(&env);

        assert!(protected_path(
            &keychains.join("login.keychain-db"),
            &protected
        ));
        assert!(protected_path(
            &keychains.join("login.keychain-db"),
            &write_protected
        ));

        for target in [
            PathBuf::from("/System/Library/CoreServices/Finder.app"),
            PathBuf::from("/Applications/Safari.app"),
            PathBuf::from("/Library/LaunchAgents/com.evil.agent.plist"),
            PathBuf::from("/Library/LaunchDaemons/com.evil.daemon.plist"),
            PathBuf::from("/private/etc/sudoers.d/evil"),
            launch_agents.join("com.evil.agent.plist"),
            home.join(".zprofile"),
            bundle.join("Contents/Info.plist"),
        ] {
            assert!(!protected_path(&target, &protected));
            assert!(protected_path(&target, &write_protected));
        }

        assert!(!protected_path(&project.join("main.rs"), &protected));
        assert!(!protected_path(&project.join("main.rs"), &write_protected));

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pending_secret_clears_on_first_use_and_subfolder_scopes_enforce_isolation() {
        let base = std::env::temp_dir().join(format!("muse-subscope-{}", token::generate()));
        let home = base.join("home");
        let work = base.join("workspace");
        let frontend = work.join("frontend");
        let nested = frontend.join("components");
        let secret_dir = work.join("secret");
        let outside = base.join("outside");
        for dir in [&home, &nested, &secret_dir, &outside] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(frontend.join("index.ts"), b"export const ok = 1;").unwrap();
        std::fs::write(secret_dir.join("key.txt"), b"top-secret").unwrap();

        let profile = RuntimeProfile {
            kind: crate::profile::ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        };
        let (runtime, err) = AccessRuntime::open(&profile);
        assert!(err.is_none());
        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: BTreeMap::from([("workspace".into(), work.clone())]),
            network_roots: BTreeMap::new(),
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            folder_grants: None,
            disks: None,
        };
        runtime.save(policy, false).unwrap();

        // Root listing, lazy subfolder listing, and openable-folder guard
        let roots = runtime.list_authorized_roots();
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].alias, "workspace");
        assert!(roots[0].has_children);
        let subs = runtime
            .list_authorized_subfolders("workspace", None)
            .unwrap();
        let names: Vec<_> = subs.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, vec!["frontend", "secret"]);
        assert!(subs[0].has_children);
        assert!(
            runtime
                .validate_openable_folder(frontend.to_str().unwrap(), &[])
                .is_ok()
        );
        assert!(
            runtime
                .validate_openable_folder(outside.to_str().unwrap(), &[])
                .is_err()
        );

        // Create a subfolder-scoped token and verify pending secret lifecycle
        let issued = runtime
            .create_agent_token(
                AgentTokenDraft {
                    note: "前端专用".into(),
                    scopes: AgentTokenScopes {
                        search: true,
                        read: true,
                        write: false,
                        exec: false,
                        agent_tasks: false,
                    },
                    roots: Some(BTreeSet::from(["workspace/frontend".into()])),
                    agent_task_inbox_mode: Default::default(),
                    ..Default::default()
                },
                false,
                |_| {},
            )
            .unwrap();
        assert!(issued.token.has_pending_secret);
        assert_eq!(
            runtime
                .pending_agent_token_secret(&issued.token.id)
                .as_deref(),
            Some(issued.secret.as_str())
        );
        // Verify plaintext secret is NEVER persisted to disk
        let raw_store = std::fs::read_to_string(runtime.agent_tokens_path()).unwrap();
        assert!(!raw_store.contains(&issued.secret));

        // First real authentication clears the in-memory pending secret
        let bearer = format!("Bearer {}", issued.secret);
        let principal = runtime.authenticate_agent(Some(&bearer)).unwrap();
        assert!(
            runtime
                .pending_agent_token_secret(&issued.token.id)
                .is_none()
        );
        let views = runtime.agent_token_views(false);
        assert!(!views[0].has_pending_secret);

        // Subfolder scope enforces strict containment
        let scoped_roots = runtime
            .agent_roots_for(&principal, Operation::Read)
            .unwrap();
        assert!(scoped_roots.contains_key("workspace/frontend"));
        assert!(!scoped_roots.contains_key("workspace"));
        assert!(
            runtime
                .resolve_agent_file_for(
                    &principal,
                    Operation::Read,
                    "workspace/frontend",
                    "index.ts"
                )
                .is_ok()
        );
        assert!(
            runtime
                .resolve_agent_file_for(
                    &principal,
                    Operation::Read,
                    "workspace",
                    "frontend/index.ts"
                )
                .is_ok()
        );
        assert!(
            runtime
                .resolve_agent_file_for(&principal, Operation::Read, "workspace", "secret/key.txt")
                .is_err()
        );
        assert!(
            runtime
                .resolve_agent_file_for(
                    &principal,
                    Operation::Read,
                    "workspace",
                    "frontend/../secret/key.txt"
                )
                .is_err()
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(windows)]
    #[test]
    fn offline_network_root_does_not_block_startup_local_roots_or_allow_exec() {
        let base = std::env::temp_dir().join(format!("muse-unc-rt-{}", token::generate()));
        let home = base.join("profile");
        let local_dir = base.join("local-work");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&local_dir).unwrap();
        std::fs::write(local_dir.join("hello.txt"), b"ok").unwrap();

        let offline_unc = PathBuf::from(r"\\192.0.2.1\offline-share\ЗАЯВКИ В ПРОИЗВОДСТВО");
        let settings = AccessSettings {
            version: VERSION,
            policy: AccessPolicy {
                mode: ScopeMode::Folders,
                roots: BTreeMap::from([
                    ("local".into(), local_dir.clone()),
                    ("orders".into(), offline_unc),
                ]),
                network_roots: BTreeMap::new(),
                folder_grants: None,
                disks: None,
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
            },
            preserve_legacy_read_only: false,
            folder_network_aliases: BTreeSet::new(),
        };
        std::fs::write(
            home.join("file-access.json"),
            serde_json::to_vec_pretty(&settings).unwrap(),
        )
        .unwrap();

        let profile = RuntimeProfile {
            kind: crate::profile::ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let started = Instant::now();
        let (runtime, open_error) = AccessRuntime::open(&profile);
        assert!(
            open_error.is_none(),
            "unexpected open error: {open_error:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "startup must not block on offline SMB root"
        );

        // Local root remains fully usable while network root is isolated.
        assert!(
            runtime
                .resolve_agent_file(Operation::Read, "local", "hello.txt")
                .is_ok()
        );
        assert!(runtime.is_network_root_alias("orders"));
        assert!(!runtime.is_network_root_alias("local"));

        // Enumerating authorized roots for UI/token picker must stay non-blocking.
        let list_started = Instant::now();
        let listed = runtime.list_authorized_roots();
        assert!(list_started.elapsed() < Duration::from_secs(1));
        assert!(listed.iter().any(|n| n.alias == "orders"));
        assert!(listed.iter().any(|n| n.alias == "local"));

        // A token scoped only to the network root cannot execute commands.
        let network_only = runtime
            .create_agent_token(
                AgentTokenDraft {
                    note: "smb-only".into(),
                    scopes: super::agent_tokens::AgentTokenScopes {
                        search: true,
                        read: true,
                        write: true,
                        exec: true,
                        agent_tasks: false,
                    },
                    roots: Some(BTreeSet::from(["orders".into()])),
                    agent_task_inbox_mode: Default::default(),
                    ..Default::default()
                },
                true,
                |_| {},
            )
            .unwrap();
        assert!(!network_only.token.effective_exec);
        let net_principal = runtime
            .authenticate_agent(Some(&format!("Bearer {}", network_only.secret)))
            .unwrap();
        assert!(!runtime.principal_can_exec(&net_principal));

        // Submitting an exec job with a network-only token is disabled immediately.
        let exec = crate::core::exec_runtime::ExecRuntime::new(&home, true, runtime.clone());
        let exec_started = Instant::now();
        let make_exec_req = || crate::core::exec_policy::ExecRequest {
            root: "orders".into(),
            cwd: None,
            mode: crate::core::exec_policy::ExecMode::Direct,
            program: Some("git".into()),
            args: vec!["status".into()],
            command: None,
            timeout_sec: None,
            wait_ms: Some(0),
            wait_for_approval: false,
            unsandboxed: false,
            reason: None,
        };
        let guard = runtime.legacy_requests.read().unwrap();
        let net_only_submit = exec.submit(&net_principal, make_exec_req(), guard, "127.0.0.1");
        assert!(exec_started.elapsed() < Duration::from_secs(1));
        assert!(matches!(
            net_only_submit,
            Err(crate::core::exec_runtime::ExecSubmitError::Disabled)
        ));

        // A token that includes a local root still gets exec on local roots,
        // while targeting the network root is explicitly rejected with Forbidden.
        let mixed = runtime
            .create_agent_token(
                AgentTokenDraft {
                    note: "mixed".into(),
                    scopes: super::agent_tokens::AgentTokenScopes {
                        search: true,
                        read: true,
                        write: true,
                        exec: true,
                        agent_tasks: false,
                    },
                    roots: None,
                    agent_task_inbox_mode: Default::default(),
                    ..Default::default()
                },
                true,
                |_| {},
            )
            .unwrap();
        assert!(mixed.token.effective_exec);
        let mixed_principal = runtime
            .authenticate_agent(Some(&format!("Bearer {}", mixed.secret)))
            .unwrap();
        let mixed_started = Instant::now();
        let guard = runtime.legacy_requests.read().unwrap();
        let mixed_submit = exec.submit(&mixed_principal, make_exec_req(), guard, "127.0.0.1");
        assert!(mixed_started.elapsed() < Duration::from_secs(1));
        assert!(matches!(
            mixed_submit,
            Err(crate::core::exec_runtime::ExecSubmitError::Forbidden(
                "command execution is not supported on network folders"
            ))
        ));

        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(windows)]
    #[test]
    fn full_mode_with_offline_network_root_allows_disk_exec_and_reports_root_hints() {
        let base = std::env::temp_dir().join(format!("muse-full-unc-rt-{}", token::generate()));
        let home = base.join("profile");
        std::fs::create_dir_all(&home).unwrap();

        let offline_unc = PathBuf::from(r"\\192.0.2.1\offline-share\Orders");
        let settings = AccessSettings {
            version: VERSION,
            policy: AccessPolicy {
                mode: ScopeMode::Full,
                roots: BTreeMap::new(),
                network_roots: BTreeMap::from([("orders".into(), offline_unc)]),
                folder_grants: None,
                disks: None,
                search: GrantScope::AllLocal,
                read: GrantScope::AllLocal,
                write: GrantScope::AllLocal,
            },
            preserve_legacy_read_only: false,
            folder_network_aliases: BTreeSet::new(),
        };
        std::fs::write(
            home.join("file-access.json"),
            serde_json::to_vec_pretty(&settings).unwrap(),
        )
        .unwrap();

        let profile = RuntimeProfile {
            kind: crate::profile::ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let (runtime, open_error) = AccessRuntime::open(&profile);
        assert!(
            open_error.is_none(),
            "unexpected open error: {open_error:?}"
        );
        assert!(runtime.is_network_root_alias("orders"));

        let issued = runtime
            .create_agent_token(
                AgentTokenDraft {
                    note: "full+smb".into(),
                    scopes: super::agent_tokens::AgentTokenScopes {
                        search: true,
                        read: true,
                        write: true,
                        exec: true,
                        agent_tasks: false,
                    },
                    roots: None,
                    agent_task_inbox_mode: Default::default(),
                    ..Default::default()
                },
                true,
                |_| {},
            )
            .unwrap();
        let principal = runtime
            .authenticate_agent(Some(&format!("Bearer {}", issued.secret)))
            .unwrap();
        let (drive_roots, network_roots) = runtime.agent_root_hints_for(&principal);
        assert!(
            !drive_roots.is_empty(),
            "expected at least one local drive root"
        );
        assert_eq!(network_roots, vec!["orders".to_owned()]);

        // Executing directly on a drive root returns the actionable subfolder guidance.
        let exec = crate::core::exec_runtime::ExecRuntime::new(&home, true, runtime.clone());
        let first_drive = drive_roots[0].clone();
        let guard = runtime.legacy_requests.read().unwrap();
        let drive_submit = exec.submit(
            &principal,
            crate::core::exec_policy::ExecRequest {
                root: first_drive,
                cwd: None,
                mode: crate::core::exec_policy::ExecMode::Direct,
                program: Some("git".into()),
                args: vec!["status".into()],
                command: None,
                timeout_sec: None,
                wait_ms: Some(0),
                wait_for_approval: false,
                unsandboxed: false,
                reason: None,
            },
            guard,
            "127.0.0.1",
        );
        assert!(matches!(
            drive_submit,
            Err(crate::core::exec_runtime::ExecSubmitError::Forbidden(msg))
                if msg.contains("GET /agent/v1/locations/desktop")
        ));

        // Executing on the attached network root is rejected with Forbidden.
        let guard = runtime.legacy_requests.read().unwrap();
        let net_submit = exec.submit(
            &principal,
            crate::core::exec_policy::ExecRequest {
                root: "orders".into(),
                cwd: None,
                mode: crate::core::exec_policy::ExecMode::Direct,
                program: Some("git".into()),
                args: vec!["status".into()],
                command: None,
                timeout_sec: None,
                wait_ms: Some(0),
                wait_for_approval: false,
                unsandboxed: false,
                reason: None,
            },
            guard,
            "127.0.0.1",
        );
        assert!(matches!(
            net_submit,
            Err(crate::core::exec_runtime::ExecSubmitError::Forbidden(
                "command execution is not supported on network folders"
            ))
        ));

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn open_isolates_stale_root_with_warning_instead_of_blocking_startup() {
        let base = std::env::temp_dir().join(format!("muse-stale-rt-{}", token::generate()));
        let home = base.join("profile");
        let valid_dir = base.join("valid-work");
        let missing_dir = base.join("deleted-work");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&valid_dir).unwrap();
        std::fs::write(valid_dir.join("ok.txt"), b"ok").unwrap();

        let settings = AccessSettings {
            version: VERSION,
            policy: AccessPolicy {
                mode: ScopeMode::Folders,
                roots: BTreeMap::from([
                    ("valid".into(), valid_dir.clone()),
                    ("deleted".into(), missing_dir),
                ]),
                network_roots: BTreeMap::new(),
                folder_grants: None,
                disks: None,
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
            },
            preserve_legacy_read_only: false,
            folder_network_aliases: BTreeSet::new(),
        };
        std::fs::write(
            home.join("file-access.json"),
            serde_json::to_vec_pretty(&settings).unwrap(),
        )
        .unwrap();

        let profile = RuntimeProfile {
            kind: crate::profile::ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let (runtime, open_error) = AccessRuntime::open(&profile);
        assert!(
            open_error.is_none(),
            "stale root must not block startup: {open_error:?}"
        );
        assert_eq!(runtime.load_warnings_snapshot().len(), 1);
        assert!(
            runtime
                .resolve_agent_file(Operation::Read, "valid", "ok.txt")
                .is_ok()
        );
        assert!(
            runtime
                .resolve_agent_file(Operation::Read, "deleted", "ok.txt")
                .is_err()
        );

        // Saving a clean policy clears load warnings.
        let clean = runtime.policy().unwrap();
        runtime.save(clean, false).unwrap();
        assert!(runtime.load_warnings_snapshot().is_empty());

        let _ = std::fs::remove_dir_all(base);
    }

    #[tokio::test]
    async fn subfolder_scoped_search_hides_sibling_files_and_unauthorized_mx_cursor_stays_forbidden()
     {
        let base =
            std::env::temp_dir().join(format!("muse-link-subscope-search-{}", token::generate()));
        let _ = std::fs::remove_dir_all(&base);
        let root_dir = base.join("root");
        let allowed_sub = root_dir.join("allowed");
        let secret_sub = root_dir.join("secret");
        let home = base.join("home");
        std::fs::create_dir_all(&allowed_sub).unwrap();
        std::fs::create_dir_all(&secret_sub).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(allowed_sub.join("ok.txt"), "hello").unwrap();
        std::fs::write(secret_sub.join("hidden.txt"), "secret").unwrap();
        std::fs::write(root_dir.join("top.txt"), "top").unwrap();

        let profile = RuntimeProfile {
            kind: crate::profile::ProfileKind::Development,
            onboarding_qa: true,
            home: home.clone(),
        };
        profile.initialize_development().unwrap();
        let (runtime, open_error) = AccessRuntime::open(&profile);
        assert!(open_error.is_none());
        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: BTreeMap::from([("work".into(), root_dir.clone())]),
            network_roots: BTreeMap::new(),
            folder_grants: None,
            disks: None,
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Off,
        };
        runtime.save(policy, false).unwrap();

        let scoped = runtime
            .create_agent_token(
                AgentTokenDraft {
                    note: "sub-only".into(),
                    scopes: AgentTokenScopes {
                        search: true,
                        read: true,
                        write: false,
                        exec: false,
                        agent_tasks: false,
                    },
                    roots: Some(BTreeSet::from(["work/allowed".into()])),
                    agent_task_inbox_mode: Default::default(),
                    ..Default::default()
                },
                false,
                |_| {},
            )
            .unwrap();
        let no_search = runtime
            .create_agent_token(
                AgentTokenDraft {
                    note: "read-only".into(),
                    scopes: AgentTokenScopes {
                        search: false,
                        read: true,
                        write: false,
                        exec: false,
                        agent_tasks: false,
                    },
                    roots: None,
                    agent_task_inbox_mode: Default::default(),
                    ..Default::default()
                },
                false,
                |_| {},
            )
            .unwrap();

        let auth_scoped = format!("Bearer {}", scoped.secret);
        let res = runtime
            .clone()
            .search_agent(
                &auth_scoped,
                SearchRequest {
                    extensions: vec!["txt".into()],
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(
            res.hits.iter().map(|h| h.path.as_str()).collect::<Vec<_>>(),
            vec!["allowed/ok.txt"]
        );

        // Unauthorized caller passing a mixed cursor must still receive 403 Forbidden (not 409)
        let auth_no_search = format!("Bearer {}", no_search.secret);
        let err = runtime
            .search_agent(
                &auth_no_search,
                SearchRequest {
                    cursor: Some("mx-fake-cursor".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AgentSearchError::Forbidden));

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn resolve_agent_file_for_rejects_oversized_relative_path_for_scoped_token() {
        let base =
            std::env::temp_dir().join(format!("muse-link-oversized-rel-{}", token::generate()));
        let _ = std::fs::remove_dir_all(&base);
        let root_dir = base.join("root");
        let sub_dir = root_dir.join("sub");
        let home = base.join("home");
        std::fs::create_dir_all(&sub_dir).unwrap();
        std::fs::create_dir_all(&home).unwrap();

        let profile = RuntimeProfile {
            kind: crate::profile::ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let (runtime, open_error) = AccessRuntime::open(&profile);
        assert!(open_error.is_none());
        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: BTreeMap::from([("work".into(), root_dir.clone())]),
            network_roots: BTreeMap::new(),
            folder_grants: None,
            disks: None,
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Off,
        };
        runtime.save(policy, false).unwrap();

        let created = runtime
            .create_agent_token(
                AgentTokenDraft {
                    note: "scoped".into(),
                    scopes: super::agent_tokens::AgentTokenScopes {
                        search: true,
                        read: true,
                        write: false,
                        exec: false,
                        agent_tasks: false,
                    },
                    roots: Some(std::collections::BTreeSet::from(["work/sub".into()])),
                    agent_task_inbox_mode: Default::default(),
                    ..Default::default()
                },
                false,
                |_| {},
            )
            .unwrap();
        let principal = runtime.principal_by_id(&created.token.id).unwrap();

        let oversized = format!(
            "sub/{}",
            "a".repeat(super::super::path_guard::MAX_RELATIVE_PATH_BYTES + 1)
        );
        assert_eq!(
            runtime
                .resolve_agent_file_for(&principal, Operation::Read, "work", &oversized)
                .err(),
            Some(super::super::path_guard::ERR_INVALID)
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[tokio::test]
    async fn search_backend_switching_external_filtering_fallback_and_write_protection() {
        use crate::profile::{ExternalSearchConfig, SearchBackendMode, SearchBackendSettings};

        let base =
            std::env::temp_dir().join(format!("muse-link-ext-backend-{}", token::generate()));
        let _ = std::fs::remove_dir_all(&base);
        let allowed_root = base.join("allowed");
        let sub_a = allowed_root.join("sub_a");
        let sub_b = allowed_root.join("sub_b");
        let outside = base.join("outside");
        let home = base.join("home");
        std::fs::create_dir_all(&sub_a).unwrap();
        std::fs::create_dir_all(&sub_b).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(&home).unwrap();

        let hit_a = sub_a.join("target-a.txt");
        let hit_b = sub_b.join("target-b.txt");
        let hit_outside = outside.join("target-secret.txt");
        let editable = allowed_root.join("editable.txt");
        std::fs::write(&hit_a, "a").unwrap();
        std::fs::write(&hit_b, "b").unwrap();
        std::fs::write(&hit_outside, "secret").unwrap();
        std::fs::write(&editable, "ok").unwrap();

        let profile = RuntimeProfile {
            kind: crate::profile::ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let (runtime, open_error) = AccessRuntime::open(&profile);
        assert!(open_error.is_none());

        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: BTreeMap::from([("work".into(), allowed_root.clone())]),
            network_roots: BTreeMap::new(),
            folder_grants: None,
            disks: None,
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
        };
        runtime.save(policy, false).unwrap();

        let full_token = runtime.issue_agent_token(|_| {}).unwrap();
        let full_auth = format!("Bearer {full_token}");
        let scoped = runtime
            .create_agent_token(
                AgentTokenDraft {
                    note: "sub-a".into(),
                    scopes: super::agent_tokens::AgentTokenScopes {
                        search: true,
                        read: true,
                        write: true,
                        exec: false,
                        agent_tasks: false,
                    },
                    roots: Some(std::collections::BTreeSet::from(["work/sub_a".into()])),
                    agent_task_inbox_mode: super::agent_tokens::AgentTaskInboxMode::StrictApproval,
                    ..Default::default()
                },
                false,
                |_| {},
            )
            .unwrap();
        let scoped_auth = format!("Bearer {}", scoped.secret);

        // 1) BuiltIn mode forces built_in backend and hides NTFS service hint.
        runtime
            .apply_search_backend(
                SearchBackendSettings {
                    mode: SearchBackendMode::BuiltIn,
                    external: ExternalSearchConfig::default(),
                },
                true,
            )
            .unwrap();
        assert_eq!(runtime.ntfs_search_service(), None);
        let built_in_res = runtime
            .clone()
            .search_agent(
                &full_auth,
                SearchRequest {
                    name: "target".into(),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(built_in_res.backend, "built_in");

        // 2) ExternalCommand script placed inside the writable authorized root:
        // returns both authorized and unauthorized paths, and must become dynamically write-protected.
        #[cfg(windows)]
        let (ext_cfg, script_rel) = {
            let response_file = base.join("adapter-response.json");
            let response_json = serde_json::json!({
                "paths": [hit_a, hit_b, hit_outside],
                "complete": true
            });
            std::fs::write(&response_file, response_json.to_string()).unwrap();

            let script = allowed_root.join("adapter.cmd");
            let body = format!("@echo off\r\ntype \"{}\"\r\n", response_file.display());
            std::fs::write(&script, body).unwrap();
            let cmd = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                .join("System32")
                .join("cmd.exe");
            (
                ExternalSearchConfig {
                    executable: cmd.to_string_lossy().into_owned(),
                    args: vec![
                        "/d".into(),
                        "/c".into(),
                        script.to_string_lossy().into_owned(),
                    ],
                    fallback_to_built_in: true,
                },
                "adapter.cmd",
            )
        };
        #[cfg(unix)]
        let (ext_cfg, script_rel) = {
            use std::os::unix::fs::PermissionsExt;
            let script = allowed_root.join("adapter.sh");
            let body = format!(
                "#!/bin/sh\ncat >/dev/null\nprintf '{{\"paths\":[\"%s\",\"%s\",\"%s\"],\"complete\":true}}\\n' '{}' '{}' '{}'\n",
                hit_a.to_string_lossy().replace('\'', "'\\''"),
                hit_b.to_string_lossy().replace('\'', "'\\''"),
                hit_outside.to_string_lossy().replace('\'', "'\\''"),
            );
            std::fs::write(&script, body).unwrap();
            let mut perms = std::fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script, perms).unwrap();
            (
                ExternalSearchConfig {
                    executable: script.to_string_lossy().into_owned(),
                    args: vec![],
                    fallback_to_built_in: true,
                },
                "adapter.sh",
            )
        };

        // Test helper reports raw vs authorized counts accurately.
        let test_res = runtime.test_external_search(&ext_cfg, Some("target"));
        assert!(test_res.ok, "external test failed: {:?}", test_res.error);
        assert_eq!(test_res.raw_count, 3);
        assert_eq!(test_res.matched_count, 2);

        runtime
            .apply_search_backend(
                SearchBackendSettings {
                    mode: SearchBackendMode::ExternalCommand,
                    external: ext_cfg.clone(),
                },
                true,
            )
            .unwrap();

        // External search returns backend="external" and strips outside paths.
        let ext_res = runtime
            .clone()
            .search_agent(
                &full_auth,
                SearchRequest {
                    name: "target".into(),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(ext_res.backend, "external");
        let paths: Vec<&str> = ext_res.hits.iter().map(|h| h.path.as_str()).collect();
        assert!(paths.contains(&"sub_a/target-a.txt"));
        assert!(paths.contains(&"sub_b/target-b.txt"));
        assert!(!paths.iter().any(|p| p.contains("secret")));

        // Cursor pagination & refresh bypass on external backend, plus slash/trailing-space query trimming.
        let paged_one = runtime
            .clone()
            .search_agent(
                &full_auth,
                SearchRequest {
                    name: "  TARGET ".into(),
                    limit: Some(1),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(paged_one.hits.len(), 1);
        let cursor = paged_one
            .next_cursor
            .expect("expected external pagination cursor");
        let paged_two = runtime
            .clone()
            .search_agent(
                &full_auth,
                SearchRequest {
                    name: "target".into(),
                    limit: Some(1),
                    cursor: Some(cursor.clone()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(paged_two.hits.len(), 1);
        assert_ne!(paged_two.hits[0].path, paged_one.hits[0].path);
        // Replaying single-use cursor must fail closed with CursorExpired.
        let replay = runtime
            .clone()
            .search_agent(
                &full_auth,
                SearchRequest {
                    name: "target".into(),
                    limit: Some(1),
                    cursor: Some(cursor),
                    ..Default::default()
                },
            )
            .await;
        assert!(matches!(
            replay,
            Err(AgentSearchError::Search(SearchError::CursorExpired))
        ));

        // Subfolder-scoped token still isolates sibling folders on external backend.
        let scoped_res = runtime
            .clone()
            .search_agent(
                &scoped_auth,
                SearchRequest {
                    name: "target".into(),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(scoped_res.backend, "external");
        assert_eq!(scoped_res.hits.len(), 1);
        assert_eq!(scoped_res.hits[0].path, "sub_a/target-a.txt");

        // Dynamic write protection blocks Muse from tampering with the external search script,
        // while ordinary files in the same authorized folder remain writable.
        assert_eq!(
            runtime
                .resolve_agent_file(Operation::Write, "work", script_rel)
                .err(),
            Some(crate::core::access::ERR_PROTECTED)
        );
        assert!(
            runtime
                .resolve_agent_file(Operation::Write, "work", "editable.txt")
                .is_ok()
        );

        // 3) Failing external command falls back to built_in when enabled, or returns ExternalUnavailable when disabled.
        #[cfg(windows)]
        let failing_cfg = {
            let script = allowed_root.join("fail.cmd");
            std::fs::write(&script, "@echo off\r\nexit /b 9\r\n").unwrap();
            let cmd = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                .join("System32")
                .join("cmd.exe");
            ExternalSearchConfig {
                executable: cmd.to_string_lossy().into_owned(),
                args: vec![
                    "/d".into(),
                    "/c".into(),
                    script.to_string_lossy().into_owned(),
                ],
                fallback_to_built_in: true,
            }
        };
        #[cfg(unix)]
        let failing_cfg = {
            use std::os::unix::fs::PermissionsExt;
            let script = allowed_root.join("fail.sh");
            std::fs::write(&script, "#!/bin/sh\nexit 9\n").unwrap();
            let mut perms = std::fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script, perms).unwrap();
            ExternalSearchConfig {
                executable: script.to_string_lossy().into_owned(),
                args: vec![],
                fallback_to_built_in: true,
            }
        };

        runtime
            .apply_search_backend(
                SearchBackendSettings {
                    mode: SearchBackendMode::ExternalCommand,
                    external: failing_cfg.clone(),
                },
                true,
            )
            .unwrap();
        let fallback_res = runtime
            .clone()
            .search_agent(
                &full_auth,
                SearchRequest {
                    name: "target".into(),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(fallback_res.backend, "built_in");

        let mut no_fallback = failing_cfg;
        no_fallback.fallback_to_built_in = false;
        runtime
            .apply_search_backend(
                SearchBackendSettings {
                    mode: SearchBackendMode::ExternalCommand,
                    external: no_fallback,
                },
                true,
            )
            .unwrap();
        let err = runtime
            .clone()
            .search_agent(
                &full_auth,
                SearchRequest {
                    name: "target".into(),
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            AgentSearchError::Search(SearchError::ExternalUnavailable)
        ));

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn local_handoff_source_honors_folder_read_grants_and_blocks_outside_paths() {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("qa-handoff-{}", token::generate()));
        let _ = std::fs::remove_dir_all(&base);
        let readable_root = base.join("readable");
        let write_only_root = base.join("write-only");
        let outside_root = base.join("outside");
        let home = base.join("home");
        std::fs::create_dir_all(&readable_root).unwrap();
        std::fs::create_dir_all(&write_only_root).unwrap();
        std::fs::create_dir_all(&outside_root).unwrap();
        std::fs::create_dir_all(&home).unwrap();

        let allowed_png = readable_root.join("shot.png");
        let write_only_png = write_only_root.join("no-read.png");
        let outside_png = outside_root.join("secret.png");
        let home_secret = home.join("protected-secret.txt");
        std::fs::write(&allowed_png, b"\x89PNG\r\n\x1a\n").unwrap();
        std::fs::write(&write_only_png, b"\x89PNG\r\n\x1a\n").unwrap();
        std::fs::write(&outside_png, b"\x89PNG\r\n\x1a\n").unwrap();
        std::fs::write(&home_secret, b"secret").unwrap();

        let temp_root = base.join("qa-temp");
        std::fs::create_dir_all(&temp_root).unwrap();
        let temp_png = temp_root.join(format!("muselink-handoff-qa-{}.png", token::generate()));
        std::fs::write(&temp_png, b"\x89PNG\r\n\x1a\n").unwrap();

        let profile = RuntimeProfile {
            kind: crate::profile::ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let (runtime, open_error) = AccessRuntime::open(&profile);
        assert!(open_error.is_none());

        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: BTreeMap::from([
                ("readable".into(), readable_root.clone()),
                ("write_only".into(), write_only_root.clone()),
            ]),
            network_roots: BTreeMap::new(),
            folder_grants: Some(BTreeMap::from([
                (
                    "readable".into(),
                    crate::core::access::FolderGrant {
                        search: true,
                        read: true,
                        write: false,
                    },
                ),
                (
                    "write_only".into(),
                    crate::core::access::FolderGrant {
                        search: false,
                        read: false,
                        write: true,
                    },
                ),
            ])),
            disks: None,
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
        };
        runtime.save(policy, false).unwrap();

        // 1) File inside an authorized readable folder succeeds.
        let resolved_allowed = runtime
            .resolve_local_handoff_source_with_temp_dir(&allowed_png.to_string_lossy(), &temp_root)
            .expect("readable authorized folder file should be allowed");
        assert!(resolved_allowed.reject_reparse);

        // 2) File inside a folder without read grant is rejected.
        assert_eq!(
            runtime
                .resolve_local_handoff_source_with_temp_dir(
                    &write_only_png.to_string_lossy(),
                    &temp_root
                )
                .err(),
            Some(ERR_NOT_AUTHORIZED)
        );

        // 3) File outside authorized folders is rejected.
        assert_eq!(
            runtime
                .resolve_local_handoff_source_with_temp_dir(
                    &outside_png.to_string_lossy(),
                    &temp_root
                )
                .err(),
            Some(ERR_NOT_AUTHORIZED)
        );

        // 4) File inside isolated temp_dir succeeds.
        let resolved_temp = runtime
            .resolve_local_handoff_source_with_temp_dir(&temp_png.to_string_lossy(), &temp_root)
            .expect("system temp dir file should be allowed");
        assert!(resolved_temp.reject_reparse);

        // 5) Protected app data path is rejected with ERR_PROTECTED.
        assert_eq!(
            runtime
                .resolve_local_handoff_source_with_temp_dir(
                    &home_secret.to_string_lossy(),
                    &temp_root
                )
                .err(),
            Some(crate::core::access::ERR_PROTECTED)
        );

        // 6) Managed worktree file and task handoff dir file under home are allowed,
        // while worktree .git metadata and task record.json remain protected.
        let wt_png = home.join("worktrees").join("tsk_demo").join("preview.png");
        let wt_git = home
            .join("worktrees")
            .join("tsk_demo")
            .join(".git")
            .join("config");
        let handoff_md = home
            .join("agent-tasks")
            .join("tasks")
            .join("tsk_demo")
            .join("handoff")
            .join("qa-notes.md");
        let record_json = home
            .join("agent-tasks")
            .join("tasks")
            .join("tsk_demo")
            .join("record.json");
        std::fs::create_dir_all(wt_png.parent().unwrap()).unwrap();
        std::fs::create_dir_all(wt_git.parent().unwrap()).unwrap();
        std::fs::create_dir_all(handoff_md.parent().unwrap()).unwrap();
        std::fs::write(&wt_png, b"\x89PNG\r\n\x1a\n").unwrap();
        std::fs::write(&wt_git, b"[core]\n").unwrap();
        std::fs::write(&handoff_md, b"# ok\n").unwrap();
        std::fs::write(&record_json, b"{}").unwrap();

        assert!(
            runtime
                .resolve_local_handoff_source_with_temp_dir(&wt_png.to_string_lossy(), &temp_root)
                .is_ok()
        );
        assert!(
            runtime
                .resolve_local_handoff_source_with_temp_dir(
                    &handoff_md.to_string_lossy(),
                    &temp_root
                )
                .is_ok()
        );
        assert_eq!(
            runtime
                .resolve_local_handoff_source_with_temp_dir(&wt_git.to_string_lossy(), &temp_root)
                .err(),
            Some(crate::core::access::ERR_PROTECTED)
        );
        assert_eq!(
            runtime
                .resolve_local_handoff_source_with_temp_dir(
                    &record_json.to_string_lossy(),
                    &temp_root
                )
                .err(),
            Some(crate::core::access::ERR_PROTECTED)
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn saved_disk_share_survives_shadow_without_authorizing_local_files() {
        let fixture = Fixture::new();
        let dir = std::fs::canonicalize(&fixture.0.home).unwrap();
        let profile = RuntimeProfile {
            kind: ProfileKind::Production,
            home: dir.join("config"),
            onboarding_qa: false,
        };
        std::fs::create_dir(&profile.home).unwrap();
        let mount = dir.join("share");
        let policy = AccessPolicy {
            mode: ScopeMode::Full,
            network_roots: BTreeMap::from([("nas".into(), mount.clone())]),
            search: GrantScope::AllLocal,
            read: GrantScope::AllLocal,
            write: GrantScope::AllLocal,
            ..Default::default()
        };
        let open = || {
            let (access, error) = AccessRuntime::open(&profile);
            assert_eq!(error, None);
            access
        };
        // Seed the saved policy as if the volume had just been ejected.
        open().save(policy.clone(), false).unwrap();
        let offline = open();
        assert!(offline.is_network_root_alias("nas"));
        std::fs::create_dir(&mount).unwrap();
        let decoy = mount.join("decoy.txt");
        std::fs::write(&decoy, b"local").unwrap();
        assert!(offline.validate(&policy).is_err(), "new local share");
        let mut changed = policy.clone();
        changed.roots.insert("other".into(), dir.join("files"));
        offline
            .validate_with_saved(&changed, Some(&policy))
            .unwrap();
        let shadow = open();
        assert!(shadow.load_warnings_snapshot().is_empty());
        assert_eq!(shadow.policy(), Some(policy.clone()));
        shadow.validate_with_saved(&changed, Some(&policy)).unwrap();
        shadow.save(changed.clone(), false).unwrap();
        let reloaded = open();
        assert_eq!(reloaded.policy(), Some(changed));
        assert_eq!(reloaded.network_root_aliases(), vec!["nas"]);
        let switched = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: BTreeMap::from([("renamed".into(), mount.clone())]),
            read: GrantScope::Folders,
            ..Default::default()
        };
        for access in [&offline, &shadow, &reloaded] {
            for op in [Operation::Read, Operation::Write, Operation::Search] {
                assert_eq!(
                    access.resolve_agent_file(op, "nas", "decoy.txt").err(),
                    Some(ERR_NOT_AUTHORIZED)
                );
            }
            assert_eq!(
                access
                    .resolve_local_handoff_source(&decoy.to_string_lossy())
                    .err(),
                Some(ERR_NOT_AUTHORIZED)
            );
        }
        reloaded
            .validate_with_saved(&switched, reloaded.policy().as_ref())
            .unwrap();
        reloaded.save(switched, false).unwrap();
        assert!(open().is_network_root_alias("renamed"));
    }

    #[test]
    fn offline_known_network_folder_alias_is_preserved_across_reload() {
        let base = std::env::temp_dir().join(format!(
            "muse-offline-net-folder-{}",
            crate::core::token::generate()
        ));
        let home = base.join("home");
        let local_root = base.join("local");
        let offline_nas = base.join("missing-nas-share");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&local_root).unwrap();

        let settings = AccessSettings {
            version: VERSION,
            policy: AccessPolicy {
                mode: ScopeMode::Folders,
                roots: BTreeMap::from([
                    ("local".into(), local_root.clone()),
                    ("nas".into(), offline_nas.clone()),
                ]),
                network_roots: BTreeMap::new(),
                folder_grants: Some(BTreeMap::from([
                    (
                        "local".into(),
                        crate::core::access::FolderGrant {
                            search: true,
                            read: true,
                            write: true,
                        },
                    ),
                    (
                        "nas".into(),
                        crate::core::access::FolderGrant {
                            search: true,
                            read: true,
                            write: false,
                        },
                    ),
                ])),
                disks: None,
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
            },
            preserve_legacy_read_only: false,
            folder_network_aliases: BTreeSet::from(["nas".to_owned()]),
        };
        let settings_path = home.join("file-access.json");
        std::fs::write(
            &settings_path,
            serde_json::to_vec_pretty(&settings).unwrap(),
        )
        .unwrap();

        let profile = RuntimeProfile {
            kind: crate::profile::ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let (runtime, open_error) = AccessRuntime::open(&profile);
        assert!(
            open_error.is_none(),
            "unexpected open error: {open_error:?}"
        );
        let loaded = runtime.policy().expect("policy should load");
        assert!(
            loaded.roots.contains_key("nas"),
            "offline known network folder alias should be preserved across reload"
        );
        assert!(
            loaded
                .folder_grants
                .as_ref()
                .is_some_and(|g| g.contains_key("nas"))
        );
        assert!(runtime.is_network_root_alias("nas"));
        assert!(runtime.network_root_aliases().contains(&"nas".to_owned()));

        // Saving unrelated changes while the network folder is still offline must also succeed.
        runtime
            .validate_with_saved(&loaded, Some(&loaded))
            .expect("saving while known network folder is offline should succeed");

        // Now place an ordinary local directory at the exact same path to simulate an
        // unmounted NAS mountpoint replaced by a same-name local folder.
        std::fs::create_dir_all(&offline_nas).unwrap();
        let decoy_file = offline_nas.join("secret.txt");
        std::fs::write(&decoy_file, b"local decoy").unwrap();

        // Reloading and saving an unrelated local folder MUST keep the network-origin binding
        // and refuse to downgrade `nas` into an accessible/executable local folder.
        let (reloaded, open_error2) = AccessRuntime::open(&profile);
        assert!(
            open_error2.is_none(),
            "unexpected open error on decoy local dir: {open_error2:?}"
        );
        let mut policy_with_extra = reloaded.policy().expect("policy should reload");
        assert!(policy_with_extra.roots.contains_key("nas"));
        assert!(reloaded.is_network_root_alias("nas"));
        assert!(reloaded.network_root_aliases().contains(&"nas".to_owned()));

        let extra_local = base.join("extra-local");
        std::fs::create_dir_all(&extra_local).unwrap();
        policy_with_extra
            .roots
            .insert("extra".into(), extra_local.clone());
        policy_with_extra.folder_grants.as_mut().unwrap().insert(
            "extra".into(),
            crate::core::access::FolderGrant {
                search: true,
                read: true,
                write: true,
            },
        );
        // Make nas read+write in grants to prove exec is STILL blocked by network-origin binding.
        policy_with_extra.folder_grants.as_mut().unwrap().insert(
            "nas".into(),
            crate::core::access::FolderGrant {
                search: true,
                read: true,
                write: true,
            },
        );
        reloaded
            .validate_with_saved(&policy_with_extra, Some(&loaded))
            .expect(
                "saving unrelated folder while known network path is shadowed must preserve it",
            );
        reloaded.save(policy_with_extra, false).unwrap();

        // Reopen one more time after save to confirm disk persistence of `folder_network_aliases`.
        let (final_rt, open_error3) = AccessRuntime::open(&profile);
        assert!(
            open_error3.is_none(),
            "unexpected open error: {open_error3:?}"
        );
        assert!(final_rt.is_network_root_alias("nas"));
        assert!(!final_rt.local_search_roots().contains_key("nas"));
        assert!(final_rt.network_root_aliases().contains(&"nas".to_owned()));

        let issued = final_rt
            .create_agent_token(
                AgentTokenDraft {
                    note: "nas-only".into(),
                    scopes: super::agent_tokens::AgentTokenScopes {
                        search: true,
                        read: true,
                        write: true,
                        exec: true,
                        agent_tasks: false,
                    },
                    roots: Some(BTreeSet::from(["nas".into()])),
                    agent_task_inbox_mode: Default::default(),
                    ..Default::default()
                },
                true,
                |_| {},
            )
            .unwrap();
        assert!(!issued.token.effective_exec);
        assert!(!issued.token.has_effective_grant);
        let auth_header = format!("Bearer {}", issued.secret);
        let nas_principal = final_rt
            .authenticate_agent_readonly(Some(&auth_header))
            .expect("token should authenticate");
        assert!(
            !final_rt.principal_can_exec(&nas_principal),
            "impersonating local directory at a known network path must NEVER grant exec"
        );
        assert_eq!(
            final_rt
                .resolve_agent_file(Operation::Read, "nas", "secret.txt")
                .err(),
            Some(ERR_NOT_AUTHORIZED)
        );
        assert_eq!(
            final_rt
                .resolve_agent_file(Operation::Write, "nas", "secret.txt")
                .err(),
            Some(ERR_NOT_AUTHORIZED)
        );
        let isolated_temp = base.join("isolated-temp");
        std::fs::create_dir_all(&isolated_temp).unwrap();
        assert_eq!(
            final_rt
                .resolve_local_handoff_source_with_temp_dir(
                    &decoy_file.to_string_lossy(),
                    &isolated_temp
                )
                .err(),
            Some(ERR_NOT_AUTHORIZED)
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn dynamic_write_protection_keeps_search_and_cli_paths_independent() {
        let base = std::env::temp_dir().join(format!(
            "muse-dynamic-wp-{}",
            crate::core::token::generate()
        ));
        let home = base.join("home");
        let tools_dir = base.join("tools");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&tools_dir).unwrap();

        let search_bin = tools_dir.join(if cfg!(windows) { "arke.cmd" } else { "arke.sh" });
        let cli_bin = tools_dir.join(if cfg!(windows) {
            "codex.cmd"
        } else {
            "codex.sh"
        });
        std::fs::write(&search_bin, "echo ok").unwrap();
        std::fs::write(&cli_bin, "echo ok").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for p in [&search_bin, &cli_bin] {
                let mut perms = std::fs::metadata(p).unwrap().permissions();
                perms.set_mode(0o755);
                std::fs::set_permissions(p, perms).unwrap();
            }
        }

        let profile = RuntimeProfile {
            kind: ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        };
        let (runtime, _) = AccessRuntime::open(&profile);

        runtime.apply_cli_write_protection(vec![cli_bin.clone()]);
        assert!(runtime.is_write_protected_path(&cli_bin));

        // Applying search backend must NOT wipe CLI write protection.
        let search_cfg = crate::profile::SearchBackendSettings {
            mode: crate::profile::SearchBackendMode::ExternalCommand,
            external: crate::profile::ExternalSearchConfig {
                executable: search_bin.to_string_lossy().into_owned(),
                args: vec![],
                fallback_to_built_in: true,
            },
        };
        runtime.apply_search_backend(search_cfg, true).unwrap();
        assert!(runtime.is_write_protected_path(&cli_bin));
        assert!(runtime.is_write_protected_path(&search_bin));

        // Switching search backend back to BuiltIn must keep CLI write protection intact.
        runtime
            .apply_search_backend(
                crate::profile::SearchBackendSettings {
                    mode: crate::profile::SearchBackendMode::BuiltIn,
                    ..Default::default()
                },
                false,
            )
            .unwrap();
        assert!(runtime.is_write_protected_path(&cli_bin));
        assert!(!runtime.is_write_protected_path(&search_bin));

        // Clearing CLI write protection removes only CLI paths.
        runtime.apply_cli_write_protection(Vec::new());
        assert!(!runtime.is_write_protected_path(&cli_bin));

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn macos_nonblocking_mount_matcher_picks_deepest_mount_and_fails_closed() {
        const MNT_LOCAL: u32 = 0x1000;
        let mounts = vec![
            (PathBuf::from("/"), "apfs".to_owned(), MNT_LOCAL),
            (PathBuf::from("/Volumes/NAS"), "smbfs".to_owned(), 0),
            (
                PathBuf::from("/Volumes/NAS/LocalOverlay"),
                "apfs".to_owned(),
                MNT_LOCAL,
            ),
            (
                PathBuf::from("/private/tmp/webdav-qa"),
                "webdav".to_owned(),
                0,
            ),
        ];

        assert!(path_is_on_network_mount(Path::new("/Volumes/NAS"), &mounts));
        assert!(path_is_on_network_mount(
            Path::new("/Volumes/NAS/Design/specs"),
            &mounts
        ));
        assert!(path_is_on_network_mount(
            Path::new("/private/tmp/webdav-qa/sub"),
            &mounts
        ));
        // Prefix collision must NOT match `/Volumes/NAS`.
        assert!(!path_is_on_network_mount(
            Path::new("/Volumes/NAS2/Design"),
            &mounts
        ));
        // Unmounted share falling back to `/` local APFS fails closed.
        assert!(!path_is_on_network_mount(
            Path::new("/Volumes/OfflineShare/Design"),
            &mounts
        ));
        // Deepest nested local mount overrides outer network mount.
        assert!(!path_is_on_network_mount(
            Path::new("/Volumes/NAS/LocalOverlay/file.txt"),
            &mounts
        ));
        // Empty mount table fails closed.
        assert!(!path_is_on_network_mount(Path::new("/Volumes/NAS"), &[]));
    }
}
