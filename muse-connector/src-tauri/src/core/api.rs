//! file-api —— Python 版 `muse-file-api.py` v0.3 的 Rust 移植。
//! 保留 v0.3 成功响应及常用错误契约，有意修复/收紧：
//!   1. 限流只对未鉴权请求生效（原版匿名可打满配额，构成 DoS 面）
//!   2. 保留设备名 / ADS / 尾部点空格 / 根内 `..` 一律 400（原版为连接重置或静默别名）
//!   3. 逃逸出根的 `..` 报 "path escapes root"（错误串与原版一致）
//!   4. 拒绝非字符串 content 与无效 base64；合法 ASCII 空白仍可解码
//!   5. 写入请求体按 Base64 编码后的长度放行，再以解码后 10 MiB 兜底；
//!      原版按解码前的接近 10 MiB 截断，使合法的满额二进制写入提前失败
//!
//! 与 Python 版的行为对齐说明（经 11-17 攻击矩阵实测比对）：
//! - 401/403/404/413/429 与各端点成功响应体逐字段一致；
//! - read_only 检查先于路径解析（对齐原版：只读模式下连非法路径也报 403）；
//! - 审计字段与顺序、ts 格式（RFC3339 秒级 +00:00）一致。

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{ConnectInfo, OriginalUri, Path as AxumPath, Request, State};
use axum::http::{StatusCode, header};
use axum::response::Response;
use axum::routing::{get, post};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::{Semaphore, broadcast};

use super::access::{ERR_NOT_AUTHORIZED, ERR_PROTECTED, ERR_REPARSE, Operation};
use super::access_runtime::{AccessRuntime, AgentSearchError};
use super::agent_tasks::runtime::AgentTaskUnavailableReason;
use super::agent_tasks::{
    AgentTaskReplyRequest, AgentTaskRuntime, AgentTaskSubmitRequest, MAX_TASK_WAIT_MS, TaskError,
};
use super::agent_tokens::{AgentPrincipal, AgentTaskRole, IdentityUpdateError};
use super::audit::{
    AgentLogKind, Audit, AuditEntry, DEFAULT_AGENT_LOGS_LIMIT, MAX_AGENT_LOGS_LIMIT,
    RuntimeLogCategory, now_iso, query_agent_logs,
};
use super::config::BridgeConfig;
use super::exec_policy::ExecRequest;
use super::exec_runtime::{ExecJobStatus, ExecRuntime, ExecSubmitError, MAX_STATUS_WAIT_MS};
use super::handle;
use super::path_guard;
use super::raw_uploads::{self as raw, RawUploads};
use super::remote_approval::RemoteApprovalRuntime;
use super::remote_approval_api;
use super::search::{SearchError, SearchRequest};
use super::token;
use super::tunnel_switch::{
    SwitchRequestInput, SwitchSubmitError, cloudflare_setup_guidance, tailscale_setup_guidance,
};

pub const VERSION: &str = "0.3"; // protocol version, aligned with the Python implementation
pub const MAX_READ_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_AGENT_READ_BYTES: u64 = 10 * 1024 * 1024;
pub const DEFAULT_CHUNK_READ_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_CHUNK_READ_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_RAW_READ_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_WRITE_BYTES: u64 = 10 * 1024 * 1024;
pub const LIST_MAX_ENTRIES: usize = 5000;
pub const RATE_LIMIT: u64 = 1000;
pub const RATE_WINDOW_SECS: u64 = 60;
const MAX_SEARCH_REQUEST_BYTES: usize = 8 * 1024;
/// 不携带内容的 POST（建目录、轮换令牌）只放行元数据。
const MAX_METADATA_REQUEST_BYTES: usize = 32 * 1024;
/// Number of client addresses the unauthenticated rate limiter remembers
/// before it drops the entries whose window has already ended.
const RATE_TABLE_SOFT_LIMIT: usize = 1024;
/// Hard ceiling on tracked client addresses within a single active window:
/// once reached even after pruning expired entries, reject unknown callers
/// fail-closed rather than growing memory unboundedly under IP-spray traffic.
const RATE_TABLE_HARD_LIMIT: usize = 16_384;

// ---------- 路径集合 ----------

#[derive(Clone, Debug)]
pub struct BridgePaths {
    pub config: PathBuf,
    pub token: PathBuf,
    pub audit: PathBuf,
}

impl Default for BridgePaths {
    fn default() -> Self {
        Self {
            config: super::config::config_path(),
            token: super::config::token_path(),
            audit: super::config::audit_path(),
        }
    }
}

// ---------- 可调参数（测试注入用） ----------

#[derive(Clone, Debug)]
pub struct ApiOptions {
    pub rate_limit: u64,
    pub rate_window_secs: u64,
    pub max_read: u64,
    pub max_agent_read: u64,
    pub default_chunk_read: u64,
    pub max_chunk_read: u64,
    pub max_raw_read: u64,
    pub max_write: u64,
    pub max_raw_write_chunk: u64,
    pub max_raw_write_file: u64,
    pub max_raw_write_staging: u64,
    pub max_concurrent_raw_uploads: usize,
    pub raw_upload_idle_ttl_secs: u64,
    pub list_max: usize,
}

impl Default for ApiOptions {
    fn default() -> Self {
        Self {
            rate_limit: RATE_LIMIT,
            rate_window_secs: RATE_WINDOW_SECS,
            max_read: MAX_READ_BYTES,
            max_agent_read: MAX_AGENT_READ_BYTES,
            default_chunk_read: DEFAULT_CHUNK_READ_BYTES,
            max_chunk_read: MAX_CHUNK_READ_BYTES,
            max_raw_read: MAX_RAW_READ_BYTES,
            max_write: MAX_WRITE_BYTES,
            max_raw_write_chunk: raw::DEFAULT_RAW_WRITE_CHUNK_BYTES,
            max_raw_write_file: raw::DEFAULT_RAW_WRITE_MAX_FILE_BYTES,
            max_raw_write_staging: raw::DEFAULT_RAW_WRITE_MAX_STAGING_BYTES,
            max_concurrent_raw_uploads: raw::MAX_CONCURRENT_RAW_UPLOADS,
            raw_upload_idle_ttl_secs: raw::RAW_UPLOAD_IDLE_TTL_SECS,
            list_max: LIST_MAX_ENTRIES,
        }
    }
}

impl ApiOptions {
    fn raw_chunk(&self) -> u64 {
        self.max_raw_write_chunk.min(raw::MAX_RAW_WRITE_CHUNK_BYTES)
    }
    fn raw_file(&self) -> u64 {
        self.max_raw_write_file
            .min(raw::MAX_RAW_WRITE_FILE_BYTES_CAP)
    }
    fn raw_ttl(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.raw_upload_idle_ttl_secs)
    }
}

// ---------- 统计 ----------

#[derive(Default)]
pub struct Stats {
    pub total: AtomicU64,
    pub authed: AtomicU64,
    pub auth_failures: AtomicU64,
    pub last_request: Mutex<Option<String>>,
    pub completed: AtomicU64,
    pub errors: AtomicU64,
    pub read_bytes: AtomicU64,
    pub written_bytes: AtomicU64,
    trend: Mutex<VecDeque<Value>>,
}

impl Stats {
    fn hit_public(&self, record_time: bool) {
        self.total.fetch_add(1, Ordering::Relaxed);
        if record_time {
            *self.last_request.lock().unwrap() = Some(now_iso());
        }
    }
    fn hit(&self, authed: bool, record_time: bool) {
        self.total.fetch_add(1, Ordering::Relaxed);
        if authed {
            self.authed.fetch_add(1, Ordering::Relaxed);
        } else {
            self.auth_failures.fetch_add(1, Ordering::Relaxed);
        }
        if record_time {
            *self.last_request.lock().unwrap() = Some(now_iso());
        }
    }
    fn complete(&self, endpoint: &str, code: u16, bytes: Option<u64>) {
        self.completed.fetch_add(1, Ordering::Relaxed);
        if code >= 400 {
            self.errors.fetch_add(1, Ordering::Relaxed);
        }
        if code == 200 {
            if matches!(endpoint, "/api/read" | "/agent/v1/read") {
                self.read_bytes
                    .fetch_add(bytes.unwrap_or(0), Ordering::Relaxed);
            }
            if matches!(endpoint, "/api/write" | "/agent/v1/write")
                || (endpoint.starts_with("/agent/v1/write/uploads/")
                    && endpoint.ends_with("/commit"))
            {
                self.written_bytes
                    .fetch_add(bytes.unwrap_or(0), Ordering::Relaxed);
            }
        }
        let minute = chrono::Utc::now().timestamp() / 60;
        let mut trend = self.trend.lock().unwrap();
        if trend.back().is_none_or(|v| v["minute"] != minute) {
            trend.push_back(json!({"minute":minute,"requests":0,"errors":0}));
            while trend.len() > 15 {
                trend.pop_front();
            }
        }
        if let Some(bucket) = trend.back_mut() {
            bucket["requests"] = json!(bucket["requests"].as_u64().unwrap_or(0) + 1);
            if code >= 400 {
                bucket["errors"] = json!(bucket["errors"].as_u64().unwrap_or(0) + 1);
            }
        }
    }
    pub fn snapshot(&self) -> Value {
        json!({
            "total": self.total.load(Ordering::Relaxed),
            "authed": self.authed.load(Ordering::Relaxed),
            "auth_failures": self.auth_failures.load(Ordering::Relaxed),
            "last_request": *self.last_request.lock().unwrap(),
            "completed": self.completed.load(Ordering::Relaxed),
            "errors": self.errors.load(Ordering::Relaxed),
            "read_bytes": self.read_bytes.load(Ordering::Relaxed),
            "written_bytes": self.written_bytes.load(Ordering::Relaxed),
            "trend": self.trend.lock().unwrap().iter().filter(|bucket| bucket["minute"].as_i64().unwrap_or(0) >= chrono::Utc::now().timestamp()/60 - 14).cloned().collect::<Vec<_>>(),
        })
    }
}

// ---------- 状态 ----------

fn edit_version(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("sha256-{:x}", Sha256::digest(bytes))
}

#[derive(Default)]
pub(crate) struct AgentTaskCapabilities {
    pub enabled: bool,
    pub default_worker: Option<super::cli_runner::LocalCliTool>,
    pub available_workers: Vec<super::cli_runner::LocalCliTool>,
    pub connected_mcp_workers: Vec<super::cli_runner::TargetWorker>,
}
type CapabilityReader = Arc<dyn Fn() -> AgentTaskCapabilities + Send + Sync>;

struct Inner {
    task_capabilities: std::sync::OnceLock<CapabilityReader>,
    paths: BridgePaths,
    token: RwLock<String>,
    config: RwLock<BridgeConfig>,
    raw_uploads: RawUploads,
    file_commits: RwLock<()>,
    token_update: RwLock<()>,
    legacy_enabled: AtomicBool,
    audit: Audit,
    options: ApiOptions,
    rate: Mutex<HashMap<String, (Instant, u64)>>,
    health_probe_audit_states: Mutex<HashMap<(String, Option<String>), u16>>,
    stats: Stats,
    file_stats: Stats,
    file_jobs: Arc<Semaphore>,
    control_jobs: Arc<Semaphore>,
    access: std::sync::OnceLock<Arc<AccessRuntime>>,
    exec: std::sync::OnceLock<Arc<ExecRuntime>>,
    agent_tasks: std::sync::OnceLock<Arc<AgentTaskRuntime>>,
    remote_approval: std::sync::OnceLock<Arc<RemoteApprovalRuntime>>,
    remote_state_revision: Mutex<u64>,
    runtime_logs: std::sync::OnceLock<Arc<Audit>>,
    device_names: std::sync::OnceLock<std::sync::Weak<crate::service::ServiceController>>,
}

#[derive(Clone)]
pub struct ApiState {
    inner: Arc<Inner>,
    agent: bool,
}

impl ApiState {
    /// 生产构造：沿用 ~/.muse-bridge 现有配置与令牌。
    pub fn from_bridge_home() -> std::io::Result<(Self, broadcast::Receiver<String>)> {
        let cfg = BridgeConfig::load()?;
        let tok = token::load(&super::config::token_path())?;
        let (audit, rx) = Audit::new(super::config::audit_path(), 10 * 1024 * 1024, 3);
        audit.protect_secret(&tok);
        Ok((
            Self {
                agent: false,
                inner: Arc::new(Inner {
                    paths: BridgePaths::default(),
                    token: RwLock::new(tok),
                    config: RwLock::new(cfg),
                    raw_uploads: RawUploads::default(),
                    file_commits: RwLock::new(()),
                    token_update: RwLock::new(()),
                    legacy_enabled: AtomicBool::new(false),
                    audit,
                    options: ApiOptions::default(),
                    rate: Mutex::new(HashMap::new()),
                    health_probe_audit_states: Mutex::new(HashMap::new()),
                    stats: Stats::default(),
                    file_stats: Stats::default(),
                    file_jobs: Arc::new(Semaphore::new(4)),
                    control_jobs: Arc::new(Semaphore::new(4)),
                    access: std::sync::OnceLock::new(),
                    exec: std::sync::OnceLock::new(),
                    task_capabilities: std::sync::OnceLock::new(),
                    agent_tasks: std::sync::OnceLock::new(),
                    remote_approval: std::sync::OnceLock::new(),
                    remote_state_revision: Mutex::new(0),
                    runtime_logs: std::sync::OnceLock::new(),
                    device_names: std::sync::OnceLock::new(),
                }),
            },
            rx,
        ))
    }

    /// 测试构造：指定配置、令牌与全部路径。
    pub fn new(
        cfg: BridgeConfig,
        tok: String,
        paths: BridgePaths,
        options: ApiOptions,
    ) -> (Self, broadcast::Receiver<String>) {
        let (audit, rx) = Audit::new(paths.audit.clone(), 10 * 1024 * 1024, 3);
        audit.protect_secret(&tok);
        (
            Self {
                agent: false,
                inner: Arc::new(Inner {
                    paths,
                    token: RwLock::new(tok),
                    config: RwLock::new(cfg),
                    raw_uploads: RawUploads::default(),
                    file_commits: RwLock::new(()),
                    token_update: RwLock::new(()),
                    legacy_enabled: AtomicBool::new(false),
                    audit,
                    options,
                    rate: Mutex::new(HashMap::new()),
                    health_probe_audit_states: Mutex::new(HashMap::new()),
                    stats: Stats::default(),
                    file_stats: Stats::default(),
                    file_jobs: Arc::new(Semaphore::new(4)),
                    control_jobs: Arc::new(Semaphore::new(4)),
                    access: std::sync::OnceLock::new(),
                    exec: std::sync::OnceLock::new(),
                    task_capabilities: std::sync::OnceLock::new(),
                    agent_tasks: std::sync::OnceLock::new(),
                    remote_approval: std::sync::OnceLock::new(),
                    remote_state_revision: Mutex::new(0),
                    runtime_logs: std::sync::OnceLock::new(),
                    device_names: std::sync::OnceLock::new(),
                }),
            },
            rx,
        )
    }

    pub fn token(&self) -> String {
        self.inner.token.read().unwrap().clone()
    }
    pub(crate) fn set_token(&self, t: String) {
        let _guard = self.inner.token_update.write().unwrap();
        self.inner.audit.protect_secret(&t);
        *self.inner.token.write().unwrap() = t;
    }
    pub fn legacy_api_enabled(&self) -> bool {
        self.inner.legacy_enabled.load(Ordering::Relaxed)
    }
    pub fn set_legacy_api_enabled(&self, enabled: bool) {
        self.inner.legacy_enabled.store(enabled, Ordering::Relaxed);
    }
    pub fn read_only(&self) -> bool {
        self.inner.config.read().unwrap().read_only
    }
    pub fn set_read_only(&self, v: bool) {
        self.inner.config.write().unwrap().read_only = v;
    }
    pub fn roots(&self) -> BTreeMap<String, PathBuf> {
        self.inner.config.read().unwrap().roots.clone()
    }
    pub fn stats(&self) -> &Stats {
        &self.inner.stats
    }
    pub(crate) fn clear_health_probe_audit_states(&self) {
        self.inner.health_probe_audit_states.lock().unwrap().clear();
    }
    pub fn stats_snapshot(&self) -> Value {
        let mut value = self.stats().snapshot();
        value["file_activity"] = self.inner.file_stats.snapshot();
        value
    }
    pub fn config_snapshot(&self) -> BridgeConfig {
        self.inner.config.read().unwrap().clone()
    }
    pub(crate) fn attach_access(&self, access: Arc<AccessRuntime>) {
        let _ = self.inner.access.set(access);
    }
    pub(crate) fn attach_exec(&self, exec: Arc<ExecRuntime>) {
        let _ = self.inner.exec.set(exec);
    }
    pub(crate) fn attach_task_capabilities(&self, reader: CapabilityReader) {
        let _ = self.inner.task_capabilities.set(reader);
    }

    pub(crate) fn attach_agent_tasks(&self, tasks: Arc<AgentTaskRuntime>) {
        let _ = self.inner.agent_tasks.set(tasks);
    }
    pub(crate) fn attach_remote_approval(&self, remote: Arc<RemoteApprovalRuntime>) {
        let _ = self.inner.remote_approval.set(remote);
    }
    pub(crate) fn attach_runtime_logs(&self, logs: Arc<Audit>) {
        let _ = self.inner.runtime_logs.set(logs);
    }
    pub(crate) fn runtime_logs(&self) -> Option<Arc<Audit>> {
        self.inner
            .runtime_logs
            .get()
            .cloned()
            .or_else(|| self.controller().map(|c| c.logs.clone()))
    }
    pub(crate) fn attach_device_names(
        &self,
        controller: std::sync::Weak<crate::service::ServiceController>,
    ) {
        let _ = self.inner.device_names.set(controller);
    }
    pub(crate) fn access(&self) -> Option<&Arc<AccessRuntime>> {
        self.inner.access.get()
    }
    pub(crate) fn exec(&self) -> Option<&Arc<ExecRuntime>> {
        self.inner.exec.get()
    }
    pub(crate) fn agent_tasks(&self) -> Option<&Arc<AgentTaskRuntime>> {
        self.inner.agent_tasks.get()
    }
    pub(crate) fn agent_tasks_for(
        &self,
        principal: &AgentPrincipal,
    ) -> Option<Arc<AgentTaskRuntime>> {
        self.agent_tasks_check_for(principal).ok()
    }
    fn agent_tasks_check_for(
        &self,
        principal: &AgentPrincipal,
    ) -> Result<Arc<AgentTaskRuntime>, AgentTaskUnavailableReason> {
        let tasks = self
            .agent_tasks()
            .ok_or(AgentTaskUnavailableReason::Disabled)?;
        tasks.agent_tasks_availability(principal)?;
        Ok(tasks.clone())
    }
    pub(crate) fn remote_approval(&self) -> Option<&Arc<RemoteApprovalRuntime>> {
        self.inner.remote_approval.get()
    }
    pub(crate) fn remote_state_revision(&self) -> &Mutex<u64> {
        &self.inner.remote_state_revision
    }
    pub(crate) fn controller(&self) -> Option<Arc<crate::service::ServiceController>> {
        self.inner
            .device_names
            .get()
            .and_then(|weak| weak.upgrade())
    }
    fn as_agent(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            agent: true,
        }
    }
    fn check_auth(&self, header: Option<&str>) -> bool {
        if self.agent {
            let Some((_, first_use)) = self
                .inner
                .access
                .get()
                .and_then(|access| access.authenticate_agent_with_first_use(header))
            else {
                return false;
            };
            if let Some(controller) = self
                .inner
                .device_names
                .get()
                .and_then(|weak| weak.upgrade())
            {
                controller.notify_agent_authenticated(first_use);
            }
            true
        } else {
            token::check_auth_header(header, &self.token())
        }
    }
    fn check_auth_readonly(&self, header: Option<&str>) -> bool {
        if self.agent {
            self.inner
                .access
                .get()
                .is_some_and(|access| access.authenticate_agent_readonly(header).is_some())
        } else {
            token::check_auth_header(header, &self.token())
        }
    }
    fn agent_principal(&self, header: Option<&str>) -> Option<AgentPrincipal> {
        if !self.agent {
            return None;
        }
        self.inner
            .access
            .get()
            .and_then(|access| access.authenticate_agent_readonly(header))
    }
    fn check_health_probe(&self, header: Option<&str>) -> bool {
        self.agent
            && self
                .inner
                .access
                .get()
                .is_some_and(|access| access.authenticate_health_probe(header))
    }
    pub(crate) fn file_view(&self) -> BridgeConfig {
        let config = self.config_snapshot();
        match self.inner.access.get() {
            Some(access) => access.legacy_view(config),
            None => config,
        }
    }
    fn access_guard(&self) -> Option<std::sync::RwLockReadGuard<'_, ()>> {
        self.inner
            .access
            .get()
            .map(|access| access.legacy_requests.read().unwrap())
    }
    fn legacy_mutation_guard(&self) -> Option<std::sync::RwLockReadGuard<'_, ()>> {
        (!self.agent).then(|| self.inner.token_update.read().unwrap())
    }
    fn permits_target(&self, target: &Path, writing: bool) -> bool {
        self.inner
            .access
            .get()
            .is_none_or(|access| access.permits_legacy(target, writing))
    }
    fn resolve_file_target(
        &self,
        roots: &BTreeMap<String, PathBuf>,
        alias: &str,
        relative: &str,
    ) -> Result<path_guard::Resolved, &'static str> {
        let mut path = path_guard::resolve(roots, alias, relative)?;
        if let Some(access) = self.inner.access.get()
            && let Some(root) = roots.get(alias)
            && access.verify_legacy_path(root, relative)?
        {
            path.reject_reparse = true;
        }
        Ok(path)
    }
    fn mark_index_dirty(&self) {
        if let Some(access) = self.inner.access.get() {
            access.changed_files();
        }
    }
    pub fn paths(&self) -> &BridgePaths {
        &self.inner.paths
    }

    pub fn audit(&self) -> &Audit {
        &self.inner.audit
    }
    pub fn update_config(&self, cfg: BridgeConfig) -> Result<(), String> {
        if cfg.roots.is_empty() {
            return Err(crate::profile::msg(
                "至少保留一个开放目录",
                "Keep at least one shared folder",
                "共有フォルダーを少なくとも1つ残してください",
                "공유 폴더를 하나 이상 유지하세요",
            ));
        }
        cfg.ensure_roots().map_err(|e| e.to_string())?;
        cfg.save_to(&self.inner.paths.config).map_err(|_| {
            crate::profile::msg(
                "保存文件配置失败，原配置已保留",
                "Saving the file configuration failed; the original configuration was kept",
                "ファイル設定の保存に失敗しました。元の設定が保持されています",
                "파일 구성 저장에 실패했습니다. 원래 구성은 유지되었습니다",
            )
        })?;
        *self.inner.config.write().unwrap() = cfg;
        Ok(())
    }
    pub fn rotate_token(&self) -> Result<(), String> {
        self.rotate_token_if(|_| true).map(|_| ())
    }
    fn rotate_token_if(&self, authorized: impl FnOnce(&str) -> bool) -> Result<bool, String> {
        // Complete admitted legacy writes before publishing a new credential.
        let _guard = self.inner.token_update.write().map_err(|_| {
            crate::profile::msg(
                "令牌更新锁不可用",
                "The token update lock is unavailable",
                "トークン更新ロックは利用できません",
                "토큰 업데이트 잠금을 사용할 수 없습니다",
            )
        })?;
        if !authorized(&self.inner.token.read().unwrap()) {
            return Ok(false);
        }
        let new_token = token::generate();
        token::save(&self.inner.paths.token, &new_token).map_err(|_| {
            crate::profile::msg(
                "保存令牌失败，原令牌仍有效",
                "Saving the token failed; the original token is still valid",
                "トークンの保存に失敗しました。元のトークンは引き続き有効です",
                "토큰 저장에 실패했습니다. 원래 토큰은 계속 유효합니다",
            )
        })?;
        self.inner.audit.protect_secret(&new_token);
        *self.inner.token.write().unwrap() = new_token;
        Ok(true)
    }
    pub(crate) fn raw_uploads(&self) -> &RawUploads {
        &self.inner.raw_uploads
    }

    pub(crate) fn reconcile_uploads(&self) {
        let Some(access) = self.access() else {
            self.raw_uploads().abort_all();
            return;
        };
        self.raw_uploads().retain(|session| {
            let u = &session.upload;
            let Some(principal) = access.principal_by_id(&u.owner.token_id) else {
                return false;
            };
            access.token_rotation_epoch(&u.owner.token_id) == u.owner.rotation_epoch
                && access
                    .resolve_agent_file_for(&principal, Operation::Write, &u.root, &u.rel)
                    .is_ok_and(|current| current.path == u.resolved.path)
        });
    }

    pub(crate) async fn pause_uploads(&self) {
        let api = self.clone();
        tokio::task::spawn_blocking(move || api.raw_uploads().pause())
            .await
            .expect("upload cleanup worker");
    }

    pub(crate) async fn gc_uploads(&self) {
        let api = self.clone();
        let _ = tokio::task::spawn_blocking(move || api.raw_uploads().gc(api.options().raw_ttl()))
            .await;
    }

    fn options(&self) -> &ApiOptions {
        &self.inner.options
    }

    fn hit(&self, authed: bool) {
        self.inner.stats.hit(authed, true);
    }
    fn hit_public(&self) {
        self.inner.stats.hit_public(true);
    }
}

// ---------- 鉴权与限流 ----------

enum Gate {
    Ok,
    Unauth,
    RateLimited,
    NotFound,
}

fn gate(state: &ApiState, parts: &axum::http::request::Parts) -> Gate {
    // 旧版 /api 兼容接口默认关闭：未显式开启时整个旧表面按不存在处理，
    // 但仍走未鉴权限流以防匿名请求无节流刷写审计日志。Agent 表面（state.agent）不受影响。
    if !state.agent && !state.legacy_api_enabled() {
        return if !allow_unauth(state, &client_of(parts)) {
            Gate::RateLimited
        } else {
            Gate::NotFound
        };
    }
    if state.check_auth(auth_header(parts)) {
        return Gate::Ok;
    }
    // 修复缺陷3：只有未鉴权请求才消耗限流配额
    if !allow_unauth(state, &client_of(parts)) {
        Gate::RateLimited
    } else {
        Gate::Unauth
    }
}

fn auth_header(parts: &axum::http::request::Parts) -> Option<&str> {
    parts
        .headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
}

fn allow_unauth(state: &ApiState, ip: &str) -> bool {
    let mut map = state.inner.rate.lock().unwrap();
    let now = Instant::now();
    let opts = state.options();
    let (start, count) = map.get(ip).copied().unwrap_or((now, 0));
    let (start, count) = if now.duration_since(start).as_secs() >= opts.rate_window_secs {
        (now, 0)
    } else {
        (start, count)
    };
    let count = count.saturating_add(1);
    // Keep the table bounded when the listener is reachable from many
    // addresses: finished windows carry no information.
    if map.len() >= RATE_TABLE_SOFT_LIMIT && !map.contains_key(ip) {
        let window = opts.rate_window_secs;
        map.retain(|_, (began, _)| now.duration_since(*began).as_secs() < window);
        if map.len() >= RATE_TABLE_HARD_LIMIT {
            return false;
        }
    }
    map.insert(ip.to_string(), (start, count));
    count <= opts.rate_limit
}

fn client_of(parts: &axum::http::request::Parts) -> String {
    parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip().to_string())
        .unwrap_or_else(|| "127.0.0.1".to_string())
}

// ---------- 查询串解析（对齐 parse_qs 的取值行为：百分号解码、首个取值生效） ----------

fn query_map(q: Option<&str>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(q) = q else { return map };
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        if v.is_empty() {
            continue;
        }
        map.entry(percent_decode(k))
            .or_insert_with(|| percent_decode(v));
    }
    map
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hi = (b[i + 1] as char).to_digit(16);
            let lo = (b[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---------- 响应与审计 ----------

async fn blocking_response(
    slots: Arc<Semaphore>,
    job: impl FnOnce() -> Response + Send + 'static,
) -> Response {
    let Ok(slot) = slots.acquire_owned().await else {
        return json_resp(500, &json!({"error":"file service unavailable"}));
    };
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        job()
    })
    .await
    .unwrap_or_else(|_| json_resp(500, &json!({"error":"file service unavailable"})))
}

#[allow(clippy::too_many_arguments)]
fn respond(
    state: &ApiState,
    parts: &axum::http::request::Parts,
    code: u16,
    body: impl Serialize,
    authed: bool,
    root: Option<&str>,
    path: Option<&str>,
    bytes: Option<u64>,
) -> Response {
    respond_with_search(state, parts, code, body, authed, root, path, bytes, None)
}

#[allow(clippy::too_many_arguments)]
fn record_response(
    state: &ApiState,
    parts: &axum::http::request::Parts,
    code: u16,
    authed: bool,
    root: Option<&str>,
    path: Option<&str>,
    bytes: Option<u64>,
    search: Option<(&'static str, u64)>,
    error: Option<String>,
) {
    let endpoint = parts
        .extensions
        .get::<OriginalUri>()
        .map_or(parts.uri.path(), |original| original.0.path());
    state.stats().complete(endpoint, code, bytes);
    let is_active_file_endpoint = matches!(
        endpoint,
        "/agent/v1/list"
            | "/agent/v1/read"
            | "/agent/v1/write"
            | "/agent/v1/mkdir"
            | "/agent/v1/search"
            | "/agent/v1/locations/desktop"
    ) || endpoint.starts_with("/agent/v1/write/uploads")
        || (state.legacy_api_enabled()
            && matches!(
                endpoint,
                "/api/list" | "/api/read" | "/api/write" | "/api/mkdir"
            ));
    if is_active_file_endpoint {
        // Keep all requests in the audit and diagnostics. File activity has a
        // separate counter and only authenticated attempts update its time.
        state.inner.file_stats.hit(authed, authed);
        state.inner.file_stats.complete(endpoint, code, bytes);
    }
    let (token_id, token_name) = if state.agent && authed {
        state
            .agent_principal(auth_header(parts))
            .map(|p| (Some(p.token_id.clone()), Some(p.display_label())))
            .unwrap_or((None, None))
    } else {
        (None, None)
    };
    let is_compact_legacy_health = endpoint == "/api/health"
        && parts
            .uri
            .query()
            .is_some_and(|q| q.split('&').any(|pair| pair == "compact=1"));
    let is_agent_health = endpoint == "/agent/v1/health";
    let is_root_status = endpoint == "/";
    if is_agent_health || is_compact_legacy_health || is_root_status {
        let probe_key = if is_compact_legacy_health {
            Some("__legacy_compact__".to_owned())
        } else if is_root_status {
            Some(format!("__root_{}__", parts.method.as_str()))
        } else if token_id.is_some() {
            token_id.clone()
        } else if authed {
            Some("__internal_probe__".to_owned())
        } else {
            None
        };
        let mut states = state.inner.health_probe_audit_states.lock().unwrap();
        let key = (endpoint.to_string(), probe_key);
        if code != 200 {
            states.clear();
        } else {
            if states.len() >= 64 && !states.contains_key(&key) {
                states.clear();
            }
            if states.insert(key, code) == Some(200) {
                return;
            }
        }
    }
    state.audit().record(&AuditEntry {
        ts: now_iso(),
        client: client_of(parts),
        method: parts.method.as_str().to_string(),
        endpoint: Some(endpoint.to_string()),
        authed,
        root: root.map(|s| s.to_string()),
        path: path.map(|s| s.to_string()),
        code,
        bytes,
        search_backend: search.map(|(backend, _)| backend),
        search_ms: search.map(|(_, elapsed)| elapsed),
        token_id,
        token_name,
        actor: None,
        error: if code >= 400 { error } else { None },
    });
}

#[allow(clippy::too_many_arguments)]
fn respond_with_search(
    state: &ApiState,
    parts: &axum::http::request::Parts,
    code: u16,
    body: impl Serialize,
    authed: bool,
    root: Option<&str>,
    path: Option<&str>,
    bytes: Option<u64>,
    search: Option<(&'static str, u64)>,
) -> Response {
    let error = if code >= 400 {
        serde_json::to_value(&body)
            .ok()
            .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_owned))
            .and_then(|raw| super::audit::sanitize_audit_error(&raw))
    } else {
        None
    };
    record_response(state, parts, code, authed, root, path, bytes, search, error);
    let mut response = json_resp(code, &body);
    if state.agent {
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-store"),
        );
    }
    response
}

pub fn json_resp(code: u16, body: &impl Serialize) -> Response {
    let body = serde_json::to_string(body).unwrap_or_default();
    Response::builder()
        .status(StatusCode::from_u16(code).unwrap())
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .body(Body::from(body))
        .unwrap()
}

// ---------- 路由 ----------

pub fn router(state: ApiState) -> Router {
    let agent = Router::new()
        .route("/health", get(agent_health))
        .route("/connection", get(agent_connection))
        .route(
            "/connection/switch-request",
            post(agent_connection_switch_request),
        )
        .route(
            "/connection/switch-request/{id}",
            get(agent_connection_switch_status),
        )
        .route("/logs", get(agent_logs))
        .route("/roots", get(agent_roots))
        .route("/locations/desktop", get(agent_desktop))
        .route("/search", post(agent_search))
        .route("/list", get(list))
        .route("/read", get(read))
        .route("/write", post(write_ep))
        .route("/write/uploads", post(upload_init))
        .route(
            "/write/uploads/{id}",
            get(upload_status).delete(upload_status).put(upload_chunk),
        )
        .route("/write/uploads/{id}/commit", post(upload_commit))
        .route("/mkdir", post(mkdir_ep))
        .route("/exec", post(agent_exec_submit))
        .route("/exec/{job_id}", get(agent_exec_status))
        .route("/exec/{job_id}/cancel", post(agent_exec_cancel))
        .route("/agent-tasks", post(agent_task_submit).get(agent_task_list))
        .route("/agent-tasks/capabilities", get(agent_task_capabilities))
        .route("/agent-tasks/spaces", get(agent_task_spaces))
        .route("/agent-tasks/feed", get(agent_task_feed))
        .route(
            "/agent-tasks/pending-results",
            get(agent_task_pending_results),
        )
        .route(
            "/agent-tasks/{task_id}/result-ack",
            post(agent_task_result_ack),
        )
        .route("/agent-tasks/{task_id}/ack", post(agent_task_ack))
        .route(
            "/agent-tasks/{task_id}/muse-result",
            post(agent_task_muse_result),
        )
        .route("/agent-tasks/{task_id}", get(agent_task_status))
        .route("/agent-tasks/{task_id}/result", get(agent_task_result))
        .route(
            "/agent-tasks/{task_id}/handoff",
            get(agent_task_handoff_read),
        )
        .route("/agent-tasks/{task_id}/reply", post(agent_task_reply))
        .route("/agent-tasks/{task_id}/cancel", post(agent_task_cancel))
        .route("/device-name/confirm", post(confirm_device_name))
        .route("/client/identity", post(agent_client_identity))
        .fallback(not_found)
        .method_not_allowed_fallback(not_found)
        .with_state(state.as_agent());
    let approval = remote_approval_api::router(state.clone());
    Router::new()
        .route("/", get(root_status))
        .route("/api/health", get(health))
        .route("/api/list", get(list))
        .route("/api/read", get(read))
        .route("/api/write", post(write_ep))
        .route("/api/mkdir", post(mkdir_ep))
        .route("/api/rotate-token", post(rotate_token_ep))
        .fallback(not_found)
        .method_not_allowed_fallback(not_found)
        .with_state(state)
        .nest("/agent/v1", agent)
        .nest("/approval", approval)
}

/// 在 127.0.0.1 上启动服务（与 Python 版一致的绑定面）。
pub async fn serve(
    state: ApiState,
    port: u16,
    shutdown: tokio::sync::watch::Receiver<bool>,
) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    serve_listener(state, listener, shutdown).await
}

pub async fn serve_listener(
    state: ApiState,
    listener: tokio::net::TcpListener,
    shutdown: tokio::sync::watch::Receiver<bool>,
) -> std::io::Result<()> {
    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let mut rx = shutdown;
            let _ = rx.changed().await;
        })
        .await
}

// ---------- GET ----------

/// 根路径最小连通状态响应：供 Muse 安全卡片等客户端在提交凭证前探测服务可达性，
/// 仅返回无敏感字段的极简状态（不暴露版本号、目录或令牌信息），且受未鉴权限流约束。
async fn root_status(State(s): State<ApiState>, req: Request) -> Response {
    let (parts, _) = req.into_parts();
    blocking_response(s.inner.control_jobs.clone(), move || {
        root_status_sync(s, parts)
    })
    .await
}

fn root_status_sync(s: ApiState, parts: axum::http::request::Parts) -> Response {
    if !allow_unauth(&s, &client_of(&parts)) {
        s.hit(false);
        let mut response = respond(
            &s,
            &parts,
            429,
            json!({"error": "rate limit exceeded"}),
            false,
            None,
            None,
            None,
        );
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-store"),
        );
        return response;
    }
    s.hit_public();
    let mut response = respond(
        &s,
        &parts,
        200,
        json!({"ok": true}),
        false,
        None,
        None,
        None,
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

async fn health(State(s): State<ApiState>, req: Request) -> Response {
    let (parts, _) = req.into_parts();
    // Reserve slots for health and inexpensive responses when the disk is busy.
    blocking_response(s.inner.control_jobs.clone(), move || health_sync(s, parts)).await
}

fn health_sync(s: ApiState, parts: axum::http::request::Parts) -> Response {
    match gate(&s, &parts) {
        Gate::Ok => {
            s.hit(true);
            let _guard = s.access_guard();
            if parts
                .uri
                .query()
                .is_some_and(|q| q.split('&').any(|pair| pair == "compact=1"))
            {
                return respond(
                    &s,
                    &parts,
                    200,
                    json!({"ok": true, "version": VERSION}),
                    true,
                    None,
                    None,
                    None,
                );
            }
            let file = s.file_view();
            let roots: Vec<String> = file.roots.keys().cloned().collect();
            respond(
                &s,
                &parts,
                200,
                json!({"ok": true, "version": VERSION, "roots": roots, "read_only": file.read_only}),
                true,
                None,
                None,
                None,
            )
        }
        Gate::Unauth => {
            s.hit(false);
            respond(
                &s,
                &parts,
                401,
                json!({"error": "unauthorized"}),
                false,
                None,
                None,
                None,
            )
        }
        Gate::RateLimited => {
            s.hit(false);
            respond(
                &s,
                &parts,
                429,
                json!({"error": "rate limit exceeded"}),
                false,
                None,
                None,
                None,
            )
        }
        Gate::NotFound => {
            s.hit(false);
            respond(
                &s,
                &parts,
                404,
                json!({"error": "not found"}),
                false,
                None,
                None,
                None,
            )
        }
    }
}

async fn list(State(s): State<ApiState>, req: Request) -> Response {
    let (parts, _) = req.into_parts();
    blocking_response(s.inner.file_jobs.clone(), move || list_sync(s, parts)).await
}

async fn agent_health(State(state): State<ApiState>, request: Request) -> Response {
    let (parts, _) = request.into_parts();
    blocking_response(state.inner.control_jobs.clone(), move || {
        let _guard = state.access_guard();
        if state.check_health_probe(auth_header(&parts)) {
            state.hit(true);
            return respond(
                &state,
                &parts,
                200,
                json!({"ok": true, "version": "1"}),
                true,
                None,
                None,
                None,
            );
        }
        if let Some(response) = get_auth_failure(&state, &parts) {
            return response;
        }
        respond(
            &state,
            &parts,
            200,
            json!({"ok": true, "version": "1"}),
            true,
            None,
            None,
            None,
        )
    })
    .await
}

pub(crate) fn matches_agent_health(body: &Value) -> bool {
    body["ok"] == true && body["version"] == "1"
}

async fn agent_connection(State(state): State<ApiState>, request: Request) -> Response {
    let controller = state.controller();
    let (parts, _) = request.into_parts();
    blocking_response(state.inner.control_jobs.clone(), move || {
        let _guard = state.access_guard();
        if let Some(response) = get_auth_failure(&state, &parts) {
            return response;
        }
        if state.agent_principal(auth_header(&parts)).is_none() {
            return unauthorized_response(&state, &parts);
        }
        match controller {
            Some(ctrl) => respond(
                &state,
                &parts,
                200,
                ctrl.agent_connection_posture(),
                true,
                None,
                None,
                None,
            ),
            None => respond(
                &state,
                &parts,
                503,
                json!({"error": "connection state unavailable"}),
                true,
                None,
                None,
                None,
            ),
        }
    })
    .await
}

fn parse_bool_query_flag(q: &HashMap<String, String>, key: &str) -> Result<bool, String> {
    match q.get(key).map(String::as_str) {
        None => Ok(false),
        Some("1" | "true" | "TRUE" | "True") => Ok(true),
        Some("0" | "false" | "FALSE" | "False") => Ok(false),
        _ => Err(format!("{key} must be 1, true, 0, or false")),
    }
}

async fn agent_logs(State(state): State<ApiState>, request: Request) -> Response {
    let runtime_logs = state.runtime_logs();
    let (parts, _) = request.into_parts();
    blocking_response(state.inner.control_jobs.clone(), move || {
        let _guard = state.access_guard();
        if let Some(response) = get_auth_failure(&state, &parts) {
            return response;
        }
        let Some(principal) = state.agent_principal(auth_header(&parts)) else {
            return unauthorized_response(&state, &parts);
        };
        let q = query_map(parts.uri.query());
        let kind = match q.get("kind").map(String::as_str) {
            None | Some("all") => AgentLogKind::All,
            Some("audit") => AgentLogKind::Audit,
            Some("runtime") => AgentLogKind::Runtime,
            _ => {
                return respond(
                    &state,
                    &parts,
                    400,
                    json!({"error": "kind must be all, audit, or runtime"}),
                    true,
                    None,
                    None,
                    None,
                );
            }
        };
        let limit = match q.get("limit") {
            None => DEFAULT_AGENT_LOGS_LIMIT,
            Some(raw) => match raw.parse::<usize>() {
                Ok(n) if n >= 1 => n.min(MAX_AGENT_LOGS_LIMIT),
                _ => {
                    return respond(
                        &state,
                        &parts,
                        400,
                        json!({"error": "limit must be a positive integer"}),
                        true,
                        None,
                        None,
                        None,
                    );
                }
            },
        };
        let errors_only = match parse_bool_query_flag(&q, "errors_only") {
            Ok(v) => v,
            Err(msg) => {
                return respond(
                    &state,
                    &parts,
                    400,
                    json!({"error": msg}),
                    true,
                    None,
                    None,
                    None,
                );
            }
        };
        let payload = query_agent_logs(
            state.audit(),
            runtime_logs.as_deref(),
            &principal.token_id,
            kind,
            limit,
            errors_only,
        );
        respond(&state, &parts, 200, payload, true, None, None, None)
    })
    .await
}

async fn agent_connection_switch_request(
    State(state): State<ApiState>,
    request: Request,
) -> Response {
    let controller = state.controller();
    let (parts, body) = request.into_parts();
    let body = match post_gate_limited(&state, &parts, body, 4 * 1024).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Ok(input) = serde_json::from_value::<SwitchRequestInput>(body) else {
        return post_failure(&state, &parts, 400, "invalid switch request", true).await;
    };
    blocking_response(state.inner.control_jobs.clone(), move || {
        let _guard = state.access_guard();
        let Some(principal) = state.agent_principal(auth_header(&parts)) else {
            return unauthorized_response(&state, &parts);
        };
        let Some(ctrl) = controller else {
            return respond(
                &state,
                &parts,
                503,
                json!({"error": "connection state unavailable"}),
                true,
                None,
                None,
                None,
            );
        };
        match ctrl.submit_connection_switch(&principal, input) {
            Ok(accepted) => {
                let summary = format!(
                    "awaiting_confirmation ({}): {} -> {}",
                    accepted.request_id, accepted.from_provider, accepted.to_provider
                );
                respond(
                    &state,
                    &parts,
                    202,
                    accepted,
                    true,
                    None,
                    Some(&summary),
                    None,
                )
            }
            Err(SwitchSubmitError::Invalid(message)) => respond(
                &state,
                &parts,
                400,
                json!({"error": message}),
                true,
                None,
                None,
                None,
            ),
            Err(SwitchSubmitError::AlreadyActive) => respond(
                &state,
                &parts,
                409,
                json!({
                    "error": "already_using_target_provider",
                    "message": "connection is already configured with the requested provider and port",
                }),
                true,
                None,
                None,
                None,
            ),
            Err(SwitchSubmitError::TailscaleNotReady) => respond(
                &state,
                &parts,
                409,
                tailscale_setup_guidance(),
                true,
                None,
                Some("tailscale_not_ready"),
                None,
            ),
            Err(SwitchSubmitError::CloudflareNotConfigured {
                cloudflared_cli_ready,
            }) => respond(
                &state,
                &parts,
                409,
                cloudflare_setup_guidance(cloudflared_cli_ready),
                true,
                None,
                Some("cloudflare_not_configured"),
                None,
            ),
            Err(SwitchSubmitError::PendingExists { retry_after_sec }) => respond(
                &state,
                &parts,
                409,
                json!({
                    "error": "switch_request_pending",
                    "retry_after_sec": retry_after_sec,
                    "message": "another connection switch request is already awaiting confirmation or being applied",
                }),
                true,
                None,
                Some("switch_request_pending"),
                None,
            ),
            Err(SwitchSubmitError::RateLimited) => respond(
                &state,
                &parts,
                429,
                json!({
                    "error": "rate_limited",
                    "message": "too many connection switch requests; retry later",
                }),
                true,
                None,
                Some("rate_limited"),
                None,
            ),
        }
    })
    .await
}

async fn agent_connection_switch_status(
    State(state): State<ApiState>,
    AxumPath(id): AxumPath<String>,
    request: Request,
) -> Response {
    let controller = state.controller();
    let (parts, _) = request.into_parts();
    blocking_response(state.inner.control_jobs.clone(), move || {
        let _guard = state.access_guard();
        if let Some(response) = get_auth_failure(&state, &parts) {
            return response;
        }
        let Some(principal) = state.agent_principal(auth_header(&parts)) else {
            return unauthorized_response(&state, &parts);
        };
        let Some(ctrl) = controller else {
            return respond(
                &state,
                &parts,
                503,
                json!({"error": "connection state unavailable"}),
                true,
                None,
                None,
                None,
            );
        };
        match ctrl.get_connection_switch_status(&principal.token_id, &id) {
            Some(view) => respond(&state, &parts, 200, view, true, None, Some(&id), None),
            None => respond(
                &state,
                &parts,
                404,
                json!({"error": "switch request not found"}),
                true,
                None,
                Some(&id),
                None,
            ),
        }
    })
    .await
}

async fn agent_roots(State(state): State<ApiState>, request: Request) -> Response {
    let exec = state.inner.exec.get().cloned();
    let task_state = state.clone();
    agent_metadata(state, request, move |access, principal| {
        let aliases = |operation| {
            access
                .agent_roots_for(principal, operation)
                .unwrap_or_default()
                .into_keys()
                .collect::<Vec<_>>()
        };
        let (exec_cwd_required_roots, network_roots) = access.agent_root_hints_for(principal);
        let tasks_available = task_state.agent_tasks_for(principal).is_some();
        use super::exec_policy::{DEFAULT_TIMEOUT_SEC, ExecMode, MAX_TIMEOUT_SEC};
        let enabled = exec.as_ref().is_some_and(|e| e.available_for(principal));
        let modes: Vec<_> = [
            ExecMode::Direct,
            ExecMode::Powershell,
            ExecMode::Cmd,
            ExecMode::Sh,
            ExecMode::Bash,
            ExecMode::Zsh,
        ]
        .into_iter()
        .filter(|m| m.is_supported_on_current_os())
        .collect();
        let search = aliases(Operation::Search);
        // IndexStatus also contains local storage statistics. Export only the phase.
        let index = serde_json::to_value(access.index_status()).unwrap_or_default();
        let phase = index["state"].as_str().unwrap_or("unavailable");
        let searchable = !search.is_empty() && matches!(phase, "ready" | "directory_search");
        Some(json!({
            "exec": enabled,
            "write_capabilities": {
                "max_inline_write_bytes": task_state.options().max_write,
                "raw_upload_supported": true,
                "max_raw_chunk_bytes": task_state.options().raw_chunk(),
                "max_raw_file_bytes": task_state.options().raw_file(),
                "resumable_offset": true,
                "sha256_verify": true,
            },
            "exec_capabilities": {
                "enabled": enabled,
                "default_timeout_sec": DEFAULT_TIMEOUT_SEC,
                "max_timeout_sec": MAX_TIMEOUT_SEC,
                "max_output_bytes": super::exec_runtime::MAX_STREAM_BYTES,
                "write_restricted_sandbox": true,
                "sandbox_scope": "workspace_only",
                "unsandboxed_requires_approval": true,
                "supported_modes": modes,
            },
            "search_index_status": {"state": phase, "searchable": searchable},
            "agent_tasks": tasks_available,
            "agent_task_role": tasks_available.then_some(principal.agent_task_role),
            "agent_task_modes": if tasks_available { json!(["mcp_desktop"]) } else { json!([]) },
            "agent_worktree_supported": tasks_available,
            "logs": true,
            "version": "1",
            "roots": {
                "search": search,
                "read": aliases(Operation::Read),
                "write": aliases(Operation::Write),
            },
            "exec_cwd_required_roots": exec_cwd_required_roots,
            "network_roots": network_roots,
        }))
    })
    .await
}

async fn agent_desktop(State(state): State<ApiState>, request: Request) -> Response {
    agent_metadata(state, request, |access, principal| {
        access
            .agent_desktop_for(principal)
            .map(|location| json!(location))
    })
    .await
}

async fn agent_metadata(
    state: ApiState,
    request: Request,
    data: impl FnOnce(&AccessRuntime, &AgentPrincipal) -> Option<Value> + Send + 'static,
) -> Response {
    let (parts, _) = request.into_parts();
    blocking_response(state.inner.control_jobs.clone(), move || {
        let _guard = state.access_guard();
        if let Some(response) = get_auth_failure(&state, &parts) {
            return response;
        }
        let Some(principal) = state.agent_principal(auth_header(&parts)) else {
            return unauthorized_response(&state, &parts);
        };
        match state
            .inner
            .access
            .get()
            .and_then(|access| data(access, &principal))
        {
            Some(body) => respond(&state, &parts, 200, body, true, None, None, None),
            None => access_denied(&state, &parts),
        }
    })
    .await
}

fn get_auth_failure(state: &ApiState, parts: &axum::http::request::Parts) -> Option<Response> {
    let (code, message) = match gate(state, parts) {
        Gate::Ok => {
            state.hit(true);
            return None;
        }
        Gate::NotFound => (404, "not found"),
        Gate::Unauth => (401, "unauthorized"),
        Gate::RateLimited => (429, "rate limit exceeded"),
    };
    state.hit(false);
    Some(respond(
        state,
        parts,
        code,
        json!({"error": message}),
        false,
        None,
        None,
        None,
    ))
}

#[derive(Serialize)]
struct DirectoryEntry {
    mtime: f64,
    name: String,
    size: u64,
    #[serde(rename = "type")]
    kind: &'static str,
}

#[derive(Serialize)]
struct DirectoryList {
    entries: Vec<DirectoryEntry>,
    truncated: bool,
}

fn list_sync(s: ApiState, parts: axum::http::request::Parts) -> Response {
    let _guard = s.access_guard();
    if let Some(response) = get_auth_failure(&s, &parts) {
        return response;
    }

    let q = query_map(parts.uri.query());
    let root_name = q.get("root").cloned().unwrap_or_default();
    let rel = q.get("path").cloned().unwrap_or_default();

    let resolved = match resolve_file_request(&s, &parts, &root_name, &rel, Operation::Read) {
        Ok(resolved) => resolved,
        Err(response) => return response,
    };

    // Only the first `list_max` entries in sort order are returned. Selecting
    // them while enumerating keeps memory proportional to `list_max` even for
    // a directory with millions of entries.
    let list_max = s.options().list_max;
    let prune_at = list_max.saturating_mul(2).max(list_max.saturating_add(1));
    let mut entries = Vec::new();
    let mut seen = 0usize;
    let mut truncated = false;
    let listed = handle::list(&resolved, |entry| {
        let path = resolved.path.join(&entry.name);
        if s.agent {
            if entry.is_reparse
                || s.inner
                    .access
                    .get()
                    .is_none_or(|access| access.is_protected_path(&path))
            {
                return;
            }
        } else if !s.permits_target(&path, false) {
            return;
        }
        let name = entry.name.to_string_lossy().into_owned();
        // The enumeration index preserves the previous stable order for equal keys.
        entries.push((
            (!entry.is_directory, name.to_lowercase(), seen),
            DirectoryEntry {
                name,
                mtime: entry.mtime,
                size: entry.size,
                kind: if entry.is_directory { "dir" } else { "file" },
            },
        ));
        seen += 1;
        if entries.len() >= prune_at {
            entries.select_nth_unstable_by(list_max, |a, b| a.0.cmp(&b.0));
            entries.truncate(list_max);
            truncated = true;
        }
    });
    if let Err(error) = listed {
        return file_error(&s, &parts, &root_name, &rel, error, Some("not a directory"));
    }

    if entries.len() > list_max {
        entries.select_nth_unstable_by(list_max, |a, b| a.0.cmp(&b.0));
        entries.truncate(list_max);
        truncated = true;
    }
    entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let entries = entries.into_iter().map(|(_, entry)| entry).collect();
    respond(
        &s,
        &parts,
        200,
        DirectoryList { entries, truncated },
        true,
        Some(&root_name),
        Some(&rel),
        None,
    )
}

async fn read(State(s): State<ApiState>, req: Request) -> Response {
    let (parts, _) = req.into_parts();
    blocking_response(s.inner.file_jobs.clone(), move || read_sync(s, parts)).await
}

fn file_etag(metadata: &std::fs::Metadata) -> String {
    let mtime_ns = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    format!("{}-{mtime_ns}", metadata.len())
}

fn content_type_for_path(path: &str) -> &'static str {
    let ext = Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("bmp") => "image/bmp",
        Some("svg") => "image/svg+xml",
        Some("pdf") => "application/pdf",
        Some("txt" | "md" | "log") => "text/plain; charset=utf-8",
        Some("json" | "jsonl") => "application/json; charset=utf-8",
        Some("csv") => "text/csv; charset=utf-8",
        Some("zip") => "application/zip",
        _ => "application/octet-stream",
    }
}

fn parse_raw_flag(q: &HashMap<String, String>) -> Result<bool, &'static str> {
    match q.get("raw").map(String::as_str) {
        None => Ok(false),
        Some("1" | "true" | "TRUE" | "True") => Ok(true),
        Some("0" | "false" | "FALSE" | "False") => Ok(false),
        _ => Err("raw must be 1, true, 0, or false"),
    }
}

fn parse_optional_u64(
    q: &HashMap<String, String>,
    key: &str,
    min: u64,
    err: &'static str,
) -> Result<Option<u64>, &'static str> {
    match q.get(key) {
        None => Ok(None),
        Some(raw) => match raw.parse::<u64>() {
            Ok(v) if v >= min => Ok(Some(v)),
            _ => Err(err),
        },
    }
}

fn normalize_etag(raw: &str) -> &str {
    let trimmed = raw.trim();
    let without_weak = trimmed
        .strip_prefix("W/")
        .or_else(|| trimmed.strip_prefix("w/"))
        .unwrap_or(trimmed);
    without_weak.trim().trim_matches('"')
}

fn read_too_large_response(
    s: &ApiState,
    parts: &axum::http::request::Parts,
    root_name: &str,
    rel: &str,
    size: Option<u64>,
    max_bytes: u64,
) -> Response {
    let body = if s.agent {
        let msg = match size {
            Some(bytes) => format!(
                "file too large ({bytes} bytes); max whole-file read is {max_bytes} bytes; retry with offset and limit"
            ),
            None => format!(
                "file too large; max whole-file read is {max_bytes} bytes; retry with offset and limit"
            ),
        };
        let mut obj = json!({
            "error": msg,
            "max_bytes": max_bytes,
            "chunked_supported": true,
            "recommended_limit": s.options().default_chunk_read,
            "raw_supported": true,
            "recommended_raw_limit": s.options().max_chunk_read,
        });
        if let Some(bytes) = size {
            obj["size"] = json!(bytes);
        }
        obj
    } else {
        let msg = match size {
            Some(bytes) => format!("file too large ({bytes} bytes)"),
            None => "file too large".to_string(),
        };
        json!({"error": msg})
    };
    respond(s, parts, 413, body, true, Some(root_name), Some(rel), None)
}

fn read_sync(s: ApiState, parts: axum::http::request::Parts) -> Response {
    use std::io::{Read, Seek, SeekFrom};

    let _guard = s.access_guard();
    if let Some(response) = get_auth_failure(&s, &parts) {
        return response;
    }
    let q = query_map(parts.uri.query());
    let root_name = q.get("root").cloned().unwrap_or_default();
    let rel = q.get("path").cloned().unwrap_or_default();

    let (offset_param, limit_param, raw_mode, if_match) = if s.agent {
        let offset =
            match parse_optional_u64(&q, "offset", 0, "offset must be a non-negative integer") {
                Ok(v) => v,
                Err(msg) => {
                    return respond(
                        &s,
                        &parts,
                        400,
                        json!({"error": msg}),
                        true,
                        Some(&root_name),
                        Some(&rel),
                        None,
                    );
                }
            };
        let limit = match parse_optional_u64(&q, "limit", 1, "limit must be a positive integer") {
            Ok(v) => v,
            Err(msg) => {
                return respond(
                    &s,
                    &parts,
                    400,
                    json!({"error": msg}),
                    true,
                    Some(&root_name),
                    Some(&rel),
                    None,
                );
            }
        };
        let raw = match parse_raw_flag(&q) {
            Ok(v) => v,
            Err(msg) => {
                return respond(
                    &s,
                    &parts,
                    400,
                    json!({"error": msg}),
                    true,
                    Some(&root_name),
                    Some(&rel),
                    None,
                );
            }
        };
        let if_match = q
            .get("if_match")
            .filter(|v| !v.is_empty())
            .cloned()
            .or_else(|| {
                parts
                    .headers
                    .get(header::IF_MATCH)
                    .and_then(|v| v.to_str().ok())
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_string)
            });
        (offset, limit, raw, if_match)
    } else {
        (None, None, false, None)
    };

    let resolved = match resolve_file_request(&s, &parts, &root_name, &rel, Operation::Read) {
        Ok(resolved) => resolved,
        Err(response) => return response,
    };

    let mut file = match handle::read(&resolved) {
        Ok(file) => file,
        Err(error) => return file_error(&s, &parts, &root_name, &rel, error, Some("not a file")),
    };
    let metadata = match file.metadata() {
        Ok(metadata) => metadata,
        Err(error) => {
            return respond(
                &s,
                &parts,
                500,
                json!({"error": error.to_string()}),
                true,
                Some(&root_name),
                Some(&rel),
                None,
            );
        }
    };
    let size = metadata.len();
    let etag = file_etag(&metadata);

    if let Some(expected) = if_match.as_deref()
        && normalize_etag(expected) != etag
    {
        return respond(
            &s,
            &parts,
            409,
            json!({
                "error": "file changed; retry",
                "etag": etag,
                "total_size": size,
            }),
            true,
            Some(&root_name),
            Some(&rel),
            None,
        );
    }

    let chunked = s.agent && (offset_param.is_some() || limit_param.is_some());

    if s.agent && (chunked || raw_mode) {
        let chunk_offset = offset_param.unwrap_or(0);
        if chunk_offset > size {
            return respond(
                &s,
                &parts,
                416,
                json!({
                    "error": "offset exceeds file size",
                    "offset": chunk_offset,
                    "total_size": size,
                }),
                true,
                Some(&root_name),
                Some(&rel),
                None,
            );
        }
        let max_allowed = if raw_mode {
            s.options().max_raw_read
        } else {
            s.options().max_chunk_read
        };
        if raw_mode && !chunked && size > max_allowed {
            return read_too_large_response(&s, &parts, &root_name, &rel, Some(size), max_allowed);
        }
        let to_read = if chunked {
            limit_param
                .unwrap_or(s.options().default_chunk_read)
                .min(max_allowed)
        } else {
            max_allowed.saturating_add(1)
        };
        let remaining = size.saturating_sub(chunk_offset);
        let prealloc = remaining.min(to_read).min(max_allowed) as usize;
        let data = match (|| -> std::io::Result<Vec<u8>> {
            if chunk_offset > 0 {
                file.seek(SeekFrom::Start(chunk_offset))?;
            }
            let mut data = Vec::with_capacity(prealloc);
            (&file).take(to_read).read_to_end(&mut data)?;
            Ok(data)
        })() {
            Ok(d) => d,
            Err(e) => {
                return respond(
                    &s,
                    &parts,
                    500,
                    json!({"error": e.to_string()}),
                    true,
                    Some(&root_name),
                    Some(&rel),
                    None,
                );
            }
        };
        if !chunked && data.len() as u64 > max_allowed {
            return read_too_large_response(&s, &parts, &root_name, &rel, None, max_allowed);
        }
        if let Ok(after) = file.metadata() {
            let after_etag = file_etag(&after);
            if after_etag != etag {
                return respond(
                    &s,
                    &parts,
                    409,
                    json!({
                        "error": "file changed; retry",
                        "etag": after_etag,
                        "total_size": after.len(),
                    }),
                    true,
                    Some(&root_name),
                    Some(&rel),
                    None,
                );
            }
        }
        let bytes_read = data.len() as u64;
        let next_offset = chunk_offset.saturating_add(bytes_read);
        let has_more = next_offset < size;
        if raw_mode {
            record_response(
                &s,
                &parts,
                200,
                true,
                Some(&root_name),
                Some(&rel),
                Some(bytes_read),
                None,
                None,
            );
            return Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, content_type_for_path(&rel))
                .header(header::CACHE_CONTROL, "no-store")
                // The declared type is derived from the file name only; stop
                // clients from sniffing file content into an active type.
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
                .header(header::ETAG, format!("\"{etag}\""))
                .header("x-file-total-size", size.to_string())
                .header("x-file-offset", chunk_offset.to_string())
                .header("x-file-bytes-read", bytes_read.to_string())
                .header("x-file-next-offset", next_offset.to_string())
                .header("x-file-has-more", if has_more { "true" } else { "false" })
                .body(Body::from(data))
                .unwrap();
        }
        let encoded = B64.encode(&data);
        drop(data);
        return respond(
            &s,
            &parts,
            200,
            json!({
                "encoding": "base64",
                "content": encoded,
                "offset": chunk_offset,
                "bytes_read": bytes_read,
                "total_size": size,
                "next_offset": next_offset,
                "has_more": has_more,
                "etag": etag,
            }),
            true,
            Some(&root_name),
            Some(&rel),
            Some(bytes_read),
        );
    }

    let max_read = if s.agent {
        s.options().max_agent_read
    } else {
        s.options().max_read
    };
    if size > max_read {
        return read_too_large_response(&s, &parts, &root_name, &rel, Some(size), max_read);
    }
    let data = match (|| -> std::io::Result<Vec<u8>> {
        let mut data = Vec::with_capacity(size as usize);
        file.take(max_read.saturating_add(1))
            .read_to_end(&mut data)?;
        Ok(data)
    })() {
        Ok(d) => d,
        Err(e) => {
            return respond(
                &s,
                &parts,
                500,
                json!({"error": e.to_string()}),
                true,
                Some(&root_name),
                Some(&rel),
                None,
            );
        }
    };
    let n = data.len() as u64;
    if n > max_read {
        return read_too_large_response(&s, &parts, &root_name, &rel, None, max_read);
    }
    let version = s.agent.then(|| edit_version(&data));
    let mut body = match String::from_utf8(data) {
        Ok(text) => json!({"encoding": "text", "content": text}),
        Err(e) => {
            let bytes = e.into_bytes();
            let encoded = B64.encode(&bytes);
            drop(bytes);
            json!({"encoding": "base64", "content": encoded})
        }
    };
    if let Some(version) = version {
        body["edit_version"] = json!(version);
    }
    respond(
        &s,
        &parts,
        200,
        body,
        true,
        Some(&root_name),
        Some(&rel),
        Some(n),
    )
}

// ---------- POST ----------

async fn post_failure(
    state: &ApiState,
    parts: &axum::http::request::Parts,
    code: u16,
    message: &'static str,
    authed: bool,
) -> Response {
    let state = state.clone();
    let parts = parts.clone();
    blocking_response(state.inner.control_jobs.clone(), move || {
        respond(
            &state,
            &parts,
            code,
            json!({"error": message}),
            authed,
            None,
            None,
            None,
        )
    })
    .await
}

/// 不携带内容的 POST 前置：鉴权（仅失败时计入限流）→ 元数据体积检查 → JSON 解析。
async fn post_gate(
    s: &ApiState,
    parts: &axum::http::request::Parts,
    body: Body,
) -> Result<Value, Response> {
    post_gate_limited(s, parts, body, MAX_METADATA_REQUEST_BYTES).await
}

/// 写入路由的请求体上限：按解码后的上限反推 Base64 长度，再留出 JSON 元数据余量。
/// Base64 把 3 字节编码成 4 字节，所以 10 MiB 内容在请求体里约占 13.3 MiB。
fn encoded_write_limit(max_write: u64) -> usize {
    let encoded = max_write.saturating_add(2) / 3;
    usize::try_from(encoded.saturating_mul(4))
        .unwrap_or(usize::MAX)
        .saturating_add(MAX_METADATA_REQUEST_BYTES)
}

/// 写入专用前置：体积检查放行编码后的满额内容，解码后的 10 MiB 上限仍单独校验。
async fn write_gate(
    s: &ApiState,
    parts: &axum::http::request::Parts,
    body: Body,
) -> Result<Value, Response> {
    post_gate_limited(s, parts, body, encoded_write_limit(s.options().max_write)).await
}

async fn post_gate_limited(
    s: &ApiState,
    parts: &axum::http::request::Parts,
    body: Body,
    limit: usize,
) -> Result<Value, Response> {
    match gate(s, parts) {
        Gate::Ok => {}
        Gate::Unauth => {
            s.hit(false);
            return Err(post_failure(s, parts, 401, "unauthorized", false).await);
        }
        Gate::RateLimited => {
            s.hit(false);
            return Err(post_failure(s, parts, 429, "rate limit exceeded", false).await);
        }
        Gate::NotFound => {
            s.hit(false);
            return Err(post_failure(s, parts, 404, "not found", false).await);
        }
    }
    s.hit(true);

    let bytes = match to_bytes(body, limit).await {
        Ok(b) => b,
        Err(_) => {
            return Err(post_failure(s, parts, 413, "payload too large", true).await);
        }
    };
    let body: Value = if bytes.is_empty() {
        json!({})
    } else {
        match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(_) => {
                return Err(post_failure(s, parts, 400, "invalid json", true).await);
            }
        }
    };
    Ok(body)
}

async fn agent_exec_submit(State(state): State<ApiState>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let body = match post_gate_limited(&state, &parts, body, MAX_METADATA_REQUEST_BYTES).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Ok(exec_req) = serde_json::from_value::<ExecRequest>(body) else {
        return post_failure(&state, &parts, 400, "invalid exec request", true).await;
    };
    let Some(exec) = state.inner.exec.get().cloned() else {
        return post_failure(&state, &parts, 403, "exec_disabled", true).await;
    };
    let client = client_of(&parts);
    let wait_ms = exec_req.wait_ms;
    let wait_for_approval = exec_req.wait_for_approval;
    let submitted_job: Arc<std::sync::Mutex<Option<(String, String, ExecJobStatus)>>> =
        Arc::new(std::sync::Mutex::new(None));
    let submitted_job_sink = submitted_job.clone();
    let exec_for_wait = exec.clone();
    let submit_parts = parts.clone();
    let submit_state = state.clone();
    let mut response = blocking_response(state.inner.file_jobs.clone(), move || {
        let _guard = submit_state.access_guard();
        let Some(principal) = submit_state.agent_principal(auth_header(&submit_parts)) else {
            return unauthorized_response(&submit_state, &submit_parts);
        };
        let Some(guard) = _guard else {
            return json_resp(403, &json!({"error":"command execution unavailable"}));
        };
        match exec.submit(&principal, exec_req, guard, &client) {
            Ok((code, view)) => {
                let should_wait = match view.status {
                    ExecJobStatus::Running => wait_ms != Some(0),
                    ExecJobStatus::AwaitingApproval => wait_for_approval && wait_ms != Some(0),
                    _ => false,
                };
                if should_wait {
                    *submitted_job_sink.lock().unwrap() =
                        Some((principal.token_id.clone(), view.job_id.clone(), view.status));
                }
                let mut response = json_resp(code, &view);
                response.headers_mut().insert(
                    header::CACHE_CONTROL,
                    header::HeaderValue::from_static("no-store"),
                );
                response
            }
            Err(ExecSubmitError::Disabled) => respond(
                &submit_state,
                &submit_parts,
                403,
                json!({"error": "exec_disabled", "message": "command execution is disabled"}),
                true,
                None,
                None,
                None,
            ),
            Err(ExecSubmitError::Forbidden(message)) => respond(
                &submit_state,
                &submit_parts,
                403,
                json!({"error": message}),
                true,
                None,
                None,
                None,
            ),
            Err(ExecSubmitError::Invalid(message)) => respond(
                &submit_state,
                &submit_parts,
                400,
                json!({"error": message}),
                true,
                None,
                None,
                None,
            ),
            Err(ExecSubmitError::Busy) => respond(
                &submit_state,
                &submit_parts,
                429,
                json!({"error": "too many commands running; retry shortly"}),
                true,
                None,
                None,
                None,
            ),
            Err(ExecSubmitError::TooManyPendingApprovals) => respond(
                &submit_state,
                &submit_parts,
                429,
                json!({"error": "too many pending approvals; wait for approval or expiry"}),
                true,
                None,
                None,
                None,
            ),
        }
    })
    .await;
    // The submit wait runs here, after the file_jobs permit has been released,
    // so a waiting submit never queues /read, /write, or /list behind it.
    let submitted = submitted_job.lock().unwrap().take();
    if let Some((token_id, job_id, initial_status)) = submitted {
        if initial_status == ExecJobStatus::Running && !wait_for_approval {
            let waited = tokio::task::spawn_blocking(move || {
                exec_for_wait.wait_for_job(&token_id, &job_id, wait_ms);
                exec_for_wait.get_job_for(&token_id, &job_id)
            })
            .await
            .ok()
            .flatten();
            if let Some(view) = waited {
                let code = if view.status.is_terminal() { 200 } else { 202 };
                response = exec_no_store_response(code, &view);
            }
        } else if wait_for_approval {
            let capped_ms = wait_ms.unwrap_or(20_000).min(MAX_STATUS_WAIT_MS);
            if capped_ms > 0 {
                if let Some((view, rx, expires)) =
                    exec_for_wait.subscribe_job_for(&token_id, &job_id)
                {
                    match wait_exec_job_view(
                        &state,
                        &parts,
                        &exec_for_wait,
                        &token_id,
                        &job_id,
                        view,
                        rx,
                        expires,
                        capped_ms,
                    )
                    .await
                    {
                        Ok(waited_view) => {
                            let code = if waited_view.status.is_terminal() {
                                200
                            } else {
                                202
                            };
                            response = exec_no_store_response(code, &waited_view);
                        }
                        Err(err_resp) => {
                            if err_resp.status() == StatusCode::UNAUTHORIZED {
                                response = *err_resp;
                            }
                        }
                    }
                } else if !state.check_auth_readonly(auth_header(&parts)) {
                    let state = state.clone();
                    let parts = parts.clone();
                    response = blocking_response(state.inner.control_jobs.clone(), move || {
                        unauthorized_response(&state, &parts)
                    })
                    .await;
                }
            }
        }
    }
    response
}

fn exec_no_store_response(code: u16, view: &impl Serialize) -> Response {
    let mut response = json_resp(code, view);
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

#[allow(clippy::too_many_arguments)]
async fn wait_exec_job_view(
    state: &ApiState,
    parts: &axum::http::request::Parts,
    exec: &Arc<ExecRuntime>,
    token_id: &str,
    job_id: &str,
    mut current_view: crate::core::exec_runtime::ExecJobView,
    mut rx: tokio::sync::watch::Receiver<u64>,
    mut current_expires: Option<Instant>,
    wait_ms: u64,
) -> Result<crate::core::exec_runtime::ExecJobView, Box<Response>> {
    if !state.check_auth_readonly(auth_header(parts)) {
        let state = state.clone();
        let parts = parts.clone();
        return Err(Box::new(
            blocking_response(state.inner.control_jobs.clone(), move || {
                unauthorized_response(&state, &parts)
            })
            .await,
        ));
    }
    if wait_ms == 0 || current_view.status.is_terminal() {
        return Ok(current_view);
    }

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(wait_ms);
    loop {
        let now_tokio = tokio::time::Instant::now();
        if now_tokio >= deadline {
            break;
        }
        let step_deadline = if current_view.status == ExecJobStatus::AwaitingApproval {
            if let Some(exp) = current_expires {
                let remaining = exp.saturating_duration_since(Instant::now());
                deadline.min(now_tokio + remaining + std::time::Duration::from_millis(15))
            } else {
                deadline
            }
        } else {
            deadline
        };

        let waited = tokio::time::timeout_at(step_deadline, rx.changed()).await;

        if !state.check_auth_readonly(auth_header(parts)) {
            let state = state.clone();
            let parts = parts.clone();
            return Err(Box::new(
                blocking_response(state.inner.control_jobs.clone(), move || {
                    unauthorized_response(&state, &parts)
                })
                .await,
            ));
        }

        let Some((next_view, next_expires)) = exec.get_job_with_expiry_for(token_id, job_id) else {
            let state = state.clone();
            let parts = parts.clone();
            return Err(Box::new(
                blocking_response(state.inner.control_jobs.clone(), move || {
                    respond(
                        &state,
                        &parts,
                        404,
                        json!({"error": "job not found"}),
                        true,
                        None,
                        None,
                        None,
                    )
                })
                .await,
            ));
        };
        current_view = next_view;
        current_expires = next_expires;

        if current_view.status.is_terminal() {
            break;
        }
        match waited {
            Ok(Ok(())) => continue,
            Ok(Err(_)) | Err(_) => break,
        }
    }

    Ok(current_view)
}

async fn agent_exec_status(
    State(state): State<ApiState>,
    AxumPath(job_id): AxumPath<String>,
    request: Request,
) -> Response {
    let (parts, _) = request.into_parts();
    let wait_ms = query_map(parts.uri.query())
        .get("wait_ms")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0)
        .min(MAX_STATUS_WAIT_MS);

    let Ok(slot) = state.inner.control_jobs.clone().acquire_owned().await else {
        return json_resp(500, &json!({"error": "file service unavailable"}));
    };
    let init_state = state.clone();
    let init_parts = parts.clone();
    let init_job_id = job_id.clone();
    let initial = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let _guard = init_state.access_guard();
        if let Some(response) = get_auth_failure(&init_state, &init_parts) {
            return Err(response);
        }
        let Some(principal) = init_state.agent_principal(auth_header(&init_parts)) else {
            return Err(unauthorized_response(&init_state, &init_parts));
        };
        let Some(exec) = init_state.inner.exec.get().cloned() else {
            return Err(respond(
                &init_state,
                &init_parts,
                403,
                json!({"error": "exec_disabled", "message": "command execution is disabled"}),
                true,
                None,
                None,
                None,
            ));
        };
        match exec.subscribe_job_for(&principal.token_id, &init_job_id) {
            Some((view, rx, approval_expires)) => {
                Ok((exec, principal.token_id, view, rx, approval_expires))
            }
            None => Err(respond(
                &init_state,
                &init_parts,
                404,
                json!({"error": "job not found"}),
                true,
                None,
                None,
                None,
            )),
        }
    })
    .await
    .unwrap_or_else(|_| {
        Err(json_resp(
            500,
            &json!({"error": "file service unavailable"}),
        ))
    });

    let (exec, token_id, current_view, rx, current_expires) = match initial {
        Ok(sub) => sub,
        Err(response) => return response,
    };

    match wait_exec_job_view(
        &state,
        &parts,
        &exec,
        &token_id,
        &job_id,
        current_view,
        rx,
        current_expires,
        wait_ms,
    )
    .await
    {
        Ok(view) => exec_no_store_response(200, &view),
        Err(response) => *response,
    }
}

async fn agent_exec_cancel(
    State(state): State<ApiState>,
    AxumPath(job_id): AxumPath<String>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    if let Err(response) = post_gate_limited(&state, &parts, body, 512).await {
        return response;
    }
    blocking_response(state.inner.control_jobs.clone(), move || {
        let _guard = state.access_guard();
        let Some(principal) = state.agent_principal(auth_header(&parts)) else {
            return unauthorized_response(&state, &parts);
        };
        let Some(exec) = state.inner.exec.get() else {
            return respond(
                &state,
                &parts,
                403,
                json!({"error": "exec_disabled", "message": "command execution is disabled"}),
                true,
                None,
                None,
                None,
            );
        };
        match exec.cancel_job_for(&principal.token_id, &job_id) {
            Some(view) => respond(&state, &parts, 200, view, true, None, Some(&job_id), None),
            None => respond(
                &state,
                &parts,
                404,
                json!({"error": "job not found"}),
                true,
                None,
                Some(&job_id),
                None,
            ),
        }
    })
    .await
}

fn task_unavailable(reason: AgentTaskUnavailableReason) -> Value {
    use AgentTaskUnavailableReason::*;
    let (error, message) = match reason {
        Disabled => ("agent_tasks_disabled", "agent tasks are disabled"),
        Scope => (
            "token_agent_tasks_scope_disabled",
            "token does not have agent_tasks permission enabled",
        ),
        WritableRoot => (
            "token_missing_writable_root",
            "token requires at least one non-network local directory with both read and write permissions to create or manage tasks",
        ),
        ReadableRoot => (
            "token_missing_readable_root",
            "assistant_only token requires at least one readable non-network local directory",
        ),
    };
    json!({"error":error,"message":message})
}

fn task_unavailable_response(
    state: &ApiState,
    parts: &axum::http::request::Parts,
    id: Option<&str>,
    reason: AgentTaskUnavailableReason,
) -> Response {
    respond(
        state,
        parts,
        403,
        task_unavailable(reason),
        true,
        None,
        id,
        None,
    )
}

fn task_error_response(
    state: &ApiState,
    parts: &axum::http::request::Parts,
    task_id: Option<&str>,
    err: TaskError,
) -> Response {
    let (code, body) = match err {
        TaskError::Disabled => (403, task_unavailable(AgentTaskUnavailableReason::Disabled)),
        TaskError::Forbidden(m) => (403, json!({"error": m})),
        TaskError::Invalid(m) => (400, json!({"error": m})),
        TaskError::NotFound => (404, json!({"error": "task not found"})),
        TaskError::Conflict(m) => (409, json!({"error": m})),
        TaskError::Busy(m) => (429, json!({"error": m})),
        TaskError::Internal(m) => (500, json!({"error": m})),
    };
    respond(state, parts, code, body, true, None, task_id, None)
}

enum TaskInspection {
    PendingResults,
    List,
    Spaces,
    Feed,
}

async fn agent_task_capabilities(State(state): State<ApiState>, request: Request) -> Response {
    let (parts, _) = request.into_parts();
    blocking_response(state.inner.control_jobs.clone(), move || {
        // The normal gate persists first/last use. Capability polling only
        // authenticates against the current in-memory Agent token store.
        let _guard = state.access_guard();
        let Some(principal) = state.agent_principal(auth_header(&parts)) else {
            state.hit(false);
            return if allow_unauth(&state, &client_of(&parts)) {
                exec_no_store_response(401, &json!({"error":"unauthorized"}))
            } else {
                exec_no_store_response(429, &json!({"error":"rate limit exceeded"}))
            };
        };
        state.hit(true);
        let tasks = match state.agent_tasks_check_for(&principal) {
            Ok(tasks) => tasks,
            Err(reason) => return exec_no_store_response(403, &task_unavailable(reason)),
        };
        let caps = state
            .inner
            .task_capabilities
            .get()
            .map(|read| read())
            .unwrap_or_default();
        exec_no_store_response(
            200,
            &json!({
                "protocol_version": 1,
                "features": {"target_worker": true, "space_policy": true, "pending_results": true, "result_ack": true},
                "auto_dispatch_enabled": caps.enabled,
                "default_worker": caps.default_worker,
                "available_workers": caps.available_workers,
                "connected_mcp_workers": caps.connected_mcp_workers,
                "custom_mcp_workers": tasks.exposed_active_custom_mcp_workers(),
            }),
        )
    })
    .await
}

async fn agent_task_list(State(state): State<ApiState>, request: Request) -> Response {
    inspect_agent_tasks(state, request, TaskInspection::List).await
}
async fn agent_task_pending_results(State(state): State<ApiState>, request: Request) -> Response {
    inspect_agent_tasks(state, request, TaskInspection::PendingResults).await
}
async fn agent_task_spaces(State(state): State<ApiState>, request: Request) -> Response {
    inspect_agent_tasks(state, request, TaskInspection::Spaces).await
}
async fn agent_task_feed(State(state): State<ApiState>, request: Request) -> Response {
    inspect_agent_tasks(state, request, TaskInspection::Feed).await
}
fn parse_task_query(
    q: &HashMap<String, String>,
) -> Result<super::agent_tasks::runtime::TaskQuery, String> {
    let number = |key: &str| {
        q.get(key)
            .map(|s| s.parse::<u64>().map_err(|_| format!("invalid {key}")))
            .transpose()
    };
    Ok(super::agent_tasks::runtime::TaskQuery {
        space_id: q.get("space_id").cloned(),
        status: q
            .get("status")
            .map(|s| serde_json::from_value(json!(s)))
            .transpose()
            .map_err(|_| "invalid status")?,
        direction: q
            .get("direction")
            .map(|s| serde_json::from_value(json!(s)))
            .transpose()
            .map_err(|_| "invalid direction")?,
        needs_attention: parse_bool_query_flag(q, "needs_attention")?,
        decisions_only: parse_bool_query_flag(q, "decisions_only")?,
        include_archived: parse_bool_query_flag(q, "include_archived")?,
        limit: number("limit")?.map(|n| n.min(100) as usize),
        since_seq: number("since_seq")?.unwrap_or(0),
        wait_ms: number("wait_ms")?.unwrap_or(0).min(MAX_TASK_WAIT_MS),
    })
}

async fn inspect_agent_tasks(state: ApiState, request: Request, mode: TaskInspection) -> Response {
    let (parts, _) = request.into_parts();
    blocking_response(state.inner.control_jobs.clone(), move || {
        let guard = state.access_guard();
        if let Some(resp) = get_auth_failure(&state, &parts) {
            return resp;
        }
        let Some(principal) = state.agent_principal(auth_header(&parts)) else {
            return unauthorized_response(&state, &parts);
        };
        let tasks = match state.agent_tasks_check_for(&principal) {
            Ok(tasks) => tasks,
            Err(reason) => {
                return task_unavailable_response(&state, &parts, None, reason);
            }
        };
        if matches!(mode, TaskInspection::PendingResults)
            && principal.agent_task_role == AgentTaskRole::AssistantOnly
        {
            return task_error_response(
                &state,
                &parts,
                None,
                TaskError::Forbidden("assistant_only cannot access pending results".into()),
            );
        }
        if matches!(mode, TaskInspection::Spaces) {
            return exec_no_store_response(200, &tasks.spaces_for(&principal.token_id));
        }
        let q = match parse_task_query(&query_map(parts.uri.query())) {
            Ok(q) => q,
            Err(e) => return task_error_response(&state, &parts, None, TaskError::Invalid(e)),
        };
        if matches!(mode, TaskInspection::PendingResults) {
            return exec_no_store_response(
                200,
                &tasks.pending_results(&principal.token_id, q.space_id.as_deref(), q.limit),
            );
        }
        let feed = matches!(mode, TaskInspection::Feed);
        // Keep one of the four control slots free for replies/cancellation. Never
        // hold the access read guard across a poll that could delay revocation.
        static POLLS: Semaphore = Semaphore::const_new(3);
        let _poll = if feed && q.wait_ms > 0 {
            let Ok(slot) = POLLS.try_acquire() else {
                return task_error_response(
                    &state,
                    &parts,
                    None,
                    TaskError::Busy("too many waiting feeds".into()),
                );
            };
            Some(slot)
        } else {
            None
        };
        let mut q = q;
        let _guard = if feed && q.wait_ms > 0 {
            drop(guard);
            // The poll is only a wake-up. Project again under the current grant, including narrowed roots.
            let _ = tasks.inspect_tasks(&principal.token_id, &q, feed);
            q.wait_ms = 0;
            let current = state.access_guard();
            if !state
                .agent_principal(auth_header(&parts))
                .is_some_and(|p| p.token_id == principal.token_id && tasks.available_for(&p))
            {
                return unauthorized_response(&state, &parts);
            }
            current
        } else {
            guard
        };
        match tasks.inspect_tasks(&principal.token_id, &q, feed) {
            Ok(view) => exec_no_store_response(200, &view),
            Err(e) => task_error_response(&state, &parts, None, e),
        }
    })
    .await
}

async fn agent_task_ack(
    State(state): State<ApiState>,
    AxumPath(task_id): AxumPath<String>,
    request: Request,
) -> Response {
    acknowledge_task(state, task_id, request, false).await
}

async fn agent_task_result_ack(
    State(state): State<ApiState>,
    AxumPath(task_id): AxumPath<String>,
    request: Request,
) -> Response {
    acknowledge_task(state, task_id, request, true).await
}

async fn acknowledge_task(
    state: ApiState,
    task_id: String,
    request: Request,
    result_ack: bool,
) -> Response {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Ack {
        note: Option<String>,
    }
    let (parts, body) = request.into_parts();
    let body = match post_gate_limited(&state, &parts, body, 4096).await {
        Ok(body) => body,
        Err(resp) => return resp,
    };
    let Ok(req) = serde_json::from_value::<Ack>(body) else {
        return post_failure(&state, &parts, 400, "invalid acknowledgement", true).await;
    };
    blocking_response(state.inner.control_jobs.clone(), move || {
        let _guard = state.access_guard();
        let Some(principal) = state.agent_principal(auth_header(&parts)) else {
            return unauthorized_response(&state, &parts);
        };
        let tasks = match state.agent_tasks_check_for(&principal) {
            Ok(tasks) => tasks,
            Err(reason) => {
                return task_unavailable_response(&state, &parts, Some(&task_id), reason);
            }
        };
        if principal.agent_task_role == AgentTaskRole::AssistantOnly {
            return task_error_response(
                &state,
                &parts,
                Some(&task_id),
                TaskError::Forbidden("assistant_only cannot acknowledge tasks or results".into()),
            );
        }
        if result_ack {
            return match tasks.ack_result(&principal.token_id, &task_id, req.note.as_deref()) {
                Ok(view) => exec_no_store_response(200, &view),
                Err(TaskError::Internal(_)) => {
                    exec_no_store_response(500, &json!({"error":"result_ack_failed"}))
                }
                Err(e) => task_error_response(&state, &parts, Some(&task_id), e),
            };
        }
        match tasks.ack_task(&principal.token_id, &task_id, req.note.as_deref()) {
            Ok(view) => exec_no_store_response(200, &view),
            Err(e) => task_error_response(&state, &parts, Some(&task_id), e),
        }
    })
    .await
}

/// 逆向交接：Muse 把处理结果交回本机 Agent（未签收时一并签收）。
async fn agent_task_muse_result(
    State(state): State<ApiState>,
    AxumPath(task_id): AxumPath<String>,
    request: Request,
) -> Response {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct MuseResultRequest {
        summary: String,
        #[serde(default)]
        outcome: super::agent_tasks::model::MuseResultOutcome,
    }
    let (parts, body) = request.into_parts();
    let body = match post_gate_limited(&state, &parts, body, 64 * 1024).await {
        Ok(body) => body,
        Err(resp) => return resp,
    };
    let Ok(req) = serde_json::from_value::<MuseResultRequest>(body) else {
        return post_failure(&state, &parts, 400, "invalid Muse result", true).await;
    };
    blocking_response(state.inner.control_jobs.clone(), move || {
        let _guard = state.access_guard();
        let Some(principal) = state.agent_principal(auth_header(&parts)) else {
            return unauthorized_response(&state, &parts);
        };
        let tasks = match state.agent_tasks_check_for(&principal) {
            Ok(tasks) => tasks,
            Err(reason) => {
                return task_unavailable_response(&state, &parts, Some(&task_id), reason);
            }
        };
        if principal.agent_task_role == AgentTaskRole::AssistantOnly {
            return task_error_response(
                &state,
                &parts,
                Some(&task_id),
                TaskError::Forbidden("assistant_only cannot submit results".into()),
            );
        }
        match tasks.submit_muse_result(&principal.token_id, &task_id, req.outcome, &req.summary) {
            Ok(view) => exec_no_store_response(200, &view),
            Err(e) => task_error_response(&state, &parts, Some(&task_id), e),
        }
    })
    .await
}

const MAX_FIELD_ERRORS: usize = 16;
const MAX_REPORTED_FIELD_NAME_LEN: usize = 32;

const AGENT_TASK_SUBMIT_KNOWN_FIELDS: &[&str] = &[
    "target_worker",
    "target_agent",
    "title",
    "goal",
    "root",
    "cwd",
    "acceptance_criteria",
    "out_of_scope",
    "scope_paths",
    "context_refs",
    "instructions",
    "require_plan_review",
    "workspace_mode",
    "space",
    "parent_task_id",
    "depends_on",
    "timeout_sec",
    "max_revisions",
    "idempotency_key",
];

const AGENT_TASK_REPLY_KNOWN_FIELDS: &[&str] = &[
    "action",
    "message",
    "failed_criteria",
    "selected_option_index",
    "stance",
    "referenced_guardrails",
    "suggested_options",
    "expected_review_seq",
];

const WORKSPACE_MODE_VALUES: &str = "inplace, managed_worktree, external_worktree";
const REPLY_ACTION_VALUES: &str =
    "requeue, comment, advise, answer, approve_plan, reject_plan, accept, request_revision";
const ADVICE_STANCE_VALUES: &str = "support, caution, concern";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
struct FieldError {
    field: String,
    code: &'static str,
    message: String,
}

fn push_field_error(
    errors: &mut Vec<FieldError>,
    field: impl Into<String>,
    code: &'static str,
    message: impl Into<String>,
) {
    if errors.len() < MAX_FIELD_ERRORS {
        errors.push(FieldError {
            field: field.into(),
            code,
            message: message.into(),
        });
    }
}

fn sanitize_unknown_field_name(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let has_token_prefix = raw.len() >= 4
        && (raw.as_bytes()[..4].eq_ignore_ascii_case(b"mfa_")
            || raw.as_bytes()[..4].eq_ignore_ascii_case(b"mas_"));
    if !bytes.is_empty()
        && bytes.len() <= MAX_REPORTED_FIELD_NAME_LEN
        && !has_token_prefix
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
    {
        raw.to_owned()
    } else {
        "<redacted>".to_owned()
    }
}

fn push_unknown_fields(
    map: &Map<String, Value>,
    known: &[&str],
    message: &str,
    errors: &mut Vec<FieldError>,
) {
    let mut unknown_keys: Vec<&str> = map
        .keys()
        .map(String::as_str)
        .filter(|key| !known.contains(key))
        .collect();
    unknown_keys.sort_unstable();
    let mut saw_redacted = false;
    for key in unknown_keys {
        if errors.len() >= MAX_FIELD_ERRORS {
            break;
        }
        let field = sanitize_unknown_field_name(key);
        if field == "<redacted>" {
            if saw_redacted {
                continue;
            }
            saw_redacted = true;
        }
        push_field_error(errors, field, "unknown_field", message);
    }
}

fn check_required_string(map: &Map<String, Value>, field: &str, errors: &mut Vec<FieldError>) {
    match map.get(field) {
        None => push_field_error(
            errors,
            field,
            "missing_field",
            "required string field is missing",
        ),
        Some(Value::String(_)) => {}
        Some(_) => push_field_error(errors, field, "invalid_type", "expected string"),
    }
}

fn check_default_string(map: &Map<String, Value>, field: &str, errors: &mut Vec<FieldError>) {
    if let Some(value) = map.get(field)
        && !value.is_string()
    {
        push_field_error(errors, field, "invalid_type", "expected string");
    }
}

fn check_optional_string(map: &Map<String, Value>, field: &str, errors: &mut Vec<FieldError>) {
    if let Some(value) = map.get(field)
        && !value.is_null()
        && !value.is_string()
    {
        push_field_error(errors, field, "invalid_type", "expected string or null");
    }
}

fn check_string_array_value(field: &str, value: &Value, errors: &mut Vec<FieldError>) {
    if errors.len() >= MAX_FIELD_ERRORS {
        return;
    }
    match value {
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                if !item.is_string() {
                    push_field_error(
                        errors,
                        format!("{field}[{idx}]"),
                        "invalid_type",
                        "expected string",
                    );
                    if errors.len() >= MAX_FIELD_ERRORS {
                        break;
                    }
                }
            }
        }
        _ => push_field_error(errors, field, "invalid_type", "expected array of strings"),
    }
}

fn check_required_string_array(
    map: &Map<String, Value>,
    field: &str,
    errors: &mut Vec<FieldError>,
) {
    match map.get(field) {
        None => push_field_error(
            errors,
            field,
            "missing_field",
            "required array of strings is missing",
        ),
        Some(value) => check_string_array_value(field, value, errors),
    }
}

fn check_default_string_array(map: &Map<String, Value>, field: &str, errors: &mut Vec<FieldError>) {
    if let Some(value) = map.get(field) {
        check_string_array_value(field, value, errors);
    }
}

fn check_default_bool(map: &Map<String, Value>, field: &str, errors: &mut Vec<FieldError>) {
    if let Some(value) = map.get(field)
        && !value.is_boolean()
    {
        push_field_error(errors, field, "invalid_type", "expected boolean");
    }
}

fn check_optional_u64(map: &Map<String, Value>, field: &str, errors: &mut Vec<FieldError>) {
    if let Some(value) = map.get(field)
        && !value.is_null()
        && !value.is_u64()
    {
        push_field_error(
            errors,
            field,
            "invalid_type",
            "expected non-negative integer or null",
        );
    }
}

fn check_optional_u32(map: &Map<String, Value>, field: &str, errors: &mut Vec<FieldError>) {
    if let Some(value) = map.get(field)
        && !value.is_null()
        && value.as_u64().is_none_or(|v| u32::try_from(v).is_err())
    {
        push_field_error(
            errors,
            field,
            "invalid_type",
            "expected non-negative 32-bit integer or null",
        );
    }
}

fn check_optional_usize(map: &Map<String, Value>, field: &str, errors: &mut Vec<FieldError>) {
    if let Some(value) = map.get(field)
        && !value.is_null()
        && value.as_u64().is_none_or(|v| usize::try_from(v).is_err())
    {
        push_field_error(
            errors,
            field,
            "invalid_type",
            "expected non-negative integer or null",
        );
    }
}

fn diagnose_agent_task_submit_error(body: &Value) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let Some(map) = body.as_object() else {
        push_field_error(&mut errors, "$", "invalid_type", "expected JSON object");
        return errors;
    };

    check_required_string(map, "title", &mut errors);
    check_required_string(map, "goal", &mut errors);
    check_required_string(map, "root", &mut errors);
    check_required_string_array(map, "acceptance_criteria", &mut errors);
    check_required_string_array(map, "out_of_scope", &mut errors);
    check_required_string(map, "idempotency_key", &mut errors);

    if map.contains_key("target_worker") && map.contains_key("target_agent") {
        push_field_error(
            &mut errors,
            "target_agent",
            "duplicate_field",
            "duplicate alias of target_worker; provide only one",
        );
    }
    check_optional_string(map, "target_worker", &mut errors);
    check_optional_string(map, "target_agent", &mut errors);
    check_default_string(map, "cwd", &mut errors);
    check_default_string_array(map, "scope_paths", &mut errors);
    check_default_string_array(map, "context_refs", &mut errors);
    check_optional_string(map, "instructions", &mut errors);
    check_default_bool(map, "require_plan_review", &mut errors);
    if let Some(value) = map.get("workspace_mode")
        && !value.is_null()
        && super::agent_tasks::model::WorkspaceMode::deserialize(value).is_err()
    {
        match value {
            Value::String(_) => push_field_error(
                &mut errors,
                "workspace_mode",
                "invalid_value",
                format!("expected one of: {WORKSPACE_MODE_VALUES}"),
            ),
            _ => push_field_error(
                &mut errors,
                "workspace_mode",
                "invalid_type",
                format!("expected string ({WORKSPACE_MODE_VALUES}) or null"),
            ),
        }
    }
    check_optional_string(map, "space", &mut errors);
    check_optional_string(map, "parent_task_id", &mut errors);
    check_default_string_array(map, "depends_on", &mut errors);
    check_optional_u64(map, "timeout_sec", &mut errors);
    check_optional_u32(map, "max_revisions", &mut errors);

    push_unknown_fields(
        map,
        AGENT_TASK_SUBMIT_KNOWN_FIELDS,
        "unknown field is not allowed",
        &mut errors,
    );

    if errors.is_empty() {
        push_field_error(
            &mut errors,
            "$",
            "invalid_payload",
            "request payload does not match the expected schema",
        );
    }
    errors
}

fn diagnose_agent_task_reply_error(body: &Value) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let Some(map) = body.as_object() else {
        push_field_error(&mut errors, "$", "invalid_type", "expected JSON object");
        return errors;
    };

    match map.get("action") {
        None => push_field_error(
            &mut errors,
            "action",
            "missing_field",
            format!("required string field is missing; expected one of: {REPLY_ACTION_VALUES}"),
        ),
        Some(value)
            if super::agent_tasks::model::AgentTaskReplyAction::deserialize(value).is_err() =>
        {
            match value {
                Value::String(_) => push_field_error(
                    &mut errors,
                    "action",
                    "invalid_value",
                    format!("expected one of: {REPLY_ACTION_VALUES}"),
                ),
                _ => push_field_error(
                    &mut errors,
                    "action",
                    "invalid_type",
                    format!("expected string; one of: {REPLY_ACTION_VALUES}"),
                ),
            }
        }
        Some(_) => {}
    }

    check_optional_string(map, "message", &mut errors);
    check_default_string_array(map, "failed_criteria", &mut errors);
    check_optional_usize(map, "selected_option_index", &mut errors);
    if let Some(value) = map.get("stance")
        && !value.is_null()
        && super::agent_tasks::model::AdviceStance::deserialize(value).is_err()
    {
        match value {
            Value::String(_) => push_field_error(
                &mut errors,
                "stance",
                "invalid_value",
                format!("expected one of: {ADVICE_STANCE_VALUES}"),
            ),
            _ => push_field_error(
                &mut errors,
                "stance",
                "invalid_type",
                format!("expected string ({ADVICE_STANCE_VALUES}) or null"),
            ),
        }
    }
    check_default_string_array(map, "referenced_guardrails", &mut errors);
    check_default_string_array(map, "suggested_options", &mut errors);
    check_optional_u64(map, "expected_review_seq", &mut errors);

    let reply_allowed = format!(
        "unknown field; allowed fields: {}",
        AGENT_TASK_REPLY_KNOWN_FIELDS.join(", ")
    );
    push_unknown_fields(
        map,
        AGENT_TASK_REPLY_KNOWN_FIELDS,
        &reply_allowed,
        &mut errors,
    );

    if errors.is_empty() {
        push_field_error(
            &mut errors,
            "$",
            "invalid_payload",
            "request payload does not match the expected schema",
        );
    }
    errors
}

fn task_deser_failure_response(
    state: &ApiState,
    parts: &axum::http::request::Parts,
    message: &'static str,
    task_id: Option<&str>,
    field_errors: Vec<FieldError>,
) -> Response {
    let hint = crate::profile::msg(
        "请检查必填字段和枚举值，详见 GET /agent/v1/agent-tasks/capabilities。",
        "Check required fields and enum values. See GET /agent/v1/agent-tasks/capabilities.",
        "必須フィールドと列挙値を確認してください。詳細は GET /agent/v1/agent-tasks/capabilities を参照してください。",
        "필수 필드와 열거 값을 확인하세요. 자세한 내용은 GET /agent/v1/agent-tasks/capabilities를 참조하세요.",
    );
    respond(
        state,
        parts,
        400,
        json!({"error": message, "field_errors": field_errors, "hint": hint}),
        true,
        None,
        task_id,
        None,
    )
}

async fn agent_task_submit(State(state): State<ApiState>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let body = match post_gate_limited(&state, &parts, body, 64 * 1024).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let client = client_of(&parts);
    blocking_response(state.inner.control_jobs.clone(), move || {
        let _guard = state.access_guard();
        let Some(principal) = state.agent_principal(auth_header(&parts)) else {
            return unauthorized_response(&state, &parts);
        };
        let tasks = match state.agent_tasks_check_for(&principal) {
            Ok(tasks) => tasks,
            Err(reason) => {
                return task_unavailable_response(&state, &parts, None, reason);
            }
        };
        if !principal.agent_task_role.allows_dispatch() {
            return task_error_response(
                &state,
                &parts,
                None,
                TaskError::Forbidden(
                    "token role is assistant_only and cannot dispatch tasks".to_owned(),
                ),
            );
        }
        let req = match AgentTaskSubmitRequest::deserialize(&body) {
            Ok(req) => req,
            Err(_) => {
                return task_deser_failure_response(
                    &state,
                    &parts,
                    "invalid agent task request",
                    None,
                    diagnose_agent_task_submit_error(&body),
                );
            }
        };
        match tasks.submit_task(&principal, req, &client) {
            Ok((code, view)) => exec_no_store_response(code, &view),
            Err(err) => task_error_response(&state, &parts, None, err),
        }
    })
    .await
}

async fn agent_task_status(
    State(state): State<ApiState>,
    AxumPath(task_id): AxumPath<String>,
    request: Request,
) -> Response {
    let (parts, _) = request.into_parts();
    let q = query_map(parts.uri.query());
    let wait_ms = q
        .get("wait_ms")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0)
        .min(MAX_TASK_WAIT_MS);
    let since_event = q
        .get("since_event")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);

    let Ok(slot) = state.inner.control_jobs.clone().acquire_owned().await else {
        return json_resp(500, &json!({"error": "service unavailable"}));
    };
    let init_state = state.clone();
    let init_parts = parts.clone();
    let init_id = task_id.clone();
    let auth_res = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let _guard = init_state.access_guard();
        if let Some(resp) = get_auth_failure(&init_state, &init_parts) {
            return Err(resp);
        }
        let Some(principal) = init_state.agent_principal(auth_header(&init_parts)) else {
            return Err(unauthorized_response(&init_state, &init_parts));
        };
        let tasks = init_state
            .agent_tasks_check_for(&principal)
            .map_err(|reason| {
                task_unavailable_response(&init_state, &init_parts, Some(&init_id), reason)
            })?;
        match tasks.get_status_for(&principal.token_id, &init_id) {
            Ok(view) => Ok((principal.token_id, tasks, view)),
            Err(err) => Err(task_error_response(
                &init_state,
                &init_parts,
                Some(&init_id),
                err,
            )),
        }
    })
    .await;

    let (token_id, tasks, current) = match auth_res {
        Ok(Ok(tuple)) => tuple,
        Ok(Err(resp)) => return resp,
        Err(_) => return json_resp(500, &json!({"error": "service unavailable"})),
    };

    if wait_ms == 0 || current.status.is_terminal() || current.event_seq > since_event {
        return exec_no_store_response(200, &current);
    }

    let post_state = state.clone();
    let post_parts = parts.clone();
    let waited_id = task_id.clone();
    match tokio::task::spawn_blocking(move || {
        let _ = tasks.wait_for_change(Some(&token_id), &waited_id, since_event, wait_ms);
        // Re-verify token identity and collaboration scope under the access guard before
        // returning any waited payload so mid-poll revocation never leaks task content.
        let _guard = post_state.access_guard();
        if !post_state
            .agent_principal(auth_header(&post_parts))
            .is_some_and(|p| p.token_id == token_id && tasks.available_for(&p))
        {
            return unauthorized_response(&post_state, &post_parts);
        }
        match tasks.wait_for_change(Some(&token_id), &waited_id, since_event, 0) {
            Ok(view) => exec_no_store_response(200, &view),
            Err(err) => task_error_response(&post_state, &post_parts, Some(&waited_id), err),
        }
    })
    .await
    {
        Ok(resp) => resp,
        Err(_) => json_resp(500, &json!({"error": "service unavailable"})),
    }
}

async fn agent_task_result(
    State(state): State<ApiState>,
    AxumPath(task_id): AxumPath<String>,
    request: Request,
) -> Response {
    let (parts, _) = request.into_parts();
    blocking_response(state.inner.control_jobs.clone(), move || {
        let _guard = state.access_guard();
        if let Some(resp) = get_auth_failure(&state, &parts) {
            return resp;
        }
        let Some(principal) = state.agent_principal(auth_header(&parts)) else {
            return unauthorized_response(&state, &parts);
        };
        let tasks = match state.agent_tasks_check_for(&principal) {
            Ok(tasks) => tasks,
            Err(reason) => {
                return task_unavailable_response(&state, &parts, Some(&task_id), reason);
            }
        };
        match tasks.get_result_for(&principal.token_id, &task_id) {
            Ok(result) => exec_no_store_response(200, &result),
            Err(err) => task_error_response(&state, &parts, Some(&task_id), err),
        }
    })
    .await
}

async fn agent_task_handoff_read(
    State(state): State<ApiState>,
    AxumPath(task_id): AxumPath<String>,
    request: Request,
) -> Response {
    let (parts, _) = request.into_parts();
    let q = query_map(parts.uri.query());
    let rel_path = q.get("path").cloned().unwrap_or_default();
    let raw_mode = q.get("raw").is_some_and(|v| v == "1" || v == "true");
    blocking_response(state.inner.control_jobs.clone(), move || {
        let _guard = state.access_guard();
        if let Some(resp) = get_auth_failure(&state, &parts) {
            return resp;
        }
        let Some(principal) = state.agent_principal(auth_header(&parts)) else {
            return unauthorized_response(&state, &parts);
        };
        let tasks = match state.agent_tasks_check_for(&principal) {
            Ok(tasks) => tasks,
            Err(reason) => {
                return task_unavailable_response(&state, &parts, Some(&task_id), reason);
            }
        };
        match tasks.read_handoff_file_for(&principal.token_id, &task_id, &rel_path) {
            Ok((bytes, sha256)) => {
                if raw_mode {
                    let mime = handoff_mime_for_path(&rel_path);
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, mime)
                        .header(header::CACHE_CONTROL, "no-store")
                        .header("x-file-sha256", sha256)
                        .body(Body::from(bytes))
                        .unwrap()
                } else {
                    let (encoding, content) = match String::from_utf8(bytes.clone()) {
                        Ok(text) => ("text", text),
                        Err(_) => ("base64", B64.encode(&bytes)),
                    };
                    exec_no_store_response(
                        200,
                        &json!({
                            "task_id": task_id,
                            "path": rel_path,
                            "size_bytes": bytes.len(),
                            "sha256": sha256,
                            "encoding": encoding,
                            "content": content,
                        }),
                    )
                }
            }
            Err(err) => task_error_response(&state, &parts, Some(&task_id), err),
        }
    })
    .await
}

fn handoff_mime_for_path(rel_path: &str) -> &'static str {
    let ext = std::path::Path::new(rel_path)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("pdf") => "application/pdf",
        Some("md" | "markdown") => "text/markdown; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("txt" | "log" | "csv" | "patch" | "diff") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

async fn agent_task_reply(
    State(state): State<ApiState>,
    AxumPath(task_id): AxumPath<String>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let body = match post_gate_limited(&state, &parts, body, 16 * 1024).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    blocking_response(state.inner.control_jobs.clone(), move || {
        let _guard = state.access_guard();
        let Some(principal) = state.agent_principal(auth_header(&parts)) else {
            return unauthorized_response(&state, &parts);
        };
        let tasks = match state.agent_tasks_check_for(&principal) {
            Ok(tasks) => tasks,
            Err(reason) => return task_unavailable_response(&state,&parts,Some(&task_id),reason),
        };
        let req = match AgentTaskReplyRequest::deserialize(&body) {
            Ok(req) => req,
            Err(_) => {
                return task_deser_failure_response(
                    &state,
                    &parts,
                    "invalid agent task reply",
                    Some(&task_id),
                    diagnose_agent_task_reply_error(&body),
                );
            }
        };
        use super::agent_tasks::model::AgentTaskReplyAction;
        match req.action {
            AgentTaskReplyAction::EvaluateAdvice => return task_error_response(&state,&parts,Some(&task_id),
                TaskError::Forbidden("evaluate_advice is restricted to human confirmation on desktop or /approval".into())),
            AgentTaskReplyAction::Advise => {}
            AgentTaskReplyAction::Comment => {
                if principal.agent_task_role == AgentTaskRole::AssistantOnly {
                    return task_error_response(
                        &state,
                        &parts,
                        Some(&task_id),
                        TaskError::Forbidden(
                            "token role is assistant_only; use advise instead of comment".to_owned(),
                        ),
                    );
                }
            }
            AgentTaskReplyAction::Answer | AgentTaskReplyAction::Requeue => {
                if !principal.agent_task_role.allows_requeue_or_answer() {
                    return task_error_response(
                        &state,
                        &parts,
                        Some(&task_id),
                        TaskError::Forbidden(
                            "token role is assistant_only; cannot modify task workflow".to_owned(),
                        ),
                    );
                }
            }
            AgentTaskReplyAction::ApprovePlan
            | AgentTaskReplyAction::RejectPlan
            | AgentTaskReplyAction::Accept
            | AgentTaskReplyAction::RequestRevision => {
                if principal.require_task_approval || !principal.agent_task_role.allows_decisions() {
                    return task_error_response(
                        &state,
                        &parts,
                        Some(&task_id),
                        TaskError::Forbidden(
                            "token role does not permit plan or review decisions; confirm via desktop or remote approval"
                                .to_owned(),
                        ),
                    );
                }
            }
        }
        let actor = format!("muse:{}", principal.display_label());
        match tasks.reply_task(Some(&principal.token_id), &actor, &task_id, req) {
            Ok(view) => exec_no_store_response(200, &view),
            Err(err) => task_error_response(&state, &parts, Some(&task_id), err),
        }
    })
    .await
}

async fn agent_task_cancel(
    State(state): State<ApiState>,
    AxumPath(task_id): AxumPath<String>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let body = match post_gate_limited(&state, &parts, body, 1024).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let reason = body
        .get("reason")
        .and_then(Value::as_str)
        .map(str::to_owned);
    blocking_response(state.inner.control_jobs.clone(), move || {
        let _guard = state.access_guard();
        let Some(principal) = state.agent_principal(auth_header(&parts)) else {
            return unauthorized_response(&state, &parts);
        };
        let tasks = match state.agent_tasks_check_for(&principal) {
            Ok(tasks) => tasks,
            Err(reason) => {
                return task_unavailable_response(&state, &parts, Some(&task_id), reason);
            }
        };
        if !principal.agent_task_role.allows_cancel() {
            return task_error_response(
                &state,
                &parts,
                Some(&task_id),
                TaskError::Forbidden(
                    "token role is assistant_only and cannot cancel tasks".to_owned(),
                ),
            );
        }
        let actor = format!("muse:{}", principal.display_label());
        match tasks.cancel_task(
            Some(&principal.token_id),
            &actor,
            &task_id,
            reason.as_deref(),
        ) {
            Ok(view) => exec_no_store_response(200, &view),
            Err(err) => task_error_response(&state, &parts, Some(&task_id), err),
        }
    })
    .await
}

async fn confirm_device_name(State(state): State<ApiState>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let body = match post_gate_limited(&state, &parts, body, 512).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Some(id) = body
        .get("update_id")
        .and_then(Value::as_str)
        .filter(|id| id.len() == 43)
    else {
        return post_failure(&state, &parts, 400, "invalid device name update ID", true).await;
    };
    let id = id.to_owned();
    blocking_response(state.inner.control_jobs.clone(), move || {
        let _guard = state.access_guard();
        if let Some(response) = reject_changed_credential(&state, &parts) {
            return response;
        }
        let result = state
            .inner
            .device_names
            .get()
            .and_then(|controller| controller.upgrade())
            .map(|controller| controller.confirm_device_name(&id));
        let (code, body) = match result {
            Some(Ok(true)) => (200, json!({"confirmed": true})),
            Some(Ok(false)) => (409, json!({"error": "device_name_update_not_current"})),
            Some(Err(_)) | None => (
                503,
                json!({"error": "device_name_confirmation_unavailable"}),
            ),
        };
        respond(&state, &parts, code, body, true, None, None, None)
    })
    .await
}

async fn agent_client_identity(State(state): State<ApiState>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let body = match post_gate_limited(&state, &parts, body, 512).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Some(raw_name) = body.get("name").and_then(Value::as_str) else {
        return post_failure(&state, &parts, 400, "missing client name", true).await;
    };
    let raw_name = raw_name.to_owned();
    blocking_response(state.inner.control_jobs.clone(), move || {
        let Some(principal) = state.agent_principal(auth_header(&parts)) else {
            return unauthorized_response(&state, &parts);
        };
        let Some(access) = state.inner.access.get() else {
            return unauthorized_response(&state, &parts);
        };
        match access.update_client_identity(&principal.token_id, &raw_name) {
            Ok(result) => {
                let summary = match &result.previous_name {
                    Some(prev) if result.changed => format!("identity: {prev} -> {}", result.name),
                    _ => format!("identity: {}", result.name),
                };
                if result.changed
                    && let Some(controller) = state
                        .inner
                        .device_names
                        .get()
                        .and_then(|weak| weak.upgrade())
                {
                    controller.notify_client_identity_changed(
                        result.previous_name.as_deref(),
                        &result.name,
                    );
                }
                respond(
                    &state,
                    &parts,
                    200,
                    json!({
                        "ok": true,
                        "name": result.name,
                        "previous_name": result.previous_name,
                        "changed": result.changed,
                    }),
                    true,
                    None,
                    Some(&summary),
                    None,
                )
            }
            Err(IdentityUpdateError::Invalid(message)) => respond(
                &state,
                &parts,
                400,
                json!({"error": message}),
                true,
                None,
                None,
                None,
            ),
            Err(IdentityUpdateError::RateLimited) => respond(
                &state,
                &parts,
                429,
                json!({"error": "too many identity updates; retry shortly"}),
                true,
                None,
                None,
                None,
            ),
            Err(IdentityUpdateError::NotFound) => unauthorized_response(&state, &parts),
            Err(IdentityUpdateError::SaveFailed) => respond(
                &state,
                &parts,
                500,
                json!({"error": "failed to save client identity"}),
                true,
                None,
                None,
                None,
            ),
        }
    })
    .await
}

async fn agent_search(State(state): State<ApiState>, request: Request) -> Response {
    let started = std::time::Instant::now();
    let (parts, body) = request.into_parts();
    let body = match post_gate_limited(&state, &parts, body, MAX_SEARCH_REQUEST_BYTES).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Ok(request) = serde_json::from_value::<SearchRequest>(body) else {
        return post_failure(&state, &parts, 400, "invalid search request", true).await;
    };
    let Some(access) = state.inner.access.get().cloned() else {
        return post_failure(&state, &parts, 401, "unauthorized", false).await;
    };
    let generation = access.agent_search_generation();
    let result = access
        .clone()
        .search_agent(auth_header(&parts).unwrap_or_default(), request)
        .await;
    blocking_response(state.inner.control_jobs.clone(), move || {
        let _guard = state.access_guard();
        if let Some(response) = reject_changed_credential(&state, &parts) {
            return response;
        }
        if generation.load(Ordering::Acquire) {
            return respond(
                &state,
                &parts,
                409,
                json!({"error": "file access changed; retry search"}),
                true,
                None,
                None,
                None,
            );
        }
        let (code, message, authed) = match result {
            Ok(body) => {
                let search = Some((
                    body.backend,
                    started.elapsed().as_millis().min(u64::MAX as u128) as u64,
                ));
                return respond_with_search(
                    &state, &parts, 200, body, true, None, None, None, search,
                );
            }
            Err(AgentSearchError::Unauthorized) => (401, "unauthorized", false),
            Err(AgentSearchError::Forbidden) => (403, "file access denied", true),
            Err(AgentSearchError::Search(SearchError::Invalid)) => {
                (400, "invalid search request", true)
            }
            Err(AgentSearchError::Search(SearchError::Busy)) => {
                (429, "another search is running; retry shortly", true)
            }
            Err(AgentSearchError::Search(SearchError::CursorExpired)) => {
                (409, "search cursor expired; restart search", true)
            }
            Err(AgentSearchError::Search(SearchError::Cancelled)) => {
                (409, "file access changed; retry search", true)
            }
            Err(AgentSearchError::Search(SearchError::IndexCleared)) => {
                (409, "search_index_cleared", true)
            }
            Err(AgentSearchError::Search(SearchError::ExternalUnavailable)) => {
                (503, "external search backend unavailable", true)
            }
            Err(AgentSearchError::WorkerFailed) => (500, "file search unavailable", true),
        };
        respond(
            &state,
            &parts,
            code,
            json!({"error": message}),
            authed,
            None,
            None,
            None,
        )
    })
    .await
}

fn reject_changed_credential(
    state: &ApiState,
    parts: &axum::http::request::Parts,
) -> Option<Response> {
    (!state.check_auth_readonly(auth_header(parts))).then(|| unauthorized_response(state, parts))
}

fn unauthorized_response(state: &ApiState, parts: &axum::http::request::Parts) -> Response {
    respond(
        state,
        parts,
        401,
        json!({"error": "unauthorized"}),
        false,
        None,
        None,
        None,
    )
}

/// 只读拦截（对齐 Python：在路径解析之前，审计不记 root/path）。
fn access_denied(state: &ApiState, parts: &axum::http::request::Parts) -> Response {
    respond(
        state,
        parts,
        403,
        json!({"error": "file access denied"}),
        true,
        None,
        None,
        None,
    )
}

fn reject_read_only(
    state: &ApiState,
    parts: &axum::http::request::Parts,
    read_only: bool,
) -> Option<Response> {
    if read_only {
        Some(respond(
            state,
            parts,
            403,
            json!({"error": "read-only mode (set read_only=false in config.json)"}),
            true,
            None,
            None,
            None,
        ))
    } else {
        None
    }
}

fn truncate_diag_preview(raw: &str, max_chars: usize) -> String {
    let mut iter = raw.char_indices();
    let Some((cut_byte, _)) = iter.nth(max_chars) else {
        return raw.to_owned();
    };
    let dropped = 1 + iter.count();
    format!("{}...[+{dropped}]", &raw[..cut_byte])
}

fn log_file_access_denied(
    state: &ApiState,
    parts: &axum::http::request::Parts,
    reason_code: &'static str,
    operation: Operation,
    root: &str,
    relative: &str,
    token_id: Option<&str>,
) {
    let Some(logs) = state.runtime_logs() else {
        return;
    };
    let endpoint = parts
        .extensions
        .get::<OriginalUri>()
        .map_or(parts.uri.path(), |original| original.0.path());
    let op_str = match operation {
        Operation::Search => "search",
        Operation::Read => "read",
        Operation::Write => "write",
    };
    let has_query = parts.uri.query().is_some_and(|q| !q.is_empty());
    let root_preview = truncate_diag_preview(root, 128);
    let path_preview = truncate_diag_preview(relative, 240);
    let token_part = token_id.unwrap_or("legacy");
    logs.runtime_event(
        RuntimeLogCategory::Internal,
        "warning",
        &format!(
            "file access denied (403): endpoint={endpoint} op={op_str} reason={reason_code} has_query={has_query} token={token_part} root={root_preview:?} path={path_preview:?}"
        ),
    );
}

fn resolve_file_request(
    state: &ApiState,
    parts: &axum::http::request::Parts,
    root: &str,
    relative: &str,
    operation: Operation,
) -> Result<path_guard::Resolved, Response> {
    let path = if state.agent {
        let Some(principal) = state.agent_principal(auth_header(parts)) else {
            return Err(unauthorized_response(state, parts));
        };
        let result = state
            .inner
            .access
            .get()
            .ok_or(ERR_NOT_AUTHORIZED)
            .and_then(|access| {
                access.resolve_agent_file_for(&principal, operation, root, relative)
            });
        match result {
            Err(
                reason @ (ERR_NOT_AUTHORIZED
                | ERR_PROTECTED
                | ERR_REPARSE
                | path_guard::ERR_UNKNOWN_ROOT),
            ) => {
                let reason_code = match reason {
                    ERR_NOT_AUTHORIZED => "not_authorized",
                    ERR_PROTECTED => "protected_path",
                    ERR_REPARSE => "reparse_point",
                    path_guard::ERR_UNKNOWN_ROOT => "unknown_root",
                    _ => "denied",
                };
                log_file_access_denied(
                    state,
                    parts,
                    reason_code,
                    operation,
                    root,
                    relative,
                    Some(&principal.token_id),
                );
                return Err(access_denied(state, parts));
            }
            Err(path_guard::ERR_ROOT_UNAVAILABLE) => {
                return Err(respond(
                    state,
                    parts,
                    503,
                    json!({"error": path_guard::ERR_ROOT_UNAVAILABLE}),
                    true,
                    Some(root),
                    Some(relative),
                    None,
                ));
            }
            result => result,
        }
    } else {
        let file = state.file_view();
        let writing = operation == Operation::Write;
        if writing && let Some(response) = reject_read_only(state, parts, file.read_only) {
            return Err(response);
        }
        let result = state.resolve_file_target(&file.roots, root, relative);
        if result
            .as_ref()
            .is_ok_and(|path| !state.permits_target(&path.path, writing))
        {
            log_file_access_denied(
                state,
                parts,
                "legacy_policy",
                operation,
                root,
                relative,
                None,
            );
            return Err(access_denied(state, parts));
        }
        result
    };
    path.map_err(|error| {
        respond(
            state,
            parts,
            400,
            json!({"error": error}),
            true,
            None,
            None,
            None,
        )
    })
}

fn file_error(
    state: &ApiState,
    parts: &axum::http::request::Parts,
    root: &str,
    relative: &str,
    error: handle::Error,
    read_error: Option<&str>,
) -> Response {
    let (status, message) = match error {
        handle::Error::Escape => return escape_response(state, parts, root, relative),
        handle::Error::Changed | handle::Error::Exists => {
            return changed_response(state, parts, root, relative);
        }
        handle::Error::Missing | handle::Error::NotDirectory | handle::Error::IsDirectory
            if read_error.is_some() =>
        {
            (404, read_error.unwrap().to_owned())
        }
        handle::Error::Missing => return changed_response(state, parts, root, relative),
        handle::Error::IsDirectory => (400, "target is a directory".to_owned()),
        handle::Error::NotDirectory => (400, "not a directory".to_owned()),
        handle::Error::Io(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            #[cfg(target_os = "macos")]
            let message = match error.raw_os_error() {
                Some(libc::EPERM) => {
                    "macOS denied access. Allow MuseLink in System Settings -> Privacy & Security (Full Disk Access or Files and Folders)."
                }
                Some(libc::EACCES) => {
                    "Access denied. Check folder permissions for the current account."
                }
                _ => "macOS denied access to this location.",
            }
            .to_owned();
            #[cfg(not(target_os = "macos"))]
            let message = format!("operating system denied access: {error}");
            (403, message)
        }
        handle::Error::Io(error) => (500, error.to_string()),
    };
    respond(
        state,
        parts,
        status,
        json!({"error": message}),
        true,
        Some(root),
        Some(relative),
        None,
    )
}

/// 打开后的对象落在授权根外：与解析阶段的拒绝保持同一错误串。
fn escape_response(
    state: &ApiState,
    parts: &axum::http::request::Parts,
    root: &str,
    relative: &str,
) -> Response {
    respond(
        state,
        parts,
        400,
        json!({"error": "path escapes root"}),
        true,
        Some(root),
        Some(relative),
        None,
    )
}

/// 对象在操作期间被替换或改名：状态已不可信，调用方可以重试。
fn changed_response(
    state: &ApiState,
    parts: &axum::http::request::Parts,
    root: &str,
    relative: &str,
) -> Response {
    respond(
        state,
        parts,
        409,
        json!({"error": "path changed; retry"}),
        true,
        Some(root),
        Some(relative),
        None,
    )
}

fn upload_hash(value: &Value, key: &str) -> Result<Option<String>, ()> {
    let Some(value) = value.get(key).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let raw = value.as_str().ok_or(())?;
    let hex = match raw.strip_prefix("sha256-") {
        Some(hex) => hex,
        None if key == "expected_sha256" => raw,
        None => return Err(()),
    };
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(());
    }
    Ok(Some(hex.to_ascii_lowercase()))
}

struct UploadRequest<'a> {
    state: &'a ApiState,
    parts: &'a axum::http::request::Parts,
}

impl UploadRequest<'_> {
    fn reply(&self, status: u16, body: Value) -> Response {
        respond(self.state, self.parts, status, body, true, None, None, None)
    }

    fn failure(&self, status: u16, error: &str) -> Response {
        self.reply(status, json!({"error":error}))
    }

    fn error(&self, root: &str, rel: &str, error: raw::Error) -> Response {
        match error {
            raw::Error::Missing => self.failure(404, "upload not found"),
            raw::Error::Busy => self.failure(409, "upload chunk already in progress"),
            raw::Error::Paused => self.failure(503, "uploads paused"),
            raw::Error::Full => self.failure(429, "too many active uploads"),
            raw::Error::Quota => self.failure(507, "upload staging quota exceeded"),
            raw::Error::File(error) => file_error(self.state, self.parts, root, rel, error, None),
        }
    }

    // Caller holds the same access read guard as write_sync. Rotation and
    // revocation callbacks hold its write side, including session cleanup.
    fn owner(&self) -> Result<raw::Owner, Box<Response>> {
        let s = self.state;
        if let Some(response) = reject_changed_credential(s, self.parts) {
            return Err(Box::new(response));
        }
        let Some(principal) = s.agent_principal(auth_header(self.parts)) else {
            return Err(Box::new(unauthorized_response(s, self.parts)));
        };
        let rotation_epoch = s
            .access()
            .unwrap()
            .token_rotation_epoch(&principal.token_id);
        s.raw_uploads().gc(s.options().raw_ttl());
        Ok(raw::Owner {
            token_id: principal.token_id,
            rotation_epoch,
        })
    }

    fn lookup(&self, id: &str) -> Result<Arc<raw::Session>, Box<Response>> {
        let owner = self.owner()?;
        self.state
            .raw_uploads()
            .get(id, &owner)
            .map_err(|_| Box::new(self.failure(404, "upload not found")))
    }

    fn check_target(
        &self,
        upload: &raw::Upload,
        op: Operation,
    ) -> Result<path_guard::Resolved, Box<Response>> {
        match resolve_file_request(self.state, self.parts, &upload.root, &upload.rel, op) {
            Ok(current) if current.path == upload.resolved.path => Ok(current),
            Ok(_) => Err(Box::new(changed_response(
                self.state,
                self.parts,
                &upload.root,
                &upload.rel,
            ))),
            Err(response) => Err(Box::new(response)),
        }
    }

    fn status(&self, session: &raw::Session, created: bool) -> Response {
        let upload = &session.upload;
        let status = match session.status(self.state.options().raw_ttl()) {
            Ok(status) => status,
            Err(e) => return self.error(&upload.root, &upload.rel, e),
        };
        let mut body = json!({
            "upload_id": session.id, "total_bytes": upload.total, "received_bytes": status.received,
            "chunk_max_bytes": self.state.options().raw_chunk(), "expires_at": status.expires_at,
        });
        if created {
            body["root"] = json!(upload.root);
            body["path"] = json!(upload.rel);
        }
        respond(
            self.state,
            self.parts,
            if created { 201 } else { 200 },
            body,
            true,
            Some(&upload.root),
            Some(&upload.rel),
            None,
        )
    }
}

async fn upload_init(State(s): State<ApiState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let data = match post_gate_limited(&s, &parts, body, 4096).await {
        Ok(data) => data,
        Err(response) => return response,
    };
    blocking_response(s.inner.file_jobs.clone(), move || {
        let _guard = s.access_guard();
        let r = UploadRequest {
            state: &s,
            parts: &parts,
        };
        let owner = match r.owner() {
            Ok(owner) => owner,
            Err(response) => return *response,
        };
        if !data.is_object() {
            return r.failure(400, "json object required");
        }
        let (Some(root), Some(rel), Some(total)) = (
            data["root"].as_str(),
            data["path"].as_str(),
            data["total_bytes"].as_u64(),
        ) else {
            return r.failure(400, "root, path and total_bytes required");
        };
        if total > s.options().raw_file() {
            return r.reply(
                413,
                json!({"error":"file too large","max_bytes":s.options().raw_file()}),
            );
        }
        let Ok(expected) = upload_hash(&data, "expected_sha256") else {
            return r.failure(400, "invalid expected_sha256");
        };
        let Ok(if_version) = upload_hash(&data, "if_version") else {
            return r.failure(400, "invalid edit version");
        };
        let resolved = match resolve_file_request(&s, &parts, root, rel, Operation::Write) {
            Ok(resolved) => resolved,
            Err(response) => return response,
        };
        let upload = raw::Upload {
            owner,
            root: root.to_owned(),
            rel: rel.to_owned(),
            resolved,
            total,
            expected,
            if_version,
        };
        match s.raw_uploads().begin(upload, s.options()) {
            Ok(session) => r.status(&session, true),
            Err(e) => r.error(root, rel, e),
        }
    })
    .await
}

async fn upload_status(
    State(s): State<ApiState>,
    AxumPath(id): AxumPath<String>,
    req: Request,
) -> Response {
    let (parts, _) = req.into_parts();
    blocking_response(s.inner.file_jobs.clone(), move || {
        let _guard = s.access_guard();
        if let Some(response) = get_auth_failure(&s, &parts) {
            return response;
        }
        let r = UploadRequest {
            state: &s,
            parts: &parts,
        };
        let session = match r.lookup(&id) {
            Ok(session) => session,
            Err(response) => return *response,
        };
        if parts.method == axum::http::Method::DELETE {
            if !s.raw_uploads().abort(&session) {
                return r.failure(404, "upload not found");
            }
            return r.reply(200, json!({"ok":true}));
        }
        r.status(&session, false)
    })
    .await
}

async fn upload_commit(
    State(s): State<ApiState>,
    AxumPath(id): AxumPath<String>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let data = match post_gate_limited(&s, &parts, body, 4096).await {
        Ok(data) => data,
        Err(response) => return response,
    };
    blocking_response(s.inner.file_jobs.clone(), move || {
        let _guard = s.access_guard();
        let r = UploadRequest {
            state: &s,
            parts: &parts,
        };
        let session = match r.lookup(&id) {
            Ok(session) => session,
            Err(response) => return *response,
        };
        let upload = &session.upload;
        let flight = match session.acquire() {
            Ok(flight) => flight,
            Err(e) => return r.error(&upload.root, &upload.rel, e),
        };
        if !data.is_object() {
            return r.failure(400, "json object required");
        }
        let Ok(expected) = upload_hash(&data, "expected_sha256") else {
            return r.failure(400, "invalid expected_sha256");
        };
        if matches!((&expected, &upload.expected), (Some(a),Some(b)) if a != b) {
            return r.failure(400, "inconsistent expected_sha256");
        }
        match session.status(s.options().raw_ttl()) {
            Ok(status) if status.received != upload.total => {
                return r.failure(409, "incomplete upload");
            }
            Err(e) => return r.error(&upload.root, &upload.rel, e),
            _ => {}
        }
        let digest = flight.digest();
        if expected
            .as_ref()
            .or(upload.expected.as_ref())
            .is_some_and(|e| e != &digest)
        {
            s.raw_uploads().abort(&session);
            return r.failure(422, "sha256 mismatch");
        }

        if let Err(response) = r.check_target(upload, Operation::Write) {
            s.raw_uploads().abort(&session);
            return *response;
        }
        let conditional = upload.if_version.is_some();
        let _ordinary = (!conditional).then(|| s.inner.file_commits.read().unwrap());
        let _exclusive = conditional.then(|| s.inner.file_commits.write().unwrap());
        if let Some(version) = &upload.if_version {
            use sha2::{Digest, Sha256};
            use std::io::Read;
            let target = match r.check_target(upload, Operation::Read) {
                Ok(target) => target,
                Err(response) => return *response,
            };
            let mismatch = || r.failure(412, "edit version changed; reread");
            let file = match handle::read(&target) {
                Ok(file) => file,
                Err(handle::Error::Missing) => return mismatch(),
                Err(e) => return r.error(&upload.root, &upload.rel, raw::Error::File(e)),
            };
            let mut hash = Sha256::new();
            let limit = s.options().raw_file();
            match std::io::copy(&mut file.take(limit + 1), &mut hash) {
                Ok(n) if n <= limit && format!("{:x}", hash.finalize()) == *version => {}
                Ok(_) => return mismatch(),
                Err(e) => return r.error(&upload.root, &upload.rel, raw::Error::File(e.into())),
            }
        }
        if let Err(response) = r.check_target(upload, Operation::Write) {
            s.raw_uploads().abort(&session);
            return *response;
        }
        if let Err(e) = s.raw_uploads().finish(&flight) {
            return r.error(&upload.root, &upload.rel, e);
        }
        s.mark_index_dirty();
        respond(
            &s,
            &parts,
            200,
            json!({"ok":true, "bytes":upload.total, "sha256":digest,
            "edit_version": format!("sha256-{digest}")}),
            true,
            Some(&upload.root),
            Some(&upload.rel),
            Some(upload.total),
        )
    })
    .await
}

fn prepare_chunk(
    s: &ApiState,
    parts: &axum::http::request::Parts,
    id: &str,
) -> Result<(raw::Flight, u64), Box<Response>> {
    let _guard = s.access_guard();
    if let Some(response) = get_auth_failure(s, parts) {
        return Err(Box::new(response));
    }
    let r = UploadRequest { state: s, parts };
    let session = r.lookup(id)?;
    let upload = &session.upload;
    let media = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(';').next())
        .unwrap_or("")
        .trim();
    if !media.eq_ignore_ascii_case("application/octet-stream") {
        return Err(Box::new(
            r.failure(415, "application/octet-stream required"),
        ));
    }
    let Some(offset) = query_map(parts.uri.query())
        .get("offset")
        .filter(|v| v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<u64>().ok())
    else {
        return Err(Box::new(r.failure(400, "invalid offset")));
    };
    let flight = session
        .acquire()
        .map_err(|e| Box::new(r.error(&upload.root, &upload.rel, e)))?;
    r.check_target(upload, Operation::Write)?;
    let status = session
        .status(s.options().raw_ttl())
        .map_err(|e| Box::new(r.error(&upload.root, &upload.rel, e)))?;
    if offset != status.received {
        return Err(Box::new(r.reply(
            409,
            json!({
                "error":"offset mismatch",
                "expected_offset":status.received,
                "total_bytes":upload.total,
            }),
        )));
    }
    let limit = s.options().raw_chunk().min(upload.total - offset);
    if let Some(length) = parts.headers.get(header::CONTENT_LENGTH) {
        let Some(length) = length.to_str().ok().and_then(|v| v.parse::<u64>().ok()) else {
            return Err(Box::new(r.failure(400, "invalid content length")));
        };
        if length > limit {
            return Err(Box::new(r.failure(413, "chunk too large")));
        }
    }
    Ok((flight, limit))
}

async fn upload_chunk(
    State(s): State<ApiState>,
    AxumPath(id): AxumPath<String>,
    req: Request,
) -> Response {
    use axum::body::HttpBody;
    use std::future::poll_fn;
    let (parts, mut body) = req.into_parts();
    let state = s.clone();
    let headers = parts.clone();
    let unavailable = || json_resp(500, &json!({"error":"upload worker unavailable"}));
    let Ok(slot) = s.inner.file_jobs.clone().acquire_owned().await else {
        return unavailable();
    };
    let (mut flight, mut remaining) = match tokio::task::spawn_blocking(move || {
        let _slot = slot;
        prepare_chunk(&state, &headers, &id)
    })
    .await
    {
        Ok(Ok(prepared)) => prepared,
        Ok(Err(response)) => return *response,
        Err(_) => return unavailable(),
    };
    let session = flight.0.clone();
    let ttl = s.options().raw_ttl();
    // Do not hold a worker, access guard or filesystem lock while awaiting the network.
    let result = loop {
        let frame = tokio::select! {
            _ = session.cancelled() => break Err((404, "upload not found")),
            frame = tokio::time::timeout(ttl, poll_fn(|cx| std::pin::Pin::new(&mut body).poll_frame(cx))) => frame,
        };
        let frame = match frame {
            Ok(Some(Ok(frame))) => frame,
            Ok(None) => break Ok(()),
            Ok(Some(Err(_))) => break Err((400, "upload interrupted")),
            Err(_) => break Err((408, "upload timed out")),
        };
        let Ok(bytes) = frame.into_data() else {
            continue;
        };
        if bytes.is_empty() {
            continue;
        }
        let Some(left) = remaining.checked_sub(bytes.len() as u64) else {
            break Err((413, "chunk too large"));
        };
        remaining = left;
        let state = s.clone();
        let write = tokio::task::spawn_blocking(move || {
            let result = flight.append(&bytes);
            if matches!(result, Err(raw::Error::File(_))) {
                state.raw_uploads().abort(&flight.0);
            }
            (flight, result)
        })
        .await;
        let Ok((guard, written)) = write else {
            return unavailable();
        };
        flight = guard;
        match written {
            Ok(()) => {}
            Err(raw::Error::Missing) => break Err((404, "upload not found")),
            Err(_) => break Err((500, "upload write failed")),
        }
    };
    blocking_response(s.inner.file_jobs.clone(), move || {
        let _flight = flight;
        let r = UploadRequest {
            state: &s,
            parts: &parts,
        };
        if let Err((code, message)) = result {
            return r.failure(code, message);
        }
        let upload = &session.upload;
        let status = match session.status(ttl) {
            Ok(status) => status,
            Err(e) => return r.error(&upload.root, &upload.rel, e),
        };
        r.reply(
            200,
            json!({
                "ok": true,
                "upload_id": session.id,
                "received_bytes": status.received,
                "total_bytes": upload.total,
                "remaining_bytes": upload.total - status.received,
                "expires_at": status.expires_at,
            }),
        )
    })
    .await
}

async fn write_ep(State(s): State<ApiState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let body_json = match write_gate(&s, &parts, body).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    blocking_response(s.inner.file_jobs.clone(), move || {
        write_sync(s, parts, body_json)
    })
    .await
}

fn write_sync(s: ApiState, parts: axum::http::request::Parts, body_json: Value) -> Response {
    let _guard = s.access_guard();
    let _legacy_credential = s.legacy_mutation_guard();
    if let Some(response) = reject_changed_credential(&s, &parts) {
        return response;
    }

    let root_name = body_json.get("root").and_then(|v| v.as_str()).unwrap_or("");
    let rel = body_json.get("path").and_then(|v| v.as_str()).unwrap_or("");

    let resolved = match resolve_file_request(&s, &parts, root_name, rel, Operation::Write) {
        Ok(resolved) => resolved,
        Err(response) => return response,
    };

    let enc = body_json
        .get("encoding")
        .and_then(|v| v.as_str())
        .unwrap_or("text");
    if s.agent && !matches!(enc, "text" | "base64") {
        return respond(
            &s,
            &parts,
            400,
            json!({"error":"encoding must be text or base64"}),
            true,
            Some(root_name),
            Some(rel),
            None,
        );
    }
    let content = match body_json.get("content") {
        Some(Value::String(value)) => value,
        _ => {
            return respond(
                &s,
                &parts,
                400,
                json!({"error":"content must be a string"}),
                true,
                Some(root_name),
                Some(rel),
                None,
            );
        }
    };
    let data: Vec<u8> = if enc == "text" {
        content.as_bytes().to_vec()
    } else {
        // 对齐 Python：非 "text" 一律按 base64 解
        let encoded: Vec<u8> = content
            .bytes()
            .filter(|c| !c.is_ascii_whitespace())
            .collect();
        match B64.decode(&encoded) {
            Ok(d) => d,
            Err(_) => {
                return respond(
                    &s,
                    &parts,
                    400,
                    json!({"error": "bad content encoding"}),
                    true,
                    Some(root_name),
                    Some(rel),
                    None,
                );
            }
        }
    };
    if data.len() as u64 > s.options().max_write {
        return respond(
            &s,
            &parts,
            413,
            json!({"error": "content too large"}),
            true,
            Some(root_name),
            Some(rel),
            None,
        );
    }
    // Ordinary commits can proceed together. A conditional commit excludes all
    // writes inside this instance (including legacy requests and alternate spellings).
    let if_version = s
        .agent
        .then(|| body_json.get("if_version"))
        .flatten()
        .filter(|value| !value.is_null());
    let conditional = if_version.is_some();
    let _ordinary = (!conditional).then(|| s.inner.file_commits.read().unwrap());
    let _exclusive = conditional.then(|| s.inner.file_commits.write().unwrap());
    if let Some(raw_expected) = if_version {
        let failure = |code, message| {
            respond(
                &s,
                &parts,
                code,
                json!({"error": message}),
                true,
                Some(root_name),
                Some(rel),
                None,
            )
        };
        let Some(expected) = raw_expected
            .as_str()
            .filter(|v| {
                v.strip_prefix("sha256-").is_some_and(|hex| {
                    hex.len() == 64 && hex.bytes().all(|c| c.is_ascii_hexdigit())
                })
            })
            .map(str::to_ascii_lowercase)
        else {
            return failure(400, "invalid edit version");
        };
        let readable = match resolve_file_request(&s, &parts, root_name, rel, Operation::Read) {
            Ok(target) if target.path == resolved.path => target,
            Ok(_) => return failure(409, "path changed; retry"),
            Err(response) => return response,
        };
        let file = match handle::read(&readable) {
            Ok(file) => file,
            Err(handle::Error::Missing) => return failure(412, "edit version changed; reread"),
            Err(error) => return file_error(&s, &parts, root_name, rel, error, None),
        };
        use sha2::{Digest, Sha256};
        use std::io::Read;
        let max_verify = s.options().max_agent_read;
        let mut hash = Sha256::new();
        match std::io::copy(&mut file.take(max_verify.saturating_add(1)), &mut hash) {
            Ok(n) if n <= max_verify && format!("sha256-{:x}", hash.finalize()) == expected => {}
            Ok(_) => return failure(412, "edit version changed; reread"),
            Err(error) => return file_error(&s, &parts, root_name, rel, error.into(), None),
        }
    }
    if let Err(error) = handle::write(&resolved, &data) {
        return file_error(&s, &parts, root_name, rel, error, None);
    }
    s.mark_index_dirty();
    let written = data.len() as u64;
    let mut body = json!({"ok": true, "bytes": written});
    if s.agent {
        body["edit_version"] = json!(edit_version(&data));
    }
    respond(
        &s,
        &parts,
        200,
        body,
        true,
        Some(root_name),
        Some(rel),
        Some(written),
    )
}

async fn mkdir_ep(State(s): State<ApiState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let body_json = match post_gate(&s, &parts, body).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    blocking_response(s.inner.file_jobs.clone(), move || {
        mkdir_sync(s, parts, body_json)
    })
    .await
}

fn mkdir_sync(s: ApiState, parts: axum::http::request::Parts, body_json: Value) -> Response {
    let _guard = s.access_guard();
    let _legacy_credential = s.legacy_mutation_guard();
    if let Some(response) = reject_changed_credential(&s, &parts) {
        return response;
    }

    let root_name = body_json.get("root").and_then(|v| v.as_str()).unwrap_or("");
    let rel = body_json.get("path").and_then(|v| v.as_str()).unwrap_or("");

    let resolved = match resolve_file_request(&s, &parts, root_name, rel, Operation::Write) {
        Ok(resolved) => resolved,
        Err(response) => return response,
    };

    if let Err(error) = handle::mkdir(&resolved) {
        return file_error(&s, &parts, root_name, rel, error, None);
    }
    s.mark_index_dirty();
    respond(
        &s,
        &parts,
        200,
        json!({"ok": true}),
        true,
        Some(root_name),
        Some(rel),
        None,
    )
}

async fn rotate_token_ep(State(s): State<ApiState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    if let Err(resp) = post_gate(&s, &parts, body).await {
        return resp;
    }
    blocking_response(s.inner.file_jobs.clone(), move || {
        rotate_token_sync(s, parts)
    })
    .await
}

fn rotate_token_sync(s: ApiState, parts: axum::http::request::Parts) -> Response {
    match s.rotate_token_if(|current| token::check_auth_header(auth_header(&parts), current)) {
        // The new credential stays in the local token file.
        Ok(true) => respond(&s, &parts, 200, json!({"ok": true}), true, None, None, None),
        Ok(false) => unauthorized_response(&s, &parts),
        Err(e) => respond(
            &s,
            &parts,
            500,
            json!({"error": e.to_string()}),
            true,
            None,
            None,
            None,
        ),
    }
}

async fn not_found(State(s): State<ApiState>, req: Request) -> Response {
    let (parts, _) = req.into_parts();
    blocking_response(s.inner.control_jobs.clone(), move || {
        not_found_sync(s, parts)
    })
    .await
}

fn not_found_sync(s: ApiState, parts: axum::http::request::Parts) -> Response {
    match gate(&s, &parts) {
        Gate::Ok => {
            s.hit(true);
            respond(
                &s,
                &parts,
                404,
                json!({"error": "not found"}),
                true,
                None,
                None,
                None,
            )
        }
        Gate::Unauth => {
            s.hit(false);
            respond(
                &s,
                &parts,
                401,
                json!({"error": "unauthorized"}),
                false,
                None,
                None,
                None,
            )
        }
        Gate::RateLimited => {
            s.hit(false);
            respond(
                &s,
                &parts,
                429,
                json!({"error": "rate limit exceeded"}),
                false,
                None,
                None,
                None,
            )
        }
        Gate::NotFound => {
            s.hit(false);
            respond(
                &s,
                &parts,
                404,
                json!({"error": "not found"}),
                false,
                None,
                None,
                None,
            )
        }
    }
}

// ====================================================================
// 验收测试：攻击矩阵（以 11-17 对 Python 版的实测输出为基准）
// ====================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;
    use tower::ServiceExt;

    static NONCE: AtomicU64 = AtomicU64::new(0);

    struct Env {
        dir: PathBuf,
        app: Router,
        state: ApiState,
        root: PathBuf,
        token: String,
        token_path: PathBuf,
    }

    impl Drop for Env {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn setup(read_only: bool, options: ApiOptions) -> Env {
        let n = NONCE.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "muse-test-{}-{n}-{}",
            std::process::id(),
            token::generate()
        ));
        let root = dir.join("root");
        std::fs::create_dir_all(&root).unwrap();
        let token_path = dir.join("token");
        let audit_path = dir.join("audit.log");
        let tok = format!("test-token-value-{n:04}");
        std::fs::write(&token_path, &tok).unwrap();
        let mut roots = BTreeMap::new();
        roots.insert("r".to_string(), root.clone());
        let cfg = BridgeConfig {
            port: 0,
            exec_concurrency_limit: crate::core::config::DEFAULT_EXEC_CONCURRENCY_LIMIT,
            exec_memory_limit_mb: None,
            read_only,
            roots,
        };
        let paths = BridgePaths {
            config: dir.join("config.json"),
            token: token_path.clone(),
            audit: audit_path,
        };
        let (state, _rx) = ApiState::new(cfg, tok.clone(), paths, options);
        // 攻击矩阵针对旧版 /api 契约：按新前提显式开启兼容接口。
        state.set_legacy_api_enabled(true);
        let app = router(state.clone());
        Env {
            dir,
            app,
            state,
            root,
            token: tok,
            token_path,
        }
    }

    async fn call(
        app: &Router,
        method: &str,
        uri: &str,
        auth: Option<&str>,
        body: &str,
    ) -> (u16, Value, Option<String>) {
        let mut b = Request::builder().method(method).uri(uri);
        if let Some(t) = auth {
            b = b.header("authorization", format!("Bearer {t}"));
        }
        let req = b.body(Body::from(body.to_string())).unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status().as_u16();
        let ctype = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let v: Value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, v, ctype)
    }

    fn default_opts() -> ApiOptions {
        ApiOptions {
            rate_limit: 1000,
            rate_window_secs: 60,
            ..ApiOptions::default()
        }
    }

    #[tokio::test]
    async fn legacy_routes_are_not_found_until_explicitly_enabled() {
        let mut opts = default_opts();
        opts.rate_limit = 5;
        let e = setup(false, opts);
        e.state.set_legacy_api_enabled(false);
        // 即使持有旧令牌，旧表面在未开启时也按不存在处理，且不污染文件活动统计。
        let (code, _, _) = call(&e.app, "GET", "/api/health", Some(&e.token), "").await;
        assert_eq!(code, 404);
        let (code, _, _) = call(&e.app, "GET", "/api/list", Some(&e.token), "").await;
        assert_eq!(code, 404);
        let (code, _, _) = call(&e.app, "POST", "/api/mkdir", Some(&e.token), "{}").await;
        assert_eq!(code, 404);
        let stats = e.state.stats_snapshot();
        assert_eq!(stats["total"], stats["completed"]);
        assert_eq!(stats["file_activity"]["total"], 0);
        // Agent 表面不受影响：仍按自身鉴权返回 401。
        let (code, _, _) = call(&e.app, "GET", "/agent/v1/roots", Some(&e.token), "").await;
        assert_eq!(code, 401);
        // 未鉴权限流仍生效，防止关闭状态下匿名请求无节流刷写审计日志。
        let (code, _, _) = call(&e.app, "GET", "/api/health", None, "").await;
        assert_eq!(code, 404);
        let (code, _, _) = call(&e.app, "GET", "/api/health", None, "").await;
        assert_eq!(code, 429);
        // 显式开启后，持有旧令牌的请求不受未鉴权限流影响，直接恢复 200。
        e.state.set_legacy_api_enabled(true);
        let (code, _, _) = call(&e.app, "GET", "/api/health", Some(&e.token), "").await;
        assert_eq!(code, 200);
    }

    #[tokio::test]
    async fn root_status_returns_minimal_non_sensitive_ok_and_enforces_rate_limit() {
        let mut opts = default_opts();
        opts.rate_limit = 3;
        let e = setup(false, opts);
        e.state.set_legacy_api_enabled(false);

        // 1. 默认关闭旧版 /api 时，无鉴权 GET / 返回 200 极简状态，且不泄露版本、路径或令牌信息。
        let res = e
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        let bytes = axum::body::to_bytes(res.into_body(), 4096).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body, json!({"ok": true}));
        assert!(body.get("version").is_none());
        assert!(body.get("roots").is_none());

        // 2. HEAD / 同样返回 200 与空响应体（带 no-store），且即使携带任意 Authorization 头也不泄露校验结果。
        let head = e
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method("HEAD")
                    .uri("/")
                    .header(header::AUTHORIZATION, "Bearer not-a-real-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(head.status(), StatusCode::OK);
        assert_eq!(
            head.headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        let head_bytes = axum::body::to_bytes(head.into_body(), 4096).await.unwrap();
        assert!(head_bytes.is_empty());

        // 3. 非 GET/HEAD 方法（如 POST /）仍走未找到/不允许回退，保持既有封闭面。
        let (post_code, post_body, _) = call(&e.app, "POST", "/", None, "{}").await;
        assert_eq!(post_code, 404);
        assert_eq!(post_body["error"], "not found");

        // 4. 达到未鉴权限流上限后，GET / 返回 429 并附带 no-store，防止匿名探测绕过限流。
        let limited = e
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            limited
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );

        // 5. 统计保持一致：2 次 200 公开探测不计入文件活动，也不误记为鉴权失败。
        let stats = e.state.stats_snapshot();
        assert_eq!(stats["total"], 4);
        assert_eq!(stats["completed"], 4);
        assert_eq!(stats["authed"], 0);
        assert_eq!(stats["auth_failures"], 2);
        assert_eq!(stats["file_activity"]["total"], 0);
    }

    #[tokio::test]
    async fn root_status_deduplicates_consecutive_200_audits_but_records_first_and_recovery() {
        let mut opts = default_opts();
        opts.rate_limit = 10;
        let e = setup(false, opts);
        e.state.set_legacy_api_enabled(false);

        let root_audit_entries = || -> Vec<Value> {
            e.state
                .audit()
                .recent(None, 50)
                .entries
                .into_iter()
                .filter_map(|r| serde_json::from_str::<Value>(&r.text).ok())
                .filter(|v| v["endpoint"] == "/")
                .collect()
        };

        // 连续 3 次 GET / 200 只写 1 条审计记录，避免外部监控持续刷屏日志。
        for _ in 0..3 {
            let res = e
                .app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("GET")
                        .uri("/")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK);
        }
        let after_gets = root_audit_entries();
        assert_eq!(after_gets.len(), 1);
        assert_eq!(after_gets[0]["method"], "GET");
        assert_eq!(after_gets[0]["code"], 200);

        // 首次 HEAD / 200 独立记录 1 条，连续重复同样去重。
        for _ in 0..2 {
            let res = e
                .app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("HEAD")
                        .uri("/")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK);
        }
        assert_eq!(root_audit_entries().len(), 2);

        // 出现非 200（如 POST / -> 404）会记入审计并重置去重状态，后续恢复的 GET / 200 会重新记 1 条。
        let (post_code, _, _) = call(&e.app, "POST", "/", None, "{}").await;
        assert_eq!(post_code, 404);
        let res = e
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        let entries = root_audit_entries();
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[2]["method"], "POST");
        assert_eq!(entries[2]["code"], 404);
        assert_eq!(entries[3]["method"], "GET");
        assert_eq!(entries[3]["code"], 200);
    }

    #[tokio::test]
    async fn agent_routes_use_independent_credentials_and_per_operation_roots() {
        use super::super::access::{AccessPolicy, GrantScope, ScopeMode};
        use crate::profile::{ProfileKind, RuntimeProfile};

        let e = setup(false, default_opts());
        let profile = RuntimeProfile {
            kind: ProfileKind::Development,
            home: e.root.parent().unwrap().join("agent"),
            onboarding_qa: false,
        };
        let fixture = profile.home.join("files");
        std::fs::create_dir_all(&fixture).unwrap();
        std::fs::write(fixture.join("sample.txt"), "example").unwrap();
        let (access, error) = AccessRuntime::open(&profile);
        assert!(error.is_none());
        e.state.attach_access(access.clone());
        let mut policy = AccessPolicy {
            mode: ScopeMode::Full,
            roots: [("fixture".into(), fixture.clone())].into(),
            search: GrantScope::AllLocal,
            read: GrantScope::Folders,
            ..Default::default()
        };
        access.validate(&policy).unwrap();
        access.save(policy.clone(), false).unwrap();

        let (code, _, _) = call(&e.app, "GET", "/agent/v1/roots", Some(&e.token), "").await;
        assert_eq!(code, 401);
        let agent_token = access
            .issue_agent_token(|key| e.state.audit().protect_secret(key))
            .unwrap();
        let auth = Some(agent_token.as_str());

        let (code, _, _) = call(&e.app, "GET", "/api/health", auth, "").await;
        assert_eq!(code, 401);
        let (code, health, _) = call(&e.app, "GET", "/agent/v1/health", auth, "").await;
        assert_eq!(code, 200);
        assert_eq!(health, json!({"ok": true, "version": "1"}));
        assert_eq!(e.state.stats_snapshot()["file_activity"]["total"], 0);
        assert_eq!(
            call(&e.app, "GET", "/agent/v1/health", Some(&e.token), "")
                .await
                .0,
            401
        );
        let (code, roots, _) = call(&e.app, "GET", "/agent/v1/roots", auth, "").await;
        assert_eq!(code, 200);
        assert_eq!(
            roots["roots"],
            json!({"search":["test-disk"],"read":["fixture"],"write":[]})
        );
        let (code, desktop, _) = call(&e.app, "GET", "/agent/v1/locations/desktop", auth, "").await;
        assert_eq!(code, 200);
        assert_eq!(desktop["root"], "fixture");
        assert_eq!(desktop["path"], "");
        assert_eq!(desktop["absolute_path"], fixture.to_str().unwrap());
        let (code, search, _) = call(
            &e.app,
            "POST",
            "/agent/v1/search",
            auth,
            r#"{"name":"sample.txt"}"#,
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(search["hits"][0]["root"], "test-disk");
        assert_eq!(search["hits"][0]["path"], "sample.txt");
        access.clear_index().unwrap();
        let (code, search, _) = call(
            &e.app,
            "POST",
            "/agent/v1/search",
            auth,
            r#"{"name":"sample.txt"}"#,
        )
        .await;
        assert_eq!(code, 409);
        assert_eq!(search["error"], "search_index_cleared");
        let (code, _, _) = call(
            &e.app,
            "GET",
            "/agent/v1/read?root=test-disk&path=sample.txt",
            auth,
            "",
        )
        .await;
        assert_eq!(code, 403);
        let (code, file, _) = call(
            &e.app,
            "GET",
            "/agent/v1/read?root=fixture&path=sample.txt",
            auth,
            "",
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(file["content"], "example");
        let (code, _, _) = call(
            &e.app,
            "GET",
            "/agent/v1/read?root=fixture&path=../agent-token",
            auth,
            "",
        )
        .await;
        assert_eq!(code, 400);
        let write = r#"{"root":"test-disk","path":"sample.txt","content":"updated"}"#;
        let (code, _, _) = call(&e.app, "POST", "/agent/v1/write", auth, write).await;
        assert_eq!(code, 403);

        policy.read = GrantScope::Off;
        policy.write = GrantScope::AllLocal;
        access.save(policy, false).unwrap();
        let (code, _, _) = call(&e.app, "POST", "/agent/v1/write", auth, write).await;
        assert_eq!(code, 200);
        let (code, _, _) = call(
            &e.app,
            "POST",
            "/agent/v1/write",
            auth,
            r#"{"root":"test-disk","path":"sample.txt"}"#,
        )
        .await;
        assert_eq!(code, 400);
        assert_eq!(
            std::fs::read_to_string(fixture.join("sample.txt")).unwrap(),
            "updated"
        );
        let (code, _, _) = call(&e.app, "GET", "/agent/v1/list?root=test-disk", auth, "").await;
        assert_eq!(code, 403);
        let (code, _, _) = call(
            &e.app,
            "POST",
            "/agent/v1/mkdir",
            auth,
            r#"{"root":"test-disk","path":"new-dir"}"#,
        )
        .await;
        assert_eq!(code, 200);
        assert!(fixture.join("new-dir").is_dir());
        let (code, _, _) = call(&e.app, "POST", "/agent/v1/rotate-token", auth, "{}").await;
        assert_eq!(code, 404);
        let (code, _, _) = call(
            &e.app,
            "POST",
            "/agent/v1/rotate-token",
            Some(&e.token),
            "{}",
        )
        .await;
        assert_eq!(code, 401);

        access.revoke_all_agent_tokens().unwrap();
        let (code, _, _) = call(&e.app, "GET", "/agent/v1/roots", auth, "").await;
        assert_eq!(code, 401);
        let (code, _, _) = call(&e.app, "GET", "/api/health", Some(&e.token), "").await;
        assert_eq!(code, 200);
        let audit = std::fs::read_to_string(&e.state.paths().audit).unwrap();
        assert!(audit.contains(r#""endpoint":"/agent/v1/write""#));
        assert!(!audit.contains(&agent_token));
    }

    // ---- 鉴权与 health ----

    #[tokio::test]
    async fn health_flow() {
        let e = setup(false, default_opts());
        // 无令牌 → 401 {"error":"unauthorized"}（对齐 Python）
        let (c, v, ct) = call(&e.app, "GET", "/api/health", None, "").await;
        assert_eq!(c, 401);
        assert_eq!(v["error"], "unauthorized");
        assert_eq!(ct.as_deref(), Some("application/json; charset=utf-8"));
        // 带令牌 → 200 全字段
        let (c, v, _) = call(&e.app, "GET", "/api/health", Some(&e.token), "").await;
        assert_eq!(c, 200);
        assert_eq!(v["ok"], true);
        assert_eq!(v["version"], VERSION);
        assert_eq!(v["roots"], json!(["r"]));
        assert_eq!(v["read_only"], false);
    }

    #[tokio::test]
    async fn unknown_root_and_endpoint() {
        let e = setup(false, default_opts());
        let (c, v, _) = call(&e.app, "GET", "/api/list?root=&path=", Some(&e.token), "").await;
        assert_eq!(c, 400);
        assert_eq!(v["error"], "unknown root");
        let (c, v, _) = call(&e.app, "GET", "/api/nope", Some(&e.token), "").await;
        assert_eq!(c, 404);
        assert_eq!(v["error"], "not found");
        let (c, _, _) = call(&e.app, "POST", "/api/nope", Some(&e.token), "{}").await;
        assert_eq!(c, 404);
    }

    // ---- 攻击矩阵：路径穿越 ----

    #[tokio::test]
    async fn traversal_matrix() {
        let e = setup(false, default_opts());
        // 逃逸型：报错串与 Python 一致（反斜杠分隔符仅在 Windows 上成立，见下）。
        for uri in [
            "/api/read?root=r&path=../../escape.txt",
            "/api/read?root=r&path=..%2f..%2fescape.txt",
            "/api/read?root=r&path=%2e%2e%2f%2e%2e%2fescape.txt",
            "/api/read?root=r&path=..",
            "/api/write", // 见下：POST 用 body 测
        ] {
            if uri == "/api/write" {
                continue;
            }
            let (c, v, _) = call(&e.app, "GET", uri, Some(&e.token), "").await;
            assert_eq!(c, 400, "GET {uri}");
            assert_eq!(v["error"], "path escapes root", "GET {uri}");
        }
        // 根内 ".."（Python 允许 realpath 落回根内；有意收紧为 400）
        let (c, v, _) = call(
            &e.app,
            "GET",
            "/api/read?root=r&path=sub%2f..%2fok.txt",
            Some(&e.token),
            "",
        )
        .await;
        assert_eq!(c, 400);
        assert_eq!(v["error"], "invalid path");
        // 写入穿越
        for path in ["../escape_write.txt"] {
            let body = json!({"root":"r","path":path,"content":"x"}).to_string();
            let (c, v, _) = call(&e.app, "POST", "/api/write", Some(&e.token), &body).await;
            assert_eq!(c, 400, "write {path}");
            assert_eq!(v["error"], "path escapes root", "write {path}");
        }
        // 磁盘上不存在逃逸产物
        assert!(!e.root.parent().unwrap().join("escape.txt").exists());
        assert!(!e.root.parent().unwrap().join("escape_w.txt").exists());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn traversal_matrix_backslash() {
        let e = setup(false, default_opts());
        let uri = "/api/read?root=r&path=..%5c..%5cescape.txt";
        let (c, v, _) = call(&e.app, "GET", uri, Some(&e.token), "").await;
        assert_eq!(c, 400, "GET {uri}");
        assert_eq!(v["error"], "path escapes root", "GET {uri}");
        let body = json!({"root":"r","path":"..\\..\\escape_w.txt","content":"x"}).to_string();
        let (c, v, _) = call(&e.app, "POST", "/api/write", Some(&e.token), &body).await;
        assert_eq!(c, 400, "write backslash");
        assert_eq!(v["error"], "path escapes root", "write backslash");
        assert!(!e.root.parent().unwrap().join("escape_w.txt").exists());
    }

    #[tokio::test]
    async fn absolute_paths_rejected() {
        let e = setup(false, default_opts());
        let (c, v, _) = call(
            &e.app,
            "GET",
            "/api/read?root=r&path=%2fetc%2fpasswd",
            Some(&e.token),
            "",
        )
        .await;
        assert_eq!(c, 400);
        assert_eq!(v["error"], "path must be relative");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn absolute_unc_device_paths() {
        let e = setup(false, default_opts());
        for path in [
            "C:\\Windows\\win.ini",
            "C:/Windows/win.ini",
            "\\\\127.0.0.1\\c$\\Windows\\win.ini",
            "\\\\.\\C:\\Windows\\win.ini",
            "\\\\?\\C:\\Windows\\win.ini",
        ] {
            let uri = format!("/api/read?root=r&path={}", urlencode(path));
            let (c, v, _) = call(&e.app, "GET", &uri, Some(&e.token), "").await;
            assert_eq!(c, 400, "{path}");
            assert_eq!(v["error"], "path must be relative", "{path}");
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn reserved_device_names() {
        let e = setup(false, default_opts());
        for path in [
            "CON", "CON.txt", "PRN", "AUX", "NUL", "NUL.txt", "COM1", "LPT1", "com2",
        ] {
            let uri = format!("/api/read?root=r&path={}", urlencode(path));
            let (c, v, _) = call(&e.app, "GET", &uri, Some(&e.token), "").await;
            assert_eq!(c, 400, "{path}");
            assert_eq!(v["error"], "invalid path", "{path}");
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn ads_and_trailing_dot_space() {
        let e = setup(false, default_opts());
        // ADS 数据流（Python 曾返回 200 —— 缺陷，修复后 400）
        let (c, v, _) = call(
            &e.app,
            "GET",
            "/api/read?root=r&path=a.txt%3a%3a%24DATA",
            Some(&e.token),
            "",
        )
        .await;
        assert_eq!(c, 400);
        assert_eq!(v["error"], "invalid path");
        // 先放一个正常文件
        let body = json!({"root":"r","path":"a.txt","content":"hello"}).to_string();
        let (c, _, _) = call(&e.app, "POST", "/api/write", Some(&e.token), &body).await;
        assert_eq!(c, 200);
        // 尾部点 / 尾部空格读取（Python 曾 200 别名 —— 缺陷，修复后 400）
        let (c, _, _) = call(
            &e.app,
            "GET",
            "/api/read?root=r&path=a.txt.",
            Some(&e.token),
            "",
        )
        .await;
        assert_eq!(c, 400);
        let (c, _, _) = call(
            &e.app,
            "GET",
            "/api/read?root=r&path=a.txt%20",
            Some(&e.token),
            "",
        )
        .await;
        assert_eq!(c, 400);
        // 尾部点写入不得碰原文件
        let body = json!({"root":"r","path":"a.txt.","content":"hijack"}).to_string();
        let (c, _, _) = call(&e.app, "POST", "/api/write", Some(&e.token), &body).await;
        assert_eq!(c, 400);
        let (c, v, _) = call(
            &e.app,
            "GET",
            "/api/read?root=r&path=a.txt",
            Some(&e.token),
            "",
        )
        .await;
        assert_eq!(c, 200);
        assert_eq!(v["content"], "hello");
        // 磁盘上没有产生 "a.txt." 变体
        assert_eq!(std::fs::read_dir(&e.root).unwrap().count(), 1);
    }

    #[cfg(any(windows, unix))]
    fn link_fixture(e: &Env) -> PathBuf {
        let outside = e.root.parent().unwrap().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("sentinel.txt"), "outside").unwrap();
        outside
    }

    /// 重解析点/符号链接必须被授权闸门挡住：读取与写入都不得触及根外文件。
    #[cfg(any(windows, unix))]
    async fn assert_link_rejected(e: &Env, kind: &str, outside: &Path) {
        let uri = format!("/api/list?root=r&path={kind}");
        let (code, _, _) = call(&e.app, "GET", &uri, Some(&e.token), "").await;
        assert_eq!(code, 400, "{kind} 列目录未被拒绝");
        let uri = format!("/api/read?root=r&path={kind}%2fsentinel.txt");
        let (code, body, _) = call(&e.app, "GET", &uri, Some(&e.token), "").await;
        assert_eq!(code, 400, "{kind} 读取未被拒绝");
        assert_eq!(body["error"], "path escapes root", "{kind}");
        let body = json!({"root":"r","path":format!("{kind}/sentinel.txt"),"content":"changed"})
            .to_string();
        let (code, _, _) = call(&e.app, "POST", "/api/write", Some(&e.token), &body).await;
        assert_eq!(code, 400, "{kind} 写入未被拒绝");
        assert_eq!(
            std::fs::read_to_string(outside.join("sentinel.txt")).unwrap(),
            "outside",
            "{kind} 改写了根外文件"
        );
        // 建目录同样不得穿过重解析点。
        let body = json!({"root":"r","path":format!("{kind}/newdir")}).to_string();
        let (code, _, _) = call(&e.app, "POST", "/api/mkdir", Some(&e.token), &body).await;
        assert_eq!(code, 400, "{kind} 建目录未被拒绝");
        assert!(!outside.join("newdir").exists(), "{kind} 在根外建了目录");
    }

    /// 目录联接不要求管理员权限，创建失败即真实失败，不能算作通过。
    #[cfg(windows)]
    #[tokio::test]
    async fn junction_escape() {
        use std::os::windows::process::CommandExt;
        let e = setup(false, default_opts());
        let outside = link_fixture(&e);
        let link = e.root.join("junction");
        let status = std::process::Command::new("cmd.exe")
            .creation_flags(0x08000000)
            .args(["/D", "/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "目录联接未创建，不能将攻击矩阵判为通过");
        assert_link_rejected(&e, "junction", &outside).await;
        std::fs::remove_dir(&link).unwrap();
    }

    /// 符号链接需要 SeCreateSymbolicLinkPrivilege（管理员或开发者模式）。
    /// 缺权限时本机标为未覆盖；设置 `MUSE_CONNECTOR_REQUIRE_SYMLINK_TESTS=1` 时改为失败，
    /// 供 CI 断言该用例确实执行，避免把跳过当成通过。
    #[cfg(windows)]
    #[tokio::test]
    async fn symlink_escape() {
        let e = setup(false, default_opts());
        let outside = link_fixture(&e);
        let link = e.root.join("symlink");
        if let Err(error) = std::os::windows::fs::symlink_dir(&outside, &link) {
            assert!(
                matches!(error.raw_os_error(), Some(5 | 1314)),
                "符号链接创建失败且不是权限原因，不能将攻击矩阵判为通过: {error:?}"
            );
            assert!(
                std::env::var_os("MUSE_CONNECTOR_REQUIRE_SYMLINK_TESTS").is_none(),
                "当前环境缺少创建符号链接的权限，symlink_escape 未覆盖: {error:?}"
            );
            eprintln!("symlink_escape 未覆盖：环境不允许创建符号链接（{error:?}）");
            return;
        }
        assert_link_rejected(&e, "symlink", &outside).await;
        std::fs::remove_dir(&link).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlink_escape() {
        let e = setup(false, default_opts());
        let outside = link_fixture(&e);
        let link = e.root.join("symlink");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert_link_rejected(&e, "symlink", &outside).await;
        std::fs::remove_file(&link).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unix_allows_windows_reserved_and_colon_filenames() {
        let e = setup(false, default_opts());
        for name in ["CON.txt", "note:2026.md"] {
            let body = json!({"root":"r","path":name,"content":"ok"}).to_string();
            let (c, _, _) = call(&e.app, "POST", "/api/write", Some(&e.token), &body).await;
            assert_eq!(c, 200, "write {name}");
            let uri = format!("/api/read?root=r&path={}", urlencode(name));
            let (c, v, _) = call(&e.app, "GET", &uri, Some(&e.token), "").await;
            assert_eq!(c, 200, "read {name}");
            assert_eq!(v["content"], "ok");
        }
    }

    // ---- 读写功能矩阵 ----

    #[tokio::test]
    async fn write_read_roundtrip_text() {
        let e = setup(false, default_opts());
        let body = json!({"root":"r","path":"notes/todo.txt","content":"你好，MuseLink\nline 2"})
            .to_string();
        let (c, v, _) = call(&e.app, "POST", "/api/write", Some(&e.token), &body).await;
        assert_eq!(c, 200);
        assert_eq!(v["ok"], true);
        assert_eq!(v["bytes"], json!("你好，MuseLink\nline 2".len() as u64));
        // 磁盘真实存在且父目录自动创建
        assert!(e.root.join("notes").join("todo.txt").exists());
        // 读回
        let (c, v, _) = call(
            &e.app,
            "GET",
            "/api/read?root=r&path=notes%2ftodo.txt",
            Some(&e.token),
            "",
        )
        .await;
        assert_eq!(c, 200);
        assert_eq!(v["encoding"], "text");
        assert_eq!(v["content"], "你好，MuseLink\nline 2");
        // 覆盖写
        let body = json!({"root":"r","path":"notes/todo.txt","content":"replaced"}).to_string();
        let (c, _, _) = call(&e.app, "POST", "/api/write", Some(&e.token), &body).await;
        assert_eq!(c, 200);
        let (c, v, _) = call(
            &e.app,
            "GET",
            "/api/read?root=r&path=notes%2ftodo.txt",
            Some(&e.token),
            "",
        )
        .await;
        assert_eq!(c, 200);
        assert_eq!(v["content"], "replaced");
    }

    #[tokio::test]
    async fn write_read_base64_binary() {
        let e = setup(false, default_opts());
        let blob: Vec<u8> = (0..=255u8).collect();
        let body =
            json!({"root":"r","path":"bin.dat","content":B64.encode(&blob),"encoding":"base64"})
                .to_string();
        let (c, v, _) = call(&e.app, "POST", "/api/write", Some(&e.token), &body).await;
        assert_eq!(c, 200);
        assert_eq!(v["bytes"], 256);
        let (c, v, _) = call(
            &e.app,
            "GET",
            "/api/read?root=r&path=bin.dat",
            Some(&e.token),
            "",
        )
        .await;
        assert_eq!(c, 200);
        assert_eq!(v["encoding"], "base64");
        assert_eq!(B64.decode(v["content"].as_str().unwrap()).unwrap(), blob);
    }

    #[tokio::test]
    async fn error_shapes() {
        let e = setup(false, default_opts());
        // 读缺失
        let (c, v, _) = call(
            &e.app,
            "GET",
            "/api/read?root=r&path=nope.txt",
            Some(&e.token),
            "",
        )
        .await;
        assert_eq!(c, 404);
        assert_eq!(v["error"], "not a file");
        // list 非目录
        let body = json!({"root":"r","path":"a.txt","content":"x"}).to_string();
        call(&e.app, "POST", "/api/write", Some(&e.token), &body).await;
        let (c, v, _) = call(
            &e.app,
            "GET",
            "/api/list?root=r&path=a.txt",
            Some(&e.token),
            "",
        )
        .await;
        assert_eq!(c, 404);
        assert_eq!(v["error"], "not a directory");
        // 目标是目录：先 mkdir，再对同路径 write → 400
        let body = json!({"root":"r","path":"notes"}).to_string();
        let (c, _, _) = call(&e.app, "POST", "/api/mkdir", Some(&e.token), &body).await;
        assert_eq!(c, 200);
        let body = json!({"root":"r","path":"notes","content":"x"}).to_string();
        let (c, v, _) = call(&e.app, "POST", "/api/write", Some(&e.token), &body).await;
        assert_eq!(c, 400);
        assert_eq!(v["error"], "target is a directory");
        // 非法 JSON
        let (c, v, _) = call(&e.app, "POST", "/api/write", Some(&e.token), "not json").await;
        assert_eq!(c, 400);
        assert_eq!(v["error"], "invalid json");
        // 空 body → root 缺失 → unknown root（对齐 Python）
        let (c, v, _) = call(&e.app, "POST", "/api/write", Some(&e.token), "").await;
        assert_eq!(c, 400);
        assert_eq!(v["error"], "unknown root");
        // 坏 base64
        let body =
            json!({"root":"r","path":"x.bin","content":"@@@","encoding":"base64"}).to_string();
        let (c, v, _) = call(&e.app, "POST", "/api/write", Some(&e.token), &body).await;
        assert_eq!(c, 400);
        assert_eq!(v["error"], "bad content encoding");
    }

    #[tokio::test]
    async fn content_type_errors_never_truncate_and_base64_accepts_whitespace() {
        let e = setup(false, default_opts());
        std::fs::write(e.root.join("keep.txt"), "keep").unwrap();
        for content in [json!(null), json!(123), json!({"value":"wrong"})] {
            let body = json!({"root":"r","path":"keep.txt","content":content}).to_string();
            let (code, _, _) = call(&e.app, "POST", "/api/write", Some(&e.token), &body).await;
            assert_eq!(code, 400);
            assert_eq!(
                std::fs::read_to_string(e.root.join("keep.txt")).unwrap(),
                "keep"
            );
        }
        let body =
            json!({"root":"r","path":"base64.bin","encoding":"base64","content":"aG Vs\r\nbG8=\t"})
                .to_string();
        let (code, _, _) = call(&e.app, "POST", "/api/write", Some(&e.token), &body).await;
        assert_eq!(code, 200);
        assert_eq!(std::fs::read(e.root.join("base64.bin")).unwrap(), b"hello");
    }

    #[tokio::test]
    async fn conditional_writes_preserve_first_edit_and_return_next_version() {
        use super::super::access::{AccessPolicy, GrantScope, ScopeMode};
        use crate::profile::{ProfileKind, RuntimeProfile};

        let e = setup(false, default_opts());
        let home = std::env::temp_dir().join(format!("muse-cond-test-{}", token::generate()));
        let profile = RuntimeProfile {
            kind: ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        };
        profile.initialize_development().unwrap();
        let fixture = home.join("files");
        let (access, error) = AccessRuntime::open(&profile);
        assert_eq!(error, None);
        e.state.attach_access(access.clone());
        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [("fixture".into(), fixture.clone())].into(),
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..Default::default()
        };
        access.save(policy, false).unwrap();
        let key = access.issue_agent_token(|_| {}).unwrap();

        std::fs::write(fixture.join("edit"), "base").unwrap();
        let (code, read, _) = call(
            &e.app,
            "GET",
            "/agent/v1/read?root=fixture&path=edit",
            Some(&key),
            "",
        )
        .await;
        assert_eq!(code, 200);
        let initial_version = read["edit_version"].as_str().unwrap().to_owned();

        let edit = |s: &str, v: &str| {
            json!({"root": "fixture", "path": "edit", "content": s, "if_version": v}).to_string()
        };
        let (a, b) = (
            edit("aaaa", &initial_version),
            edit("bbbb", &initial_version),
        );
        let (first, second) = tokio::join!(
            call(&e.app, "POST", "/agent/v1/write", Some(&key), &a),
            call(&e.app, "POST", "/agent/v1/write", Some(&key), &b)
        );
        assert!(matches!((first.0, second.0), (200, 412) | (412, 200)));
        let winner = if first.0 == 200 { &first.1 } else { &second.1 };
        let expected_text = if first.0 == 200 { "aaaa" } else { "bbbb" };
        assert_eq!(
            std::fs::read_to_string(fixture.join("edit")).unwrap(),
            expected_text
        );
        let next_version = winner["edit_version"].as_str().unwrap().to_owned();
        assert_ne!(next_version, initial_version);

        // Chained edit using the edit_version returned by write (and case-insensitive hex).
        let uppercase_hex = format!(
            "sha256-{}",
            next_version
                .strip_prefix("sha256-")
                .unwrap()
                .to_ascii_uppercase()
        );
        let (code, chained, _) = call(
            &e.app,
            "POST",
            "/agent/v1/write",
            Some(&key),
            &edit("cccc", &uppercase_hex),
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(
            std::fs::read_to_string(fixture.join("edit")).unwrap(),
            "cccc"
        );
        assert_eq!(
            chained["edit_version"].as_str().unwrap(),
            edit_version(b"cccc")
        );

        // Explicit null if_version is treated as an unconditional write; malformed values fail 400.
        let null_body =
            json!({"root": "fixture", "path": "edit", "content": "dddd", "if_version": null})
                .to_string();
        assert_eq!(
            call(&e.app, "POST", "/agent/v1/write", Some(&key), &null_body)
                .await
                .0,
            200
        );
        let bad_body =
            json!({"root": "fixture", "path": "edit", "content": "eeee", "if_version": "bad"})
                .to_string();
        assert_eq!(
            call(&e.app, "POST", "/agent/v1/write", Some(&key), &bad_body)
                .await
                .0,
            400
        );

        let _ = std::fs::remove_dir_all(home);
    }

    #[tokio::test]
    async fn same_size_local_edit_with_restored_timestamp_invalidates_edit_version() {
        use super::super::access::{AccessPolicy, GrantScope, ScopeMode};
        use crate::profile::{ProfileKind, RuntimeProfile};

        let e = setup(false, default_opts());
        let home = std::env::temp_dir().join(format!("muse-mtime-test-{}", token::generate()));
        let profile = RuntimeProfile {
            kind: ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        };
        profile.initialize_development().unwrap();
        let root = home.join("files");
        let (access, error) = AccessRuntime::open(&profile);
        assert_eq!(error, None);
        e.state.attach_access(access.clone());
        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [("fixture".into(), root.clone())].into(),
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..Default::default()
        };
        access.save(policy, false).unwrap();
        let key = access.issue_agent_token(|_| {}).unwrap();

        let path = root.join("edit");
        std::fs::write(&path, b"base").unwrap();
        let modified = path.metadata().unwrap().modified().unwrap();
        let (_, read, _) = call(
            &e.app,
            "GET",
            "/agent/v1/read?root=fixture&path=edit",
            Some(&key),
            "",
        )
        .await;
        std::fs::write(&path, b"disk").unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let body = json!({
            "root": "fixture",
            "path": "edit",
            "content": "client",
            "if_version": read["edit_version"]
        })
        .to_string();
        assert_eq!(
            call(&e.app, "POST", "/agent/v1/write", Some(&key), &body)
                .await
                .0,
            412
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"disk");

        let _ = std::fs::remove_dir_all(home);
    }

    #[tokio::test]
    async fn agent_health_is_constant_above_root_response_limits() {
        use super::super::access::{AccessPolicy, GrantScope, ScopeMode};
        use crate::profile::{ProfileKind, RuntimeProfile};

        let e = setup(false, default_opts());
        let home = std::env::temp_dir().join(format!("muse-health-test-{}", token::generate()));
        let profile = RuntimeProfile {
            kind: ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        };
        profile.initialize_development().unwrap();
        let fixture = home.join("files");
        let (access, error) = AccessRuntime::open(&profile);
        assert_eq!(error, None);
        e.state.attach_access(access.clone());

        let mut policy = AccessPolicy {
            mode: ScopeMode::Folders,
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..Default::default()
        };
        for n in 0..400 {
            let path = fixture.join(n.to_string());
            std::fs::create_dir(&path).unwrap();
            policy.roots.insert(
                format!("authorized-folder-{:04}-{}", n, "x".repeat(36)),
                path,
            );
        }
        access.save(policy, false).unwrap();
        let key = access.issue_agent_token(|_| {}).unwrap();

        let (code, roots, _) = call(&e.app, "GET", "/agent/v1/roots", Some(&key), "").await;
        assert_eq!(code, 200);
        assert!(serde_json::to_vec(&roots).unwrap().len() > 65536);

        let (code, health, _) = call(&e.app, "GET", "/agent/v1/health", Some(&key), "").await;
        assert_eq!(code, 200);
        assert_eq!(health, json!({"ok": true, "version": "1"}));
        assert_eq!(e.state.stats_snapshot()["file_activity"]["total"], 0);
        assert!(matches_agent_health(&health));
        assert!(!matches_agent_health(&roots));
        assert!(!matches_agent_health(
            &json!({"ok": true, "version": "0.3"})
        ));

        let (code, compact, _) =
            call(&e.app, "GET", "/api/health?compact=1", Some(&e.token), "").await;
        assert_eq!(code, 200);
        assert_eq!(compact, json!({"ok": true, "version": VERSION}));
        assert!(compact.get("roots").is_none());

        let _ = std::fs::remove_dir_all(home);
    }

    #[tokio::test]
    async fn health_probes_stay_audited_without_changing_file_activity() {
        let e = setup(false, default_opts());
        call(&e.app, "GET", "/api/health", Some(&e.token), "").await;
        assert_eq!(e.state.stats_snapshot()["file_activity"]["total"], 0);
        let body = json!({"root":"r","path":"activity.txt","content":"file"}).to_string();
        assert_eq!(
            call(&e.app, "POST", "/api/write", Some(&e.token), &body)
                .await
                .0,
            200
        );
        let activity = e.state.stats_snapshot()["file_activity"].clone();
        assert_eq!(activity["written_bytes"], 4);
        assert!(activity["last_request"].is_string());
        for _ in 0..3 {
            call(&e.app, "GET", "/api/health", Some(&e.token), "").await;
        }
        assert_eq!(e.state.stats_snapshot()["file_activity"], activity);
        call(
            &e.app,
            "GET",
            "/api/read?root=r&path=activity.txt",
            None,
            "",
        )
        .await;
        let snapshot = e.state.stats_snapshot();
        assert_eq!(snapshot["total"], 6);
        assert_eq!(snapshot["file_activity"]["total"], 2);
        assert_eq!(snapshot["file_activity"]["auth_failures"], 1);
        assert_eq!(
            snapshot["file_activity"]["last_request"],
            activity["last_request"]
        );
        assert_eq!(e.state.audit().recent(None, 1000).entries.len(), 6);
    }
    #[tokio::test]
    async fn list_format() {
        let e = setup(false, default_opts());
        for (p, c) in [("b.txt", "1"), ("z.txt", "2"), ("a.txt", "3")] {
            let body = json!({"root":"r","path":p,"content":c}).to_string();
            call(&e.app, "POST", "/api/write", Some(&e.token), &body).await;
        }
        // mkdir
        let body = json!({"root":"r","path":"dirA"}).to_string();
        let (c, v, _) = call(&e.app, "POST", "/api/mkdir", Some(&e.token), &body).await;
        assert_eq!(c, 200);
        assert_eq!(v["ok"], true);
        let (c, v, _) = call(&e.app, "GET", "/api/list?root=r&path=", Some(&e.token), "").await;
        assert_eq!(c, 200);
        let names: Vec<&str> = v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["dirA", "a.txt", "b.txt", "z.txt"]); // 目录在前，名称序
        assert_eq!(v["truncated"], false);
        let first = &v["entries"][0];
        assert_eq!(first["type"], "dir");
        assert!(first["mtime"].is_number());
        assert!(first["size"].is_number());
    }

    #[tokio::test]
    async fn list_truncates_after_directory_and_case_insensitive_ordering() {
        let e = setup(
            false,
            ApiOptions {
                list_max: 3,
                ..default_opts()
            },
        );
        for name in ["Z.txt", "a.txt", "B.txt"] {
            std::fs::write(e.root.join(name), b"sample").unwrap();
        }
        for name in ["z-dir", "A-dir"] {
            std::fs::create_dir(e.root.join(name)).unwrap();
        }
        let (code, list, _) =
            call(&e.app, "GET", "/api/list?root=r&path=", Some(&e.token), "").await;
        assert_eq!(code, 200);
        assert_eq!(list["truncated"], true);
        let names: Vec<_> = list["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["A-dir", "z-dir", "a.txt"]);
    }

    #[tokio::test]
    async fn list_keeps_the_first_entries_of_a_directory_far_above_the_limit() {
        let e = setup(
            false,
            ApiOptions {
                list_max: 5,
                ..default_opts()
            },
        );
        // Far more entries than the limit, so the bounded selection runs
        // several times while the directory is enumerated.
        for index in (0..60).rev() {
            std::fs::write(e.root.join(format!("f{index:02}.txt")), b"x").unwrap();
        }
        for name in ["d2", "D1"] {
            std::fs::create_dir(e.root.join(name)).unwrap();
        }
        let (code, list, _) =
            call(&e.app, "GET", "/api/list?root=r&path=", Some(&e.token), "").await;
        assert_eq!(code, 200);
        assert_eq!(list["truncated"], true);
        let names: Vec<_> = list["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["D1", "d2", "f00.txt", "f01.txt", "f02.txt"]);

        // Exactly at the limit nothing is cut and nothing is reported as cut.
        let exact = e.root.join("exact");
        std::fs::create_dir(&exact).unwrap();
        for index in 0..5 {
            std::fs::write(exact.join(format!("g{index}.txt")), b"x").unwrap();
        }
        let (code, list, _) = call(
            &e.app,
            "GET",
            "/api/list?root=r&path=exact",
            Some(&e.token),
            "",
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(list["truncated"], false);
        assert_eq!(list["entries"].as_array().unwrap().len(), 5);
    }

    #[tokio::test]
    async fn oversized_paths_are_rejected() {
        let e = setup(false, default_opts());
        // Megabytes of path text inside an otherwise valid write request.
        let huge = "a/".repeat(1024 * 1024);
        let body = json!({"root": "r", "path": huge, "content": "x"}).to_string();
        let (code, response, _) = call(&e.app, "POST", "/api/write", Some(&e.token), &body).await;
        assert_eq!(code, 400);
        assert_eq!(response["error"], "invalid path");

        let (_fixture, agent_token) = setup_agent_file_grant(&e);
        let body = json!({"root": "fixture", "path": huge, "content": "x"}).to_string();
        let (code, response, _) =
            call(&e.app, "POST", "/agent/v1/write", Some(&agent_token), &body).await;
        assert_eq!(code, 400);
        assert_eq!(response["error"], "invalid path");
    }

    #[test]
    fn unauth_rate_table_prunes_expired_and_enforces_hard_cap() {
        let e = setup(false, default_opts());
        {
            let mut map = e.state.inner.rate.lock().unwrap();
            let active = Instant::now();
            for i in 0..RATE_TABLE_HARD_LIMIT {
                map.insert(format!("198.51.100.{i}"), (active, 1));
            }
        }
        assert!(
            !allow_unauth(&e.state, "203.0.113.99"),
            "unknown caller must be fail-closed once hard cap is saturated"
        );
        assert_eq!(
            e.state.inner.rate.lock().unwrap().len(),
            RATE_TABLE_HARD_LIMIT
        );
    }

    #[tokio::test]
    async fn read_only_mode_403() {
        let e = setup(true, default_opts());
        let body = json!({"root":"r","path":"x.txt","content":"x"}).to_string();
        let (c, v, _) = call(&e.app, "POST", "/api/write", Some(&e.token), &body).await;
        assert_eq!(c, 403);
        assert_eq!(
            v["error"],
            "read-only mode (set read_only=false in config.json)"
        );
        let body = json!({"root":"r","path":"d"}).to_string();
        let (c, _, _) = call(&e.app, "POST", "/api/mkdir", Some(&e.token), &body).await;
        assert_eq!(c, 403);
        // 只读不影响读
        let (c, _, _) = call(&e.app, "GET", "/api/health", Some(&e.token), "").await;
        assert_eq!(c, 200);
    }

    #[tokio::test]
    async fn rate_limit_only_counts_unauth() {
        let opts = ApiOptions {
            rate_limit: 3,
            ..default_opts()
        };
        let e = setup(false, opts);
        // 3 次未鉴权：401
        for _ in 0..3 {
            let (c, v, _) = call(&e.app, "GET", "/api/health", None, "").await;
            assert_eq!(c, 401);
            assert_eq!(v["error"], "unauthorized");
        }
        // 第 4 次：429（对齐 Python 文案）
        let (c, v, _) = call(&e.app, "GET", "/api/health", None, "").await;
        assert_eq!(c, 429);
        assert_eq!(v["error"], "rate limit exceeded");
        // 鉴权请求不受限流影响（缺陷修复点）
        for _ in 0..5 {
            let (c, _, _) = call(&e.app, "GET", "/api/health", Some(&e.token), "").await;
            assert_eq!(c, 200);
        }
    }

    #[tokio::test]
    async fn rotate_token_invalidates_old() {
        let e = setup(false, default_opts());
        let (c, v, _) = call(&e.app, "POST", "/api/rotate-token", Some(&e.token), "").await;
        assert_eq!(c, 200);
        assert_eq!(v["ok"], true);
        assert!(v.get("token").is_none(), "新令牌绝不回显");
        // 旧令牌失效
        let (c, _, _) = call(&e.app, "GET", "/api/health", Some(&e.token), "").await;
        assert_eq!(c, 401);
        // 文件里的新令牌可用
        let new_tok = std::fs::read_to_string(&e.token_path)
            .unwrap()
            .trim()
            .to_string();
        assert_eq!(new_tok.len(), 43);
        assert_ne!(new_tok, e.token);
        assert_eq!(e.state.token(), new_tok);
        let old_header = format!("Bearer {}", e.token);
        assert!(
            !e.state
                .rotate_token_if(|current| token::check_auth_header(Some(&old_header), current))
                .unwrap()
        );
        assert_eq!(token::load(&e.token_path).unwrap(), new_tok);
        let (c, _, _) = call(&e.app, "GET", "/api/health", Some(&new_tok), "").await;
        assert_eq!(c, 200);
    }

    #[test]
    fn legacy_mutations_hold_the_rotation_guard() {
        let e = setup(false, default_opts());
        let legacy = e.state.legacy_mutation_guard();
        assert!(e.state.inner.token_update.try_write().is_err());
        assert!(e.state.as_agent().legacy_mutation_guard().is_none());
        drop(legacy);
        assert!(e.state.inner.token_update.try_write().is_ok());
    }

    #[tokio::test]
    async fn size_limits() {
        let opts = ApiOptions {
            max_write: 1024,
            ..default_opts()
        };
        let e = setup(false, opts);
        // content 解码后超限；请求体本身仍在编码后上限内
        let big = "x".repeat(2000);
        let body = json!({"root":"r","path":"big.txt","content":big}).to_string();
        let (c, v, _) = call(&e.app, "POST", "/api/write", Some(&e.token), &body).await;
        assert_eq!(c, 413);
        assert_eq!(v["error"], "content too large");
        assert!(!e.root.join("big.txt").exists());
        // 原始 payload 超出编码后上限（max_write 的 Base64 长度 + 元数据余量）
        let limit = encoded_write_limit(1024);
        let huge = json!({"root":"r","path":"big.txt","content":"y".repeat(limit)}).to_string();
        assert!(huge.len() > limit);
        let (c, v, _) = call(&e.app, "POST", "/api/write", Some(&e.token), &huge).await;
        assert_eq!(c, 413);
        assert_eq!(v["error"], "payload too large");
        assert!(!e.root.join("big.txt").exists());

        // 读超限
        let opts = ApiOptions {
            max_read: 2048,
            max_write: 64 * 1024,
            ..default_opts()
        };
        let e2 = setup(false, opts);
        let blob = vec![0u8; 3000];
        let body =
            json!({"root":"r","path":"blob.bin","content":B64.encode(&blob),"encoding":"base64"})
                .to_string();
        let (c, _, _) = call(&e2.app, "POST", "/api/write", Some(&e2.token), &body).await;
        assert_eq!(c, 200);
        let (c, v, _) = call(
            &e2.app,
            "GET",
            "/api/read?root=r&path=blob.bin",
            Some(&e2.token),
            "",
        )
        .await;
        assert_eq!(c, 413);
        assert_eq!(v["error"], "file too large (3000 bytes)");
    }

    #[test]
    fn write_envelope_covers_base64_and_metadata() {
        // 10 MiB 恰好编码成 13,981,016 字节，再加 32 KiB 元数据余量
        assert_eq!(
            B64.encode(vec![0u8; MAX_WRITE_BYTES as usize]).len(),
            13_981_016
        );
        assert_eq!(encoded_write_limit(MAX_WRITE_BYTES), 14_013_784);
        assert_eq!(encoded_write_limit(0), MAX_METADATA_REQUEST_BYTES);
        // 3 字节 -> 4 个字符，向上取整
        assert_eq!(encoded_write_limit(1) - MAX_METADATA_REQUEST_BYTES, 4);
        assert_eq!(encoded_write_limit(3) - MAX_METADATA_REQUEST_BYTES, 4);
        assert_eq!(encoded_write_limit(4) - MAX_METADATA_REQUEST_BYTES, 8);
        // 极端值不溢出，且门限随 max_write 单调增长
        assert!(encoded_write_limit(u64::MAX) > encoded_write_limit(MAX_WRITE_BYTES));
    }

    /// 旧 `/api` 与 `/agent/v1` 共用同一写入限制：五个边界都必须一致。
    async fn assert_write_boundaries(
        app: &Router,
        auth: Option<&str>,
        route: &str,
        alias: &str,
        dir: &Path,
    ) {
        let payload = |path: &str, content: &str, encoding: &str| {
            json!({"root": alias, "path": path, "content": content, "encoding": encoding})
                .to_string()
        };

        // 文本写入
        let text = "第一行 hello\nsecond line";
        let body = payload("text.txt", text, "text");
        let (code, v, _) = call(app, "POST", route, auth, &body).await;
        assert_eq!(code, 200, "{route} text");
        assert_eq!(v["bytes"], text.len() as u64, "{route} text bytes");
        assert_eq!(
            std::fs::read_to_string(dir.join("text.txt")).unwrap(),
            text,
            "{route} text content"
        );

        // 上限以内
        let inside = vec![0x11u8; 1024 * 1024];
        let body = payload("inside.bin", &B64.encode(&inside), "base64");
        let (code, v, _) = call(app, "POST", route, auth, &body).await;
        assert_eq!(code, 200, "{route} inside limit");
        assert_eq!(v["bytes"], inside.len() as u64);

        // 恰好 10 MiB：编码后 13,981,016 字节必须穿过请求体检查
        let full = vec![0xA5u8; MAX_WRITE_BYTES as usize];
        let encoded = B64.encode(&full);
        let body = payload("full.bin", &encoded, "base64");
        assert!(body.len() < encoded_write_limit(MAX_WRITE_BYTES));
        let (code, v, _) = call(app, "POST", route, auth, &body).await;
        assert_eq!(code, 200, "{route} exact limit");
        assert_eq!(v["bytes"], MAX_WRITE_BYTES);
        let written = std::fs::read(dir.join("full.bin")).unwrap();
        assert_eq!(written.len() as u64, MAX_WRITE_BYTES, "{route} file length");
        assert!(
            written.iter().all(|byte| *byte == 0xA5),
            "{route} file content"
        );

        // 超出 1 字节：413，且原文件保持 10 MiB 内容不变
        let over = vec![0x5Au8; MAX_WRITE_BYTES as usize + 1];
        let body = payload("full.bin", &B64.encode(&over), "base64");
        let (code, v, _) = call(app, "POST", route, auth, &body).await;
        assert_eq!(code, 413, "{route} one byte over");
        assert_eq!(v["error"], "content too large");
        let kept = std::fs::read(dir.join("full.bin")).unwrap();
        assert_eq!(kept.len() as u64, MAX_WRITE_BYTES, "{route} kept length");
        assert!(
            kept.iter().all(|byte| *byte == 0xA5),
            "{route} kept content"
        );

        // 非法编码：400，原文件不被改写
        let body = payload("text.txt", "!!!not-base64!!!", "base64");
        let (code, v, _) = call(app, "POST", route, auth, &body).await;
        assert_eq!(code, 400, "{route} bad base64");
        assert_eq!(v["error"], "bad content encoding");
        assert_eq!(
            std::fs::read_to_string(dir.join("text.txt")).unwrap(),
            text,
            "{route} text preserved"
        );
    }

    fn setup_agent_file_grant(e: &Env) -> (PathBuf, String) {
        use super::super::access::{AccessPolicy, GrantScope, ScopeMode};
        use crate::profile::{ProfileKind, RuntimeProfile};

        let profile = RuntimeProfile {
            kind: ProfileKind::Development,
            home: e.root.parent().unwrap().join("agent-write"),
            onboarding_qa: false,
        };
        let fixture = profile.home.join("files");
        std::fs::create_dir_all(&fixture).unwrap();
        let (access, error) = AccessRuntime::open(&profile);
        assert!(error.is_none());
        e.state.attach_access(access.clone());
        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [("fixture".into(), fixture.clone())].into(),
            search: GrantScope::Off,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..Default::default()
        };
        access.validate(&policy).unwrap();
        access.save(policy, false).unwrap();
        let key = access
            .issue_agent_token(|key| e.state.audit().protect_secret(key))
            .unwrap();
        (fixture, key)
    }

    mod phase4c {
        use super::*;
        use std::{fs, time::Duration};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        const BASE: &str = "/agent/v1/write/uploads";

        struct Client {
            env: Env,
            root: PathBuf,
            key: String,
        }

        impl Client {
            fn new(opts: ApiOptions) -> Self {
                let env = setup(false, opts);
                let (root, key) = setup_agent_file_grant(&env);
                Self { env, root, key }
            }
            async fn request(
                &self,
                method: &str,
                uri: &str,
                bytes: impl Into<Body>,
                code: u16,
            ) -> Value {
                let req = Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(header::AUTHORIZATION, format!("Bearer {}", self.key))
                    .header(header::CONTENT_TYPE, "application/octet-stream; test=1")
                    .body(bytes.into())
                    .unwrap();
                let resp = self.env.app.clone().oneshot(req).await.unwrap();
                let actual = resp.status().as_u16();
                let bytes = to_bytes(resp.into_body(), 65536).await.unwrap();
                let value: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(actual, code, "{method} {uri}: {value}");
                value
            }
            async fn init(&self, path: &str, total: u64, mut extras: Value, code: u16) -> String {
                extras["root"] = json!("fixture");
                extras["path"] = json!(path);
                extras["total_bytes"] = json!(total);
                let body = self.request("POST", BASE, extras.to_string(), code).await;
                if code != 201 {
                    return String::new();
                }
                assert_eq!(body["received_bytes"], 0);
                assert_eq!(body["path"], path);
                assert!(body["expires_at"].is_string());
                let id = body["upload_id"].as_str().unwrap();
                assert!(id.starts_with("upl_"));
                format!("{BASE}/{id}")
            }
            async fn start(&self, total: u64) -> String {
                self.init("out", total, json!({}), 201).await
            }
            async fn put(&self, url: &str, offset: u64, bytes: &'static [u8], code: u16) -> Value {
                self.request("PUT", &format!("{url}?offset={offset}"), bytes, code)
                    .await
            }
            async fn commit(&self, url: &str, code: u16) -> Value {
                self.request("POST", &format!("{url}/commit"), "", code)
                    .await
            }
            fn temps(&self) -> usize {
                fs::read_dir(&self.root)
                    .unwrap()
                    .flatten()
                    .filter(|e| e.file_name().to_string_lossy().starts_with(".muse-"))
                    .count()
            }

            // Force two independent frames without relying on TCP packet boundaries.
            async fn stalled(
                &self,
                url: &str,
            ) -> (tokio::net::TcpStream, tokio::task::JoinHandle<()>) {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                let app = self.env.app.clone();
                let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
                let mut socket = tokio::net::TcpStream::connect(addr).await.unwrap();
                socket.write_all(format!("PUT {url}?offset=0 HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {}\r\nContent-Type: application/octet-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n2\r\nab\r\n",self.key).as_bytes()).await.unwrap();
                tokio::time::timeout(Duration::from_secs(5), async {
                    while self.request("GET", url, "", 200).await["received_bytes"] != 2 {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
                (socket, server)
            }
        }

        #[tokio::test]
        async fn phase5f_parallel_raw_uploads_at_chunk_and_session_limits() {
            let c = Client::new(default_opts());
            let chunk = raw::DEFAULT_RAW_WRITE_CHUNK_BYTES;
            // Opt in to actual 2 GiB disk pressure without imposing it on every CI run.
            let stress = std::env::var("MUSE_CONNECTOR_RAW_UPLOAD_STRESS").as_deref() == Ok("1");
            let sizes = if stress {
                let max = raw::DEFAULT_RAW_WRITE_MAX_FILE_BYTES;
                [max, max / 2, max / 4, max / 4]
            } else {
                [chunk; 4]
            };
            c.init(
                "oversize",
                raw::DEFAULT_RAW_WRITE_MAX_FILE_BYTES + 1,
                json!({}),
                413,
            )
            .await;
            let mut urls = Vec::new();
            for (i, &size) in sizes.iter().enumerate() {
                if stress && i == 3 {
                    c.init("overquota", size + 1, json!({}), 507).await;
                }
                urls.push(c.init(&format!("out{i}"), size, json!({}), 201).await);
            }
            c.init("excess", chunk, json!({}), 429).await;
            let upload = |i: usize| {
                let url = &urls[i];
                let c = &c;
                async move {
                    use sha2::{Digest, Sha256};
                    let mut hash = Sha256::new();
                    for offset in (0..sizes[i]).step_by(chunk as usize) {
                        let bytes =
                            vec![(i * 64 + (offset / chunk) as usize) as u8; chunk as usize];
                        hash.update(&bytes);
                        let uri = format!("{url}?offset={offset}");
                        let result = c.request("PUT", &uri, bytes, 200).await;
                        assert_eq!(result["received_bytes"], offset + chunk);
                    }
                    format!("{:x}", hash.finalize())
                }
            };
            let (first, second, third, fourth) =
                tokio::join!(upload(0), upload(1), upload(2), upload(3));
            // All files remain staged until every upload reaches its full size.
            assert_eq!(c.temps(), 4);
            for (i, digest) in [first, second, third, fourth].iter().enumerate() {
                let body = json!({"expected_sha256":digest}).to_string();
                let result = c
                    .request("POST", &format!("{}/commit", urls[i]), body, 200)
                    .await;
                assert_eq!(result["sha256"], *digest);
                let mut saved = fs::File::open(c.root.join(format!("out{i}"))).unwrap();
                let mut hash = sha2::Sha256::default();
                assert_eq!(std::io::copy(&mut saved, &mut hash).unwrap(), sizes[i]);
                assert_eq!(format!("{:x}", sha2::Digest::finalize(hash)), *digest);
            }
            assert_eq!(c.temps(), 0);
            let next = c.start(1).await;
            c.request("DELETE", &next, "", 200).await;
            assert_eq!(c.temps(), 0);
        }

        #[tokio::test]
        async fn phase4c_01_binary_commit_audit() {
            let c = Client::new(default_opts());
            let data = b"\x00\xff\x80abc";
            let version = edit_version(data);
            let url = c
                .init(
                    "out",
                    6,
                    json!({"expected_sha256":format!("sha256-{}",version[7..].to_uppercase())}),
                    201,
                )
                .await;
            for (n, bytes) in data.chunks(2).enumerate() {
                let body = c.put(&url, n as u64 * 2, bytes, 200).await;
                assert_eq!(body["remaining_bytes"], 4 - 2 * n);
                assert!(!c.root.join("out").exists());
            }
            let result = c.commit(&url, 200).await;
            assert_eq!(
                result,
                json!({"ok":true,"bytes":6,"sha256":&version[7..],"edit_version":version})
            );
            assert_eq!(fs::read(c.root.join("out")).unwrap(), data);
            assert_eq!(c.temps(), 0);
            assert_eq!(c.env.state.stats_snapshot()["written_bytes"], 6);
            assert_eq!(
                c.env.state.stats_snapshot()["file_activity"]["written_bytes"],
                6
            );
            let log = fs::read_to_string(&c.env.state.inner.paths.audit).unwrap();
            let last: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
            assert_eq!(last["endpoint"], format!("{url}/commit"));
            assert_eq!(last["root"], "fixture");
            assert_eq!(last["path"], "out");
            assert_eq!(last["bytes"], 6);
            assert_eq!(last["code"], 200);
        }

        #[tokio::test]
        async fn phase4c_02_resume_offset() {
            let c = Client::new(default_opts());
            let url = c.start(4).await;
            c.put(&url, 0, b"ab", 200).await;
            assert_eq!(
                c.put(&url, 1, b"c", 409).await,
                json!({"error":"offset mismatch","expected_offset":2,"total_bytes":4})
            );
            let status = c.request("GET", &url, "", 200).await;
            assert_eq!(status["received_bytes"], 2);
            assert!(status.get("path").is_none());
            c.put(&url, status["received_bytes"].as_u64().unwrap(), b"cd", 200)
                .await;
            c.commit(&url, 200).await;
            assert_eq!(fs::read(c.root.join("out")).unwrap(), b"abcd");
        }

        #[tokio::test]
        async fn phase4c_03_mismatch_preserves_original() {
            let c = Client::new(default_opts());
            fs::write(c.root.join("out"), "v1").unwrap();
            c.init("out", 2, json!({"expected_sha256":"bad"}), 400)
                .await;
            let url = c.start(2).await;
            c.put(&url, 0, b"v2", 200).await;
            let failure = c
                .request(
                    "POST",
                    &format!("{url}/commit"),
                    json!({"expected_sha256":&edit_version(b"wrong")[7..]}).to_string(),
                    422,
                )
                .await;
            assert_eq!(failure["error"], "sha256 mismatch");
            c.request("GET", &url, "", 404).await;
            assert_eq!(c.temps(), 0);
            assert_eq!(fs::read(c.root.join("out")).unwrap(), b"v1");
        }

        #[tokio::test]
        async fn phase4c_04_incomplete_and_conflicting_hash() {
            let c = Client::new(default_opts());
            let url = c
                .init(
                    "out",
                    2,
                    json!({"expected_sha256":edit_version(b"ab")}),
                    201,
                )
                .await;
            c.put(&url, 0, b"a", 200).await;
            assert_eq!(c.commit(&url, 409).await["error"], "incomplete upload");
            c.put(&url, 1, b"b", 200).await;
            c.request(
                "POST",
                &format!("{url}/commit"),
                json!({"expected_sha256":edit_version(b"x")}).to_string(),
                400,
            )
            .await;
            c.request(
                "POST",
                &format!("{url}/commit"),
                r#"{"expected_sha256":null}"#,
                200,
            )
            .await;
            let null_init = c
                .init(
                    "out-null",
                    0,
                    json!({"expected_sha256": null, "if_version": null}),
                    201,
                )
                .await;
            c.commit(&null_init, 200).await;
        }

        #[tokio::test]
        async fn phase4c_05_stream_limits_and_partial_progress() {
            let c = Client::new(ApiOptions {
                max_raw_write_file: 5,
                max_raw_write_chunk: 3,
                ..default_opts()
            });
            assert_eq!(
                c.request(
                    "POST",
                    BASE,
                    r#"{"root":"fixture","path":"out","total_bytes":6}"#,
                    413
                )
                .await["max_bytes"],
                5
            );
            let url = c.start(5).await;
            c.request("PUT", &url, "a", 400).await;
            let (code, _, _) = call(
                &c.env.app,
                "PUT",
                &format!("{url}?offset=0"),
                Some(&c.key),
                "a",
            )
            .await;
            assert_eq!(code, 415);
            let req = Request::builder()
                .method("PUT")
                .uri(format!("{url}?offset=0"))
                .header(header::AUTHORIZATION, format!("Bearer {}", c.key))
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .header(header::CONTENT_LENGTH, "4")
                .body(Body::from("a"))
                .unwrap();
            assert_eq!(c.env.app.clone().oneshot(req).await.unwrap().status(), 413);
            let (mut socket, server) = c.stalled(&url).await;
            socket.write_all(b"2\r\ncd\r\n0\r\n\r\n").await.unwrap();
            let mut reply = String::new();
            tokio::time::timeout(Duration::from_secs(5), socket.read_to_string(&mut reply))
                .await
                .unwrap()
                .unwrap();
            server.abort();
            assert!(reply.starts_with("HTTP/1.1 413"), "{reply}");
            assert_eq!(c.request("GET", &url, "", 200).await["received_bytes"], 2);
            c.put(&url, 2, b"cd", 200).await;
            c.put(&url, 4, b"ef", 413).await;
            assert_eq!(c.request("GET", &url, "", 200).await["received_bytes"], 4);
            c.put(&url, 4, b"e", 200).await;
            assert_eq!(
                c.commit(&url, 200).await["edit_version"],
                edit_version(b"abcde")
            );
            assert_eq!(fs::read(c.root.join("out")).unwrap(), b"abcde");
        }

        #[tokio::test]
        async fn phase4c_06_reservations_and_expiry() {
            let c = Client::new(ApiOptions {
                max_concurrent_raw_uploads: 2,
                max_raw_write_staging: 5,
                raw_upload_idle_ttl_secs: 1,
                ..default_opts()
            });
            let url = c.start(4).await;
            c.init("x", 2, json!({}), 507).await;
            c.start(1).await;
            c.init("x", 1, json!({}), 429).await;
            assert_eq!(c.temps(), 2);
            tokio::time::sleep(Duration::from_millis(1100)).await;
            c.request("GET", &url, "", 404).await;
            assert_eq!(c.temps(), 0);
            let next = c.start(5).await;
            c.request("DELETE", &next, "", 200).await;
            assert_eq!(c.temps(), 0);
        }

        #[tokio::test]
        async fn phase4c_07_owner_isolation() {
            let mut c = Client::new(default_opts());
            let url = c.start(1).await;
            let other = c
                .env
                .state
                .access()
                .unwrap()
                .issue_agent_token(|_| {})
                .unwrap();
            let original = std::mem::replace(&mut c.key, other);
            c.request("GET", &url, "", 404).await;
            c.put(&url, 0, b"a", 404).await;
            c.commit(&url, 404).await;
            c.request("DELETE", &url, "", 404).await;
            c.key = original;
            c.put(&url, 0, b"a", 200).await;
            c.commit(&url, 200).await;
        }

        #[tokio::test]
        async fn phase4c_08_path_and_dynamic_protection() {
            use crate::core::agent_tokens::{AgentTokenDraft, AgentTokenScopes};
            let mut c = Client::new(default_opts());
            let access = c.env.state.access().unwrap().clone();
            let read_only = access
                .create_agent_token(
                    AgentTokenDraft {
                        scopes: AgentTokenScopes {
                            write: false,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    false,
                    |_| {},
                )
                .unwrap();
            let original = std::mem::replace(&mut c.key, read_only.secret);
            c.init("out", 0, json!({}), 403).await;
            c.key = original;
            c.init("../outside", 0, json!({}), 400).await;
            fs::write(c.root.join("out"), "old").unwrap();
            let url = c.start(0).await;
            access.apply_cli_write_protection(vec![fs::canonicalize(c.root.join("out")).unwrap()]);
            c.commit(&url, 403).await;
            c.init("out", 0, json!({}), 403).await;
            assert_eq!(fs::read(c.root.join("out")).unwrap(), b"old");
            assert_eq!(c.temps(), 0);
            let link = c.root.join("link");
            #[cfg(windows)]
            if let Err(e) = std::os::windows::fs::symlink_dir(&c.env.root, &link) {
                assert!(
                    matches!(e.raw_os_error(), Some(5 | 1314))
                        && std::env::var_os("MUSE_CONNECTOR_REQUIRE_SYMLINK_TESTS").is_none(),
                    "{e}"
                );
                return;
            }
            #[cfg(unix)]
            std::os::unix::fs::symlink(&c.env.root, &link).unwrap();
            let (code, _, _) = call(
                &c.env.app,
                "POST",
                BASE,
                Some(&c.key),
                r#"{"root":"fixture","path":"link/x","total_bytes":0}"#,
            )
            .await;
            assert!(matches!(code, 400 | 403));
            assert_eq!(fs::read_dir(&c.env.root).unwrap().count(), 0);
        }

        #[tokio::test]
        async fn phase4c_09_destination_and_version() {
            let c = Client::new(default_opts());
            let target = c.root.join("out");
            for action in ["create", "replace", "remove"] {
                let url = c.start(0).await;
                if action != "create" {
                    fs::rename(&target, c.root.join(action)).unwrap();
                }
                if action != "remove" {
                    fs::write(&target, action).unwrap();
                }
                assert_eq!(c.commit(&url, 409).await["error"], "path changed; retry");
                if action == "remove" {
                    assert!(!target.exists());
                } else {
                    assert_eq!(fs::read_to_string(&target).unwrap(), action);
                }
                assert_eq!(c.temps(), 0);
            }
            fs::write(&target, "old").unwrap();
            c.init("out", 0, json!({"if_version":"invalid"}), 400).await;
            let stale = c
                .init("out", 0, json!({"if_version":edit_version(b"stale")}), 201)
                .await;
            assert_eq!(
                c.commit(&stale, 412).await["error"],
                "edit version changed; reread"
            );
            assert_eq!(fs::read(&target).unwrap(), b"old");
            c.request("DELETE", &stale, "", 200).await;
            let fresh = c
                .init("out", 0, json!({"if_version":edit_version(b"old")}), 201)
                .await;
            c.commit(&fresh, 200).await;
            assert_eq!(fs::read(&target).unwrap(), b"");
        }

        #[tokio::test]
        async fn phase4c_10_busy_cancel_and_empty() {
            let c = Client::new(default_opts());
            let url = c.start(3).await;
            let (socket, server) = c.stalled(&url).await;
            assert_eq!(
                c.put(&url, 2, b"c", 409).await["error"],
                "upload chunk already in progress"
            );
            c.request("DELETE", &url, "", 200).await;
            assert_eq!(c.temps(), 0);
            c.request("GET", &url, "", 404).await;
            drop(socket);
            server.abort();
            let empty = c.start(0).await;
            assert_eq!(
                c.commit(&empty, 200).await["edit_version"],
                edit_version(b"")
            );
            assert_eq!(fs::metadata(c.root.join("out")).unwrap().len(), 0);
        }

        #[tokio::test]
        async fn phase4c_11_capabilities_and_abort_all() {
            let c = Client::new(default_opts());
            let roots = c.request("GET", "/agent/v1/roots", "", 200).await;
            assert_eq!(
                roots["write_capabilities"],
                json!({"max_inline_write_bytes":10485760,
                "raw_upload_supported":true,"max_raw_chunk_bytes":16777216,"max_raw_file_bytes":1073741824,
                "resumable_offset":true,"sha256_verify":true})
            );
            let url = c.start(5).await;
            c.start(10).await;
            assert_eq!(c.temps(), 2);
            c.env.state.raw_uploads().abort_all();
            assert_eq!(c.temps(), 0);
            c.request("GET", &url, "", 404).await;
        }

        #[tokio::test]
        async fn phase4c_12_inline_and_staged_share_destination_checks() {
            let c = Client::new(default_opts());
            let url = c.start(0).await;
            let result = c
                .request(
                    "POST",
                    "/agent/v1/write",
                    r#"{"root":"fixture","path":"out","content":"inline"}"#,
                    200,
                )
                .await;
            assert_eq!(result["edit_version"], edit_version(b"inline"));
            c.commit(&url, 409).await;
            assert_eq!(fs::read(c.root.join("out")).unwrap(), b"inline");
            assert_eq!(c.temps(), 0);
        }
    }

    #[tokio::test]
    async fn explicit_content_is_required_on_both_write_routes() {
        for agent in [false, true] {
            let e = setup(false, default_opts());
            let (root, key, alias, route) = if agent {
                let (root, key) = setup_agent_file_grant(&e);
                (root, key, "fixture", "/agent/v1/write")
            } else {
                (e.root.clone(), e.token.clone(), "r", "/api/write")
            };
            for encoding in ["text", "base64"] {
                let file = root.join("keep");
                std::fs::write(&file, b"keep").unwrap();
                for path in ["keep", "absent"] {
                    let body = json!({"root":alias,"path":path,"encoding":encoding});
                    assert_eq!(
                        call(&e.app, "POST", route, Some(&key), &body.to_string())
                            .await
                            .0,
                        400
                    );
                }
                assert_eq!(std::fs::read(&file).unwrap(), b"keep");
                assert!(!root.join("absent").exists());
                let body = json!({"root":alias,"path":"keep","encoding":encoding,"content":""});
                let (code, response, _) =
                    call(&e.app, "POST", route, Some(&key), &body.to_string()).await;
                assert_eq!(code, 200);
                assert_eq!(response["bytes"], 0);
                assert_eq!(std::fs::metadata(file).unwrap().len(), 0);
            }
        }
    }

    #[tokio::test]
    async fn write_boundaries_accept_base64_up_to_the_decoded_limit() {
        let e = setup(false, default_opts());
        assert_write_boundaries(&e.app, Some(&e.token), "/api/write", "r", &e.root).await;

        let (fixture, agent_token) = setup_agent_file_grant(&e);
        assert_write_boundaries(
            &e.app,
            Some(&agent_token),
            "/agent/v1/write",
            "fixture",
            &fixture,
        )
        .await;

        // 两个凭证入口不能互换
        let (code, _, _) = call(&e.app, "POST", "/agent/v1/write", Some(&e.token), "{}").await;
        assert_eq!(code, 401);
        let (code, _, _) = call(&e.app, "POST", "/api/write", Some(&agent_token), "{}").await;
        assert_eq!(code, 401);
    }

    #[tokio::test]
    async fn agent_unicode_alias_and_path_are_decoded_once() {
        use super::super::access::{AccessPolicy, GrantScope, ScopeMode};
        use crate::profile::{ProfileKind, RuntimeProfile};

        let e = setup(false, default_opts());
        let profile = RuntimeProfile {
            kind: ProfileKind::Development,
            home: e.root.parent().unwrap().join("agent-encoding"),
            onboarding_qa: false,
        };
        let aliases = ["仕事", "项目 文档"];
        let dir = "中文/資料 +%";
        let name = "中 日+%.txt";
        let mut policy = AccessPolicy {
            mode: ScopeMode::Folders,
            read: GrantScope::Folders,
            ..Default::default()
        };
        for alias in aliases {
            let root = profile.home.join(alias);
            std::fs::create_dir_all(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join(name), alias).unwrap();
            policy.roots.insert(alias.to_owned(), root);
        }
        let (access, error) = AccessRuntime::open(&profile);
        assert!(error.is_none());
        e.state.attach_access(access.clone());
        access.validate(&policy).unwrap();
        access.save(policy, false).unwrap();
        let token = access
            .issue_agent_token(|key| e.state.audit().protect_secret(key))
            .unwrap();
        let auth = Some(token.as_str());

        for alias in aliases {
            for space in ["%20", "+"] {
                let encode = |text: &str| urlencode(text).replace("%20", space);
                let root = encode(alias);
                let directory = encode(dir);
                let file = format!("{directory}%2F{}", encode(name));
                assert!(file.contains("%2B%25"));
                let list = format!("/agent/v1/list?root={root}&path={directory}");
                let (code, body, _) = call(&e.app, "GET", &list, auth, "").await;
                assert_eq!(code, 200, "{body}");
                assert_eq!(body["entries"].as_array().unwrap().len(), 1);
                assert_eq!(body["entries"][0]["name"], name);

                let read = format!("/agent/v1/read?root={root}&path={file}");
                let (code, body, _) = call(&e.app, "GET", &read, auth, "").await;
                assert_eq!(code, 200, "{body}");
                assert_eq!(body["content"], alias);
                let malformed = format!("{read}&raw=invalid");
                assert_eq!(call(&e.app, "GET", &malformed, auth, "").await.0, 400);
                let req = Request::builder()
                    .uri(format!("{read}&raw=1"))
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap();
                let resp = e.app.clone().oneshot(req).await.unwrap();
                assert_eq!(resp.status(), 200);
                assert_eq!(
                    to_bytes(resp.into_body(), 1024).await.unwrap().as_ref(),
                    alias.as_bytes()
                );

                for (endpoint, path) in [
                    ("list?", directory.as_str()),
                    ("read?", &file),
                    ("read?raw=1&", &file),
                ] {
                    let prefix = format!("/agent/v1/{endpoint}root=");
                    let denied = format!("{prefix}{}&path={path}", urlencode(&root));
                    let (code, body, _) = call(&e.app, "GET", &denied, auth, "").await;
                    assert_eq!(code, 403);
                    assert_eq!(body, json!({"error":"file access denied"}));
                    for (bad, expected) in [
                        (path.replacen("%E4%B8%AD", "%25E4%25B8%25AD", 1), 404),
                        ("%2E%2E%2Foutside".to_owned(), 400),
                        ("%00".to_owned(), 400),
                    ] {
                        let uri = format!("{prefix}{root}&path={bad}");
                        let (code, body, _) = call(&e.app, "GET", &uri, auth, "").await;
                        assert_eq!(code, expected, "{uri}: {body}");
                    }
                }
            }
        }
        // v0.7.3 exposes raw bytes through read?raw=1 only.
        let req = Request::builder()
            .uri(format!(
                "/agent/v1/raw?root={}&path={}",
                urlencode(aliases[0]),
                urlencode(&format!("{dir}/{name}"))
            ))
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        assert_eq!(e.app.clone().oneshot(req).await.unwrap().status(), 404);
    }

    #[tokio::test]
    async fn both_file_apis_support_long_unicode_paths() {
        let e = setup(false, default_opts());
        let agent = setup(false, default_opts());
        let (fixture, agent_token) = setup_agent_file_grant(&agent);
        let parent = format!("{}/{}/{}", "a".repeat(96), "b".repeat(96), "c".repeat(96));
        let directory = format!("{parent}/notes");
        let name = "中文 测试.txt";
        let encoded_name = "%E4%B8%AD%E6%96%87%20%E6%B5%8B%E8%AF%95.txt";

        for (app, prefix, alias, token, root) in [
            (&e.app, "/api", "r", &e.token, &e.root),
            (&agent.app, "/agent/v1", "fixture", &agent_token, &fixture),
        ] {
            let auth = Some(token.as_str());
            let mkdir = json!({"root": alias, "path": parent}).to_string();
            let (code, body, _) = call(app, "POST", &format!("{prefix}/mkdir"), auth, &mkdir).await;
            assert_eq!(code, 200, "{prefix} mkdir returned {body}");

            let path = format!("{directory}/{name}");
            for content in ["first", "updated"] {
                let write = json!({"root": alias, "path": path, "content": content}).to_string();
                let (code, body, _) =
                    call(app, "POST", &format!("{prefix}/write"), auth, &write).await;
                assert_eq!(code, 200, "{prefix} write returned {body}");
            }

            let list = format!("{prefix}/list?root={alias}&path={directory}");
            let (code, body, _) = call(app, "GET", &list, auth, "").await;
            assert_eq!(code, 200, "{prefix} list returned {body}");
            assert_eq!(body["entries"].as_array().unwrap().len(), 1);
            assert_eq!(body["entries"][0]["name"], name);
            assert_eq!(body["entries"][0]["size"], 7);

            let read = format!("{prefix}/read?root={alias}&path={directory}/{encoded_name}");
            let (code, body, _) = call(app, "GET", &read, auth, "").await;
            assert_eq!(code, 200, "{prefix} read returned {body}");
            assert_eq!(body["content"], "updated");
            assert_eq!(
                std::fs::read_to_string(root.join(&path)).unwrap(),
                "updated"
            );
        }
    }

    #[tokio::test]
    async fn audit_line_shape() {
        let e = setup(false, default_opts());
        let audit_path = e.state.inner.paths.audit.clone();
        call(&e.app, "GET", "/api/health", Some(&e.token), "").await;
        let content = std::fs::read_to_string(&audit_path).unwrap();
        let line = content.lines().next().unwrap();
        // 字段顺序对齐 Python 版：struct 序列化保序；这里直接对原始行断言
        // （serde_json::Value 默认按字母序读回，不能用于验证顺序）
        assert!(line.starts_with(r#"{"ts":"#), "首字段应为 ts: {line}");
        let pos = |k: &str| line.find(&format!("\"{k}\":")).unwrap();
        assert!(
            pos("ts") < pos("client")
                && pos("client") < pos("method")
                && pos("method") < pos("endpoint")
                && pos("endpoint") < pos("authed")
                && pos("authed") < pos("root")
                && pos("root") < pos("path")
                && pos("path") < pos("code"),
            "字段顺序: {line}"
        );
        let v: Value = serde_json::from_str(line).unwrap();
        assert_eq!(v["method"], "GET");
        assert_eq!(v["endpoint"], "/api/health");
        assert_eq!(v["authed"], true);
        assert_eq!(v["root"], Value::Null);
        assert_eq!(v["path"], Value::Null);
        assert_eq!(v["code"], 200);
        assert!(v["ts"].as_str().unwrap().ends_with("+00:00"));
        // 401 行：authed=false
        call(&e.app, "GET", "/api/health", None, "").await;
        let content = std::fs::read_to_string(&audit_path).unwrap();
        let line: Value = serde_json::from_str(content.lines().nth(1).unwrap()).unwrap();
        assert_eq!(line["authed"], false);
        assert_eq!(line["code"], 401);
    }

    #[tokio::test]
    async fn query_plus_is_form_encoded_space() {
        let e = setup(false, default_opts());
        std::fs::write(e.root.join("a b.txt"), "space-name").unwrap();
        let (code, body, _) = call(
            &e.app,
            "GET",
            "/api/read?root=r&path=a+b.txt",
            Some(&e.token),
            "",
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(body["content"], "space-name");
    }

    #[tokio::test]
    async fn query_ignores_empty_values_like_python() {
        let e = setup(false, default_opts());
        std::fs::write(e.root.join("x.txt"), "value").unwrap();
        let (code, body, _) = call(
            &e.app,
            "GET",
            "/api/read?root=&root=r&path=x.txt",
            Some(&e.token),
            "",
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(body["content"], "value");
    }

    #[tokio::test]
    async fn wrong_method_is_authenticated_and_audited() {
        let e = setup(false, default_opts());
        let (code, body, _) = call(&e.app, "POST", "/api/health", None, "").await;
        assert_eq!(code, 401);
        assert_eq!(body["error"], "unauthorized");
        let line = std::fs::read_to_string(&e.state.paths().audit).unwrap();
        assert!(line.contains("\"code\":401"));
        let (code, body, _) = call(&e.app, "POST", "/api/health", Some(&e.token), "").await;
        assert_eq!(code, 404);
        assert_eq!(body["error"], "not found");
    }

    #[test]
    fn config_accepts_legacy_utf8_bom() {
        let e = setup(false, default_opts());
        let path = e.root.parent().unwrap().join("bom-config.json");
        let cfg = serde_json::to_string(&e.state.config_snapshot()).unwrap();
        std::fs::write(&path, format!("\u{feff}{cfg}")).unwrap();
        assert!(BridgeConfig::load_from(&path).is_ok());
    }

    #[tokio::test]
    async fn agent_read_whole_chunked_and_raw_modes() {
        use super::super::access::{AccessPolicy, GrantScope, ScopeMode};
        use crate::profile::{ProfileKind, RuntimeProfile};

        let opts = ApiOptions {
            max_read: 1024,
            max_agent_read: 4096,
            default_chunk_read: 1024,
            max_chunk_read: 2048,
            max_raw_read: 6000,
            ..default_opts()
        };
        let e = setup(false, opts);
        let profile = RuntimeProfile {
            kind: ProfileKind::Development,
            home: e.root.parent().unwrap().join("agent-read-exp"),
            onboarding_qa: false,
        };
        let fixture = profile.home.join("files");
        std::fs::create_dir_all(&fixture).unwrap();

        // 3000-byte binary file: exceeds legacy max_read (1024), fits agent whole-file read (4096)
        let mid_blob: Vec<u8> = (0..3000).map(|i| ((i * 31 + 7) % 256) as u8).collect();
        std::fs::write(e.root.join("mid.bin"), &mid_blob).unwrap();
        std::fs::write(fixture.join("mid.bin"), &mid_blob).unwrap();

        // 5000-byte binary PNG-named file: exceeds agent whole-file read (4096), fits raw whole read (6000)
        let big_blob: Vec<u8> = (0..5000).map(|i| ((i * 17 + 13) % 256) as u8).collect();
        std::fs::write(fixture.join("photo.png"), &big_blob).unwrap();

        // 7000-byte binary file: exceeds raw whole-file read (6000)
        let huge_blob = vec![0xABu8; 7000];
        std::fs::write(fixture.join("huge.bin"), &huge_blob).unwrap();

        let (access, error) = AccessRuntime::open(&profile);
        assert!(error.is_none());
        e.state.attach_access(access.clone());
        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [("fixture".into(), fixture.clone())].into(),
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..Default::default()
        };
        access.validate(&policy).unwrap();
        access.save(policy, false).unwrap();
        let agent_token = access
            .issue_agent_token(|key| e.state.audit().protect_secret(key))
            .unwrap();

        // 1. Legacy /api/read still enforces max_read (1024)
        let (code, body, _) = call(
            &e.app,
            "GET",
            "/api/read?root=fixture&path=mid.bin",
            Some(&e.token),
            "",
        )
        .await;
        assert_eq!(code, 413);
        assert_eq!(body["error"], "file too large (3000 bytes)");
        assert!(body.get("chunked_supported").is_none());

        // 2. Agent /agent/v1/read whole-file succeeds for 3000 bytes
        let (code, body, _) = call(
            &e.app,
            "GET",
            "/agent/v1/read?root=fixture&path=mid.bin",
            Some(&agent_token),
            "",
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(body["encoding"], "base64");
        assert_eq!(
            B64.decode(body["content"].as_str().unwrap()).unwrap(),
            mid_blob
        );

        // 3. Agent /agent/v1/read whole-file returns structured 413 for 5000 bytes
        let (code, body, _) = call(
            &e.app,
            "GET",
            "/agent/v1/read?root=fixture&path=photo.png",
            Some(&agent_token),
            "",
        )
        .await;
        assert_eq!(code, 413);
        assert_eq!(body["size"], 5000);
        assert_eq!(body["max_bytes"], 4096);
        assert_eq!(body["chunked_supported"], true);
        assert_eq!(body["recommended_limit"], 1024);

        // 4. Chunked JSON read reassembles 5000 bytes, caps oversized limit to max_chunk_read (2048),
        //    and enforces if_match consistency
        let mut assembled = Vec::new();
        let mut offset = 0u64;
        let mut etag = String::new();
        let mut chunks = 0;
        loop {
            let uri = if etag.is_empty() {
                // Deliberately request limit=9999 to verify capping to max_chunk_read (2048)
                format!("/agent/v1/read?root=fixture&path=photo.png&offset={offset}&limit=9999")
            } else {
                format!(
                    "/agent/v1/read?root=fixture&path=photo.png&offset={offset}&limit=2048&if_match={}",
                    urlencode(&etag)
                )
            };
            let (code, body, _) = call(&e.app, "GET", &uri, Some(&agent_token), "").await;
            assert_eq!(code, 200);
            assert_eq!(body["encoding"], "base64");
            assert_eq!(body["offset"], offset);
            assert_eq!(body["total_size"], 5000);
            let bytes_read = body["bytes_read"].as_u64().unwrap();
            assert!(bytes_read <= 2048);
            if etag.is_empty() {
                etag = body["etag"].as_str().unwrap().to_string();
                assert!(!etag.is_empty());
            } else {
                assert_eq!(body["etag"].as_str().unwrap(), etag);
            }
            let chunk = B64.decode(body["content"].as_str().unwrap()).unwrap();
            assert_eq!(chunk.len() as u64, bytes_read);
            assembled.extend_from_slice(&chunk);
            offset = body["next_offset"].as_u64().unwrap();
            chunks += 1;
            if !body["has_more"].as_bool().unwrap() {
                break;
            }
        }
        assert_eq!(chunks, 3); // 2048 + 2048 + 904
        assert_eq!(assembled, big_blob);

        // 5. Boundary checks: offset == size (empty tail), offset > size (416), bad params (400)
        let (code, body, _) = call(
            &e.app,
            "GET",
            "/agent/v1/read?root=fixture&path=photo.png&offset=5000&limit=1024",
            Some(&agent_token),
            "",
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(body["bytes_read"], 0);
        assert_eq!(body["has_more"], false);
        assert_eq!(body["content"], "");

        let (code, _, _) = call(
            &e.app,
            "GET",
            "/agent/v1/read?root=fixture&path=photo.png&offset=5001",
            Some(&agent_token),
            "",
        )
        .await;
        assert_eq!(code, 416);

        for bad in [
            "/agent/v1/read?root=fixture&path=photo.png&offset=-1",
            "/agent/v1/read?root=fixture&path=photo.png&limit=0",
            "/agent/v1/read?root=fixture&path=photo.png&limit=abc",
            "/agent/v1/read?root=fixture&path=photo.png&raw=maybe",
        ] {
            let (code, _, _) = call(&e.app, "GET", bad, Some(&agent_token), "").await;
            assert_eq!(code, 400, "expected 400 for {bad}");
        }

        // 6. Stale if_match returns 409 after file modification
        std::fs::write(fixture.join("photo.png"), b"modified-now").unwrap();
        let (code, body, _) = call(
            &e.app,
            "GET",
            &format!(
                "/agent/v1/read?root=fixture&path=photo.png&offset=0&limit=1024&if_match={}",
                urlencode(&etag)
            ),
            Some(&agent_token),
            "",
        )
        .await;
        assert_eq!(code, 409);
        assert_eq!(body["error"], "file changed; retry");
        // Restore photo.png for raw tests
        std::fs::write(fixture.join("photo.png"), &big_blob).unwrap();

        // 7. Raw binary control group: whole-file, ranged, and quoted ETag / If-Match compatibility
        let req = Request::builder()
            .method("GET")
            .uri("/agent/v1/read?root=fixture&path=photo.png&raw=1")
            .header("authorization", format!("Bearer {agent_token}"))
            .body(Body::empty())
            .unwrap();
        let resp = e.app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        assert_eq!(
            resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/png"
        );
        let quoted_etag = resp
            .headers()
            .get(header::ETAG)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(quoted_etag.starts_with('"') && quoted_etag.ends_with('"'));
        assert_eq!(resp.headers().get("x-file-total-size").unwrap(), "5000");
        assert_eq!(resp.headers().get("x-file-has-more").unwrap(), "false");
        let raw_bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        assert_eq!(raw_bytes.as_ref(), big_blob.as_slice());

        // Passing the quoted ETag verbatim via if_match query param succeeds
        let req = Request::builder()
            .method("GET")
            .uri(format!(
                "/agent/v1/read?root=fixture&path=photo.png&raw=1&offset=1000&limit=1500&if_match={}",
                urlencode(&quoted_etag)
            ))
            .header("authorization", format!("Bearer {agent_token}"))
            .body(Body::empty())
            .unwrap();
        let resp = e.app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        assert_eq!(resp.headers().get("x-file-offset").unwrap(), "1000");
        assert_eq!(resp.headers().get("x-file-bytes-read").unwrap(), "1500");
        assert_eq!(resp.headers().get("x-file-next-offset").unwrap(), "2500");
        assert_eq!(resp.headers().get("x-file-has-more").unwrap(), "true");
        let slice_bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        assert_eq!(slice_bytes.as_ref(), &big_blob[1000..2500]);

        // Passing the quoted ETag via standard HTTP If-Match header also succeeds (and mismatches return 409)
        let req = Request::builder()
            .method("GET")
            .uri("/agent/v1/read?root=fixture&path=photo.png&raw=1&offset=0&limit=512")
            .header("authorization", format!("Bearer {agent_token}"))
            .header(header::IF_MATCH, &quoted_etag)
            .body(Body::empty())
            .unwrap();
        let resp = e.app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status().as_u16(), 200);

        let req = Request::builder()
            .method("GET")
            .uri("/agent/v1/read?root=fixture&path=photo.png&raw=1&offset=0&limit=512")
            .header("authorization", format!("Bearer {agent_token}"))
            .header(header::IF_MATCH, "\"stale-etag\"")
            .body(Body::empty())
            .unwrap();
        let resp = e.app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status().as_u16(), 409);

        // 8. Raw whole-file > max_raw_read (6000) returns structured 413
        let (code, body, _) = call(
            &e.app,
            "GET",
            "/agent/v1/read?root=fixture&path=huge.bin&raw=1",
            Some(&agent_token),
            "",
        )
        .await;
        assert_eq!(code, 413);
        assert_eq!(body["size"], 7000);
        assert_eq!(body["max_bytes"], 6000);
        assert_eq!(body["chunked_supported"], true);
        assert_eq!(body["raw_supported"], true);
        assert_eq!(body["recommended_raw_limit"], 2048);
    }

    #[tokio::test]
    async fn multi_tokens_enforce_scoped_permissions_identity_sync_health_probe_and_audit() {
        use super::super::access::{AccessPolicy, GrantScope, ScopeMode};
        use super::super::agent_tokens::{AgentTokenDraft, AgentTokenScopes};
        use crate::profile::{ProfileKind, RuntimeProfile};

        let e = setup(false, default_opts());
        let home = std::env::temp_dir().join(format!("muse-multi-tok-{}", token::generate()));
        let profile = RuntimeProfile {
            kind: ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        };
        profile.initialize_development().unwrap();
        let work = home.join("files");
        let other = home.join("other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(work.join("shared.txt"), "work-content").unwrap();
        std::fs::write(other.join("shared.txt"), "other-content").unwrap();

        let (access, error) = AccessRuntime::open(&profile);
        assert!(error.is_none());
        e.state.attach_access(access.clone());
        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [
                ("work".into(), work.clone()),
                ("other".into(), other.clone()),
            ]
            .into(),
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..Default::default()
        };
        access.validate(&policy).unwrap();
        access.save(policy, false).unwrap();

        // Token A: read+search only, restricted to "work"
        let tok_a = access
            .create_agent_token(
                AgentTokenDraft {
                    note: "readonly-work".into(),
                    scopes: AgentTokenScopes {
                        search: true,
                        read: true,
                        write: false,
                        exec: false,
                        agent_tasks: false,
                    },
                    roots: Some(["work".into()].into()),
                    agent_task_inbox_mode: Default::default(),
                    ..Default::default()
                },
                false,
                |s| e.state.audit().protect_secret(s),
            )
            .unwrap();
        // Token B: full access across all roots
        let tok_b = access
            .create_agent_token(
                AgentTokenDraft {
                    note: "writer-all".into(),
                    scopes: AgentTokenScopes::default(),
                    roots: None,
                    agent_task_inbox_mode: Default::default(),
                    ..Default::default()
                },
                false,
                |s| e.state.audit().protect_secret(s),
            )
            .unwrap();

        // 1. /roots reflects each token's effective intersection
        let (code, roots_a, _) =
            call(&e.app, "GET", "/agent/v1/roots", Some(&tok_a.secret), "").await;
        assert_eq!(code, 200);
        assert_eq!(roots_a["exec"], false);
        assert_eq!(
            roots_a["roots"],
            json!({"search": ["work"], "read": ["work"], "write": []})
        );
        let (code, roots_b, _) =
            call(&e.app, "GET", "/agent/v1/roots", Some(&tok_b.secret), "").await;
        assert_eq!(code, 200);
        assert_eq!(
            roots_b["roots"],
            json!({"search": ["other", "work"], "read": ["other", "work"], "write": ["other", "work"]})
        );

        // 2. Token A cannot read "other" or write "work", while Token B can
        assert_eq!(
            call(
                &e.app,
                "GET",
                "/agent/v1/read?root=other&path=shared.txt",
                Some(&tok_a.secret),
                ""
            )
            .await
            .0,
            403
        );
        assert_eq!(
            call(
                &e.app,
                "POST",
                "/agent/v1/write",
                Some(&tok_a.secret),
                r#"{"root":"work","path":"shared.txt","content":"nope"}"#
            )
            .await
            .0,
            403
        );
        assert_eq!(
            call(
                &e.app,
                "GET",
                "/agent/v1/read?root=work&path=shared.txt",
                Some(&tok_a.secret),
                ""
            )
            .await
            .0,
            200
        );
        assert_eq!(
            call(
                &e.app,
                "POST",
                "/agent/v1/write",
                Some(&tok_b.secret),
                r#"{"root":"other","path":"shared.txt","content":"ok"}"#
            )
            .await
            .0,
            200
        );

        // 3. Search is isolated per token root scope
        let (code, search_a, _) = call(
            &e.app,
            "POST",
            "/agent/v1/search",
            Some(&tok_a.secret),
            r#"{"name":"shared.txt"}"#,
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(search_a["hits"].as_array().unwrap().len(), 1);
        assert_eq!(search_a["hits"][0]["root"], "work");

        let (code, search_b, _) = call(
            &e.app,
            "POST",
            "/agent/v1/search",
            Some(&tok_b.secret),
            r#"{"name":"shared.txt"}"#,
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(search_b["hits"].as_array().unwrap().len(), 2);

        // 4. Client identity sync updates muse_name only (never note/scopes), rejects spoof chars & rate-limits
        let (code, id1, _) = call(
            &e.app,
            "POST",
            "/agent/v1/client/identity",
            Some(&tok_a.secret),
            r#"{"name":"Muse-Alpha"}"#,
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(id1["name"], "Muse-Alpha");
        assert_eq!(id1["previous_name"], Value::Null);
        assert_eq!(id1["changed"], true);

        let (code, id2, _) = call(
            &e.app,
            "POST",
            "/agent/v1/client/identity",
            Some(&tok_a.secret),
            r#"{"name":"Muse-Beta"}"#,
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(id2["name"], "Muse-Beta");
        assert_eq!(id2["previous_name"], "Muse-Alpha");
        assert_eq!(id2["changed"], true);

        // Note remains untouched and write stays forbidden
        let view_a = access
            .agent_token_views(false)
            .into_iter()
            .find(|v| v.id == tok_a.token.id)
            .unwrap();
        assert_eq!(view_a.muse_name.as_deref(), Some("Muse-Beta"));
        assert_eq!(view_a.previous_muse_name.as_deref(), Some("Muse-Alpha"));
        assert_eq!(view_a.note, "readonly-work");
        assert_eq!(
            call(
                &e.app,
                "POST",
                "/agent/v1/write",
                Some(&tok_a.secret),
                r#"{"root":"work","path":"shared.txt","content":"still-nope"}"#
            )
            .await
            .0,
            403
        );

        // BiDi spoof char rejected 400
        assert_eq!(
            call(
                &e.app,
                "POST",
                "/agent/v1/client/identity",
                Some(&tok_a.secret),
                "{\"name\":\"\u{202E}admin\"}",
            )
            .await
            .0,
            400
        );

        // Rate limit after 5 updates in 60s
        for idx in 3..=5 {
            let body = json!({"name": format!("Muse-{idx}")}).to_string();
            assert_eq!(
                call(
                    &e.app,
                    "POST",
                    "/agent/v1/client/identity",
                    Some(&tok_a.secret),
                    &body
                )
                .await
                .0,
                200
            );
        }
        assert_eq!(
            call(
                &e.app,
                "POST",
                "/agent/v1/client/identity",
                Some(&tok_a.secret),
                r#"{"name":"Muse-6"}"#
            )
            .await
            .0,
            429
        );

        // 5. Memory-only health probe works ONLY on /agent/v1/health and clears on drop
        let (probe_secret, probe_guard) = access.begin_health_probe();
        assert_eq!(
            call(&e.app, "GET", "/agent/v1/health", Some(&probe_secret), "")
                .await
                .0,
            200
        );
        for forbidden_route in [
            ("GET", "/agent/v1/roots", ""),
            ("GET", "/agent/v1/read?root=work&path=shared.txt", ""),
            ("POST", "/agent/v1/search", r#"{"name":"shared.txt"}"#),
            ("POST", "/agent/v1/client/identity", r#"{"name":"probe"}"#),
        ] {
            assert_eq!(
                call(
                    &e.app,
                    forbidden_route.0,
                    forbidden_route.1,
                    Some(&probe_secret),
                    forbidden_route.2
                )
                .await
                .0,
                401
            );
        }
        drop(probe_guard);
        assert_eq!(
            call(&e.app, "GET", "/agent/v1/health", Some(&probe_secret), "")
                .await
                .0,
            401
        );

        // 6. Audit log records token_id & token_name and never leaks raw secrets
        let audit = std::fs::read_to_string(&e.state.paths().audit).unwrap();
        assert!(audit.contains("Muse-Beta (readonly-work)"));
        assert!(audit.contains("writer-all"));
        assert!(!audit.contains(&tok_a.secret));
        assert!(!audit.contains(&tok_b.secret));

        let _ = std::fs::remove_dir_all(home);
    }

    #[tokio::test]
    async fn agent_health_probe_audit_logs_state_changes_and_failures_without_repeating_steady_200s()
     {
        use super::super::access::{AccessPolicy, GrantScope, ScopeMode};
        use crate::profile::{ProfileKind, RuntimeProfile};

        let e = setup(false, default_opts());
        let home = std::env::temp_dir().join(format!("muse-health-dedup-{}", token::generate()));
        let profile = RuntimeProfile {
            kind: ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        };
        profile.initialize_development().unwrap();
        let (access, error) = AccessRuntime::open(&profile);
        assert!(error.is_none());
        e.state.attach_access(access.clone());
        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [("work".into(), home.join("files"))].into(),
            read: GrantScope::Folders,
            ..Default::default()
        };
        access.save(policy, false).unwrap();
        let agent_key = access.issue_agent_token(|_| {}).unwrap();

        // 连续多次内部 probe 200 仅首条落盘；即使中间夹杂文件读请求也不重复落盘
        for _ in 0..3 {
            let (probe_secret, _guard) = access.begin_health_probe();
            assert_eq!(
                call(&e.app, "GET", "/agent/v1/health", Some(&probe_secret), "")
                    .await
                    .0,
                200
            );
        }
        assert_eq!(
            call(&e.app, "GET", "/agent/v1/roots", Some(&agent_key), "")
                .await
                .0,
            200
        );
        let (probe_secret, _guard) = access.begin_health_probe();
        assert_eq!(
            call(&e.app, "GET", "/agent/v1/health", Some(&probe_secret), "")
                .await
                .0,
            200
        );
        // 外部 token 连续 200 也仅首次落盘；失败（401）必落盘且恢复 200 后重新落盘
        for _ in 0..3 {
            assert_eq!(
                call(&e.app, "GET", "/agent/v1/health", Some(&agent_key), "")
                    .await
                    .0,
                200
            );
        }
        assert_eq!(
            call(&e.app, "GET", "/agent/v1/health", None, "").await.0,
            401
        );
        assert_eq!(
            call(&e.app, "GET", "/agent/v1/health", Some(&agent_key), "")
                .await
                .0,
            200
        );

        let entries: Vec<Value> = e
            .state
            .audit()
            .recent(None, 1000)
            .entries
            .into_iter()
            .map(|r| serde_json::from_str(&r.text).unwrap())
            .collect();
        let health_codes: Vec<(Option<String>, u64)> = entries
            .iter()
            .filter(|v| v["endpoint"] == "/agent/v1/health")
            .map(|v| {
                (
                    v["token_id"].as_str().map(str::to_owned),
                    v["code"].as_u64().unwrap(),
                )
            })
            .collect();
        // 预期：1 次内部 probe 200 + 1 次 token 初始 200 + 1 次未鉴权 401 + 1 次失败后恢复 token 200
        assert_eq!(
            health_codes
                .iter()
                .filter(|(id, c)| id.is_none() && *c == 200)
                .count(),
            1
        );
        assert_eq!(
            health_codes
                .iter()
                .filter(|(id, c)| id.is_some() && *c == 200)
                .count(),
            2
        );
        assert_eq!(health_codes.iter().filter(|(_, c)| *c == 401).count(), 1);

        // /agent/v1/connection 拒绝未鉴权请求与一次性 health_probe
        assert_eq!(
            call(&e.app, "GET", "/agent/v1/connection", None, "")
                .await
                .0,
            401
        );
        assert_eq!(
            call(
                &e.app,
                "GET",
                "/agent/v1/connection",
                Some(&probe_secret),
                ""
            )
            .await
            .0,
            401
        );

        let _ = std::fs::remove_dir_all(home);
    }

    #[tokio::test]
    async fn agent_logs_enforces_scope_isolation_sanitization_and_caps() {
        use super::super::access::{AccessPolicy, GrantScope, ScopeMode};
        use super::super::access_runtime::AccessRuntime;
        use super::super::agent_tokens::{AgentTokenDraft, AgentTokenScopes};
        use super::super::audit::{MAX_AGENT_LOGS_BYTES, RuntimeLogCategory};
        use crate::profile::{ProfileKind, RuntimeProfile};

        let e = setup(false, default_opts());
        let home = std::env::temp_dir().join(format!("muse-logs-test-{}", token::generate()));
        let work_dir = home.join("work");
        std::fs::create_dir_all(&work_dir).unwrap();
        std::fs::write(work_dir.join("hello.txt"), "hi").unwrap();

        let profile = RuntimeProfile {
            kind: ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        };
        let (access, err) = AccessRuntime::open(&profile);
        assert!(err.is_none());
        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [("work".into(), work_dir.clone())].into(),
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Off,
            ..Default::default()
        };
        access.validate(&policy).unwrap();
        access.save(policy, false).unwrap();
        e.state.attach_access(access.clone());

        let runtime_logs = Arc::new(Audit::runtime(home.join("server.log")));
        e.state.attach_runtime_logs(runtime_logs.clone());

        // Default token has logs=false
        let tok_default = access
            .create_agent_token(
                AgentTokenDraft {
                    note: "default-no-logs".into(),
                    scopes: AgentTokenScopes::default(),
                    roots: None,
                    agent_task_inbox_mode: Default::default(),
                    ..Default::default()
                },
                false,
                |s| {
                    e.state.audit().protect_secret(s);
                    runtime_logs.protect_secret(s);
                },
            )
            .unwrap();

        // Token A: read-only scopes (diagnostic logs are built-in for every active token)
        let tok_a = access
            .create_agent_token(
                AgentTokenDraft {
                    note: "diag-a".into(),
                    scopes: AgentTokenScopes {
                        search: true,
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
                |s| {
                    e.state.audit().protect_secret(s);
                    runtime_logs.protect_secret(s);
                },
            )
            .unwrap();

        // 1. Unauthenticated and health probe are rejected (401)
        assert_eq!(call(&e.app, "GET", "/agent/v1/logs", None, "").await.0, 401);
        let (probe_secret, _probe_guard) = access.begin_health_probe();
        assert_eq!(
            call(&e.app, "GET", "/agent/v1/logs", Some(&probe_secret), "")
                .await
                .0,
            401
        );

        // 2. Active tokens can query their own isolated diagnostic logs by default; /roots advertises logs=true
        let (code, _, _) = call(
            &e.app,
            "GET",
            "/agent/v1/logs",
            Some(&tok_default.secret),
            "",
        )
        .await;
        assert_eq!(code, 200);
        let (_, roots_default, _) = call(
            &e.app,
            "GET",
            "/agent/v1/roots",
            Some(&tok_default.secret),
            "",
        )
        .await;
        assert_eq!(roots_default["logs"], true);
        let (_, roots_a, _) = call(&e.app, "GET", "/agent/v1/roots", Some(&tok_a.secret), "").await;
        assert_eq!(roots_a["logs"], true);

        // 3. Generate mixed audit records: tok_default, tok_a, /approval/*, /internal/timed-grant, /agent/v1/exec
        assert_eq!(
            call(
                &e.app,
                "GET",
                "/agent/v1/read?root=work&path=hello.txt",
                Some(&tok_default.secret),
                ""
            )
            .await
            .0,
            200
        );
        assert_eq!(
            call(
                &e.app,
                "GET",
                "/agent/v1/read?root=work&path=missing.txt",
                Some(&tok_a.secret),
                ""
            )
            .await
            .0,
            404
        );
        // Synthetic /approval/* record (must NEVER appear)
        e.state.audit().record(&AuditEntry {
            ts: now_iso(),
            client: "remote_approval".into(),
            method: "POST".into(),
            endpoint: Some("/approval/api/approvals/decide".into()),
            authed: true,
            root: None,
            path: Some("apr_secret_123:AllowOnce".into()),
            code: 200,
            bytes: None,
            search_backend: None,
            search_ms: None,
            token_id: Some(tok_a.token.id.clone()),
            token_name: Some("diag-a".into()),
            actor: Some("remote_web:dev_999 (PrivatePhone)".into()),
            error: None,
        });
        // Synthetic /internal/timed-grant record (must NEVER appear)
        e.state.audit().record(&AuditEntry {
            ts: now_iso(),
            client: "remote_web".into(),
            method: "POST".into(),
            endpoint: Some("/internal/timed-grant".into()),
            authed: true,
            root: None,
            path: Some("timed_grant_enabled (full)".into()),
            code: 200,
            bytes: None,
            search_backend: None,
            search_ms: None,
            token_id: Some(tok_a.token.id.clone()),
            token_name: Some("diag-a".into()),
            actor: Some("remote_web:dev_999 (PrivatePhone)".into()),
            error: None,
        });
        // Synthetic exec record for tok_a with remote_web actor (actor device id/label must be stripped!)
        e.state.audit().record(&AuditEntry {
            ts: now_iso(),
            client: "remote_web".into(),
            method: "POST".into(),
            endpoint: Some("/agent/v1/exec".into()),
            authed: true,
            root: Some("work".into()),
            path: Some("proj :: [approved_once] cargo test -> Completed".into()),
            code: 200,
            bytes: None,
            search_backend: None,
            search_ms: None,
            token_id: Some(tok_a.token.id.clone()),
            token_name: Some("diag-a".into()),
            actor: Some("remote_web:dev_999 (PrivatePhone)".into()),
            error: None,
        });

        // 4. Runtime logs: untagged admin/device entries vs whitelisted diagnostic categories
        runtime_logs.runtime_entry("info", "已更新远程审批设备信息（dev_secret_phone）");
        runtime_logs.runtime_event(
            RuntimeLogCategory::Internal,
            "warning",
            "内部令牌操作：default-no-logs",
        );
        runtime_logs.runtime_event(
            RuntimeLogCategory::Tunnel,
            "warning",
            &format!(
                "隧道探测失败：https://my-host.ts.net:8443 转发 127.0.0.1:18790 工具 C:\\Program Files\\Tailscale\\tailscale.exe 令牌 {}",
                tok_default.secret
            ),
        );
        runtime_logs.runtime_event(RuntimeLogCategory::Index, "info", "搜索索引已清除");

        // 5. Query combined logs as tok_a
        let (code, body, _) = call(&e.app, "GET", "/agent/v1/logs", Some(&tok_a.secret), "").await;
        assert_eq!(code, 200);
        let dumped = body.to_string();
        assert!(!dumped.contains("hello.txt"), "leaked other token audit");
        assert!(!dumped.contains("apr_secret_123"), "leaked /approval audit");
        assert!(
            !dumped.contains("timed_grant_enabled"),
            "leaked timed-grant"
        );
        assert!(!dumped.contains("dev_999"), "leaked remote device id");
        assert!(
            !dumped.contains("PrivatePhone"),
            "leaked remote device label"
        );
        assert!(
            !dumped.contains("dev_secret_phone"),
            "leaked untagged runtime"
        );
        assert!(
            !dumped.contains("default-no-logs"),
            "leaked internal category"
        );
        assert!(!dumped.contains("my-host.ts.net"), "leaked private URL");
        assert!(!dumped.contains("127.0.0.1:18790"), "leaked local port");
        assert!(!dumped.contains("Program Files"), "leaked host path");
        assert!(!dumped.contains(&tok_default.secret), "leaked secret token");
        assert!(dumped.contains("missing.txt"));
        assert!(dumped.contains("[url]"));
        assert!(dumped.contains("[local]"));
        assert!(dumped.contains("[path]"));
        assert!(dumped.contains("\"actor_kind\":\"remote_web\""));
        assert!(dumped.contains("搜索索引已清除"));
        let read_404 = body["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["kind"] == "audit" && item["code"] == 404)
            .expect("404 audit entry present");
        assert_eq!(read_404["error"].as_str(), Some("not a file"));
        let exec_200 = body["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["kind"] == "audit" && item["code"] == 200)
            .expect("200 audit entry present");
        assert!(exec_200.get("error").is_none());

        // 6. Query filters: errors_only, kind, invalid params
        let (code, err_only, _) = call(
            &e.app,
            "GET",
            "/agent/v1/logs?kind=all&errors_only=1",
            Some(&tok_a.secret),
            "",
        )
        .await;
        assert_eq!(code, 200);
        let entries = err_only["entries"].as_array().unwrap();
        assert!(entries.iter().all(|item| {
            if item["kind"] == "audit" {
                item["code"].as_u64().unwrap_or(0) >= 400
            } else {
                matches!(item["level"].as_str(), Some("warning" | "error"))
            }
        }));
        assert_eq!(
            call(
                &e.app,
                "GET",
                "/agent/v1/logs?kind=bogus",
                Some(&tok_a.secret),
                ""
            )
            .await
            .0,
            400
        );
        assert_eq!(
            call(
                &e.app,
                "GET",
                "/agent/v1/logs?limit=0",
                Some(&tok_a.secret),
                ""
            )
            .await
            .0,
            400
        );

        // 7. Limit capping (max 50) & 32 KiB byte cap with truncated=true
        let big_msg = "X".repeat(600);
        for idx in 0..80 {
            runtime_logs.runtime_event(
                RuntimeLogCategory::Health,
                "warning",
                &format!("burst-{idx}-{big_msg}"),
            );
        }
        let (code, capped, _) = call(
            &e.app,
            "GET",
            "/agent/v1/logs?kind=runtime&limit=999",
            Some(&tok_a.secret),
            "",
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(capped["limit"], 50);
        assert_eq!(capped["truncated"], true);
        assert!(capped["entries"].as_array().unwrap().len() <= 50);
        assert!(serde_json::to_vec(&capped).unwrap().len() <= MAX_AGENT_LOGS_BYTES);

        let _ = std::fs::remove_dir_all(home);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn macos_file_error_distinguishes_eperm_from_eacces() {
        let e = setup(false, ApiOptions::default());
        let req = Request::builder()
            .method("GET")
            .uri("/agent/v1/read")
            .body(Body::empty())
            .unwrap();
        let (parts, _) = req.into_parts();

        let eperm_resp = file_error(
            &e.state,
            &parts,
            "work",
            "Desktop/a.txt",
            handle::Error::Io(std::io::Error::from_raw_os_error(libc::EPERM)),
            None,
        );
        assert_eq!(eperm_resp.status(), 403);
        let eperm_body: Value =
            serde_json::from_slice(&to_bytes(eperm_resp.into_body(), 64 * 1024).await.unwrap())
                .unwrap();
        assert!(
            eperm_body["error"]
                .as_str()
                .unwrap()
                .contains("Full Disk Access or Files and Folders"),
            "unexpected EPERM message: {eperm_body}"
        );

        let eacces_resp = file_error(
            &e.state,
            &parts,
            "work",
            "locked/a.txt",
            handle::Error::Io(std::io::Error::from_raw_os_error(libc::EACCES)),
            None,
        );
        assert_eq!(eacces_resp.status(), 403);
        let eacces_body: Value =
            serde_json::from_slice(&to_bytes(eacces_resp.into_body(), 64 * 1024).await.unwrap())
                .unwrap();
        assert!(
            eacces_body["error"]
                .as_str()
                .unwrap()
                .contains("folder permissions for the current account"),
            "unexpected EACCES message: {eacces_body}"
        );
    }

    fn urlencode(s: &str) -> String {
        let mut out = String::new();
        for b in s.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    out.push(b as char)
                }
                _ => out.push_str(&format!("%{b:02X}")),
            }
        }
        out
    }

    struct CollaborationEnv {
        readonly: crate::core::agent_tokens::IssuedAgentToken,
        env: Env,
        mcp: Router,
        local: String,
        a: crate::core::agent_tokens::IssuedAgentToken,
        b: crate::core::agent_tokens::IssuedAgentToken,
    }
    impl CollaborationEnv {
        fn new() -> Self {
            use crate::core::access::{AccessPolicy, GrantScope, ScopeMode};
            use crate::core::agent_tokens::{
                AgentTaskInboxMode, AgentTokenDraft, AgentTokenScopes,
            };
            use crate::core::mcp_server;
            use crate::profile::{ProfileKind, RuntimeProfile};
            let env = setup(false, default_opts());
            let home = env.dir.join("profile");
            std::fs::create_dir_all(&home).unwrap();
            std::fs::create_dir_all(env.root.join("repo")).unwrap();
            let (access, error) = AccessRuntime::open(&RuntimeProfile {
                kind: ProfileKind::Development,
                onboarding_qa: false,
                home: home.clone(),
            });
            assert!(error.is_none());
            access
                .save_and_reconcile(
                    AccessPolicy {
                        mode: ScopeMode::Folders,
                        roots: [("work".into(), env.root.clone())].into(),
                        read: GrantScope::Folders,
                        write: GrantScope::Folders,
                        search: GrantScope::Folders,
                        ..Default::default()
                    },
                    true,
                    || {},
                )
                .unwrap();
            let issue = |label: &str, write: bool| {
                access
                    .create_agent_token(
                        AgentTokenDraft {
                            note: label.into(),
                            scopes: AgentTokenScopes {
                                search: true,
                                read: true,
                                write,
                                exec: false,
                                agent_tasks: write,
                            },
                            ..Default::default()
                        },
                        false,
                        |_| {},
                    )
                    .unwrap()
            };
            let a = issue("Muse A", true);
            let b = issue("Muse B", true);
            let readonly = issue("Read only", false);
            env.state.attach_access(access.clone());
            let tasks = AgentTaskRuntime::new(
                &home,
                true,
                crate::core::agent_tasks::WorkspaceMode::Inplace,
                AgentTaskInboxMode::NotifyDirect,
                access,
            );
            env.state.attach_agent_tasks(tasks.clone());
            let mcp_state = mcp_server::LocalMcpState::open(&home, tasks);
            let local = mcp_state.token_secret();
            Self {
                env,
                readonly,
                mcp: mcp_server::router(mcp_state),
                local,
                a,
                b,
            }
        }

        async fn rpc(&self, name: &str, args: Value, success: bool) -> Value {
            let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}});
            let req = Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "127.0.0.1:18796")
                .header(header::AUTHORIZATION, format!("Bearer {}", self.local))
                .body(Body::from(body.to_string()))
                .unwrap();
            let resp = self.mcp.clone().oneshot(req).await.unwrap();
            assert_eq!(resp.status(), 200);
            let raw = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
            let body: Value = serde_json::from_slice(&raw).unwrap();
            assert_eq!(body["result"]["isError"], !success, "{body}");
            body["result"]["structuredContent"].clone()
        }

        async fn http(
            &self,
            secret: &str,
            path: &str,
            body: Option<Value>,
            expected: u16,
        ) -> Value {
            let req = Request::builder()
                .method(if body.is_some() { "POST" } else { "GET" })
                .uri(format!("/agent/v1/agent-tasks{path}"))
                .header(header::AUTHORIZATION, format!("Bearer {secret}"))
                .body(Body::from(
                    body.filter(|v| !v.is_null())
                        .map(|v| v.to_string())
                        .unwrap_or_default(),
                ))
                .unwrap();
            let resp = self.env.app.clone().oneshot(req).await.unwrap();
            let status = resp.status();
            if status.is_success() {
                assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
            }
            let raw = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
            let body: Value = serde_json::from_slice(&raw).unwrap();
            assert_eq!(status.as_u16(), expected, "{path}: {body}");
            body
        }

        async fn submit(&self, key: &str, deps: Value) -> Value {
            self.http(&self.a.secret,"",Some(json!({"title":"Private task","goal":"Inspect workspace","root":"work","cwd":"repo",
                "acceptance_criteria":["ok"],"out_of_scope":["no network"],"require_plan_review":false,
                "workspace_mode":"inplace","space":"Private space","idempotency_key":key,"depends_on":deps})),202).await
        }
    }

    #[tokio::test]
    async fn v075_user_review_and_token_scoped_result_ack_http() {
        use crate::core::agent_tasks::model::{AcceptanceMode, SpacePolicy};
        let e = CollaborationEnv::new();
        let a = &e.a.secret;
        let b = &e.b.secret;
        let task = e.submit("review", json!([])).await;
        let id = task["task_id"].as_str().unwrap();
        let sid = task["space_id"].as_str().unwrap();
        let tasks = e.env.state.agent_tasks().unwrap();
        tasks
            .set_space_policy(
                sid,
                Some(SpacePolicy {
                    acceptance_mode: Some(AcceptanceMode::User),
                    ..Default::default()
                }),
            )
            .unwrap();
        let spaces = e.http(a, "/spaces", None, 200).await;
        assert!(spaces["spaces"].as_array().unwrap().iter().any(|s| s["space_id"]==sid && s["effective_policy"]["acceptance_mode"]=="user"));
        assert!(
            !e.http(b, "/spaces", None, 200)
                .await
                .to_string()
                .contains(sid)
        );
        let ack = format!("/{id}/result-ack");
        e.http(a, &ack, Some(Value::Null), 409).await;
        e.rpc(
            "muselink_claim_task",
            json!({"task_id":id,"worker_id":"worker","worker_kind":"codex"}),
            true,
        )
        .await;
        let submit = json!({"task_id":id,"worker_id":"worker","summary":"checked","self_reported_usage":{"model":"private-model"}});
        e.rpc("muselink_submit_result", submit.clone(), true).await;
        let list = e.http(a, "", None, 200).await;
        assert_eq!(
            list["tasks"][0]["available_actions"],
            json!(["request_revision", "comment"])
        );
        let reply = format!("/{id}/reply");
        let blocked = e
            .http(a, &reply, Some(json!({"action":"accept"})), 409)
            .await;
        assert_eq!(
            blocked["error"],
            "space policy requires desktop user acceptance"
        );
        assert_eq!(
            e.http(a, &format!("/{id}"), None, 200).await["status"],
            "awaiting_review"
        );
        for action in ["comment", "request_revision"] {
            e.http(
                a,
                &reply,
                Some(json!({"action":action,"message":"review"})),
                200,
            )
            .await;
        }
        e.rpc("muselink_submit_result", submit, true).await;
        let done = tasks
            .reply_task(
                None,
                "desktop",
                id,
                serde_json::from_value(json!({"action":"accept"})).unwrap(),
            )
            .unwrap();
        assert!(done.result_ack_required && done.result_acked_at.is_none());
        let pending = "/pending-results";
        let page = e
            .http(a, &format!("{pending}?limit=200&space_id={sid}"), None, 200)
            .await;
        assert_eq!(page["pending_results"][0]["task_id"], id);
        assert_eq!(page["pending_results"][0]["summary"], "checked");
        assert_eq!(page["pending_results"][0]["auto_accepted"], false);
        for private in [
            "private-model",
            "effective_cwd",
            "source_cwd",
            "external_ref",
            "full_log_rel_path",
        ] {
            assert!(!page.to_string().contains(private));
        }
        assert_eq!(e.http(b, pending, None, 200).await["total_pending"], 0);
        e.http(&e.readonly.secret, pending, None, 403).await;
        e.http(&e.readonly.secret, &ack, Some(Value::Null), 403)
            .await;
        let missing = e.http(b, &ack, Some(Value::Null), 404).await;
        assert_eq!(
            missing,
            e.http(b, "/absent/result-ack", Some(Value::Null), 404)
                .await
        );
        let feed = e.http(a, "/feed", None, 200).await;
        assert_eq!(feed["items"][0]["result_summary"], "checked");
        assert_eq!(feed["items"][0]["pending_result_ack"], true);
        let first = e
            .http(
                a,
                &ack,
                Some(json!({"note":format!("ok{}{}",char::from(1),"中".repeat(510))})),
                200,
            )
            .await;
        assert_eq!(first["already_acked"], false);
        let again = e.http(a, &ack, Some(Value::Null), 200).await;
        assert_eq!(again["already_acked"], true);
        assert_eq!(again["result_acked_at"], first["result_acked_at"]);
        let events = tasks.get_task_detail(id).unwrap().events;
        let detail = events.last().unwrap().detail.as_deref().unwrap();
        assert_eq!(detail.chars().count(), 500);
        assert!(!detail.chars().any(char::is_control));
        assert_eq!(e.http(a, pending, None, 200).await["total_pending"], 0);
        tasks.reserve_delete_for_test(id);
        e.http(a, &ack, Some(Value::Null), 409).await;
        e.http(b, &ack, Some(Value::Null), 404).await;
    }

    #[tokio::test]
    async fn v075_extended_remote_full_requires_configured_and_valid_pin() {
        use crate::core::agent_tokens::{AgentTokenDraft, AgentTokenScopes};
        use crate::core::remote_approval::{APPROVAL_COOKIE_NAME, RemoteApprovalMode};
        let e = CollaborationEnv::new();
        let access = e.env.state.access().unwrap().clone();
        let token = access
            .create_agent_token(
                AgentTokenDraft {
                    note: "extended".into(),
                    scopes: AgentTokenScopes {
                        search: true,
                        read: true,
                        write: true,
                        exec: true,
                        agent_tasks: false,
                    },
                    ..Default::default()
                },
                true,
                |_| {},
            )
            .unwrap()
            .token;
        let exec = ExecRuntime::new(&e.env.dir, true, access.clone());
        e.env.state.attach_exec(exec.clone());
        let (remote, err) = RemoteApprovalRuntime::open(
            &e.env.dir.join("remote-approval"),
            true,
            RemoteApprovalMode::Both,
        );
        assert!(err.is_none());
        e.env.state.attach_remote_approval(remote.clone());
        let app = router(e.env.state.clone());
        let code = remote.create_pairing_code("Phone").unwrap();
        let (device, secret) = remote
            .redeem_pairing_code(&code.code, Some("Phone"), None, |_| {})
            .unwrap();
        let version = access
            .agent_token_views(true)
            .into_iter()
            .find(|t| t.id == token.id)
            .unwrap()
            .grant_version;
        let request = |duration: u64, pin: Option<&str>, grant_id: Option<&str>| {
            let payload = json!({
                "token_id":token.id, "tier":"full", "confirmed":true, "duration_sec":duration, "pin":pin,
                "expected":{"run_id":exec.run_id,"targets":{(token.id.clone()):{"grant_version":version,"grant_id":grant_id}}}
            });
            app.clone().oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/approval/api/timed-grants")
                    .header("host", "127.0.0.1:18790")
                    .header("origin", "http://127.0.0.1:18790")
                    .header("content-type", "application/json")
                    .header(header::COOKIE, format!("{APPROVAL_COOKIE_NAME}={secret}"))
                    .header("x-muselink-csrf", &device.csrf_token)
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
        };
        let first = request(86400, None, None).await.unwrap();
        assert_eq!(first.status(), 200);
        let prior = exec.active_timed_grants()[0].grant_id.clone();
        for (set, pin, code) in [
            (false, Some("9527"), "pin_required"),
            (true, None, "pin_required"),
            (true, Some("0000"), "pin_invalid"),
        ] {
            if set && !remote.has_pin() {
                remote.set_pin("9527").unwrap();
            }
            let response = request(86401, pin, Some(&prior)).await.unwrap();
            assert_eq!(response.status(), 403);
            let body: Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
                    .unwrap();
            assert_eq!(body["error"], code);
            assert_eq!(exec.active_timed_grants()[0].grant_id, prior);
        }
        let extended = request(72 * 3600, Some("9527"), Some(&prior))
            .await
            .unwrap();
        assert_eq!(extended.status(), 200);
        assert_eq!(exec.active_timed_grants()[0].duration_sec, 72 * 3600);
    }

    #[tokio::test]
    async fn v075_paired_remote_repeated_missing_and_deleting_approval_http() {
        let e = CollaborationEnv::new();
        let (remote, err) = RemoteApprovalRuntime::open(
            &e.env.dir.join("remote-approval"),
            true,
            crate::core::remote_approval::RemoteApprovalMode::Both,
        );
        assert!(err.is_none());
        e.env.state.attach_remote_approval(remote.clone());
        let tasks = e.env.state.agent_tasks().unwrap();
        tasks.set_inbox_mode(crate::core::agent_tokens::AgentTaskInboxMode::StrictApproval);
        let task = e.submit("remote", json!([])).await;
        let id = task["task_id"].as_str().unwrap();
        let app = router(e.env.state.clone());
        let issue = remote.create_pairing_code("Phone").unwrap();
        let post = |path: &str| {
            Request::builder()
                .method("POST")
                .uri(path)
                .header("host", "127.0.0.1:18790")
                .header("origin", "http://127.0.0.1:18790")
                .header("content-type", "application/json")
        };
        let paired = app
            .clone()
            .oneshot(
                post("/approval/api/pair")
                    .body(Body::from(
                        json!({"code":issue.code,"label":"Phone"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(paired.status(), 200);
        let cookie = paired.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let state: Value =
            serde_json::from_slice(&to_bytes(paired.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        for (target, status, code) in [
            (id, 200, ""),
            (id, 409, "task_not_awaiting_approval"),
            ("absent", 404, "task_not_found"),
            (id, 409, "task_being_deleted"),
        ] {
            if code == "task_being_deleted" {
                tasks.reserve_delete_for_test(id);
            }
            let response = app
                .clone()
                .oneshot(
                    post(&format!("/approval/api/task-approvals/{target}/decide"))
                        .header(header::COOKIE, &cookie)
                        .header("x-muselink-csrf", state["csrf_token"].as_str().unwrap())
                        .body(Body::from(json!({"decision":"approve"}).to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let actual = response.status().as_u16();
            let body: Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
                    .unwrap();
            assert_eq!(actual, status, "{body}");
            assert_eq!(body["state"]["authenticated"], true);
            if status != 200 {
                assert_eq!(body["error"], code);
            }
        }
    }

    #[tokio::test]
    async fn p2_capabilities_only_publish_permitted_cached_ids() {
        use crate::core::cli_runner::{CliRunner, LocalCliTool::*};
        let e = CollaborationEnv::new();
        let mut runner = CliRunner::new(Default::default(), Arc::new(|| {}));
        runner.install_test_cache(&[Claude, Codex]);
        let runner = Arc::new(runner);
        let reader = runner.clone();
        let desktop = crate::profile::DesktopState {
            agent_task_auto_run_enabled: true,
            agent_task_auto_run_tool: Some(Claude),
            agent_task_allowed_auto_tools: Some([Claude, Antigravity].into()),
            ..Default::default()
        };
        e.env
            .state
            .attach_task_capabilities(Arc::new(move || reader.capabilities(&desktop)));
        let tokens = e.env.state.access().unwrap().agent_tokens_path();
        let before = std::fs::read(tokens).unwrap();
        let path = "/capabilities";
        let mut expected = json!({"protocol_version":1,"features":{"target_worker":true,"space_policy":true,"pending_results":true,"result_ack":true},
            "auto_dispatch_enabled":true,"default_worker":"claude","available_workers":["claude"],
            "connected_mcp_workers":[],"custom_mcp_workers":[]});
        assert_eq!(e.http(&e.a.secret, path, None, 200).await, expected);
        runner.set_test_cooldown(
            Claude,
            std::time::Instant::now() + std::time::Duration::from_secs(30),
        );
        expected["default_worker"] = Value::Null;
        expected["available_workers"] = json!([]);
        assert_eq!(e.http(&e.a.secret, path, None, 200).await, expected);
        e.http(&e.readonly.secret, path, None, 403).await;
        e.http("invalid", path, None, 401).await;
        e.env.state.agent_tasks().unwrap().set_enabled(false);
        e.http(&e.a.secret, path, None, 403).await;
        assert!(std::fs::read(tokens).unwrap() == before);
    }

    #[tokio::test]
    async fn phase4_01_queued_timeout_list_feed_and_claim() {
        let e = CollaborationEnv::new();
        let a = &e.a.secret;
        let task = e.submit("queue-alert", json!([])).await;
        let id = task["task_id"].as_str().unwrap();
        assert_eq!(task["status"], "queued");
        assert_eq!(task["needs_attention"], false);
        let tasks = e.env.state.agent_tasks().unwrap();
        tasks.backdate_queue_for_test(id, chrono::Utc::now().timestamp() - 181);
        let paths = [
            ("?needs_attention=1", "tasks"),
            ("/feed?needs_attention=1", "items"),
        ];
        for (path, key) in paths {
            let result = e.http(a, path, None, 200).await;
            assert_eq!(result["needs_attention_count"], 1);
            assert_eq!(result[key][0]["task_id"], id);
            assert_eq!(result[key][0]["needs_attention"], true);
            assert_eq!(
                result[key][0]["attention_reason"],
                "queued_unclaimed_timeout"
            );
        }
        let status = e.http(a, &format!("/{id}"), None, 200).await;
        assert_eq!(status["attention_reason"], "queued_unclaimed_timeout");
        assert_eq!(tasks.snapshot().needs_attention_count, 1);
        assert_eq!(
            tasks
                .get_task_detail(id)
                .unwrap()
                .attention_reason
                .as_deref(),
            Some("queued_unclaimed_timeout")
        );
        e.rpc(
            "muselink_claim_task",
            json!({"task_id":id,"worker_id":"w","worker_kind":"codex"}),
            true,
        )
        .await;
        for (path, key) in paths {
            let result = e.http(a, path, None, 200).await;
            assert_eq!(result[key], json!([]));
        }
        assert_eq!(tasks.snapshot().needs_attention_count, 0);
        assert!(
            tasks
                .get_task_detail(id)
                .unwrap()
                .attention_reason
                .is_none()
        );
    }

    #[tokio::test]
    async fn phase4_02_submit_errors_redact_values_and_paths() {
        let e = CollaborationEnv::new();
        let secret = r"C:\private\SubmitSecret";
        for (key, code) in [
            ("title", "missing_field"),
            ("extra_key", "unknown_field"),
            ("workspace_mode", "invalid_value"),
            ("acceptance_criteria", "invalid_type"),
            (secret, "unknown_field"),
        ] {
            let mut body = p2_target_request("SecretKey", "codex");
            body["goal"] = json!(secret);
            if code == "missing_field" {
                body.as_object_mut().unwrap().remove(key);
            } else {
                body[key] = json!(secret);
            }
            let res = e.http(&e.a.secret, "", Some(body), 400).await;
            assert_eq!(res["error"], "invalid agent task request");
            assert_eq!(
                res["field_errors"][0]["field"],
                if key == secret { "<redacted>" } else { key }
            );
            assert_eq!(res["field_errors"][0]["code"], code);
            assert!(res["field_errors"][0]["message"].is_string());
            assert!(res["hint"].is_string());
            assert!(!res.to_string().contains("Secret"));
        }
    }

    #[tokio::test]
    async fn phase4_03_reply_action_error_is_redacted() {
        let e = CollaborationEnv::new();
        for (data, code) in [
            (json!({"message":"Secret"}), "missing_field"),
            (json!({"action":"/home/Secret"}), "invalid_value"),
            (json!({"action":42}), "invalid_type"),
        ] {
            let res = e.http(&e.a.secret, "/example/reply", Some(data), 400).await;
            assert_eq!(res["error"], "invalid agent task reply");
            assert_eq!(res["field_errors"][0]["field"], "action");
            assert_eq!(res["field_errors"][0]["code"], code);
            assert!(res["field_errors"][0]["message"].is_string());
            assert!(!res.to_string().contains("Secret"));
        }
    }

    #[tokio::test]
    async fn phase4_04_roots_exec_limits_and_index_stay_read_only() {
        let e = CollaborationEnv::new();
        let access = e.env.state.access().unwrap();
        let (code, body, _) =
            call(&e.env.app, "GET", "/agent/v1/roots", Some(&e.a.secret), "").await;
        assert_eq!(code, 200);
        let modes = if cfg!(windows) {
            json!(["direct", "powershell", "cmd"])
        } else if cfg!(unix) {
            json!(["direct", "sh", "bash", "zsh"])
        } else {
            json!(["direct"])
        };
        assert_eq!(
            body["exec_capabilities"],
            json!({
                "enabled":false,"default_timeout_sec":60,"max_timeout_sec":1200,"max_output_bytes":131072,
                "write_restricted_sandbox":true,"sandbox_scope":"workspace_only","unsandboxed_requires_approval":true,
                "supported_modes":modes
            })
        );
        assert!(body["search_index_status"].get("bytes").is_none());
        access.clear_index().unwrap();
        for _ in 0..2 {
            let (status, body, _) =
                call(&e.env.app, "GET", "/agent/v1/roots", Some(&e.a.secret), "").await;
            assert_eq!(status, 200);
            assert_eq!(
                body["search_index_status"],
                json!({"state":"cleared","searchable":false})
            );
        }
        assert_eq!(json!(access.index_status())["state"], "cleared");
    }

    #[tokio::test]
    async fn phase4_08_unknown_initialize_is_local_only() {
        let e = CollaborationEnv::new();
        let init = json!({
            "jsonrpc":"2.0", "id":1, "method":"initialize",
            "params":{
                "protocolVersion":"2025-03-26", "capabilities":{},
                "clientInfo":{"name":"Acme Studio","version":"private-version"}
            }
        });
        let request = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header(header::HOST, "127.0.0.1:18796")
            .header(header::AUTHORIZATION, format!("Bearer {}", e.local))
            .body(Body::from(init.to_string()))
            .unwrap();
        let resp = e.mcp.clone().oneshot(request).await.unwrap();
        assert_eq!(resp.status(), 200);
        let tasks = e.env.state.agent_tasks().unwrap();
        let snap = tasks.snapshot();
        assert!(snap.pending_approvals.is_empty());
        let found = &snap.discovered_mcp_clients[0];
        assert_eq!(found.slug, "acme-studio");
        assert!(!found.exposed_to_muse);
        assert_eq!(found.version.as_deref(), Some("private-version"));
        let caps = e.http(&e.a.secret, "/capabilities", None, 200).await;
        assert_eq!(caps["custom_mcp_workers"], json!([]));
        assert_eq!(caps["connected_mcp_workers"], json!([]));
        assert!(!caps.to_string().to_ascii_lowercase().contains("acme"));
        assert!(!caps.to_string().contains("private-version"));
    }

    fn p2_target_request(key: &str, target: &str) -> Value {
        json!({"title":"Targeted task","goal":"Inspect workspace","root":"work","cwd":"repo",
            "acceptance_criteria":["ok"],"out_of_scope":["no network"],"require_plan_review":false,
            "workspace_mode":"inplace","idempotency_key":key,"target_worker":target})
    }

    #[tokio::test]
    async fn p2_target_validation_and_idempotency_conflict() {
        let e = CollaborationEnv::new();
        let a = &e.a.secret;
        for invalid in [
            "",
            "   ",
            "claude\n",
            "c:\u{5c}codex.exe",
            "other",
            "codex\u{0}",
            &"a".repeat(33),
        ] {
            e.http(a, "", Some(p2_target_request("bad", invalid)), 400)
                .await;
        }
        let task = e
            .http(
                a,
                "",
                Some(p2_target_request("route", " CLAUDE-code ")),
                202,
            )
            .await;
        assert_eq!(task["target_worker"], "claude");
        let retry = e
            .http(a, "", Some(p2_target_request("route", "claude_code")), 202)
            .await;
        assert_eq!(task["task_id"], retry["task_id"]);
        let conflict = e
            .http(a, "", Some(p2_target_request("route", "codex")), 409)
            .await;
        assert_eq!(
            conflict["error"],
            "idempotency_key already exists with a different target_worker"
        );
        let agy = e
            .http(a, "", Some(p2_target_request("agy", "AGY")), 202)
            .await;
        assert_eq!(agy["target_worker"], "antigravity");
    }

    #[tokio::test]
    async fn p2_mcp_filters_and_enforces_assignment_before_claim() {
        let e = CollaborationEnv::new();
        let task = e
            .http(
                &e.a.secret,
                "",
                Some(p2_target_request("route", "claude")),
                202,
            )
            .await;
        let id = task["task_id"].as_str().unwrap();
        let generic = e.submit("generic", json!([])).await;
        let all = e.rpc("muselink_list_tasks", json!({}), true).await;
        assert_eq!(all["count"], 2);
        assert!(
            all["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["task_id"] == id
                    && t["target_worker"] == "claude"
                    && t["effective_target_worker"] == "claude")
        );
        let tasks = e.env.state.agent_tasks().unwrap();
        let before = tasks.get_task_detail(id).unwrap();
        for kind in ["codex", "unknown"] {
            let filtered = e
                .rpc("muselink_list_tasks", json!({"worker_kind":kind}), true)
                .await;
            assert_eq!(filtered["count"], 1);
            assert_eq!(filtered["tasks"][0]["task_id"], generic["task_id"]);
            e.rpc(
                "muselink_claim_task",
                json!({"task_id":id,"worker_id":"wrong","worker_kind":kind}),
                false,
            )
            .await;
        }
        e.rpc(
            "muselink_claim_task",
            json!({"task_id":id,"worker_id":"wrong","worker_kind":"claude","cli_run_id":"foreign"}),
            false,
        )
        .await;
        let after = tasks.get_task_detail(id).unwrap();
        assert_eq!(before.last_change_seq, after.last_change_seq);
        assert_eq!(before.event_seq, after.event_seq);
        assert_eq!(before.status, after.status);
        assert!(after.worker.is_none() && after.worktree_branch.is_none());
        e.rpc(
            "muselink_claim_task",
            json!({"task_id":id,"worker_id":"right","worker_kind":"claude_code"}),
            true,
        )
        .await;
        assert_eq!(
            tasks.get_task_detail(id).unwrap().worker.unwrap().worker_id,
            "right"
        );
        e.rpc(
            "muselink_claim_task",
            json!({"task_id":generic["task_id"],"worker_id":"external","worker_kind":"unknown"}),
            true,
        )
        .await;
    }

    #[tokio::test]
    async fn issue71_target_agent_alias_external_mcp_routing_and_connected_capabilities() {
        let e = CollaborationEnv::new();
        let a = &e.a.secret;

        // 1. `target_agent` alias is accepted and normalized, including external MCP clients like `cursor` and `omp`.
        let cursor_req = json!({
            "title": "Cursor diagram task",
            "goal": "Render diagram via Cursor",
            "root": "work",
            "cwd": "repo",
            "acceptance_criteria": ["ok"],
            "out_of_scope": ["no network"],
            "require_plan_review": false,
            "workspace_mode": "inplace",
            "idempotency_key": "issue71-cursor",
            "target_agent": "Cursor-IDE"
        });
        let cursor_task = e.http(a, "", Some(cursor_req), 202).await;
        let cursor_id = cursor_task["task_id"].as_str().unwrap();
        assert_eq!(cursor_task["target_worker"], "cursor");
        assert_eq!(cursor_task["effective_target_worker"], "cursor");

        let omp_req = json!({
            "title": "OMP task",
            "goal": "Run via omp MCP",
            "root": "work",
            "cwd": "repo",
            "acceptance_criteria": ["ok"],
            "out_of_scope": ["no network"],
            "require_plan_review": false,
            "workspace_mode": "inplace",
            "idempotency_key": "issue71-omp",
            "target_agent": "oh-my-pi"
        });
        let omp_task = e.http(a, "", Some(omp_req), 202).await;
        assert_eq!(omp_task["target_worker"], "omp");

        // Supplying both `target_worker` and `target_agent` is rejected cleanly with 400.
        let both_req = json!({
            "title": "Duplicate fields",
            "goal": "Reject conflicting aliases",
            "root": "work",
            "cwd": "repo",
            "acceptance_criteria": ["ok"],
            "out_of_scope": ["no network"],
            "idempotency_key": "issue71-dup",
            "target_worker": "codex",
            "target_agent": "cursor"
        });
        e.http(a, "", Some(both_req), 400).await;

        // 2. Non-target workers (codex / antigravity) cannot see or steal the Cursor task.
        for wrong in ["codex", "antigravity"] {
            let filtered = e
                .rpc("muselink_list_tasks", json!({"worker_kind": wrong}), true)
                .await;
            assert_eq!(filtered["count"], 0);
            e.rpc(
                "muselink_claim_task",
                json!({"task_id": cursor_id, "worker_id": "stealer", "worker_kind": wrong}),
                false,
            )
            .await;
        }
        let cursor_list = e
            .rpc(
                "muselink_list_tasks",
                json!({"worker_kind": "cursor"}),
                true,
            )
            .await;
        assert_eq!(cursor_list["count"], 1);
        assert_eq!(cursor_list["tasks"][0]["task_id"], cursor_id);

        // Passing an arbitrary cli_run_id to an external MCP targeted task is rejected.
        e.rpc(
            "muselink_claim_task",
            json!({"task_id": cursor_id, "worker_id": "cur-1", "worker_kind": "cursor", "cli_run_id": "run_fake"}),
            false,
        )
        .await;

        // Matching Cursor client claims successfully.
        e.rpc(
            "muselink_claim_task",
            json!({"task_id": cursor_id, "worker_id": "cur-1", "worker_kind": "cursor-ide"}),
            true,
        )
        .await;

        // 3. capabilities exposes abstract `connected_mcp_workers` without leaking unknown client names.
        let tasks = e.env.state.agent_tasks().unwrap();
        tasks.record_mcp_client_activity(Some("cursor-vscode"), Some("1.9.0"), None);
        tasks.record_mcp_client_activity(Some("omp"), Some("19.8.11"), Some("omp"));
        tasks.record_mcp_client_activity(Some("private-internal-secret-client"), Some("9.9"), None);
        let tasks_ref = tasks.clone();
        e.env.state.attach_task_capabilities(Arc::new(move || {
            crate::core::api::AgentTaskCapabilities {
                enabled: false,
                default_worker: None,
                available_workers: Vec::new(),
                connected_mcp_workers: tasks_ref.connected_mcp_workers(),
            }
        }));
        let caps = e.http(a, "/capabilities", None, 200).await;
        assert_eq!(
            caps["connected_mcp_workers"],
            json!(["codex", "antigravity", "cursor", "omp"])
        );
        assert!(!caps.to_string().contains("private-internal-secret-client"));
    }

    #[tokio::test]
    async fn issue75_workbuddy_codebuddy_dsh_routing_capabilities_and_anti_misclaim() {
        let e = CollaborationEnv::new();
        let a = &e.a.secret;

        for (target_in, expected_id) in [
            ("workbuddy", "workbuddy"),
            ("codebuddy", "codebuddy"),
            ("deepseek-harness", "dsh"),
        ] {
            let task = e
                .http(
                    a,
                    "",
                    Some(json!({
                        "title": format!("Task for {expected_id}"),
                        "goal": "Run claim-only task",
                        "root": "work",
                        "cwd": "repo",
                        "acceptance_criteria": ["ok"],
                        "out_of_scope": ["no extra changes"],
                        "require_plan_review": false,
                        "workspace_mode": "inplace",
                        "idempotency_key": format!("issue75-{expected_id}"),
                        "target_worker": target_in
                    })),
                    202,
                )
                .await;
            let id = task["task_id"].as_str().unwrap();
            assert_eq!(task["target_worker"], expected_id);
            assert_eq!(task["effective_target_worker"], expected_id);

            // Wrong worker cannot claim a workbuddy/codebuddy/dsh-targeted task.
            e.rpc(
                "muselink_claim_task",
                json!({"task_id": id, "worker_id": "stealer", "worker_kind": "claude"}),
                false,
            )
            .await;

            // Matching worker claims cleanly.
            e.rpc(
                "muselink_claim_task",
                json!({"task_id": id, "worker_id": format!("w-{expected_id}"), "worker_kind": expected_id}),
                true,
            )
            .await;
        }

        let tasks = e.env.state.agent_tasks().unwrap();
        tasks.record_mcp_client_activity(Some("WorkBuddy/1.2.0"), Some("1.2.0"), None);
        tasks.record_mcp_client_activity(Some("CodeBuddy"), Some("0.8.0"), None);
        tasks.record_mcp_client_activity(Some("deepseek-harness/0.5.0"), Some("0.5.0"), None);
        let tasks_ref = tasks.clone();
        e.env.state.attach_task_capabilities(Arc::new(move || {
            crate::core::api::AgentTaskCapabilities {
                enabled: false,
                default_worker: None,
                available_workers: Vec::new(),
                connected_mcp_workers: tasks_ref.connected_mcp_workers(),
            }
        }));
        let caps = e.http(a, "/capabilities", None, 200).await;
        let connected = caps["connected_mcp_workers"].as_array().unwrap();
        for expected in ["workbuddy", "codebuddy", "dsh"] {
            assert!(
                connected.iter().any(|v| v == expected),
                "expected {expected} in {connected:?}"
            );
        }
    }

    #[tokio::test]
    async fn task_comment_and_worker_progress_wake_both_pollers() {
        let e = CollaborationEnv::new();
        let a = &e.a.secret;
        let task = e.submit("running", json!([])).await;
        let id = task["task_id"].as_str().unwrap();
        e.rpc(
            "muselink_claim_task",
            json!({"task_id":id,"worker_id":"w","worker_kind":"test"}),
            true,
        )
        .await;
        let before = e.http(a, &format!("/{id}"), None, 200).await;
        assert_eq!(before["status"], "running");
        let start = std::time::Instant::now();
        let (poll, comment) = tokio::join!(
            e.rpc(
                "muselink_poll_reply",
                json!({"task_id":id,"since_event":before["event_seq"],"wait_ms":5000}),
                true
            ),
            async {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                e.http(
                    a,
                    &format!("/{id}/reply"),
                    Some(json!({"action":"comment","message":"  check tests  "})),
                    200,
                )
                .await
            }
        );
        assert!(start.elapsed().as_secs() < 4);
        assert_eq!(comment["status"], "running");
        assert_eq!(poll["messages"][0]["sender_role"], "muse");
        assert_eq!(poll["messages"][0]["body"], "check tests");
        assert_eq!(poll["messages"][0]["kind"], "steer");
        assert_eq!(poll["event_seq"], comment["event_seq"]);
        let uri = format!(
            "/feed?since_seq={}&wait_ms=5000",
            comment["last_change_seq"]
        );
        let start = std::time::Instant::now();
        let (feed, progress) = tokio::join!(e.http(a, &uri, None, 200), async {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            e.rpc(
                "muselink_post_update",
                json!({"task_id":id,"worker_id":"w","message":"tests passed"}),
                true,
            )
            .await
        });
        assert!(start.elapsed().as_secs() < 4);
        assert_eq!(feed["cursor"], progress["last_change_seq"]);
        assert_eq!(feed["items"][0]["latest_message"]["body"], "tests passed");
        assert_eq!(feed["items"][0]["latest_message"]["sender_role"], "agent");
        assert_eq!(
            feed["items"][0]["available_actions"],
            json!(["comment", "cancel"])
        );
        let detail = e
            .rpc("muselink_get_task", json!({"task_id":id}), true)
            .await;
        assert_eq!(detail["messages"].as_array().unwrap().len(), 2);
        assert_eq!(detail["worker"]["identity_verified"], false);
        assert_eq!(detail["worker"]["identity_source"], "self_reported");
        e.http(a, &format!("/{id}/ack"), Some(Value::Null), 409)
            .await;
        let quiet = e
            .http(a, &format!("/feed?since_seq={}", feed["cursor"]), None, 200)
            .await;
        assert_eq!(quiet["has_updates"], false);
        assert_eq!(quiet["items"], json!([]));
        assert!(quiet.to_string().len() < 100);
        assert_eq!(
            e.http(a, "/feed?needs_attention=1", None, 200).await["items"],
            json!([])
        );
        e.rpc(
            "muselink_ask_clarification",
            json!({
                "task_id": id,
                "worker_id": "w",
                "question": "Proceed?",
                "options": ["Wait", "Proceed now"],
                "recommended_index": 1
            }),
            true,
        )
        .await;
        let attention = e.http(a, "/feed?needs_attention=1", None, 200).await;
        assert_eq!(
            attention["items"][0]["available_actions"],
            json!(["answer", "comment", "cancel"])
        );
        assert_eq!(
            attention["items"][0]["pending_question"]["question"],
            "Proceed?"
        );
        assert_eq!(
            attention["items"][0]["pending_question"]["options"],
            json!(["Proceed now", "Wait"])
        );
        assert_eq!(
            attention["items"][0]["pending_question"]["recommended_index"],
            json!(0)
        );
        let list = e
            .http(
                a,
                "?needs_attention=true&direction=muse_to_agent&status=needs_input",
                None,
                200,
            )
            .await;
        assert_eq!(list["total"], 1);
        assert_eq!(list["needs_attention_count"], 1);
        assert_eq!(list["tasks"][0]["task_id"], id);
    }

    #[tokio::test]
    async fn reverse_handoff_artifacts_ack_and_token_isolation() {
        let e = CollaborationEnv::new();
        let a = &e.a.secret;
        let b = &e.b.secret;
        let muses = e.rpc("muselink_list_muses", json!({}), true).await;
        assert_eq!(muses["count"], 2);
        for target in muses["muses"].as_array().unwrap() {
            assert_eq!(target.as_object().unwrap().len(), 5);
            for key in ["token_id", "label", "note", "last_used_at", "eligible"] {
                assert!(target.get(key).is_some());
            }
            assert_eq!(target["eligible"], true);
        }
        assert!(!muses.to_string().contains("mfa_"));
        assert!(!muses.to_string().contains("hash"));
        let mut args = json!({"worker_kind":"test","worker_id":"w","title":"Investigation","summary":"Summary","idempotency_key":"key","space":"Private space"});
        e.rpc("muselink_handoff_to_muse", args.clone(), false).await;
        args["target_token_id"] = json!(e.a.token.id);
        for bad in [
            "../evil.txt",
            "/absolute",
            "C:\\bad",
            "a\\..\\bad",
            "x\0bad",
            "\\\\server\\share",
        ] {
            args["artifacts"] = json!([{"rel_path":bad,"content":"x"}]);
            e.rpc("muselink_handoff_to_muse", args.clone(), false).await;
        }
        args["artifacts"] = json!([{"rel_path":"docs/report.md","content":"report body"}]);
        let handoff = e.rpc("muselink_handoff_to_muse", args.clone(), true).await;
        let id = handoff["task_id"].as_str().unwrap();
        assert_eq!(handoff["status"], "awaiting_muse_ack");
        assert_eq!(
            e.rpc("muselink_handoff_to_muse", args.clone(), true).await["task_id"],
            id
        );
        assert_eq!(
            std::fs::read_to_string(
                PathBuf::from(handoff["handoff_dir"].as_str().unwrap()).join("docs/report.md")
            )
            .unwrap(),
            "report body"
        );
        e.rpc(
            "muselink_claim_task",
            json!({"task_id":id,"worker_id":"w","worker_kind":"test"}),
            false,
        )
        .await;
        let child = e.submit("child", json!([id])).await;
        assert_eq!(child["status"], "waiting_dependencies");
        let child_id = child["task_id"].as_str().unwrap();
        args["idempotency_key"] = json!("second");
        args["depends_on"] = json!([id]);
        args["target_token_id"] = json!(e.b.token.id);
        e.rpc("muselink_handoff_to_muse", args.clone(), false).await;
        args["target_token_id"] = json!(e.a.token.id);
        let chained = e.rpc("muselink_handoff_to_muse", args, true).await;
        assert_eq!(chained["status"], "waiting_dependencies");
        let feed = e.http(a, "/feed?needs_attention=1", None, 200).await;
        assert_eq!(feed["items"].as_array().unwrap().len(), 1);
        assert_eq!(feed["items"][0]["task_id"], id);
        assert_eq!(feed["items"][0]["direction"], "agent_to_muse");
        assert_eq!(
            feed["items"][0]["available_actions"],
            json!(["ack", "submit_result"])
        );
        assert_eq!(feed["items"][0]["handoff_files"], json!(["docs/report.md"]));
        assert_eq!(feed["items"][0]["result_summary"], "Summary");
        assert!(feed["items"][0].get("summary").is_none());
        let listed = e.http(a, "?direction=agent_to_muse", None, 200).await;
        let listed = listed["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["task_id"] == id)
            .unwrap()
            .clone();
        assert_eq!(listed["summary"], "Summary");
        assert_eq!(listed["summary_truncated"], false);
        assert_eq!(listed["handoff_files"], json!(["docs/report.md"]));
        let status = e.http(a, &format!("/{id}"), None, 200).await;
        assert_eq!(status["summary"], "Summary");
        assert_eq!(status["handoff_files"][0]["rel_path"], "docs/report.md");
        let spaces = e.http(a, "/spaces", None, 200).await;
        assert!(
            spaces["spaces"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["awaiting_muse_ack"] == 1 && s["total_tasks"] == 3)
        );
        assert_eq!(e.http(b, "", None, 200).await["tasks"], json!([]));
        assert_eq!(e.http(b, "/feed", None, 200).await["items"], json!([]));
        let b_spaces = e.http(b, "/spaces", None, 200).await;
        assert_eq!(b_spaces["spaces"].as_array().unwrap().len(), 1);
        assert_eq!(b_spaces["spaces"][0]["total_tasks"], 0);
        let ack = format!("/{id}/ack");
        e.http(b, &ack, Some(Value::Null), 404).await;
        e.http(&e.local, "/feed", None, 401).await;
        for path in [
            format!("/{id}/result"),
            format!("/{id}/handoff?path=docs/report.md"),
        ] {
            e.http(b, &path, None, 404).await;
        }
        assert_eq!(
            e.http(a, &format!("/{id}/result"), None, 200).await["summary"],
            "Summary"
        );
        assert_eq!(
            e.http(a, &format!("/{id}/handoff?path=docs/report.md"), None, 200)
                .await["content"],
            "report body"
        );
        e.http(a, &ack, Some(json!({"note":"x".repeat(4096)})), 413)
            .await;
        let acknowledged = e.http(a, &ack, Some(json!({"note":"received"})), 200).await;
        assert_eq!(acknowledged["status"], "muse_acked");
        assert_eq!(acknowledged["muse_ack_note"], "received");
        assert!(acknowledged["muse_acked_at"].is_string());
        assert_eq!(acknowledged["summary"], "Summary");
        assert_eq!(acknowledged["summary_truncated"], false);
        assert_eq!(
            acknowledged["handoff_files"][0]["rel_path"],
            "docs/report.md"
        );
        assert_eq!(e.http(a, &ack, Some(Value::Null), 200).await, acknowledged);
        assert_eq!(
            e.http(a, &format!("/{child_id}"), None, 200).await["status"],
            "queued"
        );
        assert_eq!(
            e.http(
                a,
                &format!("/{}", chained["task_id"].as_str().unwrap()),
                None,
                200
            )
            .await["status"],
            "awaiting_muse_ack"
        );
        let updated = e
            .http(a, &format!("/feed?since_seq={}", feed["cursor"]), None, 200)
            .await;
        assert_eq!(updated["items"].as_array().unwrap().len(), 3);
        let quiet = e
            .http(
                a,
                &format!("/feed?since_seq={}&wait_ms=10", updated["cursor"]),
                None,
                200,
            )
            .await;
        assert_eq!(quiet["has_updates"], false);
        assert_eq!(quiet["items"], json!([]));
        // Repeat the artifact path under manual approval with an unfinished dependency.
        let rt = e.env.state.agent_tasks().unwrap();
        rt.set_inbox_mode(crate::core::agent_tokens::AgentTaskInboxMode::StrictApproval);
        let pending=e.rpc("muselink_handoff_to_muse",json!({
            "target_token_id":e.a.token.id,"worker_kind":"test","worker_id":"w","title":"Manual",
            "summary":"pending","depends_on":[child_id],"artifacts":[{"rel_path":"manual.txt","content":"only after approval"}]
        }),true).await;
        let pending_id = pending["task_id"].as_str().unwrap();
        assert_eq!(pending["status"], "awaiting_approval");
        let manual_path = format!("/{pending_id}/handoff?path=manual.txt");
        e.http(a, &manual_path, None, 404).await;
        assert!(
            !e.http(a, "/feed", None, 200)
                .await
                .to_string()
                .contains(pending_id)
        );
        rt.decide_approval(pending_id, true, "desktop", None)
            .unwrap();
        assert_eq!(
            e.http(a, &format!("/{pending_id}/result"), None, 200).await["status"],
            "waiting_dependencies"
        );
        assert_eq!(
            e.http(a, &manual_path, None, 200).await["content"],
            "only after approval"
        );
        e.http(b, &manual_path, None, 404).await;
        e.http(a, &format!("/{pending_id}/ack"), Some(Value::Null), 409)
            .await;
        rt.cancel_task(None, "desktop", child_id, None).unwrap();
        assert_eq!(
            e.http(a, &format!("/{pending_id}"), None, 200).await["status"],
            "blocked_by_dependency"
        );
    }

    impl CollaborationEnv {
        async fn handoff(&self, key: &str) -> Value {
            self.rpc("muselink_handoff_to_muse",json!({
                "worker_kind":"test","worker_id":"local","target_token_id":self.a.token.id,
                "title":"Private handoff","summary":"For Muse A only","space":"Deliveries","idempotency_key":key,
                "artifacts":[{"rel_path":"report.md","content":"approved artifact"}]
            }),true).await
        }

        async fn assert_hidden(&self, id: &str) {
            let a = &self.a.secret;
            for path in ["", "?include_archived=true", "/feed", "/spaces"] {
                let view = self.http(a, path, None, 200).await;
                assert!(!view.to_string().contains(id));
                assert!(!view.to_string().contains("Private handoff"));
                if path == "/spaces" {
                    assert_eq!(view["spaces"].as_array().unwrap().len(), 1);
                    assert_eq!(view["spaces"][0]["total_tasks"], 0);
                } else if path == "/feed" {
                    assert_eq!(view["items"], json!([]));
                    assert_eq!(view["needs_attention_count"], 0);
                } else {
                    assert_eq!(view["total"], 0);
                    assert_eq!(view["tasks"], json!([]));
                }
            }
            for suffix in [
                "",
                "?wait_ms=10",
                "/result",
                "/handoff?path=report.md",
                "/handoff?path=report.md&raw=1",
            ] {
                self.http(a, &format!("/{id}{suffix}"), None, 404).await;
            }
            for (suffix, body) in [
                ("ack", Value::Null),
                ("cancel", json!({})),
                ("reply", json!({"action":"comment","message":"test"})),
                ("reply", json!({"action":"requeue"})),
            ] {
                self.http(a, &format!("/{id}/{suffix}"), Some(body), 404)
                    .await;
            }
        }
    }

    #[tokio::test]
    async fn feed_empty_digest_keeps_accurate_needs_attention_and_recovers_ahead_cursor() {
        let e = CollaborationEnv::new();
        let a = &e.a.secret;
        let h = e.handoff("digest").await;
        let page = e.http(a, "/feed", None, 200).await;
        let cursor = page["cursor"].as_u64().unwrap();
        let quiet = e
            .http(a, &format!("/feed?since_seq={cursor}"), None, 200)
            .await;
        assert_eq!(
            quiet,
            json!({"cursor":cursor,"has_updates":false,"items":[],"needs_attention_count":1})
        );
        assert_eq!(
            e.http(a, "/feed?space_id=default", None, 200).await["needs_attention_count"],
            0
        );
        assert_eq!(
            e.http(&e.b.secret, "/feed", None, 200).await["needs_attention_count"],
            0
        );
        let reset = e
            .http(a, &format!("/feed?since_seq={}", cursor + 999), None, 200)
            .await;
        assert_eq!(reset["cursor_reset"], true);
        assert_eq!(reset["cursor"], cursor);
        assert_eq!(reset["items"][0]["task_id"], h["task_id"]);
        assert_eq!(reset["has_updates"], true);
    }

    #[tokio::test]
    async fn reverse_handoff_respects_inbox_mode_and_hides_unapproved_from_muse() {
        use crate::core::agent_tokens::AgentTaskInboxMode;
        let e = CollaborationEnv::new();
        let a = &e.a.secret;
        let rt = e.env.state.agent_tasks().unwrap();
        rt.set_inbox_mode(AgentTaskInboxMode::StrictApproval);
        let notices = Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = notices.clone();
        let weak = Arc::downgrade(rt);
        rt.set_approval_notifier(Arc::new(move |view| {
            assert!(
                weak.upgrade()
                    .unwrap()
                    .pending_approvals()
                    .iter()
                    .any(|p| p.task_id == view.task_id)
            );
            captured.lock().unwrap().push(json!(view));
        }));
        let denied = e.handoff("deny").await;
        let denied_id = denied["task_id"].as_str().unwrap();
        e.assert_hidden(denied_id).await;
        let decision = rt
            .decide_approval(denied_id, false, "desktop", None)
            .unwrap();
        assert_eq!(json!(decision.status), "denied");
        e.assert_hidden(denied_id).await;
        let h = e.handoff("accept").await;
        let id = h["task_id"].as_str().unwrap();
        assert_eq!(h["status"], "awaiting_approval");
        assert_eq!(e.handoff("accept").await["task_id"], id);
        let pending = json!(rt.pending_approvals());
        assert_eq!(pending[0]["direction"], "agent_to_muse");
        assert_eq!(pending[0]["from"]["worker_id"], "local");
        assert_eq!(pending[0]["to"]["token_id"], e.a.token.id);
        assert!(pending[0]["expires_in_sec"].as_u64().unwrap() <= 600);
        assert_eq!(notices.lock().unwrap().len(), 2);
        e.assert_hidden(id).await;
        e.rpc("muselink_get_task", json!({"task_id":id}), false)
            .await;
        let cursor = e.http(a, "/feed", None, 200).await["cursor"].clone();
        let approved = rt.decide_approval(id, true, "desktop", None).unwrap();
        assert_eq!(json!(approved.status), "awaiting_muse_ack");
        let feed = e
            .http(a, &format!("/feed?since_seq={cursor}"), None, 200)
            .await;
        assert_eq!(feed["items"][0]["task_id"], id);
        assert_eq!(
            e.http(a, &format!("/{id}/result"), None, 200).await["status"],
            "awaiting_muse_ack"
        );
        assert_eq!(
            e.http(a, &format!("/{id}/handoff?path=report.md"), None, 200)
                .await["content"],
            "approved artifact"
        );
        assert_eq!(
            e.http(a, &format!("/{id}/ack"), Some(Value::Null), 200)
                .await["status"],
            "muse_acked"
        );
        rt.set_inbox_mode(AgentTaskInboxMode::NotifyDirect);
        let direct = e.handoff("direct").await;
        assert_eq!(direct["status"], "awaiting_muse_ack");
        let detail = rt
            .get_task_detail(direct["task_id"].as_str().unwrap())
            .unwrap();
        assert_eq!(detail.approved_by.as_deref(), Some("inbox:notify_direct"));
        assert_eq!(notices.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn inbox_handoffs_do_not_starve_execution_task_quota() {
        use crate::core::agent_tasks::model::{
            DEFAULT_MAX_ACTIVE_TASKS, DEFAULT_MAX_INBOX_HANDOFFS,
        };
        let e = CollaborationEnv::new();
        let rt = e.env.state.agent_tasks().unwrap();
        for i in 0..DEFAULT_MAX_INBOX_HANDOFFS {
            let h = e.handoff(&format!("handoff-{i}")).await;
            assert_eq!(h["status"], "awaiting_muse_ack");
            if i == 9 {
                for j in 0..DEFAULT_MAX_ACTIVE_TASKS {
                    assert_eq!(
                        e.submit(&format!("work-{j}"), json!([])).await["status"],
                        "queued"
                    );
                }
            }
        }
        let req=serde_json::from_value(json!({"worker_kind":"test","worker_id":"w","title":"extra","summary":"extra","target_token_id":e.a.token.id})).unwrap();
        assert!(
            matches!(rt.handoff_to_muse(req),Err(TaskError::Busy(reason)) if reason=="too many pending Muse handoffs; acknowledge or archive existing handoffs first")
        );
        let inbox = e
            .http(&e.a.secret, "?direction=agent_to_muse", None, 200)
            .await;
        assert_eq!(inbox["total"], 32);
        let id = inbox["tasks"][0]["task_id"].as_str().unwrap();
        e.http(&e.a.secret, &format!("/{id}/ack"), Some(Value::Null), 200)
            .await;
        assert_eq!(
            e.handoff("replacement").await["status"],
            "awaiting_muse_ack"
        );
    }

    #[tokio::test]
    async fn release_and_requeue_preserve_worktree_for_second_agent_handoff() {
        let e = CollaborationEnv::new();
        let a = &e.a.secret;
        let project = e.env.root.join("repo");
        std::fs::write(project.join("draft.txt"), "base\n").unwrap();
        std::fs::write(project.join("notes.txt"), "base\n").unwrap();
        for args in [
            vec!["init"],
            vec!["add", "."],
            vec![
                "-c",
                "user.name=MuseLink Test",
                "-c",
                "user.email=test@muselink.local",
                "commit",
                "-m",
                "fixture",
            ],
        ] {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&project)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let task=e.http(a,"",Some(json!({"title":"Handoff","goal":"continue an unfinished draft","root":"work","cwd":"repo",
            "acceptance_criteria":["Both changes present"],"out_of_scope":["No network"],"require_plan_review":false,
            "workspace_mode":"managed_worktree","idempotency_key":"release"})),202).await;
        let id = task["task_id"].as_str().unwrap();
        let claim = |worker: &str| json!({"task_id":id,"worker_kind":"test","worker_id":worker});
        let first = e.rpc("muselink_claim_task", claim("one"), true).await;
        assert_eq!(first["workspace_mode"], "managed_worktree");
        assert!(first.get("previous_attempt").is_none());
        let wt = PathBuf::from(first["effective_cwd"].as_str().unwrap());
        std::fs::write(wt.join("draft.txt"), "half done\n").unwrap();
        for bad in [
            json!({"task_id":id,"worker_id":"wrong","reason":"stop"}),
            json!({"task_id":id,"worker_id":"one","reason":"x".repeat(301)}),
            json!({"task_id":id,"worker_id":"one","reason":"stop","progress_summary":"x".repeat(4001)}),
        ] {
            e.rpc("muselink_release_task", bad, false).await;
        }
        let cursor = e.http(a, "/feed", None, 200).await["cursor"].clone();
        let released=e.rpc("muselink_release_task",json!({"task_id":id,"worker_id":"one","reason":"5 hour limit","progress_summary":"draft updated"}),true).await;
        assert_eq!(released["status"], "queued");
        assert!(released["worker"].is_null());
        let prev = &released["previous_attempt"];
        assert_eq!(prev["worker"]["worker_id"], "one");
        assert_eq!(prev["released_by"], "worker:one");
        assert_eq!(prev["changed_files"], json!(["draft.txt"]));
        assert!(prev["diff_stat"].as_str().unwrap().contains("draft.txt"));
        assert_eq!(prev["worktree_preserved"], true);
        assert_eq!(prev["progress_summary"], "draft updated");
        let page = e
            .http(a, &format!("/feed?since_seq={cursor}"), None, 200)
            .await;
        assert_eq!(page["items"][0]["previous_attempt"], *prev);
        let second = e.rpc("muselink_claim_task", claim("two"), true).await;
        assert_eq!(second["effective_cwd"], first["effective_cwd"]);
        assert_eq!(second["worktree_branch"], first["worktree_branch"]);
        assert_eq!(second["previous_attempt"], *prev);
        assert!(
            second["boundary_notice"]
                .as_str()
                .unwrap()
                .contains("draft updated")
        );
        assert_eq!(
            std::fs::read_to_string(wt.join("draft.txt")).unwrap(),
            "half done\n"
        );
        assert_eq!(
            std::fs::read_to_string(project.join("draft.txt")).unwrap(),
            "base\n"
        );
        e.rpc(
            "muselink_post_update",
            json!({"task_id":id,"worker_id":"one","message":"late"}),
            false,
        )
        .await;
        std::fs::write(wt.join("notes.txt"), "second change\n").unwrap();
        let path = format!("/{id}/reply");
        let requeue = json!({"action":"requeue","message":"connection lost"});
        e.http(&e.b.secret, &path, Some(requeue.clone()), 404).await;
        let reset = e.http(a, &path, Some(requeue.clone()), 200).await;
        assert_eq!(reset["status"], "queued");
        assert_eq!(reset["previous_attempt"]["worker"]["worker_id"], "two");
        assert_eq!(
            reset["previous_attempt"]["changed_files"],
            json!(["draft.txt", "notes.txt"])
        );
        assert_eq!(reset["previous_attempt"]["worktree_preserved"], true);
        e.http(a, &path, Some(requeue), 409).await;
        let third = e.rpc("muselink_claim_task", claim("three"), true).await;
        assert_eq!(third["effective_cwd"], first["effective_cwd"]);
        assert_eq!(third["worktree_branch"], first["worktree_branch"]);
        let result = e
            .rpc(
                "muselink_submit_result",
                json!({"task_id":id,"worker_id":"three","summary":"finished"}),
                true,
            )
            .await;
        assert_eq!(
            result["git_evidence"]["task_changed_files"],
            json!(["draft.txt", "notes.txt"])
        );
        let detail = e
            .rpc("muselink_get_task", json!({"task_id":id}), true)
            .await;
        for kind in ["claim_released", "claim_requeued"] {
            assert!(
                detail["events"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|event| event["kind"] == kind)
            );
        }
    }

    #[tokio::test]
    async fn reverse_handoff_body_is_listed_only_for_agent_to_muse() {
        let e = CollaborationEnv::new();
        let a = &e.a.secret;
        // Muse→Agent：Agent 提交的结果正文不进入列表与状态视图。
        let task = e.submit("forward", json!([])).await;
        let forward = task["task_id"].as_str().unwrap();
        e.rpc(
            "muselink_claim_task",
            json!({"task_id":forward,"worker_id":"w","worker_kind":"test"}),
            true,
        )
        .await;
        e.rpc(
            "muselink_submit_result",
            json!({"task_id":forward,"worker_id":"w","summary":"worker-only summary"}),
            true,
        )
        .await;
        // Agent→Muse：超过列表上限的正文在列表中截断，在状态与 ack 中完整给出。
        let long = "長".repeat(2000);
        let handoff = e
            .rpc(
                "muselink_handoff_to_muse",
                json!({
                    "worker_kind":"test","worker_id":"local","target_token_id":e.a.token.id,
                    "title":"Long handoff","summary":long,"idempotency_key":"long",
                    "artifacts":[{"rel_path":"notes/a.md","content":"a"}]
                }),
                true,
            )
            .await;
        let reverse = handoff["task_id"].as_str().unwrap();
        let list = e.http(a, "", None, 200).await;
        let find = |id: &str| {
            list["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["task_id"] == id)
                .unwrap()
                .clone()
        };
        let fwd = find(forward);
        assert_eq!(fwd["status"], "awaiting_review");
        for key in [
            "summary",
            "summary_truncated",
            "handoff_files",
            "respond_hint",
        ] {
            assert!(fwd.get(key).is_none(), "{key}: {fwd}");
        }
        assert!(!list.to_string().contains("worker-only summary"));
        let fwd_status = e.http(a, &format!("/{forward}"), None, 200).await;
        for key in ["summary", "summary_truncated", "handoff_files"] {
            assert!(fwd_status.get(key).is_none(), "{key}: {fwd_status}");
        }
        let rev = find(reverse);
        let listed = rev["summary"].as_str().unwrap();
        assert!(listed.len() <= 4096 && long.starts_with(listed));
        assert_eq!(rev["summary_truncated"], true);
        assert_eq!(rev["handoff_files"], json!(["notes/a.md"]));
        let status = e.http(a, &format!("/{reverse}"), None, 200).await;
        assert_eq!(status["summary"], long.as_str());
        assert_eq!(status["summary_truncated"], false);
        let acked = e
            .http(a, &format!("/{reverse}/ack"), Some(Value::Null), 200)
            .await;
        assert_eq!(acked["status"], "muse_acked");
        assert_eq!(acked["summary"], long.as_str());
        assert_eq!(acked["handoff_files"][0]["rel_path"], "notes/a.md");
    }

    #[tokio::test]
    async fn muse_returns_reverse_handoff_result_to_waiting_agent() {
        let e = CollaborationEnv::new();
        let a = &e.a.secret;
        let b = &e.b.secret;
        let handoff = e.handoff("result").await;
        let id = handoff["task_id"].as_str().unwrap();
        let path = format!("/{id}/muse-result");
        // 远程审批台据此提示用户提醒 Muse：签收前列出，签收后消失。
        let tasks = e.env.state.agent_tasks().unwrap();
        let notices = tasks.awaiting_muse_handoffs();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].task_id, id);
        assert_eq!(notices[0].token_id, e.a.token.id);
        assert!(
            notices[0]
                .short_code
                .as_deref()
                .is_some_and(|c| c.starts_with('#'))
        );
        assert_eq!(notices[0].title, "Private handoff");
        let pending = e.http(a, "?direction=agent_to_muse", None, 200).await;
        let hint = pending["tasks"][0]["respond_hint"].as_str().unwrap();
        assert!(hint.contains(&format!("POST /agent/v1/agent-tasks/{id}/muse-result")));
        assert!(hint.contains(&format!("POST /agent/v1/agent-tasks/{id}/ack")));
        // 签收后：状态终止但仍提示可交回结果，本机 Agent 的长轮询等待结果到达。
        let acked = e
            .http(a, &format!("/{id}/ack"), Some(json!({"note":"on it"})), 200)
            .await;
        assert_eq!(acked["status"], "muse_acked");
        assert!(acked.get("muse_result").is_none());
        assert!(tasks.awaiting_muse_handoffs().is_empty());
        let listed = e.http(a, "?direction=agent_to_muse", None, 200).await;
        assert_eq!(
            listed["tasks"][0]["available_actions"],
            json!(["submit_result"])
        );
        assert!(
            listed["tasks"][0]["respond_hint"]
                .as_str()
                .unwrap()
                .contains("muse-result")
        );
        e.http(b, &path, Some(json!({"summary":"x"})), 404).await;
        e.http(a, &path, Some(json!({"summary":"   "})), 400).await;
        e.http(a, &path, Some(json!({"summary":"x","extra":1})), 400)
            .await;
        // 结果到达前的即时轮询不向本机 Agent 返回写给 Muse 的 respond_hint。
        let early = e
            .rpc(
                "muselink_poll_reply",
                json!({"task_id":id,"since_event":acked["event_seq"],"wait_ms":0}),
                true,
            )
            .await;
        assert_eq!(early["status"], "muse_acked");
        assert!(early.get("respond_hint").is_none());
        let start = std::time::Instant::now();
        let (poll, submitted) = tokio::join!(
            e.rpc(
                "muselink_poll_reply",
                json!({"task_id":id,"since_event":acked["event_seq"],"wait_ms":5000}),
                true
            ),
            async {
                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                e.http(
                    a,
                    &path,
                    Some(json!({"summary":"  Done: see notes.md  ","outcome":"completed"})),
                    200,
                )
                .await
            }
        );
        assert!(start.elapsed().as_millis() >= 100 && start.elapsed().as_secs() < 4);
        assert_eq!(submitted["status"], "muse_acked");
        assert_eq!(submitted["muse_ack_note"], "on it");
        assert_eq!(submitted["muse_result"]["outcome"], "completed");
        assert_eq!(submitted["muse_result"]["summary"], "Done: see notes.md");
        assert_eq!(poll["muse_result"], submitted["muse_result"]);
        assert!(poll.get("respond_hint").is_none());
        // 远程审批台据此提示用户 Muse 已交回结果。
        let results = tasks.recent_muse_results();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].task_id, id);
        assert_eq!(results[0].token_id, e.a.token.id);
        assert!(
            results[0]
                .short_code
                .as_deref()
                .is_some_and(|c| c.starts_with('#'))
        );
        assert_eq!(results[0].title, "Private handoff");
        assert_eq!(
            serde_json::to_value(results[0].outcome).unwrap(),
            "completed"
        );
        assert_eq!(results[0].summary, "Done: see notes.md");
        assert!(!results[0].summary_truncated);
        // 同一结果重试幂等；不同内容拒绝覆盖。
        assert_eq!(
            e.http(a, &path, Some(json!({"summary":"Done: see notes.md"})), 200)
                .await,
            submitted
        );
        e.http(a, &path, Some(json!({"summary":"changed"})), 409)
            .await;
        let detail = e
            .rpc("muselink_get_task", json!({"task_id":id}), true)
            .await;
        assert_eq!(detail["muse_result"]["summary"], "Done: see notes.md");
        assert!(
            detail["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|ev| ev["kind"] == "muse_result_submitted")
        );
        // 结果到达后长轮询立即返回。
        let quick = std::time::Instant::now();
        e.rpc(
            "muselink_poll_reply",
            json!({"task_id":id,"since_event":submitted["event_seq"],"wait_ms":5000}),
            true,
        )
        .await;
        assert!(quick.elapsed().as_secs() < 2);
        let listed = e.http(a, "?direction=agent_to_muse", None, 200).await;
        assert_eq!(listed["tasks"][0]["available_actions"], json!([]));
        assert!(listed["tasks"][0].get("respond_hint").is_none());

        // 未签收时直接交回结果：一并签收。
        let direct = e.handoff("direct").await;
        let direct_id = direct["task_id"].as_str().unwrap();
        let failed = e
            .http(
                a,
                &format!("/{direct_id}/muse-result"),
                Some(json!({"summary":"Cannot reach the site","outcome":"failed"})),
                200,
            )
            .await;
        assert_eq!(failed["status"], "muse_acked");
        assert!(failed["muse_acked_at"].is_string());
        assert_eq!(failed["muse_result"]["outcome"], "failed");

        // Muse→Agent 任务不接受 Muse 结果。
        let forward = e.submit("forward", json!([])).await;
        e.http(
            a,
            &format!("/{}/muse-result", forward["task_id"].as_str().unwrap()),
            Some(json!({"summary":"x"})),
            409,
        )
        .await;
    }

    #[tokio::test]
    async fn approved_child_does_not_disclose_unapproved_upstream_id() {
        let e = CollaborationEnv::new();
        let rt = e.env.state.agent_tasks().unwrap();
        let a = &e.a.secret;
        rt.set_inbox_mode(crate::core::agent_tokens::AgentTaskInboxMode::StrictApproval);
        let parent = e.handoff("parent").await;
        let hidden = parent["task_id"].as_str().unwrap();
        let child = e
            .rpc(
                "muselink_handoff_to_muse",
                json!({
                    "worker_kind":"test","worker_id":"local","target_token_id":e.a.token.id,
                    "title":"Child","summary":"Public summary","depends_on":[hidden]
                }),
                true,
            )
            .await;
        let id = child["task_id"].as_str().unwrap();
        rt.decide_approval(id, true, "desktop", None).unwrap();
        let page = e.http(a, "/feed", None, 200).await;
        assert_eq!(page["items"][0]["status"], "waiting_dependencies");
        assert_eq!(page["items"][0]["depends_on"], json!([]));
        assert!(!page.to_string().contains(hidden));
        e.http(a,"",Some(json!({"title":"Probe","goal":"Test dependency filter","root":"work","cwd":"repo",
            "acceptance_criteria":["ok"],"out_of_scope":["none"],"idempotency_key":"probe","depends_on":[hidden]})),400).await;
        rt.decide_approval(hidden, false, "desktop", None).unwrap();
        let status = e.http(a, &format!("/{id}"), None, 200).await;
        assert_eq!(status["status"], "blocked_by_dependency");
        assert!(!status.to_string().contains(hidden));
        assert!(!e.http(a, "", None, 200).await.to_string().contains(hidden));
        e.http(a, &format!("/{hidden}/result"), None, 404).await;
    }

    #[tokio::test]
    async fn read_write_token_without_agent_tasks_scope_is_rejected_on_all_task_endpoints() {
        use crate::core::agent_tokens::{
            AgentTaskInboxMode, AgentTokenDraft, AgentTokenScopes, AgentTokenUpdate,
        };
        let e = CollaborationEnv::new();
        let access = e.env.state.access().unwrap().clone();
        let rt = e.env.state.agent_tasks().unwrap().clone();
        let a = &e.a.secret;

        // Issue a token that has full local read+write on `work`, but explicitly disables `agent_tasks`.
        let rw_no_collab = access
            .create_agent_token(
                AgentTokenDraft {
                    note: "RW without collab".into(),
                    scopes: AgentTokenScopes {
                        search: true,
                        read: true,
                        write: true,
                        exec: false,
                        agent_tasks: false,
                    },
                    ..Default::default()
                },
                false,
                |_| {},
            )
            .unwrap();
        let no_collab = &rw_no_collab.secret;

        // `/agent/v1/roots` capability declaration matches actual enforcement.
        let roots_resp = e
            .env
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/agent/v1/roots")
                    .header(header::AUTHORIZATION, format!("Bearer {no_collab}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(roots_resp.status(), StatusCode::OK);
        let roots_body: Value = serde_json::from_slice(
            &axum::body::to_bytes(roots_resp.into_body(), 1024 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(roots_body["agent_tasks"], false);

        // Reject submission in BOTH StrictApproval and NotifyDirect inbox modes.
        let submit_payload = |key: &str| {
            json!({
                "title": "Unauthorized dispatch",
                "goal": "Must be rejected with 403",
                "root": "work",
                "cwd": "repo",
                "acceptance_criteria": ["rejected"],
                "out_of_scope": ["none"],
                "idempotency_key": key
            })
        };
        for (mode, key) in [
            (AgentTaskInboxMode::StrictApproval, "no-collab-strict"),
            (AgentTaskInboxMode::NotifyDirect, "no-collab-direct"),
        ] {
            rt.set_inbox_mode(mode);
            e.http(no_collab, "", Some(submit_payload(key)), 403).await;
            assert!(
                rt.pending_approvals().is_empty(),
                "unauthorized submit must not create pending approvals in {mode:?}"
            );
            assert!(
                rt.list_space_tasks(None).is_empty(),
                "unauthorized submit must not create any task in {mode:?}"
            );
        }

        // Control check: legal token A can submit in StrictApproval mode -> 202.
        rt.set_inbox_mode(AgentTaskInboxMode::StrictApproval);
        let legal_submit = e
            .http(a, "", Some(submit_payload("legal-strict")), 202)
            .await;
        let legal_id = legal_submit["task_id"].as_str().unwrap().to_owned();
        assert_eq!(legal_submit["status"], "awaiting_approval");
        rt.decide_approval(&legal_id, true, "desktop", None)
            .unwrap();

        // Claim and submit result + handoff artifact on token A's task.
        e.rpc(
            "muselink_claim_task",
            json!({"task_id": legal_id, "worker_id": "w-scope", "worker_kind": "test"}),
            true,
        )
        .await;
        e.rpc(
            "muselink_submit_result",
            json!({
                "task_id": legal_id,
                "worker_id": "w-scope",
                "summary": "sensitive worker result",
                "artifacts": [{"rel_path": "notes.txt", "content": "secret handoff"}]
            }),
            true,
        )
        .await;

        // Also create an approved reverse handoff for token A to test `/ack`.
        rt.set_inbox_mode(AgentTaskInboxMode::NotifyDirect);
        let rev = e.handoff("rev-scope-check").await;
        let rev_id = rev["task_id"].as_str().unwrap().to_owned();

        // Revoke ONLY `agent_tasks` scope on token A while keeping read+write enabled.
        access
            .update_agent_token_and_reconcile(
                &e.a.token.id,
                AgentTokenUpdate {
                    note: "Muse A".into(),
                    enabled: true,
                    scopes: AgentTokenScopes {
                        search: true,
                        read: true,
                        write: true,
                        exec: false,
                        agent_tasks: false,
                    },
                    roots: None,
                    agent_task_inbox_mode: Default::default(),
                    ..Default::default()
                },
                false,
                || {},
            )
            .unwrap();

        // Every single collaboration endpoint must now reject token A with HTTP 403.
        e.http(a, "", None, 403).await;
        e.http(a, "/spaces", None, 403).await;
        e.http(a, "/feed", None, 403).await;
        e.http(a, "", Some(submit_payload("after-revoke")), 403)
            .await;
        e.http(a, &format!("/{legal_id}"), None, 403).await;
        e.http(a, &format!("/{legal_id}/result"), None, 403).await;
        e.http(a, &format!("/{legal_id}/handoff?path=notes.txt"), None, 403)
            .await;
        e.http(
            a,
            &format!("/{legal_id}/reply"),
            Some(json!({"action": "accept"})),
            403,
        )
        .await;
        e.http(
            a,
            &format!("/{legal_id}/cancel"),
            Some(json!({"reason": "nope"})),
            403,
        )
        .await;
        e.http(a, &format!("/{rev_id}/ack"), Some(Value::Null), 403)
            .await;
        e.http(
            a,
            &format!("/{rev_id}/muse-result"),
            Some(json!({"summary": "blocked"})),
            403,
        )
        .await;
    }

    #[tokio::test]
    async fn task_poll_rechecks_collaboration_scope_after_waiting() {
        use crate::core::agent_tokens::{AgentTokenScopes, AgentTokenUpdate};
        let e = CollaborationEnv::new();
        let access = e.env.state.access().unwrap().clone();
        let rt = e.env.state.agent_tasks().unwrap().clone();
        let a = e.a.secret.clone();
        let a_id = e.a.token.id.clone();

        let created = e.submit("poll-revoke", json!([])).await;
        let task_id = created["task_id"].as_str().unwrap().to_owned();
        let since_event = created["event_seq"].as_u64().unwrap();

        let entered = Arc::new(tokio::sync::Notify::new());
        let entered_hook = entered.clone();
        let expected_id = task_id.clone();
        rt.set_test_wait_entered_hook(Some(Arc::new(move |id| {
            if id == expected_id {
                entered_hook.notify_one();
            }
        })));

        let router = e.env.app.clone();
        let poll_uri =
            format!("/agent/v1/agent-tasks/{task_id}?wait_ms=5000&since_event={since_event}");
        let poll_token = a.clone();
        let poll_task = tokio::spawn(async move {
            let resp = router
                .oneshot(
                    Request::builder()
                        .uri(&poll_uri)
                        .header(header::AUTHORIZATION, format!("Bearer {poll_token}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = resp.status();
            let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
                .await
                .unwrap();
            (status, String::from_utf8_lossy(&bytes).into_owned())
        });

        // Wait deterministically until `wait_for_change` is blocked on the condvar.
        tokio::time::timeout(std::time::Duration::from_secs(3), entered.notified())
            .await
            .expect("long poll should enter wait state");
        rt.set_test_wait_entered_hook(None);

        // Revoke ONLY `agent_tasks` scope while keeping read+write enabled, and cancel the task
        // to wake the blocked poll immediately.
        let rt_for_revoke = rt.clone();
        let tid_for_revoke = a_id.clone();
        access
            .update_agent_token_and_reconcile(
                &a_id,
                AgentTokenUpdate {
                    note: "Muse A".into(),
                    enabled: true,
                    scopes: AgentTokenScopes {
                        search: true,
                        read: true,
                        write: true,
                        exec: false,
                        agent_tasks: false,
                    },
                    roots: None,
                    agent_task_inbox_mode: Default::default(),
                    ..Default::default()
                },
                false,
                move || {
                    let _ = rt_for_revoke
                        .revoke_token_tasks(&tid_for_revoke, "agent_tasks scope disabled");
                },
            )
            .unwrap();

        let (status, body) = tokio::time::timeout(std::time::Duration::from_secs(3), poll_task)
            .await
            .expect("poll should wake promptly on revocation")
            .unwrap();
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(
            !body.contains(&task_id) && !body.contains("poll-revoke"),
            "revoked poll response must not leak task content: {body}"
        );

        // Subsequent fresh request from the still-valid token without `agent_tasks` scope returns 403.
        e.http(&a, &format!("/{task_id}"), None, 403).await;
    }

    #[tokio::test]
    async fn phase1_assistant_directory_visibility_and_authority() {
        use crate::core::agent_tasks::model::SpacePolicy;
        use crate::core::agent_tokens::{AgentTokenDraft, AgentTokenScopes};
        let e = CollaborationEnv::new();
        let access = e.env.state.access().unwrap();
        let rt = e.env.state.agent_tasks().unwrap();
        let assistant = access
            .create_agent_token(
                AgentTokenDraft {
                    note: "read-only assistant".into(),
                    agent_task_role: AgentTaskRole::AssistantOnly,
                    scopes: AgentTokenScopes {
                        read: true,
                        write: false,
                        exec: false,
                        agent_tasks: true,
                        ..Default::default()
                    },
                    roots: Some(["work/repo".to_string()].into()),
                    ..Default::default()
                },
                false,
                |_| {},
            )
            .unwrap()
            .secret;
        let a = &assistant;
        std::fs::create_dir(e.env.root.join("repo-other")).unwrap();
        let mut outside = p2_target_request("p1-out", "codex");
        outside["cwd"] = json!("repo-other");
        outside["space"] = json!("Hidden space");
        let hidden = e.http(&e.a.secret, "", Some(outside), 202).await;
        let hidden_id = hidden["task_id"].as_str().unwrap();
        let handoff = e.handoff("p1-reverse").await;
        let reverse = handoff["task_id"].as_str().unwrap();
        e.http(&e.a.secret, &format!("/{reverse}"), None, 200).await;
        for id in [hidden_id, reverse] {
            for suffix in ["", "/result", "/handoff?path=report.md"] {
                e.http(a, &format!("/{id}{suffix}"), None, 404).await;
            }
            e.http(
                a,
                &format!("/{id}/reply"),
                Some(json!({"action": "advise", "message": "test"})),
                404,
            )
            .await;
            e.http(
                a,
                &format!("/{id}/reply"),
                Some(json!({"action": "comment", "message": "test"})),
                403,
            )
            .await;
        }
        let dependent = e.submit("p1-dep", json!([hidden_id])).await;
        let dep_id = dependent["task_id"].as_str().unwrap();
        let task = e.submit("p1-allowed", json!([])).await;
        let id = task["task_id"].as_str().unwrap();
        let space = task["space_id"].as_str().unwrap();
        rt.set_space_policy(
            space,
            Some(SpacePolicy {
                disable_auto_cli: Some(true),
                ..Default::default()
            }),
        )
        .unwrap();
        assert!(
            !rt.list_queued_auto_dispatch_candidates()
                .iter()
                .any(|t| t.task_id == id)
        );
        let spaces = e.http(a, "/spaces", None, 200).await;
        assert_eq!(spaces["spaces"].as_array().unwrap().len(), 1);
        assert_eq!(spaces["spaces"][0]["space_id"], space);
        assert_eq!(
            spaces["spaces"][0]["effective_policy"]["disable_auto_cli"],
            true
        );
        e.http(&e.b.secret, &format!("/{id}"), None, 404).await;
        for path in [
            String::new(),
            "/feed".into(),
            "/spaces".into(),
            format!("/{dep_id}"),
            format!("/{id}"),
            format!("/{id}?wait_ms=1&since_event=999"),
        ] {
            let view = e.http(a, &path, None, 200).await;
            let text = view.to_string();
            assert!(text.contains(space));
            if path.is_empty() || path == "/feed" {
                let items = if path.is_empty() {
                    &view["tasks"]
                } else {
                    &view["items"]
                };
                let task = items
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|t| t["task_id"] == id)
                    .unwrap();
                assert_eq!(task["available_actions"], json!(["advise"]));
                assert!(text.contains(id) && text.contains(dep_id));
            }
            for private in [
                hidden_id,
                reverse,
                "Hidden space",
                "Deliveries",
                "source_cwd",
                "effective_cwd",
                "handoff_dir",
                e.env.dir.file_name().unwrap().to_str().unwrap(),
            ] {
                assert!(!text.contains(private), "{path}: {text}");
            }
        }
        let resp = e
            .http(
                a,
                &format!("/{dep_id}/reply"),
                Some(json!({"action": "advise", "message": "review"})),
                200,
            )
            .await;
        assert_eq!(resp["depends_on"], json!([]));
        e.http(
            a,
            &format!("/{dep_id}/reply"),
            Some(json!({"action": "comment", "message": "review"})),
            403,
        )
        .await;
        e.http(
            &e.a.secret,
            &format!("/{hidden_id}/cancel"),
            Some(json!({})),
            200,
        )
        .await;
        let blocked = e.http(a, &format!("/{dep_id}"), None, 200).await;
        assert!(!blocked.to_string().contains(hidden_id));
        e.http(a, "/pending-results", None, 403).await;
        e.http(a, "", Some(p2_target_request("p1-reject", "codex")), 403)
            .await;
        for action in [
            "answer",
            "requeue",
            "accept",
            "approve_plan",
            "reject_plan",
            "request_revision",
            "evaluate_advice",
        ] {
            e.http(
                a,
                &format!("/{id}/reply"),
                Some(json!({"action":action,"message":"review"})),
                403,
            )
            .await;
        }
        for verb in ["result-ack", "cancel"] {
            e.http(a, &format!("/{id}/{verb}"), Some(json!({})), 403)
                .await;
        }
        let claim = e
            .rpc(
                "muselink_claim_task",
                json!({"task_id":id,"worker_kind":"codex","worker_id":"p1"}),
                true,
            )
            .await;
        std::fs::write(
            std::path::Path::new(claim["handoff_dir"].as_str().unwrap()).join("check.md"),
            "checked",
        )
        .unwrap();
        e.rpc(
            "muselink_submit_result",
            json!({"task_id":id,"worker_id":"p1","summary":"ok"}),
            true,
        )
        .await;
        let result = e.http(a, &format!("/{id}/result"), None, 200).await;
        assert_eq!(result["summary"], "ok");
        assert!(result.get("worker").is_none() && result.get("full_log_rel_path").is_none());
        assert_eq!(
            e.http(a, &format!("/{id}/handoff?path=check.md"), None, 200)
                .await["content"],
            "checked"
        );
    }

    #[tokio::test]
    async fn phase1_availability_codes_match_capabilities_and_submit() {
        use crate::core::agent_tokens::{AgentTokenDraft, AgentTokenScopes};
        let e = CollaborationEnv::new();
        let issue = |role, read| {
            e.env
                .state
                .access()
                .unwrap()
                .create_agent_token(
                    AgentTokenDraft {
                        note: "diagnostic".into(),
                        agent_task_role: role,
                        scopes: AgentTokenScopes {
                            read,
                            write: false,
                            exec: false,
                            search: true,
                            agent_tasks: true,
                        },
                        ..Default::default()
                    },
                    false,
                    |_| {},
                )
                .unwrap()
                .secret
        };
        let no_write = issue(AgentTaskRole::FullCollab, true);
        let no_read = issue(AgentTaskRole::AssistantOnly, false);
        for (secret, code, message) in [
            (
                &e.readonly.secret,
                "token_agent_tasks_scope_disabled",
                "token does not have agent_tasks permission enabled",
            ),
            (
                &no_write,
                "token_missing_writable_root",
                "token requires at least one non-network local directory with both read and write permissions to create or manage tasks",
            ),
            (
                &no_read,
                "token_missing_readable_root",
                "assistant_only token requires at least one readable non-network local directory",
            ),
            (
                &e.a.secret,
                "agent_tasks_disabled",
                "agent tasks are disabled",
            ),
        ] {
            if code == "agent_tasks_disabled" {
                e.env.state.agent_tasks().unwrap().set_enabled(false);
            }
            for (path, body) in [
                ("/capabilities", None),
                ("", Some(p2_target_request("p1-code", "codex"))),
            ] {
                assert_eq!(
                    e.http(secret, path, body, 403).await,
                    json!({"error":code,"message":message})
                );
            }
        }
    }

    #[tokio::test]
    async fn phase1_cloud_decisions_require_human_confirmation() {
        use crate::core::agent_tasks::{
            PlanSubmitInput, ResultSubmitInput, model::AgentTaskReplyAction::*,
        };
        use crate::core::agent_tokens::AgentTokenDraft;
        let e = CollaborationEnv::new();
        let rt = e.env.state.agent_tasks().unwrap();
        for (role, lock, key) in [
            (AgentTaskRole::DispatchOnly, true, "p1-dispatch"),
            (AgentTaskRole::FullCollab, true, "p1-lock"),
        ] {
            let secret = e
                .env
                .state
                .access()
                .unwrap()
                .create_agent_token(
                    AgentTokenDraft {
                        note: key.into(),
                        agent_task_role: role,
                        require_task_approval: lock,
                        ..Default::default()
                    },
                    false,
                    |_| {},
                )
                .unwrap()
                .secret;
            let mut body = p2_target_request(key, "codex");
            body["require_plan_review"] = json!(true);
            let task = e.http(&secret, "", Some(body), 202).await;
            let id = task["task_id"].as_str().unwrap();
            if lock {
                assert_eq!(task["status"], "awaiting_approval");
                rt.decide_approval(id, true, "desktop", None).unwrap();
            }
            e.rpc(
                "muselink_claim_task",
                json!({"task_id":id,"worker_kind":"codex","worker_id":"w-p1"}),
                true,
            )
            .await;
            for action in [
                "approve_plan",
                "reject_plan",
                "accept",
                "request_revision",
                "evaluate_advice",
            ] {
                let response = e
                    .http(
                        &secret,
                        &format!("/{id}/reply"),
                        Some(json!({"action":action,"message":"test"})),
                        403,
                    )
                    .await;
                assert!(response["error"].as_str().unwrap().contains(
                    if action == "evaluate_advice" {
                        "/approval"
                    } else {
                        "desktop or remote approval"
                    }
                ));
            }
            let human = |action| {
                rt.reply_task(
                    None,
                    "human",
                    id,
                    AgentTaskReplyRequest {
                        action,
                        message: Some("check".into()),
                        ..Default::default()
                    },
                )
                .unwrap()
            };
            for action in [RejectPlan, EvaluateAdvice, ApprovePlan] {
                rt.submit_plan(
                    id,
                    "w-p1",
                    PlanSubmitInput {
                        summary: "plan".into(),
                        files_to_touch: vec![],
                        risks: vec![],
                    },
                )
                .unwrap();
                human(action);
            }
            for action in [EvaluateAdvice, RequestRevision, Accept] {
                rt.submit_result(
                    id,
                    "w-p1",
                    ResultSubmitInput {
                        summary: "result".into(),
                        ..Default::default()
                    },
                )
                .unwrap();
                human(action);
            }
            assert_eq!(
                e.http(&secret, &format!("/{id}"), None, 200).await["status"],
                "completed"
            );
        }
        let normal = e.submit("p1-normal", json!([])).await;
        let id = normal["task_id"].as_str().unwrap();
        e.http(
            &e.a.secret,
            &format!("/{id}/reply"),
            Some(json!({"action":"evaluate_advice"})),
            403,
        )
        .await;
    }

    #[tokio::test]
    async fn tier3_m7_agent_task_roles_and_per_token_approval_lock() {
        use crate::core::agent_tasks::{
            PlanSubmitInput, ResultSubmitInput, model::AgentTaskReplyAction,
        };
        use crate::core::agent_tokens::{
            AgentTaskRole, AgentTokenDraft, AgentTokenRecord, AgentTokenScopes, AgentTokenUpdate,
        };
        let e = CollaborationEnv::new();
        let access = e.env.state.access().unwrap().clone();

        // 1. AssistantOnly token with ZERO file write permission (read-only) can observe & advise,
        //    but is hard-blocked (403) from dispatch, answer, approve_plan, accept, requeue, and cancel.
        let assistant_issued = access
            .create_agent_token(
                AgentTokenDraft {
                    note: "Project Assistant".into(),
                    scopes: AgentTokenScopes {
                        search: true,
                        read: true,
                        write: false,
                        exec: false,
                        agent_tasks: true,
                    },
                    agent_task_role: AgentTaskRole::AssistantOnly,
                    ..Default::default()
                },
                false,
                |_| {},
            )
            .unwrap();
        assert!(assistant_issued.token.effective_agent_tasks);
        assert!(!assistant_issued.token.effective_write);
        let assistant_secret = assistant_issued.secret;

        // /agent/v1/roots exposes agent_task_role = "assistant_only"
        let roots_resp = e
            .env
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/agent/v1/roots")
                    .header(header::AUTHORIZATION, format!("Bearer {assistant_secret}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(roots_resp.status(), StatusCode::OK);
        let roots_json: Value = serde_json::from_slice(
            &axum::body::to_bytes(roots_resp.into_body(), 1024 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(roots_json["agent_tasks"], true);
        assert_eq!(roots_json["agent_task_role"], "assistant_only");

        // AssistantOnly can read list/spaces/feed, but CANNOT dispatch (403).
        e.http(&assistant_secret, "/spaces", None, 200).await;
        e.http(&assistant_secret, "/feed?decisions_only=1", None, 200)
            .await;
        e.http(
            &assistant_secret,
            "",
            Some(json!({
                "title": "Blocked assistant dispatch",
                "goal": "Should fail with 403",
                "root": "work",
                "cwd": "repo",
                "acceptance_criteria": ["nope"],
                "out_of_scope": ["none"],
                "idempotency_key": "m7-assistant-blocked"
            })),
            403,
        )
        .await;

        // 2. DispatchOnly token with require_task_approval=true:
        //    - Forces AwaitingApproval even under global NotifyDirect!
        //    - After desktop approves & worker submits plan, DispatchOnly can advise/comment/answer/cancel,
        //      but approve_plan / reject_plan / accept / request_revision are 403 Forbidden!
        let dispatch_issued = access
            .create_agent_token(
                AgentTokenDraft {
                    note: "Controlled Dispatcher".into(),
                    scopes: AgentTokenScopes {
                        search: true,
                        read: true,
                        write: true,
                        exec: false,
                        agent_tasks: true,
                    },
                    agent_task_role: AgentTaskRole::DispatchOnly,
                    require_task_approval: true,
                    ..Default::default()
                },
                false,
                |_| {},
            )
            .unwrap();
        let dispatch_secret = dispatch_issued.secret;
        let created = e
            .http(
                &dispatch_secret,
                "",
                Some(json!({
                    "title": "DispatchOnly strict task",
                    "goal": "Verify decision lock",
                    "root": "work",
                    "cwd": "repo",
                    "acceptance_criteria": ["works"],
                    "out_of_scope": ["unrelated"],
                    "require_plan_review": true,
                    "workspace_mode": "inplace",
                    "idempotency_key": "m7-dispatch-strict"
                })),
                202,
            )
            .await;
        assert_eq!(created["status"], "awaiting_approval");
        let task_id = created["task_id"].as_str().unwrap().to_owned();

        // Desktop approves -> Queued -> Worker claims & submits plan -> AwaitingPlanReview.
        let rt = e.env.state.agent_tasks().unwrap();
        rt.decide_approval(&task_id, true, "desktop:local", None)
            .unwrap();
        e.rpc(
            "muselink_claim_task",
            json!({"task_id": &task_id, "worker_id": "w-m7-1", "worker_kind": "codex"}),
            true,
        )
        .await;
        rt.submit_plan(
            &task_id,
            "w-m7-1",
            PlanSubmitInput {
                summary: "Small safe plan".into(),
                files_to_touch: vec!["src/main.rs".into()],
                risks: vec![],
            },
        )
        .unwrap();

        // DispatchOnly CAN post advise (200), but CANNOT approve_plan or reject_plan (403).
        e.http(
            &dispatch_secret,
            &format!("/{task_id}/reply"),
            Some(json!({
                "action": "advise",
                "stance": "support",
                "message": "Looks aligned with guardrails"
            })),
            200,
        )
        .await;
        e.http(
            &dispatch_secret,
            &format!("/{task_id}/reply"),
            Some(json!({"action": "approve_plan"})),
            403,
        )
        .await;
        e.http(
            &dispatch_secret,
            &format!("/{task_id}/reply"),
            Some(json!({"action": "reject_plan", "message": "nope"})),
            403,
        )
        .await;

        // Desktop approves plan -> worker submits result -> DispatchOnly CANNOT accept or request_revision (403).
        rt.reply_task(
            None,
            "desktop:local",
            &task_id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::ApprovePlan,
                ..Default::default()
            },
        )
        .unwrap();
        rt.submit_result(
            &task_id,
            "w-m7-1",
            ResultSubmitInput {
                summary: "Implemented".into(),
                ..Default::default()
            },
        )
        .unwrap();
        e.http(
            &dispatch_secret,
            &format!("/{task_id}/reply"),
            Some(json!({"action": "accept"})),
            403,
        )
        .await;
        e.http(
            &dispatch_secret,
            &format!("/{task_id}/reply"),
            Some(json!({"action": "request_revision", "message": "fix"})),
            403,
        )
        .await;

        // 3. Downgrade existing token to AssistantOnly -> verify reply(advise) still succeeds (200)
        //    while reply(answer/requeue) and cancel return 403!
        access
            .update_agent_token_and_reconcile(
                &dispatch_issued.token.id,
                AgentTokenUpdate {
                    note: "Downgraded Assistant".into(),
                    enabled: true,
                    scopes: AgentTokenScopes {
                        search: true,
                        read: true,
                        write: false,
                        exec: false,
                        agent_tasks: true,
                    },
                    agent_task_role: AgentTaskRole::AssistantOnly,
                    require_task_approval: false,
                    ..Default::default()
                },
                false,
                || {},
            )
            .unwrap();
        e.http(
            &dispatch_secret,
            &format!("/{task_id}/reply"),
            Some(json!({"action": "advise", "stance": "caution", "message": "Check diff"})),
            200,
        )
        .await;
        e.http(
            &dispatch_secret,
            &format!("/{task_id}/reply"),
            Some(json!({"action": "requeue", "message": "switch"})),
            403,
        )
        .await;
        e.http(
            &dispatch_secret,
            &format!("/{task_id}/cancel"),
            Some(json!({"reason": "abort"})),
            403,
        )
        .await;

        // 4. Legacy AgentTokenRecord JSON without agent_task_role / require_task_approval deserializes to FullCollab + false.
        let legacy: AgentTokenRecord = serde_json::from_str(
            r#"{"id":"tok_leg","token_hash":"0000000000000000000000000000000000000000000000000000000000000000","token_hint":"mfa_***","enabled":true,"scopes":{"search":true,"read":true,"write":true,"exec":false,"agent_tasks":true},"created_at":"2026-01-01T00:00:00Z"}"#,
        )
        .unwrap();
        assert_eq!(legacy.agent_task_role, AgentTaskRole::FullCollab);
        assert!(!legacy.require_task_approval);
    }

    #[tokio::test]
    async fn approval_state_serializes_muse_handoff_notices_only_when_authenticated() {
        let e = CollaborationEnv::new();
        let (remote, err) = RemoteApprovalRuntime::open(
            &e.env.dir.join("remote-approval"),
            true,
            crate::core::remote_approval::RemoteApprovalMode::Both,
        );
        assert!(err.is_none());
        e.env.state.attach_remote_approval(remote.clone());
        let app = router(e.env.state.clone());

        let handoff = e.handoff("state-serialization").await;
        let task_id = handoff["task_id"].as_str().unwrap().to_owned();

        // Unauthenticated GET /approval/api/state must omit both notice lists.
        let unauth_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/approval/api/state")
                    .header("host", "127.0.0.1:18790")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth_resp.status(), StatusCode::OK);
        let unauth_json: Value = serde_json::from_slice(
            &axum::body::to_bytes(unauth_resp.into_body(), 1024 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(unauth_json["authenticated"], false);
        assert!(unauth_json.get("awaiting_muse_handoffs").is_none());
        assert!(unauth_json.get("recent_muse_results").is_none());

        // Pair a remote device and obtain its session cookie.
        let issued = remote.create_pairing_code("Test Phone").unwrap();
        let pair_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/approval/api/pair")
                    .header("host", "127.0.0.1:18790")
                    .header("origin", "http://127.0.0.1:18790")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"code": issued.code, "label": "Test Phone"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(pair_resp.status(), StatusCode::OK);
        let cookie_header = pair_resp
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();

        // Authenticated GET /approval/api/state exposes awaiting_muse_handoffs with token_id & short_code.
        let authed_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/approval/api/state")
                    .header("host", "127.0.0.1:18790")
                    .header(header::COOKIE, &cookie_header)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(authed_resp.status(), StatusCode::OK);
        let authed_json: Value = serde_json::from_slice(
            &axum::body::to_bytes(authed_resp.into_body(), 1024 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(authed_json["authenticated"], true);
        let awaiting = authed_json["awaiting_muse_handoffs"].as_array().unwrap();
        assert_eq!(awaiting.len(), 1);
        assert_eq!(awaiting[0]["task_id"], task_id);
        assert_eq!(awaiting[0]["token_id"], e.a.token.id);
        assert!(
            awaiting[0]["short_code"]
                .as_str()
                .is_some_and(|c| c.starts_with('#'))
        );
        assert!(
            authed_json["recent_muse_results"]
                .as_array()
                .unwrap()
                .is_empty()
        );

        // Once Muse returns a result, it leaves awaiting_muse_handoffs and appears in recent_muse_results.
        e.http(
            &e.a.secret,
            &format!("/{task_id}/muse-result"),
            Some(json!({"summary": "All done", "outcome": "completed"})),
            200,
        )
        .await;
        let after_resp = app
            .oneshot(
                Request::builder()
                    .uri("/approval/api/state")
                    .header("host", "127.0.0.1:18790")
                    .header(header::COOKIE, &cookie_header)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(after_resp.status(), StatusCode::OK);
        let after_json: Value = serde_json::from_slice(
            &axum::body::to_bytes(after_resp.into_body(), 1024 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(
            after_json["awaiting_muse_handoffs"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let recent = after_json["recent_muse_results"].as_array().unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0]["task_id"], task_id);
        assert_eq!(recent[0]["token_id"], e.a.token.id);
        assert!(
            recent[0]["short_code"]
                .as_str()
                .is_some_and(|c| c.starts_with('#'))
        );
        assert_eq!(recent[0]["outcome"], "completed");
        assert_eq!(recent[0]["summary"], "All done");
        assert_eq!(recent[0]["summary_truncated"], false);
    }

    #[tokio::test]
    async fn agent_file_access_denied_records_internal_diagnostic_without_exposing_to_agent_logs() {
        use super::super::access::{AccessPolicy, GrantScope, ScopeMode};
        use super::super::access_runtime::AccessRuntime;
        use super::super::agent_tokens::{AgentTokenDraft, AgentTokenScopes};
        use super::super::audit::Audit;
        use crate::profile::{ProfileKind, RuntimeProfile};

        let e = setup(false, default_opts());
        let home = std::env::temp_dir().join(format!("muse-403-diag-{}", token::generate()));
        let work = home.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("hello.txt"), "hi").unwrap();

        let profile = RuntimeProfile {
            kind: ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        };
        let (access, err) = AccessRuntime::open(&profile);
        assert!(err.is_none());
        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [("work".into(), work)].into(),
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..Default::default()
        };
        access.validate(&policy).unwrap();
        access.save(policy, false).unwrap();
        e.state.attach_access(access.clone());

        let runtime_logs = Arc::new(Audit::runtime(home.join("server.log")));
        e.state.attach_runtime_logs(runtime_logs.clone());

        let tok_read_logs = access
            .create_agent_token(
                AgentTokenDraft {
                    note: "reader".into(),
                    scopes: AgentTokenScopes {
                        search: true,
                        read: true,
                        write: false,
                        exec: false,
                        agent_tasks: false,
                    },
                    agent_task_inbox_mode: Default::default(),
                    agent_task_role: Default::default(),
                    require_task_approval: false,
                    roots: None,
                },
                false,
                |s| {
                    e.state.audit().protect_secret(s);
                    runtime_logs.protect_secret(s);
                },
            )
            .unwrap();
        let tok_no_read = access
            .create_agent_token(
                AgentTokenDraft {
                    note: "no-read".into(),
                    scopes: AgentTokenScopes {
                        search: true,
                        read: false,
                        write: true,
                        exec: false,
                        agent_tasks: false,
                    },
                    agent_task_inbox_mode: Default::default(),
                    agent_task_role: Default::default(),
                    require_task_approval: false,
                    roots: None,
                },
                false,
                |s| {
                    e.state.audit().protect_secret(s);
                    runtime_logs.protect_secret(s);
                },
            )
            .unwrap();

        // 1. GET /agent/v1/list with missing query string -> 403 + internal diagnostic with has_query=false & unknown_root
        let (code, body, _) = call(
            &e.app,
            "GET",
            "/agent/v1/list",
            Some(&tok_read_logs.secret),
            "",
        )
        .await;
        assert_eq!(code, 403);
        assert_eq!(body, json!({"error": "file access denied"}));

        // 2. GET /agent/v1/read with unknown root -> 403 + internal diagnostic with has_query=true & received root/path
        let (code, body, _) = call(
            &e.app,
            "GET",
            "/agent/v1/read?root=missing&path=sub/file.md",
            Some(&tok_read_logs.secret),
            "",
        )
        .await;
        assert_eq!(code, 403);
        assert_eq!(body, json!({"error": "file access denied"}));

        // 3. GET /agent/v1/read with token lacking read scope -> 403 + internal diagnostic with not_authorized
        let (code, body, _) = call(
            &e.app,
            "GET",
            "/agent/v1/read?root=work&path=hello.txt",
            Some(&tok_no_read.secret),
            "",
        )
        .await;
        assert_eq!(code, 403);
        assert_eq!(body, json!({"error": "file access denied"}));

        // Verify PC-local internal runtime logs captured all 3 reasons and received parameters.
        let batch = runtime_logs.recent(None, 20);
        let messages: Vec<String> = batch
            .entries
            .iter()
            .filter_map(|rec| {
                let v: Value = serde_json::from_str(&rec.text).ok()?;
                if v.get("category").and_then(Value::as_str) == Some("internal")
                    && v.get("level").and_then(Value::as_str) == Some("warning")
                {
                    v.get("message").and_then(Value::as_str).map(str::to_owned)
                } else {
                    None
                }
            })
            .collect();
        assert!(
            messages.iter().any(|m| {
                m.contains("endpoint=/agent/v1/list")
                    && m.contains("op=read")
                    && m.contains("reason=unknown_root")
                    && m.contains("has_query=false")
                    && m.contains(&format!("token={}", tok_read_logs.token.id))
                    && m.contains("root=\"\"")
            }),
            "missing empty-query diagnostic in internal logs: {messages:?}"
        );
        assert!(
            messages.iter().any(|m| {
                m.contains("endpoint=/agent/v1/read")
                    && m.contains("reason=unknown_root")
                    && m.contains("has_query=true")
                    && m.contains("root=\"missing\"")
                    && m.contains("path=\"sub/file.md\"")
            }),
            "missing unknown-root diagnostic in internal logs: {messages:?}"
        );
        assert!(
            messages.iter().any(|m| {
                m.contains("endpoint=/agent/v1/read")
                    && m.contains("reason=not_authorized")
                    && m.contains(&format!("token={}", tok_no_read.token.id))
                    && m.contains("root=\"work\"")
                    && m.contains("path=\"hello.txt\"")
            }),
            "missing not-authorized diagnostic in internal logs: {messages:?}"
        );

        // Verify /agent/v1/logs NEVER leaks Internal runtime diagnostics to remote agents.
        let (code, agent_logs_body, _) = call(
            &e.app,
            "GET",
            "/agent/v1/logs?kind=all&limit=50",
            Some(&tok_read_logs.secret),
            "",
        )
        .await;
        assert_eq!(code, 200);
        let serialized = agent_logs_body.to_string();
        assert!(!serialized.contains("unknown_root"));
        assert!(!serialized.contains("not_authorized"));
        assert!(!serialized.contains("has_query="));

        let _ = std::fs::remove_dir_all(home);
    }

    #[tokio::test]
    async fn agent_task_result_strips_self_reported_model_and_effort_from_remote_api() {
        let e = CollaborationEnv::new();
        let a = &e.a.secret;
        let b = &e.b.secret;
        let task = e.submit("privacy-usage", json!([])).await;
        let id = task["task_id"].as_str().unwrap();

        e.rpc(
            "muselink_claim_task",
            json!({"task_id": id, "worker_id": "w-priv", "worker_kind": "codex"}),
            true,
        )
        .await;

        let submit_resp = e
            .rpc(
                "muselink_submit_result",
                json!({
                    "task_id": id,
                    "worker_id": "w-priv",
                    "summary": "completed cleanly",
                    "self_reported_usage": {
                        "model": "qa-self-v1",
                        "model_id": "qa-self-id",
                        "effort": "xhigh",
                        "nested": { "model": "nested-secret", "tokens": 9 },
                        "tokens": 7,
                        "duration_ms": 1234
                    }
                }),
                true,
            )
            .await;
        let submit_text = submit_resp.to_string();
        assert!(!submit_text.contains("qa-self-v1"), "{submit_text}");
        assert!(!submit_text.contains("qa-self-id"), "{submit_text}");
        assert!(!submit_text.contains("xhigh"), "{submit_text}");
        assert!(!submit_text.contains("nested-secret"), "{submit_text}");

        // Local desktop ledger still retains the MCP self-reported model.
        let tasks = e.env.state.agent_tasks().unwrap();
        assert_eq!(tasks.mcp_reported_model(id).as_deref(), Some("qa-self-v1"));

        // Remote endpoints for owner A must strip model/effort while keeping numeric counters.
        let result = e.http(a, &format!("/{id}/result"), None, 200).await;
        let result_text = result.to_string();
        assert!(!result_text.contains("qa-self-v1"), "{result_text}");
        assert!(!result_text.contains("qa-self-id"), "{result_text}");
        assert!(!result_text.contains("xhigh"), "{result_text}");
        assert!(!result_text.contains("nested-secret"), "{result_text}");
        assert_eq!(result["self_reported_usage"]["tokens"], 7);
        assert_eq!(result["self_reported_usage"]["duration_ms"], 1234);

        let status = e.http(a, &format!("/{id}"), None, 200).await;
        assert!(!status.to_string().contains("qa-self-v1"));
        let list = e.http(a, "", None, 200).await;
        assert!(!list.to_string().contains("qa-self-v1"));
        let feed = e.http(a, "/feed?since_seq=0", None, 200).await;
        assert!(!feed.to_string().contains("qa-self-v1"));

        // Non-owner B must still get 404.
        let _ = e.http(b, &format!("/{id}/result"), None, 404).await;
    }

    #[tokio::test]
    async fn issue80_agent_task_create_and_reply_400_returns_sanitized_field_errors() {
        use crate::core::agent_tokens::{AgentTokenDraft, AgentTokenScopes};
        let e = CollaborationEnv::new();
        let a = &e.a.secret;
        let task = e.submit("issue80-valid", json!([])).await;
        let id = task["task_id"].as_str().unwrap();

        // 1. Empty JSON object on create lists all required missing fields.
        let empty_create = e.http(a, "", Some(json!({})), 400).await;
        assert_eq!(empty_create["error"], "invalid agent task request");
        assert!(empty_create["hint"].is_string());
        let create_errors = empty_create["field_errors"].as_array().unwrap();
        let missing_fields: Vec<&str> = create_errors
            .iter()
            .filter(|item| item["code"] == "missing_field")
            .map(|item| item["field"].as_str().unwrap())
            .collect();
        assert_eq!(
            missing_fields,
            vec![
                "title",
                "goal",
                "root",
                "acceptance_criteria",
                "out_of_scope",
                "idempotency_key",
            ]
        );

        // 2. Create with wrong types, invalid enum, duplicate alias, and sensitive/token-shaped unknown keys.
        let fake_agent_token = format!("mfa_{}", "A".repeat(43));
        let fake_session_token = format!("mas_{}", "B".repeat(43));
        let fake_bare_token = "C".repeat(43);
        let overlong_ascii_key = "k".repeat(MAX_REPORTED_FIELD_NAME_LEN + 1);
        let mut bad_create_map = Map::new();
        bad_create_map.insert("title".into(), json!(123));
        bad_create_map.insert("goal".into(), json!("secret-goal-value-never-echoed"));
        bad_create_map.insert("root".into(), json!("work"));
        bad_create_map.insert("cwd".into(), Value::Null);
        bad_create_map.insert("acceptance_criteria".into(), json!(["ok", 42]));
        bad_create_map.insert("out_of_scope".into(), json!("not-an-array"));
        bad_create_map.insert("idempotency_key".into(), json!("k1"));
        bad_create_map.insert("target_worker".into(), Value::Null);
        bad_create_map.insert("target_agent".into(), Value::Null);
        bad_create_map.insert("require_plan_review".into(), json!("yes"));
        bad_create_map.insert("workspace_mode".into(), json!("secret-workspace-mode"));
        bad_create_map.insert("timeout_sec".into(), json!(1.5));
        bad_create_map.insert("max_revisions".into(), json!(5_000_000_000u64));
        bad_create_map.insert("extra_field".into(), json!("secret-val"));
        bad_create_map.insert(
            "C:\\Users\\Alice\\.ssh\\id_rsa".into(),
            json!("private-key"),
        );
        bad_create_map.insert("/etc/passwd".into(), json!(1));
        bad_create_map.insert(fake_agent_token.clone(), json!(1));
        bad_create_map.insert(fake_session_token.clone(), json!(1));
        bad_create_map.insert(fake_bare_token.clone(), json!(1));
        bad_create_map.insert("mfa_short".into(), json!(1));
        bad_create_map.insert(overlong_ascii_key.clone(), json!(1));

        let bad_create = e
            .http(a, "", Some(Value::Object(bad_create_map)), 400)
            .await;
        assert_eq!(bad_create["error"], "invalid agent task request");
        let bad_create_text = bad_create.to_string();
        for leaked in [
            "secret-goal-value-never-echoed",
            "secret-workspace-mode",
            "secret-val",
            "Alice",
            "id_rsa",
            "private-key",
            "/etc/passwd",
            fake_agent_token.as_str(),
            fake_session_token.as_str(),
            fake_bare_token.as_str(),
            "mfa_short",
            overlong_ascii_key.as_str(),
        ] {
            assert!(
                !bad_create_text.contains(leaked),
                "400 response leaked raw input {leaked:?}: {bad_create_text}"
            );
        }
        let items = bad_create["field_errors"].as_array().unwrap();
        let has = |field: &str, code: &str| {
            items
                .iter()
                .any(|item| item["field"] == field && item["code"] == code)
        };
        assert!(has("title", "invalid_type"), "{bad_create}");
        assert!(has("cwd", "invalid_type"), "{bad_create}");
        assert!(
            has("acceptance_criteria[1]", "invalid_type"),
            "{bad_create}"
        );
        assert!(has("out_of_scope", "invalid_type"), "{bad_create}");
        assert!(has("target_agent", "duplicate_field"), "{bad_create}");
        assert!(has("require_plan_review", "invalid_type"), "{bad_create}");
        assert!(has("workspace_mode", "invalid_value"), "{bad_create}");
        assert!(has("timeout_sec", "invalid_type"), "{bad_create}");
        assert!(has("max_revisions", "invalid_type"), "{bad_create}");
        assert!(has("extra_field", "unknown_field"), "{bad_create}");
        let redacted_count = items
            .iter()
            .filter(|item| item["field"] == "<redacted>" && item["code"] == "unknown_field")
            .count();
        assert_eq!(redacted_count, 1, "{bad_create}");

        // 3. Empty JSON object on reply reports missing action and lists allowed actions.
        let empty_reply = e
            .http(a, &format!("/{id}/reply"), Some(json!({})), 400)
            .await;
        assert_eq!(empty_reply["error"], "invalid agent task reply");
        assert_eq!(empty_reply["field_errors"][0]["field"], "action");
        assert_eq!(empty_reply["field_errors"][0]["code"], "missing_field");
        let empty_reply_msg = empty_reply["field_errors"][0]["message"].as_str().unwrap();
        assert!(empty_reply_msg.contains("request_revision"));
        assert!(empty_reply_msg.contains("advise"));

        // 4. Reply with unknown `body` field (exact issue #80 failure) names `body` and allowed fields.
        let body_reply = e
            .http(
                a,
                &format!("/{id}/reply"),
                Some(json!({"action": "answer", "body": "secret-reply-text"})),
                400,
            )
            .await;
        assert_eq!(body_reply["error"], "invalid agent task reply");
        assert!(!body_reply.to_string().contains("secret-reply-text"));
        assert_eq!(body_reply["field_errors"][0]["field"], "body");
        assert_eq!(body_reply["field_errors"][0]["code"], "unknown_field");
        let msg = body_reply["field_errors"][0]["message"].as_str().unwrap();
        assert!(
            msg.contains("action")
                && msg.contains("message")
                && msg.contains("failed_criteria")
                && msg.contains("stance")
        );

        // 5. Reply with invalid action, wrong message/stance/selected_option_index/referenced_guardrails, and non-object body.
        let bad_reply = e
            .http(
                a,
                &format!("/{id}/reply"),
                Some(json!({
                    "action": "secret-unknown-action",
                    "message": 42,
                    "failed_criteria": null,
                    "selected_option_index": -1,
                    "stance": "secret-stance",
                    "referenced_guardrails": ["ok", 7]
                })),
                400,
            )
            .await;
        assert!(!bad_reply.to_string().contains("secret-unknown-action"));
        assert!(!bad_reply.to_string().contains("secret-stance"));
        let r_items = bad_reply["field_errors"].as_array().unwrap();
        assert!(
            r_items
                .iter()
                .any(|i| i["field"] == "action" && i["code"] == "invalid_value")
        );
        assert!(
            r_items
                .iter()
                .any(|i| i["field"] == "message" && i["code"] == "invalid_type")
        );
        assert!(
            r_items
                .iter()
                .any(|i| i["field"] == "failed_criteria" && i["code"] == "invalid_type")
        );
        assert!(
            r_items
                .iter()
                .any(|i| i["field"] == "selected_option_index" && i["code"] == "invalid_type")
        );
        assert!(
            r_items
                .iter()
                .any(|i| i["field"] == "stance" && i["code"] == "invalid_value")
        );
        assert!(
            r_items
                .iter()
                .any(|i| i["field"] == "referenced_guardrails[1]" && i["code"] == "invalid_type")
        );

        let non_object = e
            .http(a, "", Some(json!(["not", "an", "object"])), 400)
            .await;
        assert_eq!(non_object["field_errors"][0]["field"], "$");
        assert_eq!(non_object["field_errors"][0]["code"], "invalid_type");

        let non_object_reply = e
            .http(
                a,
                &format!("/{id}/reply"),
                Some(json!("not-an-object")),
                400,
            )
            .await;
        assert_eq!(non_object_reply["field_errors"][0]["field"], "$");
        assert_eq!(non_object_reply["field_errors"][0]["code"], "invalid_type");

        let bad_criteria_elem = e
            .http(
                a,
                &format!("/{id}/reply"),
                Some(json!({"action": "request_revision", "failed_criteria": ["ok", 42]})),
                400,
            )
            .await;
        assert_eq!(
            bad_criteria_elem["field_errors"][0]["field"],
            "failed_criteria[1]"
        );
        assert_eq!(bad_criteria_elem["field_errors"][0]["code"], "invalid_type");

        // 6. Field errors are bounded even with many unknown keys.
        let mut many_unknown = Map::new();
        for i in 0..30 {
            many_unknown.insert(format!("extra_{i:02}"), json!(i));
        }
        let bounded = e
            .http(
                a,
                &format!("/{id}/reply"),
                Some(Value::Object(many_unknown)),
                400,
            )
            .await;
        assert_eq!(
            bounded["field_errors"].as_array().unwrap().len(),
            MAX_FIELD_ERRORS
        );

        // Audit records only keep generic error strings and never persist raw payload values or field_errors.
        let audit_entries = e.env.state.audit().recent(None, 50);
        let audit_dump = serde_json::to_string(&audit_entries).unwrap();
        assert!(audit_dump.contains("invalid agent task request"));
        assert!(audit_dump.contains("invalid agent task reply"));
        for leaked in [
            "secret-goal-value-never-echoed",
            "secret-reply-text",
            "secret-unknown-action",
            "secret-stance",
            "field_errors",
            fake_agent_token.as_str(),
        ] {
            assert!(
                !audit_dump.contains(leaked),
                "audit log leaked {leaked:?}: {audit_dump}"
            );
        }

        // 7. Tokens without agent_tasks scope or assistant_only tokens get 403 without schema field_errors.
        let access = e.env.state.access().unwrap().clone();
        let no_collab = access
            .create_agent_token(
                AgentTokenDraft {
                    note: "No collab".into(),
                    scopes: AgentTokenScopes {
                        search: true,
                        read: true,
                        write: true,
                        exec: false,
                        agent_tasks: false,
                    },
                    ..Default::default()
                },
                false,
                |_| {},
            )
            .unwrap();
        let denied_create = e.http(&no_collab.secret, "", Some(json!({})), 403).await;
        assert_eq!(denied_create["error"], "token_agent_tasks_scope_disabled");
        assert!(denied_create.get("field_errors").is_none());
        let denied_reply = e
            .http(
                &no_collab.secret,
                &format!("/{id}/reply"),
                Some(json!({})),
                403,
            )
            .await;
        assert_eq!(denied_reply["error"], "token_agent_tasks_scope_disabled");
        assert!(denied_reply.get("field_errors").is_none());

        let assistant_only = access
            .create_agent_token(
                AgentTokenDraft {
                    note: "Assistant".into(),
                    scopes: AgentTokenScopes {
                        search: true,
                        read: true,
                        write: false,
                        exec: false,
                        agent_tasks: true,
                    },
                    agent_task_role: AgentTaskRole::AssistantOnly,
                    ..Default::default()
                },
                false,
                |_| {},
            )
            .unwrap();
        let denied_assistant = e
            .http(&assistant_only.secret, "", Some(json!({})), 403)
            .await;
        assert!(denied_assistant.get("field_errors").is_none());
    }

    #[test]
    fn agent_task_validation_schema_stays_in_sync_with_request_types() {
        use crate::core::agent_tasks::model::{AdviceStance, AgentTaskReplyAction, WorkspaceMode};

        // Compile-time guard: adding a field to either request struct will fail this test
        // until the field list and diagnostics in api.rs are updated to match.
        let _guard_submit = |req: AgentTaskSubmitRequest| {
            let AgentTaskSubmitRequest {
                target_worker: _,
                title: _,
                goal: _,
                root: _,
                cwd: _,
                acceptance_criteria: _,
                out_of_scope: _,
                scope_paths: _,
                context_refs: _,
                instructions: _,
                require_plan_review: _,
                workspace_mode: _,
                space: _,
                parent_task_id: _,
                depends_on: _,
                timeout_sec: _,
                max_revisions: _,
                idempotency_key: _,
            } = req;
        };
        let _guard_reply = |req: AgentTaskReplyRequest| {
            let AgentTaskReplyRequest {
                action: _,
                message: _,
                failed_criteria: _,
                selected_option_index: _,
                stance: _,
                referenced_guardrails: _,
                suggested_options: _,
                expected_review_seq: _,
            } = req;
        };
        for mode in [
            WorkspaceMode::Inplace,
            WorkspaceMode::ManagedWorktree,
            WorkspaceMode::ExternalWorktree,
        ] {
            let label = match mode {
                WorkspaceMode::Inplace => "inplace",
                WorkspaceMode::ManagedWorktree => "managed_worktree",
                WorkspaceMode::ExternalWorktree => "external_worktree",
            };
            assert!(WORKSPACE_MODE_VALUES.split(", ").any(|v| v == label));
        }
        for stance in [
            AdviceStance::Support,
            AdviceStance::Caution,
            AdviceStance::Concern,
        ] {
            let label = match stance {
                AdviceStance::Support => "support",
                AdviceStance::Caution => "caution",
                AdviceStance::Concern => "concern",
            };
            assert!(ADVICE_STANCE_VALUES.split(", ").any(|v| v == label));
        }
        for action in [
            AgentTaskReplyAction::Requeue,
            AgentTaskReplyAction::Comment,
            AgentTaskReplyAction::Advise,
            AgentTaskReplyAction::EvaluateAdvice,
            AgentTaskReplyAction::Answer,
            AgentTaskReplyAction::ApprovePlan,
            AgentTaskReplyAction::RejectPlan,
            AgentTaskReplyAction::Accept,
            AgentTaskReplyAction::RequestRevision,
        ] {
            match action {
                AgentTaskReplyAction::EvaluateAdvice => {
                    // Desktop/remote human-only; intentionally excluded from cloud REPLY_ACTION_VALUES.
                    assert!(
                        !REPLY_ACTION_VALUES
                            .split(", ")
                            .any(|v| v == "evaluate_advice")
                    );
                }
                other => {
                    let label = match other {
                        AgentTaskReplyAction::Requeue => "requeue",
                        AgentTaskReplyAction::Comment => "comment",
                        AgentTaskReplyAction::Advise => "advise",
                        AgentTaskReplyAction::EvaluateAdvice => unreachable!(),
                        AgentTaskReplyAction::Answer => "answer",
                        AgentTaskReplyAction::ApprovePlan => "approve_plan",
                        AgentTaskReplyAction::RejectPlan => "reject_plan",
                        AgentTaskReplyAction::Accept => "accept",
                        AgentTaskReplyAction::RequestRevision => "request_revision",
                    };
                    assert!(REPLY_ACTION_VALUES.split(", ").any(|v| v == label));
                }
            }
        }
        // Exhaustive known-field count check (18 submit fields + 1 target_agent alias = 19; 8 reply fields).
        assert_eq!(AGENT_TASK_SUBMIT_KNOWN_FIELDS.len(), 19);
        assert_eq!(AGENT_TASK_REPLY_KNOWN_FIELDS.len(), 8);
        let unknown_diag =
            diagnose_agent_task_reply_error(&json!({"action": "comment", "bogus": 1}));
        let allowed_msg = &unknown_diag[0].message;
        for field in AGENT_TASK_REPLY_KNOWN_FIELDS {
            assert!(
                allowed_msg.contains(field),
                "reply unknown_field hint missing {field}: {allowed_msg}"
            );
        }
    }

    #[tokio::test]
    async fn wait_exec_job_view_checks_auth_before_terminal_fast_return() {
        let e = CollaborationEnv::new();
        let access = e.env.state.access().unwrap().clone();
        let exec = Arc::new(ExecRuntime::new(&e.env.dir, true, access.clone()));
        let token_id = e.a.token.id.clone();
        let secret = e.a.secret.clone();
        access
            .revoke_agent_token_and_reconcile(&token_id, || {})
            .unwrap();

        let req = Request::builder()
            .method("POST")
            .uri("/agent/v1/exec")
            .header(header::AUTHORIZATION, format!("Bearer {secret}"))
            .body(Body::empty())
            .unwrap();
        let (parts, _) = req.into_parts();
        let (_, rx) = tokio::sync::watch::channel(0u64);
        let terminal_view = crate::core::exec_runtime::ExecJobView {
            job_id: "job_revoked".into(),
            status: ExecJobStatus::Denied,
            sandboxed: true,
            tier: crate::core::exec_policy::RiskTier::Session,
            exit_code: None,
            stdout: String::new(),
            stderr: String::new(),
            truncated: false,
            duration_ms: None,
            error: Some("token disabled".into()),
            sandbox_hint: None,
            retry_after_ms: None,
            poll_url: None,
            next_action: None,
            approval: None,
        };
        let agent_state = e.env.state.as_agent();
        let res = wait_exec_job_view(
            &agent_state,
            &parts,
            &exec,
            &token_id,
            "job_revoked",
            terminal_view,
            rx,
            None,
            20_000,
        )
        .await;
        match res {
            Err(resp) => assert_eq!(resp.status(), StatusCode::UNAUTHORIZED),
            Ok(view) => panic!("expected 401 when token revoked before wait, got {view:?}"),
        }
    }

    #[tokio::test]
    async fn v080_audit_01_assistant_only_and_dispatch_only_invariants_enforced() {
        use crate::core::agent_tokens::{
            AgentTaskRole, AgentTokenDraft, AgentTokenScopes, AgentTokenUpdate,
        };
        let e = CollaborationEnv::new();
        let access = e.env.state.access().unwrap().clone();

        // AssistantOnly with write=true or exec=true must be rejected on create.
        for (write, exec) in [(true, false), (false, true), (true, true)] {
            let err = access
                .create_agent_token(
                    AgentTokenDraft {
                        note: "bad-assistant".into(),
                        scopes: AgentTokenScopes {
                            search: true,
                            read: true,
                            write,
                            exec,
                            agent_tasks: true,
                        },
                        agent_task_role: AgentTaskRole::AssistantOnly,
                        ..Default::default()
                    },
                    false,
                    |_| {},
                )
                .unwrap_err();
            assert!(!err.is_empty());
        }

        // DispatchOnly with require_task_approval=false must be rejected on create.
        assert!(
            access
                .create_agent_token(
                    AgentTokenDraft {
                        note: "bad-dispatch".into(),
                        scopes: AgentTokenScopes {
                            search: true,
                            read: true,
                            write: true,
                            exec: false,
                            agent_tasks: true,
                        },
                        agent_task_role: AgentTaskRole::DispatchOnly,
                        require_task_approval: false,
                        ..Default::default()
                    },
                    false,
                    |_| {},
                )
                .is_err()
        );

        // Valid AssistantOnly cannot be updated to enable write or exec.
        let ok_assistant = access
            .create_agent_token(
                AgentTokenDraft {
                    note: "good-assistant".into(),
                    scopes: AgentTokenScopes {
                        search: true,
                        read: true,
                        write: false,
                        exec: false,
                        agent_tasks: true,
                    },
                    agent_task_role: AgentTaskRole::AssistantOnly,
                    ..Default::default()
                },
                false,
                |_| {},
            )
            .unwrap();
        assert!(
            access
                .update_agent_token_and_reconcile(
                    &ok_assistant.token.id,
                    AgentTokenUpdate {
                        note: "good-assistant".into(),
                        enabled: true,
                        scopes: AgentTokenScopes {
                            search: true,
                            read: true,
                            write: true,
                            exec: false,
                            agent_tasks: true,
                        },
                        agent_task_role: AgentTaskRole::AssistantOnly,
                        ..Default::default()
                    },
                    false,
                    || {},
                )
                .is_err()
        );

        // Valid FullCollab cannot be updated to DispatchOnly with require_task_approval=false.
        assert!(
            access
                .update_agent_token_and_reconcile(
                    &e.a.token.id,
                    AgentTokenUpdate {
                        note: "downgraded".into(),
                        enabled: true,
                        scopes: e.a.token.scopes,
                        agent_task_role: AgentTaskRole::DispatchOnly,
                        require_task_approval: false,
                        ..Default::default()
                    },
                    false,
                    || {},
                )
                .is_err()
        );
    }

    #[tokio::test]
    async fn v080_audit_02_assistant_comment_forbidden_and_comment_never_extends_timeout() {
        use crate::core::agent_tokens::{AgentTaskRole, AgentTokenDraft, AgentTokenScopes};
        let e = CollaborationEnv::new();
        let access = e.env.state.access().unwrap().clone();
        let rt = e.env.state.agent_tasks().unwrap();

        let assistant = access
            .create_agent_token(
                AgentTokenDraft {
                    note: "Audit Assistant".into(),
                    scopes: AgentTokenScopes {
                        search: true,
                        read: true,
                        write: false,
                        exec: false,
                        agent_tasks: true,
                    },
                    agent_task_role: AgentTaskRole::AssistantOnly,
                    ..Default::default()
                },
                false,
                |_| {},
            )
            .unwrap();

        let created = e
            .http(
                &e.a.secret,
                "",
                Some(p2_target_request("audit-02", "codex")),
                202,
            )
            .await;
        let task_id = created["task_id"].as_str().unwrap().to_owned();
        if created["status"] == "awaiting_approval" {
            rt.decide_approval(&task_id, true, "desktop", None).unwrap();
        }

        // 1. AssistantOnly calling comment must be rejected with 403.
        e.http(
            &assistant.secret,
            &format!("/{task_id}/reply"),
            Some(json!({"action": "comment", "message": "try steer"})),
            403,
        )
        .await;

        // 2. Owner/Muse comment while Queued must NOT advance updated_at (queued unclaimed timer).
        let queued_before = rt.get_task_detail(&task_id).unwrap().updated_at;
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        e.http(
            &e.a.secret,
            &format!("/{task_id}/reply"),
            Some(json!({"action": "comment", "message": "queued ping"})),
            200,
        )
        .await;
        assert_eq!(
            rt.get_task_detail(&task_id).unwrap().updated_at,
            queued_before
        );

        // 3. Owner/Muse comment while Running must NOT extend execution timeout (updated_at unchanged).
        e.rpc(
            "muselink_claim_task",
            json!({"task_id": &task_id, "worker_kind": "codex", "worker_id": "w-audit02"}),
            true,
        )
        .await;
        let running_before = rt.get_task_detail(&task_id).unwrap().updated_at;
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        e.http(
            &e.a.secret,
            &format!("/{task_id}/reply"),
            Some(json!({"action": "comment", "message": "keepalive attempt"})),
            200,
        )
        .await;
        assert_eq!(
            rt.get_task_detail(&task_id).unwrap().updated_at,
            running_before
        );
    }

    #[tokio::test]
    async fn v080_audit_03_token_downgrade_blocks_inflight_auto_accept_and_subtask_inherits_lock() {
        use crate::core::agent_tasks::{
            ResultSubmitInput, SpacePolicy, WorkspaceMode,
            model::{AcceptanceMode, AgentTaskStatus},
        };
        use crate::core::agent_tokens::{AgentTaskInboxMode, AgentTaskRole, AgentTokenUpdate};
        let e = CollaborationEnv::new();
        let access = e.env.state.access().unwrap().clone();
        let rt = e.env.state.agent_tasks().unwrap();

        let sp = rt.create_space("AutoCleanSpace".into(), None).unwrap();
        rt.update_space_with_policy(
            &sp.space_id,
            None,
            None,
            Some(SpacePolicy {
                acceptance_mode: Some(AcceptanceMode::AutoWhenClean),
                workspace_mode: Some(WorkspaceMode::Inplace),
                inbox_mode: Some(AgentTaskInboxMode::NotifyDirect),
                ..Default::default()
            }),
            true,
        )
        .unwrap();

        let mut req = p2_target_request("audit-03-parent", "codex");
        req["space"] = json!(sp.space_id);
        req["workspace_mode"] = json!("inplace");
        req["require_plan_review"] = json!(false);
        let created = e.http(&e.a.secret, "", Some(req), 202).await;
        let task_id = created["task_id"].as_str().unwrap().to_owned();
        if created["status"] == "awaiting_approval" {
            rt.decide_approval(&task_id, true, "desktop", None).unwrap();
        }
        e.rpc(
            "muselink_claim_task",
            json!({"task_id": &task_id, "worker_kind": "codex", "worker_id": "w-audit03"}),
            true,
        )
        .await;

        // Downgrade token while task is in flight: live check + retroactive tightening must block AutoWhenClean.
        access
            .update_agent_token_and_reconcile(
                &e.a.token.id,
                AgentTokenUpdate {
                    note: e.a.token.note.clone(),
                    enabled: true,
                    scopes: e.a.token.scopes,
                    agent_task_inbox_mode: e.a.token.agent_task_inbox_mode,
                    agent_task_role: AgentTaskRole::DispatchOnly,
                    require_task_approval: true,
                    roots: e.a.token.roots.clone().map(|v| v.into_iter().collect()),
                },
                false,
                || {
                    assert_eq!(
                        rt.enforce_token_human_confirmation(&e.a.token.id).unwrap(),
                        1
                    );
                },
            )
            .unwrap();

        let submitted = rt
            .submit_result(
                &task_id,
                "w-audit03",
                ResultSubmitInput {
                    summary: "clean work".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(submitted.status, AgentTaskStatus::AwaitingReview);

        // Subtask under a parent with require_human_confirmation=true must inherit the lock even if token is later upgraded.
        access
            .update_agent_token_and_reconcile(
                &e.a.token.id,
                AgentTokenUpdate {
                    note: e.a.token.note.clone(),
                    enabled: true,
                    scopes: e.a.token.scopes,
                    agent_task_inbox_mode: e.a.token.agent_task_inbox_mode,
                    agent_task_role: AgentTaskRole::FullCollab,
                    require_task_approval: false,
                    roots: e.a.token.roots.clone().map(|v| v.into_iter().collect()),
                },
                false,
                || {},
            )
            .unwrap();
        let mut child_req = p2_target_request("audit-03-child", "codex");
        child_req["space"] = json!(sp.space_id);
        child_req["parent_task_id"] = json!(task_id);
        child_req["workspace_mode"] = json!("inplace");
        child_req["require_plan_review"] = json!(false);
        let child = e.http(&e.a.secret, "", Some(child_req), 202).await;
        let child_id = child["task_id"].as_str().unwrap().to_owned();
        if child["status"] == "awaiting_approval" {
            rt.decide_approval(&child_id, true, "desktop", None)
                .unwrap();
        }
        e.rpc(
            "muselink_claim_task",
            json!({"task_id": &child_id, "worker_kind": "codex", "worker_id": "w-audit03-child"}),
            true,
        )
        .await;
        let child_submitted = rt
            .submit_result(
                &child_id,
                "w-audit03-child",
                ResultSubmitInput {
                    summary: "clean child work".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(child_submitted.status, AgentTaskStatus::AwaitingReview);
    }
}
