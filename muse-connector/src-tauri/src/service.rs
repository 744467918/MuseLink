//! 一个监督层拥有 API 监听器和隧道；用户操作与恢复共享同一把异步锁。
use crate::core::{
    access::{AccessPolicy, GrantScope, ScopeMode},
    access_runtime::{AccessRuntime, HealthProbeGuard, IndexStatus},
    agent_tasks::{
        AgentTaskReplyRequest, AgentTaskRuntime, AgentTaskStatusView, AgentTasksSnapshot,
        BatchAcceptOutcome, PurgeArchivedOutcome, QueuedAutoDispatchCandidate,
        SpaceGovernanceInput, SpacePolicy, TaskAuditSink, TaskDeleteOutcome, TaskDetailView,
        TaskSpace, WorkspaceMode,
    },
    agent_tokens::{
        AgentPrincipal, AgentTokenDraft, AgentTokenUpdate, AgentTokenView, IssuedAgentToken,
    },
    api::{self, ApiOptions, ApiState, BridgePaths},
    audit::{Audit, AuditEntry, RuntimeLogCategory, now_iso},
    cli_runner::{
        AutoDispatchReservation, AutoStartError, CliPermissionMode, CliRunView, CliRunner,
        CliRunnerSnapshot, DetectedCliTool, LocalCliTool, MAX_CONCURRENT_AUTO_RUNS, TargetWorker,
        diagnose_claimed_stalled_zero_exit, diagnose_unclaimed_zero_exit,
        probe_custom_cli_executable, protected_cli_write_paths,
        protected_cli_write_paths_with_detected, validate_custom_cli_path,
    },
    config::BridgeConfig,
    enqueue_hooks::{
        self, EnqueueHookPayload, EnqueueHookRunView, EnqueueHooksConfig, EnqueueHooksRuntime,
        EnqueueHooksSnapshot, HookRun, QueuedHookCandidate,
    },
    exec_runtime::{
        ApprovalActor, ApprovalDecision, ApprovalEvent, ApprovalView, AuditSink, ExecRuntime,
        RecentExecView, RevokeTimedOutcome, SessionGrantView, TimedGrantTier, TimedGrantView,
        TimedRevokeTarget,
    },
    mcp_server::{self, DEFAULT_MCP_PORT, DEV_MCP_PORT, LocalMcpState},
    remote_approval::{
        IssuedPairingCode, RemoteApprovalMode, RemoteApprovalRuntime, RemoteApprovalSnapshot,
    },
    scheduled_grants::{
        ScheduledGrantDraft, ScheduledGrantRuntime, ScheduledGrantView, ScheduledGrantsSnapshot,
    },
    search::{SearchRequest, SearchResponse},
    token,
    tunnel_switch::{
        ConnectionSwitchRuntime, ConnectionSwitchView, ResolvedSwitch, SWITCH_APPLY_DELAY_MS,
        SwitchAccepted, SwitchPromptEvent, SwitchRequestInput, SwitchStatusView, SwitchSubmitError,
    },
};
use crate::profile::{
    DesktopState, DeviceNameUpdate, Language, ProviderKind, ProviderSettings, RuntimeProfile,
    SavedCloudflareSettings, msg, msg_for, msgf, valid_device_name,
};
use crate::tunnel::{
    Health, TunnelManager, TunnelObservation, TunnelStatus, observe_tailscale_target,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{
    Arc, RwLock,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Mutex, watch};

fn supervisor_interval_with_base(base_sec: u64, failures: u32) -> Duration {
    if failures == 0 {
        return Duration::from_secs(base_sec.clamp(15, 120));
    }
    Duration::from_secs(15 << failures.saturating_sub(1).min(3))
}

struct Runtime {
    api_task: Option<tokio::task::JoinHandle<std::io::Result<()>>>,
    shutdown: Option<watch::Sender<bool>>,
    tunnel: TunnelManager,
    actual_port: u16,
    retries: u32,
    generation: u64,
}
impl Drop for Runtime {
    fn drop(&mut self) {
        if let Some(task) = self.api_task.take() {
            task.abort();
        }
    }
}

struct McpRuntimeHandle {
    task: Option<tauri::async_runtime::JoinHandle<std::io::Result<()>>>,
    shutdown: watch::Sender<bool>,
    port: u16,
}

impl Drop for McpRuntimeHandle {
    fn drop(&mut self) {
        let _ = self.shutdown.send(true);
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[derive(Clone, Serialize)]
pub struct LocalMcpConfigView {
    pub enabled: bool,
    pub running: bool,
    pub port: Option<u16>,
    pub endpoint: Option<String>,
    pub token: String,
    pub token_hint: String,
    pub default_workspace_mode: WorkspaceMode,
}
#[derive(Clone, Serialize)]
pub struct Snapshot {
    pub enqueue_hooks: EnqueueHooksSnapshot,
    pub run_id: String,
    pub revision: u64,
    pub server_now_ms: i64,
    pub profile: crate::profile::ProfileKind,
    pub initialized: bool,
    pub connection_configured: bool,
    pub access_configured: bool,
    pub file_access: Option<AccessPolicy>,
    pub ntfs_search_service: Option<bool>,
    pub everything_bundled: bool,
    pub(crate) index_status: IndexStatus,
    pub agent_enabled: bool,
    pub agent_ready: bool,
    pub token_store_state: &'static str,
    pub agent_token_version: Option<String>,
    pub agent_tokens: Vec<AgentTokenView>,
    pub exec_supported: bool,
    pub exec_enabled: bool,
    pub exec_available: bool,
    pub sandbox_backend: crate::core::sandbox::SandboxBackend,
    pub legacy_api_enabled: bool,
    pub legacy_api_can_enable: bool,
    pub pending_approvals: Vec<ApprovalView>,
    pub pending_connection_switch: Option<ConnectionSwitchView>,
    pub exec_sessions: Vec<SessionGrantView>,
    pub timed_grants: Vec<TimedGrantView>,
    pub scheduled_grants: ScheduledGrantsSnapshot,
    pub recent_execs: Vec<RecentExecView>,
    pub agent_tasks: AgentTasksSnapshot,
    pub cli_runner: CliRunnerSnapshot,
    pub remote_approval: RemoteApprovalSnapshot,
    pub fresh_setup: bool,
    pub setup_error: Option<String>,
    pub file_access_warnings: Vec<String>,
    pub file_access_network_aliases: Vec<String>,
    pub file_token_version: Option<String>,
    pub home: String,
    pub config: BridgeConfig,
    pub desktop: DesktopState,
    pub suggested_device_name: Option<String>,
    pub status: TunnelStatus,
    pub stats: Value,
    pub dependencies: Value,
    pub capabilities: crate::capabilities::CapabilityBoundary,
    pub version: &'static str,
    pub log_bytes: u64,
    pub log_errors: Vec<String>,
}

#[derive(Clone, Copy, Deserialize)]
pub(crate) struct FileAccessEdit {
    pub(super) expected_mode: Option<ScopeMode>,
    pub(super) enable_all_operations: bool,
}

struct ApiAuditSink(ApiState);

impl AuditSink for ApiAuditSink {
    fn record_exec(&self, entry: AuditEntry) {
        self.0.audit().record(&entry);
    }
    fn redact(&self, text: &str) -> String {
        self.0.audit().redact_text(text)
    }
}

impl TaskAuditSink for ApiAuditSink {
    fn record_task_audit(&self, entry: AuditEntry) {
        self.0.audit().record(&entry);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClearLogsScope {
    All,
    DeletedMuses,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ClearLogsOutcome {
    pub removed: usize,
}

pub(crate) fn grant_changed_msg() -> String {
    msg(
        "授权对象或权限已变化，请重新确认。",
        "The selected Muse or its permissions changed. Review and confirm again.",
        "対象の Muse または権限が変更されました。もう一度確認してください。",
        "선택한 Muse 또는 권한이 변경되었습니다. 다시 확인하세요.",
    )
}

pub struct ServiceController {
    enqueue_hooks: Arc<EnqueueHooksRuntime>,
    hook_settings_lock: tokio::sync::Mutex<()>,
    health_poll_changed: Arc<tokio::sync::Notify>,
    pub profile: RuntimeProfile,
    pub api: ApiState,
    pub(crate) history: crate::log_history::History,
    pub logs: Arc<Audit>,
    access: Arc<AccessRuntime>,
    exec: Arc<ExecRuntime>,
    schedules: std::sync::OnceLock<Arc<ScheduledGrantRuntime>>,
    agent_tasks: Arc<AgentTaskRuntime>,
    cli_runner: Arc<CliRunner>,
    local_mcp: LocalMcpState,
    mcp_runtime: Mutex<Option<McpRuntimeHandle>>,
    remote_approval: Arc<RemoteApprovalRuntime>,
    connection_switch: Arc<ConnectionSwitchRuntime>,
    access_update: Mutex<()>,
    // Lock order: cli_path_save_lock (if needed) -> desktop_save_lock -> desktop.
    cli_path_save_lock: Mutex<()>,
    desktop_save_lock: std::sync::Mutex<()>,
    #[cfg(test)]
    before_desktop_save: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
    dispatch_owner: std::sync::OnceLock<std::sync::Weak<Self>>,
    cooldown_wake: std::sync::Mutex<Option<(Instant, tokio::sync::oneshot::Sender<()>)>>,
    desktop: RwLock<DesktopState>,
    runtime: Mutex<Runtime>,
    status: watch::Sender<TunnelStatus>,
    initialized: AtomicBool,
    legacy_config_loaded: AtomicBool,
    fresh_setup: bool,
    setup_error: RwLock<Option<String>>,
    tools: std::sync::Mutex<Option<(Instant, Value)>>,
    snapshot_io_cache: std::sync::Mutex<Option<(Instant, Option<bool>, Option<String>, u64)>>,
    snapshot_io_epoch: AtomicU64,
    tailscale_preflight: std::sync::Mutex<Option<(Instant, crate::tunnel::TailscalePreflight)>>,
    last_peer_notify: std::sync::Mutex<Option<Instant>>,
    snapshot_revision: std::sync::Mutex<u64>,
    port_override: Option<u16>,
    pub exiting: AtomicBool,
    maintenance: AtomicBool,
    ntfs_service_observed: AtomicBool,
    auto_dispatch_running: AtomicBool,
    auto_dispatch_dirty: AtomicBool,
}
impl ServiceController {
    pub fn open(profile: RuntimeProfile) -> Arc<Self> {
        Self::open_inner(profile, None)
    }
    fn open_inner(profile: RuntimeProfile, port_override: Option<u16>) -> Arc<Self> {
        // 先以系统语言兜底，再尽快加载 desktop-state.json 并切换到已保存语言，
        // 避免冷启动早期的配置或权限存储报错回退为默认英文。
        crate::profile::set_current_language(Language::detect_system());
        let desktop_result = profile.load_desktop_with_meta();
        let (mut desktop, desktop_error, legacy_api_explicit) = match desktop_result {
            Ok((state, explicit)) => (state, None, explicit),
            Err(error) => (DesktopState::default(), Some(error), false),
        };
        crate::profile::set_current_language(desktop.language);
        match enqueue_hooks::validate_config(desktop.enqueue_hooks.clone()) {
            Ok(config) => desktop.enqueue_hooks = config,
            Err(_) => desktop.enqueue_hooks.enabled = false,
        }
        let initialization = profile.initialize_development().err();
        let loaded = BridgeConfig::load_from(&profile.config_path()).and_then(|mut config| {
            profile
                .validate_config_scope(&config)
                .map_err(std::io::Error::other)?;
            if profile.is_development() {
                config.port = 18795;
            }
            Ok(config)
        });
        let loaded_token = token::load(&profile.token_path());
        let legacy_config_loaded = loaded.is_ok();
        let initialized = legacy_config_loaded && loaded_token.is_ok();
        let is_missing = |error: &std::io::Error| error.kind() == std::io::ErrorKind::NotFound;
        let fresh_setup = initialization.is_none()
            && loaded.as_ref().is_err_and(is_missing)
            && loaded_token.as_ref().is_err_and(is_missing)
            && matches!(profile.state_path().try_exists(), Ok(false));
        let (access, access_error) = AccessRuntime::open(&profile);
        if initialization.is_none()
            && access_error.is_none()
            && desktop_error.is_none()
            && !legacy_api_explicit
            && initialized
            && !access.agent_enabled()
        {
            // 方案 A 自动迁移：尚无显式偏好且已存在旧版 config.json + token、
            // 未启用新版 Agent 的存量用户自动保持旧版 /api 开启，且不提前写盘。
            desktop.legacy_api_enabled = true;
        }
        let mut setup_error = initialization.or(desktop_error).or(access_error);
        if setup_error.is_none() {
            if desktop.legacy_api_enabled {
                setup_error = match (&loaded, &loaded_token) {
                    (Err(_), Err(_)) => Some(msg(
                        "无法读取现有目录配置和本机令牌，请检查 config.json 与 token 文件。",
                        "Could not read the existing directory configuration and local token; check config.json and the token file.",
                        "既存のディレクトリ設定とローカルトークンを読み取れませんでした。config.json とトークンファイルを確認してください",
                        "기존 디렉터리 구성과 로컬 토큰을 읽을 수 없습니다. config.json과 토큰 파일을 확인하세요",
                    )),
                    (Err(_), _) => Some(msg(
                        "无法读取现有目录配置，请检查 config.json 和开放目录。",
                        "Could not read the existing directory configuration; check config.json and the shared folders.",
                        "既存のディレクトリ設定を読み取れませんでした。config.json と共有フォルダーを確認してください",
                        "기존 디렉터리 구성을 읽을 수 없습니다. config.json과 공유 폴더를 확인하세요",
                    )),
                    (_, Err(_)) => Some(msg(
                        "无法读取本机令牌，请检查 token 文件。",
                        "Could not read the local token; check the token file.",
                        "ローカルトークンを読み取れませんでした。トークンファイルを確認してください",
                        "로컬 토큰을 읽을 수 없습니다. 토큰 파일을 확인하세요",
                    )),
                    _ => None,
                };
            } else if fresh_setup && access.policy().is_none() {
                setup_error = Some(msg(
                    "请选择开放目录。",
                    "Choose a shared folder.",
                    "共有フォルダーを選択してください",
                    "공유 폴더를 선택하세요",
                ));
            } else if access.policy().is_none()
                && loaded.as_ref().is_err_and(|error| !is_missing(error))
            {
                setup_error = Some(msg(
                    "无法读取现有目录配置，请检查 config.json 和开放目录。",
                    "Could not read the existing directory configuration; check config.json and the shared folders.",
                    "既存のディレクトリ設定を読み取れませんでした。config.json と共有フォルダーを確認してください",
                    "기존 디렉터리 구성을 읽을 수 없습니다. config.json과 공유 폴더를 확인하세요",
                ));
            }
        }
        let config_load_err = loaded
            .as_ref()
            .err()
            .filter(|error| !is_missing(error))
            .map(format_io_error);
        let token_load_err = loaded_token
            .as_ref()
            .err()
            .filter(|error| !is_missing(error))
            .map(format_io_error);
        let config = loaded.unwrap_or_else(|_| BridgeConfig {
            port: profile.default_port(),
            exec_concurrency_limit: crate::core::config::DEFAULT_EXEC_CONCURRENCY_LIMIT,
            exec_memory_limit_mb: None,
            read_only: true,
            roots: Default::default(),
        });
        let paths = BridgePaths {
            config: profile.config_path(),
            token: profile.token_path(),
            audit: profile.home.join("audit.log"),
        };
        let exec_ceiling = config.exec_concurrency_limit();
        let exec_memory_limit_mb = config.exec_memory_limit_mb;
        let (api, _) = ApiState::new(
            config,
            loaded_token.unwrap_or_else(|_| token::generate()),
            paths,
            ApiOptions::default(),
        );
        api.attach_access(access.clone());
        api.set_legacy_api_enabled(desktop.legacy_api_enabled);
        let exec_supported = crate::core::sandbox::platform_exec_supported();
        desktop.remote_approval_enabled &= exec_supported;
        if desktop.provider.kind == ProviderKind::CloudflareNamed
            && desktop.saved_cloudflare.is_none()
            && crate::tunnel::validate_provider(&desktop.provider).is_ok()
        {
            desktop.saved_cloudflare = Some(SavedCloudflareSettings {
                tunnel_id: desktop.provider.tunnel_id.clone(),
                hostname: desktop.provider.hostname.clone(),
            });
        }
        let exec = ExecRuntime::new(&profile.home, desktop.exec_enabled, access.clone());
        exec.set_exec_concurrency_limit(exec_ceiling);
        exec.set_exec_memory_limit_mb(exec_memory_limit_mb);
        exec.attach_audit(Arc::new(ApiAuditSink(api.clone())));
        api.attach_exec(exec.clone());
        let agent_tasks = AgentTaskRuntime::new(
            &profile.home,
            desktop.agent_tasks_enabled,
            desktop.agent_task_workspace_mode,
            desktop.agent_task_inbox_mode,
            access.clone(),
        );
        agent_tasks.set_exposed_custom_mcp_workers(desktop.exposed_custom_mcp_workers.clone());
        agent_tasks.set_audit_sink(Arc::new(ApiAuditSink(api.clone())));
        api.attach_agent_tasks(agent_tasks.clone());
        let local_mcp = LocalMcpState::open(&profile.home, agent_tasks.clone());
        let mcp_secret = local_mcp.token_secret();
        api.audit().protect_secret(&mcp_secret);
        agent_tasks.set_mcp_status(false, None, Some(local_mcp.token_hint()));
        let (remote_approval, remote_approval_err) = RemoteApprovalRuntime::open(
            &profile.home,
            desktop.remote_approval_enabled,
            desktop.remote_approval_mode,
        );
        exec.set_remote_approval_ttl(remote_approval.is_enabled());
        api.attach_remote_approval(remote_approval.clone());
        let logs = Arc::new(Audit::runtime(profile.home.join("server.log")));
        api.attach_runtime_logs(logs.clone());
        let select_open_dir = msg(
            "请选择开放目录。",
            "Choose a shared folder.",
            "共有フォルダーを選択してください",
            "공유 폴더를 선택하세요",
        );
        access.attach_runtime_logs(logs.clone());
        match agent_tasks.reconcile_revoked_tokens() {
            Ok(0) => {}
            Ok(count) => {
                logs.runtime_entry(
                    "info",
                    &msgf(
                        "启动对账已清理 {} 条失效令牌遗留的活跃协作任务",
                        "Startup reconciliation cancelled {} active collaboration task(s) from revoked or disabled tokens",
                        "起動時の整合チェックにより、無効化されたトークンに残っていたアクティブな連携タスク {} 件をキャンセルしました",
                        "시작 정합성 점검에서 비활성화되거나 취소된 토큰에 남아 있던 활성 협업 작업 {}건을 취소했습니다",
                        &[&count],
                    ),
                );
            }
            Err(err) => {
                logs.runtime_entry(
                    "warning",
                    &msgf(
                        "启动对账清理失效令牌的活跃协作任务失败：{}",
                        "Startup reconciliation could not finish cancelling active tasks for revoked tokens: {}",
                        "起動時の整合チェックで無効化トークンのアクティブタスクをキャンセルできませんでした: {}",
                        "시작 정합성 점검에서 취소된 토큰의 활성 작업을 정리하지 못했습니다: {}",
                        &[&err],
                    ),
                );
            }
        }
        let _ = access.apply_search_backend(desktop.search_backend.clone(), false);
        access.apply_cli_write_protection(protected_cli_write_paths(&desktop.agent_task_cli_paths));
        access.apply_hook_write_protection(desktop.enqueue_hooks.protected_paths());
        if let Some(err) = setup_error
            .as_deref()
            .filter(|m| !(fresh_setup && *m == select_open_dir.as_str()))
        {
            let mut causes = Vec::new();
            if let Some(cfg_err) = &config_load_err {
                causes.push(format!("config={cfg_err}"));
            }
            if let Some(tok_err) = &token_load_err {
                causes.push(format!("token={tok_err}"));
            }
            let detail = if causes.is_empty() {
                msgf(
                    "启动配置检查失败：{}",
                    "Startup configuration check failed: {}",
                    "起動構成チェックに失敗しました：{}",
                    "시작 구성 검사에 실패했습니다: {}",
                    &[&err],
                )
            } else {
                msgf(
                    "启动配置检查失败：{}（{}）",
                    "Startup configuration check failed: {} ({})",
                    "起動構成チェックに失敗しました：{}（{}）",
                    "시작 구성 검사에 실패했습니다: {}({})",
                    &[&err, &causes.join(", ")],
                )
            };
            logs.runtime_event(RuntimeLogCategory::Service, "error", &detail);
        }
        if let Some(err) = remote_approval_err {
            logs.runtime_event(RuntimeLogCategory::Service, "warning", &err);
        }
        logs.protect_secret(&api.token());
        logs.protect_secret(&mcp_secret);
        if let Some(secret) = access.take_migrated_legacy_secret() {
            api.audit().protect_secret(&secret);
            logs.protect_secret(&secret);
            logs.runtime_entry(
                "info",
                &msg("已将原有 Muse 专用令牌升级为多令牌哈希存储，现有连接无需重新配置", "The existing Muse token was upgraded to multi-token hashed storage; existing connections need no reconfiguration", "既存の Muse トークンはマルチトークンハッシュストレージに移行されました。既存の接続の再設定は不要です", "기존 Muse 토큰이 다중 토큰 해시 저장소로 업그레이드되었습니다. 기존 연결은 다시 설정할 필요가 없습니다"),
            );
        }
        let mut tunnel = TunnelManager::new(profile.clone());
        let port = api.config_snapshot().port;
        tunnel.adopt_pending_owner(&desktop.provider, port);
        let (status, _) = watch::channel(TunnelStatus {
            health: Health::Paused,
            enabled: desktop.desired_enabled,
            note: msg(
                "连接已暂停",
                "Connection paused",
                "接続が一時停止しました",
                "연결이 일시 중지되었습니다",
            ),
            ..Default::default()
        });
        let status_for_cli = status.clone();
        let cli_runner = Arc::new(CliRunner::new(
            desktop.agent_task_cli_paths.clone(),
            Arc::new(move || {
                status_for_cli.send_modify(|_| {});
            }),
        ));
        let local_logs = logs.clone();
        cli_runner.set_local_diagnostic(Arc::new(move |summary| {
            local_logs.runtime_event(RuntimeLogCategory::Internal, "warning", summary);
        }));
        let controller = Arc::new(Self {
            enqueue_hooks: Default::default(),
            hook_settings_lock: Default::default(),
            health_poll_changed: Default::default(),
            profile,
            api,
            history: Default::default(),
            logs,
            access,
            exec,
            schedules: Default::default(),
            agent_tasks,
            cli_runner,
            local_mcp,
            mcp_runtime: Mutex::new(None),
            remote_approval,
            connection_switch: ConnectionSwitchRuntime::new(),
            access_update: Mutex::new(()),
            cli_path_save_lock: Mutex::new(()),
            desktop_save_lock: std::sync::Mutex::new(()),
            #[cfg(test)]
            before_desktop_save: std::sync::OnceLock::new(),
            dispatch_owner: std::sync::OnceLock::new(),
            cooldown_wake: std::sync::Mutex::new(None),
            desktop: RwLock::new(desktop),
            runtime: Mutex::new(Runtime {
                api_task: None,
                shutdown: None,
                tunnel,
                actual_port: port,
                retries: 0,
                generation: 0,
            }),
            status,
            initialized: AtomicBool::new(initialized),
            legacy_config_loaded: AtomicBool::new(legacy_config_loaded),
            fresh_setup,
            setup_error: RwLock::new(setup_error),
            tools: std::sync::Mutex::new(None),
            snapshot_io_cache: std::sync::Mutex::new(None),
            snapshot_io_epoch: AtomicU64::new(0),
            tailscale_preflight: std::sync::Mutex::new(None),
            last_peer_notify: std::sync::Mutex::new(None),
            snapshot_revision: std::sync::Mutex::new(0),
            port_override,
            exiting: AtomicBool::new(false),
            maintenance: AtomicBool::new(false),
            ntfs_service_observed: AtomicBool::new(false),
            auto_dispatch_running: AtomicBool::new(false),
            auto_dispatch_dirty: AtomicBool::new(false),
        });
        let weak = Arc::downgrade(&controller);
        let schedules = ScheduledGrantRuntime::open(
            &controller.profile.home,
            controller.desktop_state().scheduled_grants_min_revision,
            controller.exec.clone(),
            Box::new(move |revision| {
                let Some(ctrl) = weak.upgrade() else {
                    return false;
                };
                let saved = ctrl
                    .update_desktop(|state| {
                        if state.scheduled_grants_min_revision >= revision {
                            return Ok(false);
                        }
                        state.scheduled_grants_min_revision = revision;
                        Ok(true)
                    })
                    .is_ok();
                if !saved {
                    ctrl.logs
                        .runtime_entry("warning", "schedule_anchor_write_failed");
                }
                saved
            }),
        );
        if let Some(alert) = &schedules.snapshot().tampered_alert {
            controller.logs.runtime_entry("warning", alert);
        }
        let _ = controller.schedules.set(schedules);
        controller
            .api
            .attach_device_names(Arc::downgrade(&controller));
        {
            let weak = Arc::downgrade(&controller);
            let _ = controller.dispatch_owner.set(weak.clone());
            controller.api.attach_task_capabilities(Arc::new(move || {
                weak.upgrade()
                    .map(|ctrl| {
                        let mut caps = ctrl.cli_runner.capabilities(&ctrl.desktop_state());
                        caps.connected_mcp_workers = ctrl.agent_tasks.connected_mcp_workers();
                        caps
                    })
                    .unwrap_or_default()
            }));
            let weak_tasks = Arc::downgrade(&controller);
            controller.agent_tasks.set_on_change(Arc::new(move || {
                if let Some(ctrl) = weak_tasks.upgrade() {
                    ctrl.exec.bump_external_event();
                    ctrl.dispatch_queued_hooks();
                    ctrl.reconcile_terminal_cli_runs();
                    ctrl.trigger_auto_cli_dispatch_coalesced();
                }
            }));
        }
        {
            let weak_cli = Arc::downgrade(&controller);
            controller.cli_runner.set_on_finished(Arc::new(move || {
                if let Some(ctrl) = weak_cli.upgrade() {
                    ctrl.trigger_auto_cli_dispatch_coalesced();
                }
            }));
        }
        {
            let weak_rel = Arc::downgrade(&controller);
            controller
                .cli_runner
                .set_on_reservation_released(Arc::new(move || {
                    if let Some(ctrl) = weak_rel.upgrade() {
                        ctrl.wake_dispatch_at(Instant::now() + Duration::from_millis(50));
                    }
                }));
        }
        {
            let weak_check = Arc::downgrade(&controller);
            controller.cli_runner.set_post_exit_check(Arc::new(
                move |task_id, run_id, tool, output_tail| {
                    let ctrl = weak_check.upgrade()?;
                    if ctrl
                        .agent_tasks
                        .is_task_still_queued_for_run(task_id, run_id)
                    {
                        Some(diagnose_unclaimed_zero_exit(tool, output_tail))
                    } else if ctrl
                        .agent_tasks
                        .is_task_claimed_without_submission_for_run(task_id, run_id)
                    {
                        diagnose_claimed_stalled_zero_exit(tool, output_tail)
                    } else {
                        None
                    }
                },
            ));
        }
        {
            let weak_abnormal = Arc::downgrade(&controller);
            controller.cli_runner.set_on_abnormal_exit(Arc::new(
                move |task_id, tool, run_seq, exit_code, err_msg| {
                    let Some(ctrl) = weak_abnormal.upgrade() else {
                        return;
                    };
                    let detail = match (exit_code, err_msg) {
                        (Some(code), Some(err)) => {
                            format!("{} exited abnormally (code {code}): {err}", tool.label())
                        }
                        (Some(code), None) => {
                            format!("{} exited abnormally (code {code})", tool.label())
                        }
                        (None, Some(err)) => format!("{} exited abnormally: {err}", tool.label()),
                        (None, None) => format!("{} exited abnormally", tool.label()),
                    };
                    if let Ok(Some(_)) = ctrl.agent_tasks.release_on_cli_abnormal_exit(
                        task_id,
                        &detail,
                        Some(run_seq),
                    ) {
                        ctrl.status.send_modify(|_| {});
                    } else {
                        ctrl.agent_tasks
                            .clear_managed_cli_session(task_id, Some(run_seq));
                    }
                },
            ));
        }
        {
            let weak_unclaimed = Arc::downgrade(&controller);
            controller
                .cli_runner
                .set_unclaimed_check(Arc::new(move |task_id| {
                    weak_unclaimed
                        .upgrade()
                        .is_some_and(|ctrl| ctrl.agent_tasks.is_task_still_queued(task_id))
                }));
        }
        {
            let weak_secret = Arc::downgrade(&controller);
            controller
                .cli_runner
                .set_secret_protector(Arc::new(move |secret| {
                    if let Some(ctrl) = weak_secret.upgrade() {
                        ctrl.api.audit().protect_secret(secret);
                        ctrl.logs.protect_secret(secret);
                    }
                }));
        }
        // Pre-warm local CLI detection off the startup critical path and fold any detected
        // editor plugin and desktop binaries into AccessRuntime write protection once ready.
        {
            let weak_warm = Arc::downgrade(&controller);
            tauri::async_runtime::spawn(async move {
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    if let Some(ctrl) = weak_warm.upgrade() {
                        let _ = ctrl.refresh_local_cli_tools();
                    }
                })
                .await;
            });
        }
        {
            let weak = Arc::downgrade(&controller);
            controller
                .remote_approval
                .attach_change_listener(Arc::new(move || {
                    if let Some(ctrl) = weak.upgrade() {
                        ctrl.exec.bump_external_event();
                        if ctrl.fallback_needed() {
                            ctrl.exec.request_local_fallback();
                        }
                        ctrl.status.send_modify(|_| {});
                    }
                }));
        }
        controller
    }
    pub(crate) fn schedules(&self) -> &ScheduledGrantRuntime {
        self.schedules.get().expect("schedules initialized")
    }
    pub(crate) async fn upsert_scheduled_grant(
        &self,
        input: ScheduledGrantDraft,
    ) -> Result<ScheduledGrantView, String> {
        self.schedules().upsert(input).await
    }
    pub(crate) async fn set_scheduled_grant_status(
        &self,
        rule_id: String,
        enabled: bool,
    ) -> Result<ScheduledGrantView, String> {
        self.schedules().status(rule_id, enabled).await
    }
    pub(crate) async fn skip_next_scheduled_grant(
        &self,
        rule_id: String,
        expected_start_at_ms: Option<i64>,
    ) -> Result<ScheduledGrantView, String> {
        self.schedules()
            .skip_next(rule_id, expected_start_at_ms)
            .await
    }
    pub(crate) async fn delete_scheduled_grant(&self, rule_id: String) -> Result<bool, String> {
        self.schedules().delete(rule_id).await
    }
    pub(crate) async fn reset_tampered_scheduled_grants(
        &self,
    ) -> Result<ScheduledGrantsSnapshot, String> {
        self.schedules().reset().await
    }
    pub fn snapshot(&self) -> Snapshot {
        // Gather slow/external diagnostics (SCM, disk stats, PATH tool checks)
        // outside `snapshot_revision` with a short TTL cache so fast polling
        // never hammers Windows SCM or enumerates log directories repeatedly.
        const SNAPSHOT_IO_TTL: Duration = Duration::from_secs(15);
        let (ntfs_search_service, suggested_device_name, log_bytes) = {
            let epoch = self.snapshot_io_epoch.load(Ordering::Acquire);
            let cached = self
                .snapshot_io_cache
                .lock()
                .unwrap()
                .as_ref()
                .filter(|(at, _, _, _)| at.elapsed() < SNAPSHOT_IO_TTL)
                .map(|(_, ntfs, dev, bytes)| (*ntfs, dev.clone(), *bytes));
            if let Some(hit) = cached {
                hit
            } else {
                let ntfs = self.access.ntfs_search_service();
                let dev = suggested_device_name();
                let bytes = self
                    .api
                    .audit()
                    .disk_bytes()
                    .saturating_add(self.logs.disk_bytes());
                let mut cache = self.snapshot_io_cache.lock().unwrap();
                if self.snapshot_io_epoch.load(Ordering::Acquire) == epoch {
                    *cache = Some((Instant::now(), ntfs, dev.clone(), bytes));
                }
                (ntfs, dev, bytes)
            }
        };
        let service_running = ntfs_search_service == Some(true);
        if service_running && !self.ntfs_service_observed.swap(true, Ordering::AcqRel) {
            self.prewarm_file_search();
        } else if !service_running {
            self.ntfs_service_observed.store(false, Ordering::Release);
        }
        let index_status = self.access.index_status();
        let dependencies = self.tool_status();
        let file_token_version_if_legacy =
            if self.api.legacy_api_enabled() && self.initialized.load(Ordering::Relaxed) {
                token::file_version(&self.api.paths().token)
            } else {
                None
            };

        let (
            revision,
            initialized,
            legacy_api_enabled,
            legacy_active,
            file_access,
            agent_enabled,
            agent_ready,
            token_store_state,
            agent_token_version,
            sandbox_backend,
            exec_enabled,
            exec_available,
            agent_tokens,
            setup_error,
            views,
            pending_connection_switch,
            remote_approval,
            file_access_warnings,
            file_access_network_aliases,
            config,
            desktop,
            status,
            stats,
            log_errors,
        ) = {
            let mut rev = self
                .snapshot_revision
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *rev = rev.wrapping_add(1);
            let revision = *rev;
            let initialized = self.initialized.load(Ordering::Relaxed);
            let legacy_api_enabled = self.api.legacy_api_enabled();
            let legacy_active = legacy_api_enabled && initialized;
            let file_access = self.access.policy();
            let agent_enabled = self.access.agent_enabled();
            let agent_ready = self.access.agent_ready();
            let token_store_state = self.access.token_store_state();
            let agent_token_version = self.access.agent_token_version();
            let (sandbox_backend, exec_enabled, exec_available) = self.exec.capability();
            let agent_tokens = self.access.agent_token_views(exec_enabled);
            let setup_error = self.setup_error.read().unwrap().clone();
            let views = self.exec.views();
            let pending_connection_switch = self.connection_switch.pending_view();
            let remote_approval = self.remote_approval.snapshot();
            let file_access_warnings = self.access.load_warnings_snapshot();
            let file_access_network_aliases = self.access.network_root_aliases();
            let config = self.api.file_view();
            let desktop = self.desktop_state();
            let status = self.status();
            let stats = self.api.stats_snapshot();
            let log_errors = [self.api.audit().error(), self.logs.error()]
                .into_iter()
                .flatten()
                .collect();
            (
                revision,
                initialized,
                legacy_api_enabled,
                legacy_active,
                file_access,
                agent_enabled,
                agent_ready,
                token_store_state,
                agent_token_version,
                sandbox_backend,
                exec_enabled,
                exec_available,
                agent_tokens,
                setup_error,
                views,
                pending_connection_switch,
                remote_approval,
                file_access_warnings,
                file_access_network_aliases,
                config,
                desktop,
                status,
                stats,
                log_errors,
            )
        };

        let advertise_exec = exec_available && agent_tokens.iter().any(|t| t.effective_exec);
        let advertise_agent_tasks = self.agent_tasks.is_enabled()
            && agent_tokens
                .iter()
                .any(|t| t.enabled && t.effective_agent_tasks);
        let legacy_api_can_enable = setup_error.is_none()
            && (self.legacy_config_loaded.load(Ordering::Relaxed)
                || file_access.as_ref().is_some_and(|policy| {
                    policy.mode == ScopeMode::Folders
                        && policy.read == GrantScope::Folders
                        && !policy.roots.is_empty()
                }));

        Snapshot {
            enqueue_hooks: self.enqueue_hooks.snapshot(desktop.enqueue_hooks.clone()),
            revision,
            server_now_ms: views.server_now_ms,
            run_id: self.exec.run_id.clone(),
            profile: self.profile.kind,
            initialized,
            connection_configured: legacy_active || agent_enabled,
            access_configured: legacy_active || file_access.is_some(),
            fresh_setup: self.fresh_setup && !initialized && file_access.is_none(),
            file_access,
            ntfs_search_service,
            everything_bundled: self.access.everything_bundled(),
            index_status,
            agent_enabled,
            agent_ready,
            token_store_state,
            agent_token_version,
            agent_tokens,
            exec_supported: crate::core::sandbox::platform_exec_supported(),
            exec_enabled,
            exec_available,
            sandbox_backend,
            legacy_api_enabled,
            legacy_api_can_enable,
            pending_approvals: views.pending_approvals,
            pending_connection_switch,
            exec_sessions: views.sessions,
            timed_grants: views.timed_grants,
            scheduled_grants: self.schedules().snapshot(),
            recent_execs: views.recent_execs,
            agent_tasks: self.agent_tasks.snapshot(),
            cli_runner: CliRunnerSnapshot {
                allowed_auto_tools: desktop.effective_allowed_auto_tools().into_iter().collect(),
                ..self.cli_runner.snapshot(
                    desktop.agent_task_auto_run_enabled,
                    desktop.agent_task_auto_run_tool,
                    desktop.agent_task_cli_permission_mode,
                )
            },
            remote_approval,
            setup_error,
            file_access_warnings,
            file_access_network_aliases,
            file_token_version: if legacy_active {
                file_token_version_if_legacy
            } else {
                None
            },
            home: self.profile.home.to_string_lossy().into(),
            config,
            desktop,
            suggested_device_name,
            status,
            stats,
            dependencies,
            capabilities: crate::capabilities::file_tools_boundary(
                agent_ready,
                advertise_exec,
                advertise_agent_tasks,
            ),
            version: env!("CARGO_PKG_VERSION"),
            log_bytes,
            log_errors,
        }
    }
    pub fn legacy_api_ready(&self) -> bool {
        self.api.legacy_api_enabled() && self.initialized.load(Ordering::Relaxed)
    }
    fn connection_configured(&self) -> bool {
        self.legacy_api_ready() || self.access.agent_enabled()
    }

    pub async fn create_agent_token(
        &self,
        draft: AgentTokenDraft,
    ) -> Result<IssuedAgentToken, String> {
        let _update = self.access_update.lock().await;
        if let Some(error) = self.setup_error.read().unwrap().clone() {
            return Err(error);
        }
        let access = self.access.clone();
        let api = self.api.clone();
        let logs = self.logs.clone();
        let global_exec = self.exec.is_enabled();
        let issued = tokio::task::spawn_blocking(move || {
            let issued = access.create_agent_token(draft, global_exec, |secret| {
                api.audit().protect_secret(secret);
                logs.protect_secret(secret);
            })?;
            logs.runtime_entry(
                "info",
                &msgf(
                    "已创建 Muse 专用令牌（{}），明文仅展示一次",
                    "Created the Muse token ({}); the plaintext is shown only once",
                    "Muse トークンを作成しました（{}）。平文は一度だけ表示されます",
                    "Muse 토큰을 만들었습니다({}). 평문은 한 번만 표시됩니다",
                    &[&issued.token.token_hint],
                ),
            );
            Ok::<IssuedAgentToken, String>(issued)
        })
        .await
        .map_err(|_| {
            msg(
                "创建 Muse 专用令牌未完成",
                "Creating the Muse token did not complete",
                "Muse トークンの作成が完了しませんでした",
                "Muse 토큰 만들기가 완료되지 않았습니다",
            )
        })??;
        self.reset_agent_public_result();
        self.status.send_modify(|_| {});
        Ok(issued)
    }

    pub async fn update_agent_token(
        &self,
        id: &str,
        update: AgentTokenUpdate,
    ) -> Result<AgentTokenView, String> {
        let _update = self.access_update.lock().await;
        if let Some(error) = self.setup_error.read().unwrap().clone() {
            return Err(error);
        }
        let access = self.access.clone();
        let uploads_api = self.api.clone();
        let exec = self.exec.clone();
        let agent_tasks = self.agent_tasks.clone();
        let logs = self.logs.clone();
        let global_exec = self.exec.is_enabled();
        let token_id = id.to_owned();
        let enabled = update.enabled;
        let allows_rw = update.scopes.read && update.scopes.write;
        let allows_agent_tasks = update.scopes.agent_tasks;
        let (view, task_cleanup_err) = tokio::task::spawn_blocking(move || {
            let was_ineligible = access.token_task_revocation_reason(&token_id).is_some();
            if enabled
                && allows_rw
                && allows_agent_tasks
                && (was_ineligible || agent_tasks.has_pending_revocations_for(&token_id))
            {
                if let Err(err) = agent_tasks.reconcile_revoked_token(&token_id) {
                    logs.runtime_entry(
                        "warning",
                        &msgf(
                            "恢复 Muse 令牌权限前清理遗留活跃任务失败：{}",
                            "Could not finish cancelling leftover active tasks before re-enabling the Muse token: {}",
                            "Muse トークンの権限を再有効化する前に残留アクティブタスクをキャンセルできませんでした: {}",
                            "Muse 토큰 권한을 다시 활성화하기 전에 남아 있는 활성 작업을 취소하지 못했습니다: {}",
                            &[&err],
                        ),
                    );
                    return Err(msg(
                        "该令牌此前停用或收回权限时尚有活跃任务未完成取消落盘，请解除任务文件占用后重试",
                        "Leftover active tasks from an earlier disable or scope revocation could not be saved as cancelled; release any file lock and retry before re-enabling",
                        "以前の無効化または権限回収時に未保存のまま残ったアクティブタスクをキャンセルできませんでした。ファイルのロックを解除してから再試行してください",
                        "이전 비활성화 또는 권한 회수 시 저장되지 못한 활성 작업을 취소하지 못했습니다. 파일 잠금을 해제한 뒤 다시 시도해 주세요",
                    ));
                }
            }
            let tid = token_id.clone();
            let revoke_err: Arc<std::sync::Mutex<Option<String>>> =
                Arc::new(std::sync::Mutex::new(None));
            let revoke_err_cb = revoke_err.clone();
            let requires_human_confirm = update.require_task_approval
                || !update.agent_task_role.allows_decisions();
            let view = access.update_agent_token_and_reconcile(
                &token_id,
                update,
                global_exec,
                move || {
                    uploads_api.reconcile_uploads();
                    let result = if !enabled {
                        exec.abort_token(
                            &tid,
                            &msg(
                                "Muse 专用令牌已停用",
                                "The Muse token was disabled",
                                "Muse トークンが無効化されました",
                                "Muse 토큰이 비활성화되었습니다",
                            ),
                        );
                        agent_tasks.revoke_token_tasks(&tid, "token disabled")
                    } else {
                        let res = if !allows_rw {
                            agent_tasks.revoke_token_tasks(&tid, "read/write scope disabled")
                        } else if !allows_agent_tasks {
                            agent_tasks.revoke_token_tasks(&tid, "agent_tasks scope disabled")
                        } else if requires_human_confirm {
                            agent_tasks.enforce_token_human_confirmation(&tid)
                        } else {
                            Ok(0)
                        };
                        exec.reconcile_access();
                        res
                    };
                    if let Err(err) = result {
                        *revoke_err_cb.lock().unwrap() = Some(err.to_string());
                    }
                },
            )?;
            let task_cleanup_err = if let Some(err) = revoke_err.lock().unwrap().take() {
                logs.runtime_entry(
                    "warning",
                    &msgf(
                        "已更新 Muse 专用令牌配置（{}），但取消关联活跃任务落盘失败：{}",
                        "Updated the Muse token ({}), but failed to persist cancellation of active tasks: {}",
                        "Muse トークン（{}）を更新しましたが、関連アクティブタスクのキャンセル保存に失敗しました: {}",
                        "Muse 토큰({})을 업데이트했지만 관련 활성 작업 취소 저장에 실패했습니다: {}",
                        &[&view.token_hint, &err],
                    ),
                );
                Some(msg(
                    "令牌权限变更已生效，但部分关联活跃任务取消落盘失败；请解除文件占用后重试或重启 MuseLink",
                    "The token update took effect, but cancelling some active tasks could not be saved; release any file lock and retry or restart MuseLink",
                    "トークン権限の変更は反映されましたが、一部の関連アクティブタスクのキャンセル保存に失敗しました。ファイルのロックを解除して再試行するか MuseLink を再起動してください",
                    "토큰 권한 변경은 적용되었지만 일부 관련 활성 작업의 취소 저장에 실패했습니다. 파일 잠금을 해제하고 다시 시도하거나 MuseLink를 재시작해 주세요",
                ))
            } else {
                logs.runtime_entry(
                    "info",
                    &msgf(
                        "已更新 Muse 专用令牌配置（{}）",
                        "Updated the Muse token configuration ({})",
                        "Muse トークンの設定を更新しました（{}）",
                        "Muse 토큰 구성을 업데이트했습니다({})",
                        &[&view.token_hint],
                    ),
                );
                None
            };
            Ok::<(AgentTokenView, Option<String>), String>((view, task_cleanup_err))
        })
        .await
        .map_err(|_| {
            msg(
                "更新 Muse 专用令牌未完成",
                "Updating the Muse token did not complete",
                "Muse トークンの更新が完了しませんでした",
                "Muse 토큰 업데이트가 완료되지 않았습니다",
            )
        })??;
        if !enabled {
            self.connection_switch.abort_token(id, "token disabled");
        }
        self.reset_agent_public_result();
        self.status.send_modify(|_| {});
        if let Some(err) = task_cleanup_err {
            return Err(err);
        }
        Ok(view)
    }

    pub async fn rotate_agent_token(&self, id: &str) -> Result<IssuedAgentToken, String> {
        let _update = self.access_update.lock().await;
        if let Some(error) = self.setup_error.read().unwrap().clone() {
            return Err(error);
        }
        let access = self.access.clone();
        let uploads_api = self.api.clone();
        let exec = self.exec.clone();
        let agent_tasks = self.agent_tasks.clone();
        let api = self.api.clone();
        let logs = self.logs.clone();
        let global_exec = self.exec.is_enabled();
        let token_id = id.to_owned();
        let issued = tokio::task::spawn_blocking(move || {
            let tid = token_id.clone();
            let revoke_err: Arc<std::sync::Mutex<Option<String>>> =
                Arc::new(std::sync::Mutex::new(None));
            let revoke_err_cb = revoke_err.clone();
            let issued = access.rotate_agent_token_and_reconcile(
                &token_id,
                global_exec,
                |secret| {
                    api.audit().protect_secret(secret);
                    logs.protect_secret(secret);
                },
                move |new_rotation_epoch| {
                    uploads_api.raw_uploads().abort_token(&tid);
                    exec.abort_token(
                        &tid,
                        &msg(
                            "Muse 专用令牌已轮换",
                            "The Muse token was rotated",
                            "Muse トークンがローテーションされました",
                            "Muse 토큰이 교체되었습니다",
                        ),
                    );
                    if let Err(err) = agent_tasks.revoke_rotated_token_tasks(
                        &tid,
                        new_rotation_epoch,
                        "token rotated",
                    ) {
                        *revoke_err_cb.lock().unwrap() = Some(err.to_string());
                    }
                },
            )?;
            if let Some(err) = revoke_err.lock().unwrap().take() {
                logs.runtime_entry(
                    "warning",
                    &msgf(
                        "已轮换 Muse 专用令牌（新标识：{}），但取消旧令牌活跃任务落盘失败：{}",
                        "Rotated the Muse token (new ID: {}), but failed to persist cancellation of previous active tasks: {}",
                        "Muse トークンをローテーションしました（新しい ID: {}）が、旧トークンのアクティブタスクのキャンセル保存に失敗しました: {}",
                        "Muse 토큰을 교체했습니다(새 ID: {})만 이전 활성 작업 취소 저장에 실패했습니다: {}",
                        &[&issued.token.token_hint, &err],
                    ),
                );
            } else {
                logs.runtime_entry(
                    "info",
                    &msgf(
                        "已轮换 Muse 专用令牌（新标识：{}），旧令牌立即失效",
                        "Rotated the Muse token (new ID: {}); the old token is invalid immediately",
                        "Muse トークンをローテーションしました（新しい ID: {}）。古いトークンは直ちに無効になります",
                        "Muse 토큰을 교체했습니다(새 ID: {}). 이전 토큰은 즉시 무효화됩니다",
                        &[&issued.token.token_hint],
                    ),
                );
            }
            Ok::<IssuedAgentToken, String>(issued)
        })
        .await
        .map_err(|_| {
            msg(
                "轮换 Muse 专用令牌未完成",
                "Rotating the Muse token did not complete",
                "Muse トークンのローテーションが完了しませんでした",
                "Muse 토큰 교체가 완료되지 않았습니다",
            )
        })??;
        self.connection_switch.abort_token(id, "token rotated");
        self.reset_agent_public_result();
        self.status.send_modify(|_| {});
        Ok(issued)
    }

    pub async fn revoke_agent_token(&self, id: &str) -> Result<(), String> {
        let _update = self.access_update.lock().await;
        let access = self.access.clone();
        let uploads_api = self.api.clone();
        let exec = self.exec.clone();
        let agent_tasks = self.agent_tasks.clone();
        let logs = self.logs.clone();
        let token_id = id.to_owned();
        let (removed, retried_cancelled, task_cleanup_err) = tokio::task::spawn_blocking(move || {
            let tid = token_id.clone();
            let revoke_err: Arc<std::sync::Mutex<Option<String>>> =
                Arc::new(std::sync::Mutex::new(None));
            let revoke_err_cb = revoke_err.clone();
            let agent_tasks_cb = agent_tasks.clone();
            let removed = access.revoke_agent_token_and_reconcile(&token_id, move || {
                uploads_api.raw_uploads().abort_token(&tid);
                exec.abort_token(
                    &tid,
                    &msg(
                        "Muse 专用令牌已撤销",
                        "The Muse token was revoked",
                        "Muse トークンが取り消されました",
                        "Muse 토큰이 취소되었습니다",
                    ),
                );
                if let Err(err) = agent_tasks_cb.revoke_token_tasks(&tid, "token revoked") {
                    *revoke_err_cb.lock().unwrap() = Some(err.to_string());
                }
            })?;
            let mut retried_cancelled = 0usize;
            if !removed {
                // Idempotent retry path: token was already removed earlier, still retry
                // cancelling any leftover active tasks whose persistence previously failed.
                match agent_tasks.revoke_token_tasks(&token_id, "token revoked") {
                    Ok(count) => retried_cancelled = count,
                    Err(err) => *revoke_err.lock().unwrap() = Some(err.to_string()),
                }
            }
            let task_cleanup_err = if let Some(err) = revoke_err.lock().unwrap().take() {
                logs.runtime_entry(
                    "warning",
                    &msgf(
                        "Muse 专用令牌已撤销，但取消关联活跃任务落盘失败：{}",
                        "The Muse token was revoked, but cancelling its active tasks could not be saved: {}",
                        "Muse トークンは取り消されましたが、関連アクティブタスクのキャンセル保存に失敗しました: {}",
                        "Muse 토큰은 취소되었지만 관련 활성 작업 취소 저장에 실패했습니다: {}",
                        &[&err],
                    ),
                );
                Some(msg(
                    "令牌已撤销，但部分关联活跃任务取消落盘失败；请解除文件占用后重试或重启 MuseLink",
                    "The token was revoked, but cancelling some active tasks could not be saved; release any file lock and retry or restart MuseLink",
                    "トークンは取り消されましたが、一部の関連アクティブタスクのキャンセル保存に失敗しました。ファイルのロックを解除して再試行するか MuseLink を再起動してください",
                    "토큰은 취소되었지만 일부 관련 활성 작업의 취소 저장에 실패했습니다. 파일 잠금을 해제하고 다시 시도하거나 MuseLink를 재시작해 주세요",
                ))
            } else {
                if removed {
                    logs.runtime_entry(
                        "info",
                        &msg(
                            "已撤销指定的 Muse 专用令牌",
                            "Revoked the specified Muse token",
                            "指定された Muse トークンを取り消しました",
                            "지정한 Muse 토큰을 취소했습니다",
                        ),
                    );
                }
                None
            };
            Ok::<(bool, usize, Option<String>), String>((
                removed,
                retried_cancelled,
                task_cleanup_err,
            ))
        })
        .await
        .map_err(|_| {
            msg(
                "撤销 Muse 专用令牌未完成",
                "Revoking the Muse token did not complete",
                "Muse トークンの取り消しが完了しませんでした",
                "Muse 토큰 취소가 완료되지 않았습니다",
            )
        })??;
        let mut clear_err = None;
        if removed {
            self.connection_switch.abort_token(id, "token revoked");
            clear_err = self.after_tokens_cleared_if_empty().await.err();
            self.status.send_modify(|_| {});
        } else if retried_cancelled > 0 {
            self.status.send_modify(|_| {});
        }
        match (clear_err, task_cleanup_err) {
            (Some(c), Some(t)) => return Err(format!("{c}; {t}")),
            (Some(c), None) => return Err(c),
            (None, Some(t)) => return Err(t),
            (None, None) => {}
        }
        Ok(())
    }

    pub async fn revoke_all_agent_tokens(&self) -> Result<(), String> {
        let _update = self.access_update.lock().await;
        let access = self.access.clone();
        let uploads_api = self.api.clone();
        let exec = self.exec.clone();
        let agent_tasks = self.agent_tasks.clone();
        let logs = self.logs.clone();
        let task_cleanup_err = tokio::task::spawn_blocking(move || {
            let revoke_err: Arc<std::sync::Mutex<Option<String>>> =
                Arc::new(std::sync::Mutex::new(None));
            let revoke_err_cb = revoke_err.clone();
            access.revoke_all_agent_tokens_and_reconcile(move || {
                uploads_api.raw_uploads().abort_all();
                exec.abort_all(&msg(
                    "Muse 专用令牌已全部撤销",
                    "All Muse tokens were revoked",
                    "すべての Muse トークンが取り消されました",
                    "모든 Muse 토큰이 취소되었습니다",
                ));
                if let Err(err) = agent_tasks.revoke_all_tasks("all tokens revoked") {
                    *revoke_err_cb.lock().unwrap() = Some(err.to_string());
                }
            })?;
            let task_cleanup_err = if let Some(err) = revoke_err.lock().unwrap().take() {
                logs.runtime_entry(
                    "warning",
                    &msgf(
                        "已撤销全部 Muse 专用令牌，但取消关联活跃任务落盘失败：{}",
                        "Revoked all Muse tokens, but cancelling active tasks could not be saved: {}",
                        "すべての Muse トークンを取り消しましたが、関連アクティブタスクのキャンセル保存に失敗しました: {}",
                        "모든 Muse 토큰을 취소했지만 관련 활성 작업 취소 저장에 실패했습니다: {}",
                        &[&err],
                    ),
                );
                Some(msg(
                    "全部令牌已撤销，但部分关联活跃任务取消落盘失败；请解除文件占用后重试或重启 MuseLink",
                    "All tokens were revoked, but cancelling some active tasks could not be saved; release any file lock and retry or restart MuseLink",
                    "すべてのトークンを取り消しましたが、一部の関連アクティブタスクのキャンセル保存に失敗しました。ファイルのロックを解除して再試行するか MuseLink を再起動してください",
                    "모든 토큰이 취소되었지만 일부 관련 활성 작업의 취소 저장에 실패했습니다. 파일 잠금을 해제하고 다시 시도하거나 MuseLink를 재시작해 주세요",
                ))
            } else {
                logs.runtime_entry(
                    "info",
                    &msg(
                        "已撤销全部 Muse 专用令牌",
                        "Revoked all Muse tokens",
                        "すべての Muse トークンを取り消しました",
                        "모든 Muse 토큰을 취소했습니다",
                    ),
                );
                None
            };
            Ok::<Option<String>, String>(task_cleanup_err)
        })
        .await
        .map_err(|_| {
            msg(
                "撤销 Muse 专用令牌未完成",
                "Revoking the Muse token did not complete",
                "Muse トークンの取り消しが完了しませんでした",
                "Muse 토큰 취소가 완료되지 않았습니다",
            )
        })??;
        self.connection_switch.abort_pending("tokens revoked");
        let clear_err = self.after_tokens_cleared_if_empty().await.err();
        self.status.send_modify(|_| {});
        match (clear_err, task_cleanup_err) {
            (Some(c), Some(t)) => return Err(format!("{c}; {t}")),
            (Some(c), None) => return Err(c),
            (None, Some(t)) => return Err(t),
            (None, None) => {}
        }
        Ok(())
    }

    async fn after_tokens_cleared_if_empty(&self) -> Result<(), String> {
        self.reset_agent_public_result();
        if !self.access.agent_enabled()
            && self.initialized.load(Ordering::Relaxed)
            && !self.api.legacy_api_enabled()
        {
            // 显式落盘关闭状态，避免旧版 token 仍留在磁盘时重启被误判为纯旧版用户。
            let _ = self.update_desktop(|state| {
                state.legacy_api_enabled = false;
                Ok(true)
            });
        }
        if !self.connection_configured() && self.desktop_state().desired_enabled {
            self.toggle(false)
                .await
                .map_err(|error| msgf("Muse 专用令牌已撤销，暂停连接时遇到问题：{}", "The Muse token was revoked; a problem occurred while pausing the connection: {}", "Muse トークンが取り消されました。接続の一時停止中に問題が発生しました: {}", "Muse 토큰이 취소되었습니다. 연결을 일시 중지하는 동안 문제가 발생했습니다: {}", &[&error]))?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub async fn set_agent_access(&self, enabled: bool) -> Result<(), String> {
        if enabled {
            let _ = self
                .create_agent_token(AgentTokenDraft {
                    note: String::new(),
                    scopes: crate::core::agent_tokens::AgentTokenScopes::default(),
                    roots: None,
                    agent_task_inbox_mode: Default::default(),
                    ..Default::default()
                })
                .await?;
            Ok(())
        } else {
            self.revoke_all_agent_tokens().await
        }
    }

    pub(crate) fn notify_agent_authenticated(&self, first_use: bool) {
        const PEER_NOTIFY_THROTTLE: Duration = Duration::from_secs(60);
        let now = Instant::now();
        let needs_peer_stamp = {
            let status = self.status.borrow();
            status.api_up && status.funnel_up && status.agent_peer_verified_at.is_none()
        };
        let should_push = first_use || needs_peer_stamp || {
            let guard = self.last_peer_notify.lock().unwrap();
            guard.is_none_or(|prev| now.duration_since(prev) >= PEER_NOTIFY_THROTTLE)
        };
        if !should_push {
            return;
        }
        *self.last_peer_notify.lock().unwrap() = Some(now);
        let stamp = now_iso();
        self.status.send_modify(|status| {
            if status.api_up && status.funnel_up {
                status.agent_peer_verified_at = Some(stamp);
            }
        });
    }

    pub(crate) fn notify_client_identity_changed(&self, previous: Option<&str>, current: &str) {
        let msg = match previous {
            Some(prev) => crate::profile::msgf(
                "Muse 名称已同步更新：{} → {}",
                "The Muse name was updated in sync: {} \u{2192} {}",
                "Muse 名が同期で更新されました: {} → {}",
                "Muse 이름이 동기화로 업데이트되었습니다: {} → {}",
                &[&prev, &current],
            ),
            None => crate::profile::msgf(
                "Muse 已接入并同步名称：{}",
                "Muse connected and synced its name: {}",
                "Muse が接続し、名前が同期されました: {}",
                "Muse가 연결되어 이름이 동기화되었습니다: {}",
                &[&current],
            ),
        };
        self.logs.runtime_entry("info", &msg);
        self.status.send_modify(|_| {});
    }

    pub fn pending_agent_token_secret(&self, id: &str) -> Option<String> {
        self.access.pending_agent_token_secret(id)
    }

    pub fn list_authorized_roots(&self) -> Vec<crate::core::access_runtime::AuthorizedFolderNode> {
        self.access.list_authorized_roots()
    }

    pub fn list_authorized_subfolders(
        &self,
        alias: &str,
        relative: Option<&str>,
    ) -> Result<Vec<crate::core::access_runtime::AuthorizedFolderNode>, String> {
        self.access.list_authorized_subfolders(alias, relative)
    }

    pub fn validate_openable_folder(&self, raw_path: &str) -> Result<std::path::PathBuf, String> {
        let extra: Vec<std::path::PathBuf> = self
            .exec
            .pending_approvals()
            .into_iter()
            .map(|a| std::path::PathBuf::from(a.workspace_path))
            .collect();
        self.access.validate_openable_folder(raw_path, &extra)
    }

    pub fn legacy_token_path(&self) -> Result<std::path::PathBuf, String> {
        if self.legacy_api_ready() && self.profile.token_path().is_file() {
            Ok(self.profile.token_path())
        } else {
            Err(msg(
                "请先在「设置 → 兼容性」开启旧版 /api 接口",
                "Enable the legacy /api interface first in Settings \u{2192} Compatibility",
                "先に「設定 → 互換性」で旧版 /api インターフェースを有効にしてください",
                "먼저 「설정 → 호환성」에서 구버전 /api 인터페이스를 활성화하세요",
            ))
        }
    }

    pub async fn rotate_file_token(&self) -> Result<(), String> {
        let _operation = self.runtime.lock().await;
        if !self.legacy_api_ready() {
            return Err(msg(
                "请先在「设置 → 兼容性」开启旧版 /api 接口",
                "Enable the legacy /api interface first in Settings \u{2192} Compatibility",
                "先に「設定 → 互換性」で旧版 /api インターフェースを有効にしてください",
                "먼저 「설정 → 호환성」에서 구버전 /api 인터페이스를 활성화하세요",
            ));
        }
        let api = self.api.clone();
        tokio::task::spawn_blocking(move || api.rotate_token())
            .await
            .map_err(|_| {
                msg(
                    "文件令牌轮换未完成",
                    "Rotating the file token did not complete",
                    "ファイルトークンのローテーションが完了しませんでした",
                    "파일 토큰 교체가 완료되지 않았습니다",
                )
            })??;
        self.logs.protect_secret(&self.api.token());
        self.logs.runtime_entry(
            "info",
            &msg(
                "文件令牌已轮换，请在本机更新安全卡片",
                "The file token was rotated; update the security card on this device",
                "ファイルトークンがローテーションされました。このデバイスのセキュリティカードを更新してください",
                "파일 토큰이 교체되었습니다. 이 기기의 보안 카드를 업데이트하세요",
            ),
        );
        self.status.send_modify(|status| {
            status.public_verified = None;
        });
        Ok(())
    }

    pub(crate) async fn agent_probe_context(
        &self,
    ) -> Result<(String, HealthProbeGuard, Option<String>, AccessPolicy), String> {
        let _update = self.access_update.lock().await;
        let policy = self
            .access
            .policy()
            .filter(|_| self.access.agent_ready())
            .ok_or(msg(
                "请先保存文件授权并创建已启用的 Muse 专用令牌",
                "Save the file authorization and create an enabled Muse token first",
                "先にファイル認可を保存し、有効な Muse トークンを作成してください",
                "먼저 파일 권한을 저장하고 활성화된 Muse 토큰을 만드세요",
            ))?;
        let token_version = self.access.agent_token_version();
        let (probe_secret, guard) = self.access.begin_health_probe();
        Ok((probe_secret, guard, token_version, policy))
    }

    pub async fn save_file_access(&self, policy: AccessPolicy) -> Result<(), String> {
        self.save_file_access_edit(policy, None).await
    }

    pub(crate) async fn save_file_access_edit(
        &self,
        mut policy: AccessPolicy,
        edit: Option<FileAccessEdit>,
    ) -> Result<(), String> {
        // Snapshot THIS controller's language at the door: the messages
        // below are produced after awaits, and the process language cell
        // can be re-seeded meanwhile by another controller's construction
        // (in tests, parallel controllers). The controller's own desktop
        // state is the authority for its operations and cannot be changed
        // by anyone else, so msg_for(lang, ...) is race-free by
        // construction.
        let lang = self.desktop.read().unwrap().language;
        let _update = self.access_update.lock().await;
        let saved = self.access.policy();
        if let Some(edit) = edit
            && edit.expected_mode != saved.as_ref().map(|saved| saved.mode)
        {
            return Err(msg_for(
                lang,
                "文件权限已变更，请检查后重新保存。",
                "The file permissions changed; review them and save again.",
                "ファイル権限が変更されました。確認してからもう一度保存してください",
                "파일 권한이 변경되었습니다. 검토한 뒤 다시 저장하세요",
            ));
        }
        let access_for_validate = self.access.clone();
        let saved_for_validate = saved.clone();
        policy = tokio::task::spawn_blocking(move || -> Result<AccessPolicy, String> {
            for root in policy
                .roots
                .values_mut()
                .chain(policy.network_roots.values_mut())
            {
                let normalized = crate::core::config::normalize_host_home_prefix(root.clone());
                *root = crate::core::access::normalize_network_root(&normalized);
            }
            access_for_validate.validate_with_saved(&policy, saved_for_validate.as_ref())?;
            Ok(policy)
        })
        .await
        .map_err(|_| {
            msg_for(
                lang,
                "保存文件授权未完成",
                "Saving the file authorization did not complete",
                "ファイル認可の保存が完了しませんでした",
                "파일 권한 저장이 완료되지 않았습니다",
            )
        })??;
        if !edit.is_some_and(|edit| edit.enable_all_operations)
            && let Some(saved) = saved.as_ref().filter(|saved| saved.mode != policy.mode)
        {
            let scopes = [policy.search, policy.read, policy.write];
            if scopes.contains(&GrantScope::AllLocal) {
                return Err(msg_for(
                    lang,
                    "切换到磁盘模式前，请确认对所选范围启用全部操作。",
                    "Before switching to disk mode, confirm all operations are enabled for the selected scope.",
                    "ディスクモードに切り替える前に、選択したスコープで全操作が有効になっていることを確認してください",
                    "디스크 모드로 전환하기 전에 선택한 범위에서 모든 작업이 활성화되었는지 확인하세요",
                ));
            }
            if scopes.contains(&GrantScope::Folders) {
                let access = self.access.clone();
                let saved = saved.clone();
                policy = tokio::task::spawn_blocking(move || {
                    access.preserve_folder_access(&saved, policy, lang)
                })
                .await
                .map_err(|_| {
                    msg_for(
                        lang,
                        "保存文件授权未完成",
                        "Saving the file authorization did not complete",
                        "ファイル認可の保存が完了しませんでした",
                        "파일 권한 저장이 완료되지 않았습니다",
                    )
                })??;
            }
        }
        if saved.as_ref() == Some(&policy) && self.access.load_warnings_snapshot().is_empty() {
            return Ok(());
        }
        let initialized = self.initialized.load(Ordering::Relaxed);
        let legacy_enabled = self.api.legacy_api_enabled();
        let legacy_read_only = initialized && self.api.read_only();
        // Bootstrap a narrow v0.3 entry only when legacy /api is enabled and the user selects folders.
        if legacy_enabled
            && !initialized
            && initialization_files_absent(&self.profile)
            && policy.mode == ScopeMode::Folders
            && policy.read == GrantScope::Folders
        {
            let snapshot_cfg = self.api.config_snapshot();
            self.configure(BridgeConfig {
                port: snapshot_cfg.port,
                exec_concurrency_limit: snapshot_cfg.exec_concurrency_limit,
                exec_memory_limit_mb: snapshot_cfg.exec_memory_limit_mb,
                roots: policy.roots.clone(),
                read_only: true,
            })
            .await?;
        }
        let prev_mode = saved.as_ref().map(|p| p.mode);
        let prev_disks = saved.as_ref().and_then(|p| p.disks.clone());
        let next_mode = policy.mode;
        let next_roots_count = policy.roots.len();
        let next_network_count = policy.network_roots.len();
        let next_disks = policy.disks.clone();

        let access = self.access.clone();
        let uploads_api = self.api.clone();
        let exec = self.exec.clone();
        tokio::task::spawn_blocking(move || {
            access.save_and_reconcile(policy, legacy_read_only, || {
                uploads_api.reconcile_uploads();
                exec.reconcile_access();
            })
        })
        .await
        .map_err(|_| {
            msg_for(
                lang,
                "保存文件授权未完成",
                "Saving the file authorization did not complete",
                "ファイル認可の保存が完了しませんでした",
                "파일 권한 저장이 완료되지 않았습니다",
            )
        })??;
        let prev_label = match prev_mode {
            Some(ScopeMode::Full) => "full",
            Some(ScopeMode::Folders) => "folders",
            None => "none",
        };
        let disk_expanded = next_mode == ScopeMode::Full
            && prev_mode == Some(ScopeMode::Full)
            && match (&prev_disks, &next_disks) {
                (Some(_), None) => true,
                (Some(old), Some(new)) => new.iter().any(|d| !old.contains(d)),
                _ => false,
            };
        let log_level = if next_mode == ScopeMode::Full
            && (prev_mode != Some(ScopeMode::Full) || disk_expanded)
        {
            "warn"
        } else {
            "info"
        };
        let log_detail = match next_mode {
            ScopeMode::Full => {
                let disks_label = match &next_disks {
                    None => "all".to_owned(),
                    Some(list) => list.iter().cloned().collect::<Vec<_>>().join(","),
                };
                format!(
                    "File access scope updated: mode=full (prev={prev_label}), disks={disks_label}, network_folders={next_network_count}"
                )
            }
            ScopeMode::Folders => format!(
                "File access scope updated: mode=folders (prev={prev_label}), folders={next_roots_count}"
            ),
        };
        self.logs
            .runtime_event(RuntimeLogCategory::Service, log_level, &log_detail);
        self.reset_agent_public_result();
        if self.initialized.load(Ordering::Relaxed)
            || initialization_files_absent(&self.profile)
            || (!legacy_enabled && self.legacy_config_loaded.load(Ordering::Relaxed))
        {
            let mut setup_error = self.setup_error.write().unwrap();
            let protect_msg = msg_for(
                lang,
                "无法保护凭证目录权限",
                "Could not protect the credential directory permissions",
                "資格情報ディレクトリの権限を保護できませんでした",
                "자격 증명 디렉터리 권한을 보호할 수 없습니다",
            );
            let agent_read_msg = msg_for(
                lang,
                "无法安全读取 Agent 令牌，请检查凭证文件和目录权限",
                "Could not read the Agent token safely; check the credential file and directory permissions",
                "エージェントトークンを安全に読み取れませんでした。資格情報ファイルとディレクトリの権限を確認してください",
                "에이전트 토큰을 안전하게 읽을 수 없습니다. 자격 증명 파일과 디렉터리 권한을 확인하세요",
            );
            if !matches!(
                setup_error.as_deref(),
                Some(x) if x == protect_msg.as_str() || x == agent_read_msg.as_str()
            ) {
                *setup_error = None;
            }
        }
        self.prewarm_file_search();
        Ok(())
    }

    pub fn local_disk_aliases(&self) -> Vec<String> {
        self.access.local_disk_aliases()
    }

    pub async fn search_local_files(
        &self,
        request: SearchRequest,
    ) -> Result<SearchResponse, String> {
        self.access.clone().search_local(request).await
    }
    pub async fn clear_search_index(&self) -> Result<(), String> {
        let access = self.access.clone();
        let res = tokio::task::spawn_blocking(move || access.clear_index())
            .await
            .map_err(|_| {
                msg(
                    "清理索引任务中断",
                    "The index cleanup task was interrupted",
                    "インデックスクリーンアップタスクが中断されました",
                    "인덱스 정리 작업이 중단되었습니다",
                )
            })?;
        match &res {
            Ok(()) => self.logs.runtime_event(
                RuntimeLogCategory::Index,
                "info",
                &msg(
                    "搜索索引已清除",
                    "Search index cleared",
                    "検索インデックスをクリアしました",
                    "검색 인덱스가 지워졌습니다",
                ),
            ),
            Err(err) => self.logs.runtime_event(
                RuntimeLogCategory::Index,
                "warning",
                &msgf(
                    "搜索索引清除失败：{}",
                    "Failed to clear the search index: {}",
                    "検索インデックスのクリアに失敗しました：{}",
                    "검색 인덱스를 지우지 못했습니다: {}",
                    &[err],
                ),
            ),
        }
        res
    }

    pub fn index_folder_path(&self) -> std::path::PathBuf {
        let dir = self.access.index_home();
        if dir.is_dir() {
            dir.to_path_buf()
        } else {
            self.profile.home.clone()
        }
    }

    fn effective_cloudflare_settings(
        &self,
        desktop: &DesktopState,
    ) -> Option<SavedCloudflareSettings> {
        let candidate = if desktop.provider.kind == ProviderKind::CloudflareNamed {
            Some(SavedCloudflareSettings {
                tunnel_id: desktop.provider.tunnel_id.trim().to_owned(),
                hostname: desktop.provider.hostname.trim().to_owned(),
            })
        } else {
            desktop
                .saved_cloudflare
                .as_ref()
                .map(|cf| SavedCloudflareSettings {
                    tunnel_id: cf.tunnel_id.trim().to_owned(),
                    hostname: cf.hostname.trim().to_owned(),
                })
        }?;
        let probe = ProviderSettings {
            kind: ProviderKind::CloudflareNamed,
            tunnel_id: candidate.tunnel_id.clone(),
            hostname: candidate.hostname.clone(),
            https_port: 443,
        };
        crate::tunnel::validate_provider(&probe).ok()?;
        Some(candidate)
    }

    fn connection_cli_readiness(&self, desktop: &DesktopState) -> (bool, bool, bool) {
        let tools = self.tool_status();
        let simulated = self.profile.is_development();
        let tailscale_cli_ready = simulated || tools["tailscale"].as_bool().unwrap_or(false);
        let cloudflared_cli_ready = simulated || tools["cloudflared"].as_bool().unwrap_or(false);
        let cloudflare_configured =
            cloudflared_cli_ready && self.effective_cloudflare_settings(desktop).is_some();
        (
            tailscale_cli_ready,
            cloudflared_cli_ready,
            cloudflare_configured,
        )
    }

    pub(crate) fn agent_connection_posture(&self) -> Value {
        let desktop = self.desktop_state();
        let status = self.status();
        let remote = self.remote_approval.snapshot();
        let (tailscale_cli_ready, cloudflared_cli_ready, cloudflare_configured) =
            self.connection_cli_readiness(&desktop);
        let (provider, exposure, tailnet_only, https_port) = match desktop.provider.kind {
            ProviderKind::Tailscale => (
                "tailscale_funnel",
                "public",
                false,
                Some(
                    status
                        .effective_https_port
                        .unwrap_or_else(|| desktop.provider.effective_https_port()),
                ),
            ),
            ProviderKind::TailscaleServe => (
                "tailscale_serve",
                "tailnet",
                true,
                Some(
                    status
                        .effective_https_port
                        .unwrap_or_else(|| desktop.provider.effective_https_port()),
                ),
            ),
            ProviderKind::CloudflareNamed => ("cloudflare_named", "public", false, None),
        };
        json!({
            "version": "1",
            "provider": provider,
            "exposure": exposure,
            "tailnet_only": tailnet_only,
            "https_port": https_port,
            "tunnel_enabled": desktop.desired_enabled && status.funnel_up,
            "desired_enabled": desktop.desired_enabled,
            "tailscale_cli_ready": tailscale_cli_ready,
            "cloudflared_cli_ready": cloudflared_cli_ready,
            "cloudflare_configured": cloudflare_configured,
            "pending_switch": self.connection_switch.pending_posture_summary(),
            "remote_approval": {
                "enabled": remote.enabled,
                "mode": remote.mode,
                "pin_configured": remote.has_pin,
            }
        })
    }

    pub(crate) fn submit_connection_switch(
        &self,
        principal: &AgentPrincipal,
        input: SwitchRequestInput,
    ) -> Result<SwitchAccepted, SwitchSubmitError> {
        let desktop = self.desktop_state();
        let (tailscale_cli_ready, cloudflared_cli_ready, _) =
            self.connection_cli_readiness(&desktop);
        let saved_cf = self.effective_cloudflare_settings(&desktop);
        let accepted = self.connection_switch.submit(
            principal,
            input,
            &desktop.provider,
            saved_cf.as_ref(),
            tailscale_cli_ready,
            cloudflared_cli_ready,
        )?;
        self.status.send_modify(|_| {});
        Ok(accepted)
    }

    pub(crate) fn get_connection_switch_status(
        &self,
        token_id: &str,
        id: &str,
    ) -> Option<SwitchStatusView> {
        self.connection_switch.get_status_for(token_id, id)
    }

    pub fn resolve_connection_switch(
        self: &Arc<Self>,
        id: &str,
        approve: bool,
    ) -> Result<bool, String> {
        let Some(resolved) = self.connection_switch.begin_resolve(id, approve) else {
            self.status.send_modify(|_| {});
            return Ok(false);
        };
        match resolved {
            ResolvedSwitch::Denied(view) => {
                self.api.audit().record(&AuditEntry {
                    ts: now_iso(),
                    client: "desktop".into(),
                    method: "POST".into(),
                    endpoint: Some("/agent/v1/connection/switch-request".into()),
                    authed: true,
                    root: None,
                    path: Some(format!(
                        "denied: {} -> {}",
                        view.from_provider, view.to_provider
                    )),
                    code: 403,
                    bytes: None,
                    search_backend: None,
                    search_ms: None,
                    token_id: Some(view.token_id),
                    token_name: Some(crate::core::agent_tokens::format_token_label(
                        view.muse_name.as_deref(),
                        &view.token_note,
                        &view.token_hint,
                    )),
                    actor: Some("desktop:local".into()),
                    error: Some("switch_denied".into()),
                });
                self.logs.runtime_event(
                    RuntimeLogCategory::Tunnel,
                    "info",
                    &msgf(
                        "本机已拒绝通道切换请求（{} → {}）",
                        "This machine rejected the channel switch request ({} → {})",
                        "このマシンがチャネル切り替え要求を拒否しました（{} → {}）",
                        "이 컴퓨터가 채널 전환 요청을 거부했습니다({} → {})",
                        &[&view.from_provider, &view.to_provider],
                    ),
                );
                self.status.send_modify(|_| {});
            }
            ResolvedSwitch::Approved { view, target } => {
                let req_id = view.id.clone();
                let from_provider = view.from_provider;
                let to_provider = view.to_provider;
                let token_id = view.token_id.clone();
                let token_label = crate::core::agent_tokens::format_token_label(
                    view.muse_name.as_deref(),
                    &view.token_note,
                    &view.token_hint,
                );
                self.api.audit().record(&AuditEntry {
                    ts: now_iso(),
                    client: "desktop".into(),
                    method: "POST".into(),
                    endpoint: Some("/agent/v1/connection/switch-request".into()),
                    authed: true,
                    root: None,
                    path: Some(format!("approved: {from_provider} -> {to_provider}")),
                    code: 200,
                    bytes: None,
                    search_backend: None,
                    search_ms: None,
                    token_id: Some(token_id),
                    token_name: Some(token_label),
                    actor: Some("desktop:local".into()),
                    error: None,
                });
                self.logs.runtime_event(
                    RuntimeLogCategory::Tunnel,
                    "info",
                    &msgf(
                        "本机已确认通道切换（{} → {}），即将应用",
                        "This machine confirmed the channel switch ({} → {}); applying now",
                        "この端末でチャネル切り替えを確認しました（{} → {}）。まもなく適用します",
                        "이 기기에서 채널 전환을 확인했습니다({} → {}). 곧 적용합니다",
                        &[&from_provider, &to_provider],
                    ),
                );
                self.status.send_modify(|_| {});

                let controller = Arc::clone(self);
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(SWITCH_APPLY_DELAY_MS)).await;
                    let result = controller.set_provider(target, true).await;
                    match &result {
                        Ok(()) => controller.logs.runtime_event(
                            RuntimeLogCategory::Tunnel,
                            "info",
                            &msgf(
                                "受控通道切换已完成（{} → {}）",
                                "Confirmed channel switch completed ({} → {})",
                                "確認済みチャネル切り替えが完了しました（{} → {}）",
                                "확인된 채널 전환이 완료되었습니다({} → {})",
                                &[&from_provider, &to_provider],
                            ),
                        ),
                        Err(err) => controller.logs.runtime_event(
                            RuntimeLogCategory::Tunnel,
                            "warning",
                            &msgf(
                                "受控通道切换失败（{} → {}）：{}",
                                "Confirmed channel switch failed ({} → {}): {}",
                                "確認済みチャネル切り替えに失敗しました（{} → {}）：{}",
                                "확인된 채널 전환에 실패했습니다({} → {}): {}",
                                &[&from_provider, &to_provider, err],
                            ),
                        ),
                    }
                    controller.connection_switch.finish_apply(&req_id, result);
                    controller.status.send_modify(|_| {});
                });
            }
        }
        Ok(true)
    }

    pub(crate) fn attach_switch_notifier(
        &self,
        notifier: Arc<dyn Fn(SwitchPromptEvent) + Send + Sync>,
    ) {
        self.connection_switch.attach_notifier(notifier);
    }

    pub(crate) fn has_pending_connection_switch(&self) -> bool {
        self.connection_switch.has_pending()
    }

    pub(crate) fn can_prune_audit(&self) -> bool {
        self.access.can_prune_audit()
    }

    pub async fn clear_logs(&self, scope: ClearLogsScope) -> Result<ClearLogsOutcome, String> {
        // Close any active history snapshot first so its read handles are released
        // before Windows exclusive preflight opens the log files.
        self.history.close(None);
        let api = self.api.clone();
        let runtime = self.logs.clone();
        let outcome = match scope {
            ClearLogsScope::All => tokio::task::spawn_blocking(move || {
                let audit = api.audit().prepare_clear()?;
                let logs = runtime.prepare_clear()?;
                audit.commit()?;
                let result = logs.commit();
                api.clear_health_probe_audit_states();
                result.map_err(|_| Audit::partial_clear_error())?;
                Ok::<ClearLogsOutcome, String>(ClearLogsOutcome { removed: 0 })
            })
            .await
            .map_err(|_| {
                msg(
                    "清除日志任务中断",
                    "The log clearing task was interrupted",
                    "ログクリアタスクが中断されました",
                    "로그 지우기 작업이 중단되었습니다",
                )
            })?,
            ClearLogsScope::DeletedMuses => {
                let access = self.access.clone();
                tokio::task::spawn_blocking(move || {
                    let removed = access.prune_audit(api.audit())?;
                    Ok::<ClearLogsOutcome, String>(ClearLogsOutcome { removed })
                })
                .await
                .map_err(|_| {
                    msg(
                        "清除日志任务中断",
                        "The log clearing task was interrupted",
                        "ログクリアタスクが中断されました",
                        "로그 지우기 작업이 중단되었습니다",
                    )
                })?
            }
        };
        if outcome.is_ok() {
            self.snapshot_io_epoch.fetch_add(1, Ordering::AcqRel);
            *self.snapshot_io_cache.lock().unwrap() = None;
        }
        outcome
    }

    pub async fn rebuild_search_index(&self) -> Result<(), String> {
        let access = self.access.clone();
        let res = tokio::task::spawn_blocking(move || access.resume_index())
            .await
            .map_err(|_| {
                msg(
                    "重新建库任务中断",
                    "The index rebuild task was interrupted",
                    "インデックス再構築タスクが中断されました",
                    "인덱스 다시 빌드 작업이 중단되었습니다",
                )
            })?;
        if let Err(err) = &res {
            self.logs.runtime_event(
                RuntimeLogCategory::Index,
                "warning",
                &msgf(
                    "搜索索引重建失败：{}",
                    "Failed to rebuild the search index: {}",
                    "検索インデックスの再構築に失敗しました：{}",
                    "검색 인덱스를 다시 만들지 못했습니다: {}",
                    &[err],
                ),
            );
            return Err(err.clone());
        }
        self.logs.runtime_event(
            RuntimeLogCategory::Index,
            "info",
            &msg(
                "已启动搜索索引重建",
                "Search index rebuild started",
                "検索インデックスの再構築を開始しました",
                "검색 인덱스 다시 만들기를 시작했습니다",
            ),
        );
        self.prewarm_file_search();
        Ok(())
    }
    pub fn cancel_local_file_search(&self) {
        self.access.cancel_search();
    }
    pub(crate) fn invalidate_tool_status(&self) {
        *self.tools.lock().unwrap() = None;
        *self.tailscale_preflight.lock().unwrap() = None;
    }
    pub async fn tailscale_preflight(
        &self,
        force: bool,
    ) -> Option<crate::tunnel::TailscalePreflight> {
        if self.profile.is_development() {
            return None;
        }
        if force {
            self.invalidate_tool_status();
        } else if let Some((checked, cached)) = self.tailscale_preflight.lock().unwrap().clone() {
            let ttl = if cached.state == crate::tunnel::TailscalePreflightState::Ready {
                Duration::from_secs(30)
            } else {
                Duration::from_secs(10)
            };
            if checked.elapsed() < ttl {
                return Some(cached);
            }
        }
        let result = crate::tunnel::probe_tailscale_preflight().await;
        *self.tailscale_preflight.lock().unwrap() = Some((Instant::now(), result.clone()));
        Some(result)
    }
    fn tool_status(&self) -> Value {
        let mut tools = self.tools.lock().unwrap();
        if let Some((checked, status)) = &*tools
            && checked.elapsed() < Duration::from_secs(60)
        {
            return status.clone();
        }
        let status = json!({
            "tailscale": crate::tunnel::discover_executable("tailscale.exe").is_some(),
            "cloudflared": crate::tunnel::discover_executable("cloudflared.exe").is_some(),
            "simulated": self.profile.is_development(),
        });
        *tools = Some((Instant::now(), status.clone()));
        status
    }
    pub(crate) fn desktop_state(&self) -> DesktopState {
        self.desktop.read().unwrap().clone()
    }
    pub fn status(&self) -> TunnelStatus {
        self.status.borrow().clone()
    }
    pub fn subscribe(&self) -> watch::Receiver<TunnelStatus> {
        self.status.subscribe()
    }
    fn publish(
        &self,
        health: Health,
        api_up: bool,
        observation: TunnelObservation,
        note: String,
        port: u16,
    ) {
        let mut next = TunnelStatus {
            health,
            api_up,
            cloudflared_running: (self.desktop_state().provider.kind
                == ProviderKind::CloudflareNamed)
                .then_some(observation.configured),
            cloudflare_diagnostic: observation.cloudflare_diagnostic,
            agent_probe_at: None,
            funnel_up: observation.configured && observation.online,
            url: observation.url,
            enabled: self.desktop.read().unwrap().desired_enabled,
            last_check: now_iso(),
            note,
            api_port: port,
            public_verified: None,
            agent_public_verified: None,
            agent_probe_inconclusive: false,
            agent_peer_verified_at: None,
            tailscale_out_of_sync: observation.tailscale_out_of_sync,
            tailscale_health: observation.tailscale_health,
            effective_https_port: observation.effective_https_port,
            relocated_from: observation.relocated_from,
        };
        self.schedules().connection(
            next.enabled
                && api_up
                && matches!(next.health, Health::Up | Health::Degraded)
                && !self.maintenance.load(Ordering::Acquire)
                && !self.exiting.load(Ordering::Acquire),
        );
        let mut log_note = None;
        let mut sync_warn = None;
        self.status.send_modify(|previous| {
            if previous.api_up
                && next.api_up
                && previous.funnel_up
                && next.funnel_up
                && previous.url == next.url
                && previous.api_port == next.api_port
                && previous.health == next.health
                && previous.enabled == next.enabled
                && previous.effective_https_port == next.effective_https_port
                && previous.relocated_from == next.relocated_from
            {
                next.public_verified = previous.public_verified;
                next.agent_public_verified = previous.agent_public_verified;
                next.agent_probe_inconclusive = previous.agent_probe_inconclusive;
                next.agent_probe_at.clone_from(&previous.agent_probe_at);
                next.agent_peer_verified_at
                    .clone_from(&previous.agent_peer_verified_at);
                if previous.public_verified.is_some() {
                    next.note = previous.note.clone();
                }
            }
            if !previous.tailscale_out_of_sync
                && next.tailscale_out_of_sync
                && next.health == Health::Up
            {
                let summary = next.tailscale_health.first().cloned().unwrap_or_default();
                sync_warn = Some(if summary.is_empty() {
                    msg(
                        "检测到 Tailscale 与协调服务器同步异常，请检查 Tailscale 状态与本机代理/VPN 分流规则",
                        "Tailscale appears out of sync with its coordination server; check Tailscale status and local proxy/VPN routing rules",
                        "Tailscale とコーディネーションサーバーの同期異常を検出しました。Tailscale の状態とローカルのプロキシ／VPN ルーティング設定を確認してください",
                        "Tailscale과 조정 서버 간 동기화 이상이 감지되었습니다. Tailscale 상태와 로컬 프록시/VPN 라우팅 규칙을 확인하세요",
                    )
                } else {
                    msgf(
                        "检测到 Tailscale 与协调服务器同步异常（{}），请检查本机代理/VPN 分流规则",
                        "Tailscale appears out of sync with its coordination server ({}); check local proxy/VPN routing rules",
                        "Tailscale とコーディネーションサーバーの同期異常を検出しました（{}）。ローカルのプロキシ／VPN ルーティング設定を確認してください",
                        "Tailscale과 조정 서버 간 동기화 이상이 감지되었습니다({}). 로컬 프록시/VPN 라우팅 규칙을 확인하세요",
                        &[&summary],
                    )
                });
            }
            if previous.health != next.health || previous.note != next.note {
                let level = match next.health {
                    Health::Down | Health::Conflict => "error",
                    Health::Degraded => "warning",
                    _ => "info",
                };
                log_note = Some((level, next.note.clone()));
            }
            *previous = next;
        });
        if let Some((level, note)) = log_note {
            self.logs
                .runtime_event(RuntimeLogCategory::Tunnel, level, &note);
        }
        if let Some(warning) = sync_warn {
            self.logs
                .runtime_event(RuntimeLogCategory::Tunnel, "warning", &warning);
        }
    }
    pub fn set_health_poll_interval(&self, interval_sec: Option<u64>) -> Result<u64, String> {
        if interval_sec
            .is_some_and(|sec| !crate::profile::ALLOWED_HEALTH_POLL_INTERVALS.contains(&sec))
        {
            return Err(msg(
                "请选择 15、30、60 或 120 秒。",
                "Choose 15, 30, 60 or 120 seconds.",
                "15、30、60、120 秒のいずれかを選択してください。",
                "15초, 30초, 60초 또는 120초를 선택하세요.",
            ));
        }
        let effective = interval_sec.unwrap_or(crate::profile::DEFAULT_HEALTH_POLL_INTERVAL_SEC);
        if self.update_desktop(|state| {
            let changed = state.health_poll_interval_sec != interval_sec;
            state.health_poll_interval_sec = interval_sec;
            Ok(changed)
        })? {
            self.health_poll_changed.notify_one();
            self.logs.runtime_entry(
                "info",
                &msgf(
                    "稳态健康检查间隔已设为 {} 秒",
                    "Steady health checks now run every {} seconds",
                    "通常時のヘルスチェック間隔を {} 秒に設定しました",
                    "정상 상태 점검 간격을 {}초로 설정했습니다",
                    &[&effective],
                ),
            );
        }
        Ok(effective)
    }

    pub fn set_custom_mcp_worker_exposed(
        &self,
        slug: String,
        exposed: bool,
    ) -> Result<Vec<String>, String> {
        use crate::core::agent_tasks::runtime::{
            MAX_EXPOSED_CUSTOM_MCP_WORKERS, normalize_custom_mcp_slug,
        };
        let slug = normalize_custom_mcp_slug(&slug).ok_or_else(|| {
            msg(
                "客户端标识无效或已被保留",
                "Invalid or reserved client identifier",
                "クライアント識別子が無効または予約済みです",
                "유효하지 않거나 예약된 클라이언트 ID입니다",
            )
        })?;
        let mut result = Vec::new();
        if self.update_desktop(|state| {
            let set = &mut state.exposed_custom_mcp_workers;
            let changed = if exposed {
                if !set.contains(&slug) && set.len() >= MAX_EXPOSED_CUSTOM_MCP_WORKERS {
                    return Err(msg(
                        "最多可公开 16 个自定义客户端",
                        "You can share up to 16 custom clients",
                        "公開できるカスタムクライアントは最大 16 件です",
                        "사용자 지정 클라이언트는 최대 16개까지 공개할 수 있습니다",
                    ));
                }
                set.insert(slug)
            } else {
                set.remove(&slug)
            };
            result = set.iter().cloned().collect();
            Ok(changed)
        })? {
            self.status.send_modify(|_| {});
        }
        Ok(result)
    }

    pub fn spawn_supervisor(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        tauri::async_runtime::spawn(async move {
            if let Some(controller) = weak.upgrade() {
                controller.sync_local_mcp_runtime().await;
            }
            loop {
                let Some(controller) = weak.upgrade() else {
                    break;
                };
                if controller.exiting.load(Ordering::Relaxed) {
                    break;
                }
                controller.api.gc_uploads().await;
                controller.supervise().await;
                let retry = controller.runtime.lock().await.retries;
                let base = controller
                    .desktop
                    .read()
                    .unwrap()
                    .effective_health_poll_interval_sec();
                let changed = controller.health_poll_changed.clone();
                drop(controller);
                tokio::select! {
                    _=tokio::time::sleep(supervisor_interval_with_base(base,retry))=>{},
                    _=changed.notified()=>{},
                }
            }
        });
    }
    /// 归属探针与当前启用的表面对齐：有 Agent 令牌时探 /agent/v1/health，
    /// 否则仅当旧版 /api 已开启时探 /api/health?compact=1。
    async fn probe_owned(&self, port: u16) -> Result<(), String> {
        if self.access.agent_enabled() {
            let (probe_secret, _guard) = self.access.begin_health_probe();
            probe_owned_agent_api_detail(port, &probe_secret).await
        } else if self.api.legacy_api_enabled() {
            probe_owned_api_detail(port, &self.api.token()).await
        } else {
            Err("no local API surface enabled (agent=false, legacy=false)".into())
        }
    }
    async fn supervise(&self) {
        self.supervise_with(|port, kind, https_port| async move {
            if let Err(reason) = self.probe_owned(port).await {
                self.logs.runtime_event(
                    RuntimeLogCategory::Health,
                    "warning",
                    &msgf(
                        "内置 API 巡检健康检查失败（127.0.0.1:{}）：{}",
                        "Local API periodic health check failed (127.0.0.1:{}): {}",
                        "ローカル API の定期ヘルスチェックに失敗しました（127.0.0.1:{}）：{}",
                        "로컬 API 정기 상태 검사에 실패했습니다(127.0.0.1:{}): {}",
                        &[&port, &reason],
                    ),
                );
                return None;
            }
            Some(if self.profile.is_development() {
                Ok(TunnelObservation::simulated(true))
            } else {
                observe_tailscale_target(port, &kind, https_port).await
            })
        })
        .await;
    }
    async fn supervise_with<Fut>(&self, probe: impl FnOnce(u16, ProviderKind, u16) -> Fut)
    where
        Fut: std::future::Future<Output = Option<Result<TunnelObservation, String>>>,
    {
        let (generation, port, kind, https_port) = {
            let mut runtime = self.runtime.lock().await;
            if self.exiting.load(Ordering::Relaxed) || self.maintenance.load(Ordering::Relaxed) {
                return;
            }
            if !self.desktop_state().desired_enabled {
                // Only a matching ownership ledger permits interrupted-pause cleanup.
                if runtime.tunnel.is_owned()
                    && let Err(error) = self.stop_locked(&mut runtime).await
                {
                    self.logs
                        .runtime_event(RuntimeLogCategory::Tunnel, "error", &error);
                }
                return;
            }
            if !self.connection_configured()
                || self.setup_error.read().unwrap().is_some()
                || self.status().health == Health::Conflict
            {
                return;
            }
            let Some((kind, https_port)) =
                runtime.tunnel.live_tailscale_target(runtime.actual_port)
            else {
                let result = self.start_locked(&mut runtime).await;
                self.record_retry(&mut runtime, result);
                return;
            };
            if runtime
                .api_task
                .as_ref()
                .is_none_or(|task| task.is_finished())
            {
                let result = self.start_locked(&mut runtime).await;
                self.record_retry(&mut runtime, result);
                return;
            }
            (runtime.generation, runtime.actual_port, kind, https_port)
        };
        self.finish_observation(generation, probe(port, kind, https_port).await)
            .await;
    }
    async fn finish_observation(
        &self,
        generation: u64,
        observation: Option<Result<TunnelObservation, String>>,
    ) {
        let mut runtime = self.runtime.lock().await;
        if runtime.generation != generation
            || self.exiting.load(Ordering::Relaxed)
            || self.maintenance.load(Ordering::Relaxed)
            || !self.desktop_state().desired_enabled
        {
            return;
        }
        let result = match observation {
            Some(observed)
                if runtime
                    .api_task
                    .as_ref()
                    .is_some_and(|task| !task.is_finished()) =>
            {
                self.reconcile_tunnel(&mut runtime, observed, false).await
            }
            _ => self.start_locked(&mut runtime).await,
        };
        self.record_retry(&mut runtime, result);
    }
    fn record_retry(&self, runtime: &mut Runtime, result: Result<(), String>) {
        if let Err(error) = result {
            runtime.retries = runtime.retries.saturating_add(1);
            self.logs
                .runtime_event(RuntimeLogCategory::Tunnel, "error", &error);
        }
    }
    async fn start_locked(&self, runtime: &mut Runtime) -> Result<(), String> {
        self.start_locked_pinned(runtime, false).await
    }
    async fn start_locked_pinned(
        &self,
        runtime: &mut Runtime,
        pin_https_port: bool,
    ) -> Result<(), String> {
        runtime.generation = runtime.generation.wrapping_add(1);
        if !self.connection_configured() {
            return Err(msg(
                "请先保存文件授权并启用 Muse 文件工具",
                "Save the file authorization and enable the Muse file tools first",
                "先にファイル認可を保存し、Muse ファイルツールを有効にしてください",
                "먼저 파일 권한을 저장하고 Muse 파일 도구를 활성화하세요",
            ));
        }
        if runtime.api_task.as_ref().is_some_and(|t| t.is_finished())
            && let Some(task) = runtime.api_task.take()
        {
            runtime.shutdown.take();
            let exit_reason = match task.await {
                Ok(Ok(())) => "unexpected clean exit".to_string(),
                Ok(Err(err)) => format!("io error {}", format_io_error(&err)),
                Err(join_err) if join_err.is_panic() => "task panicked".to_string(),
                Err(join_err) if join_err.is_cancelled() => "task cancelled".to_string(),
                Err(_) => "task join failed".to_string(),
            };
            self.logs.runtime_event(
                RuntimeLogCategory::Service,
                "warning",
                &msgf(
                    "内置 API 任务已退出（{}），正在恢复",
                    "The built-in API task exited ({}); recovering",
                    "組み込み API タスクが終了しました（{}）。復旧しています",
                    "내장 API 작업이 종료되었습니다({}). 복구하고 있습니다",
                    &[&exit_reason],
                ),
            );
        }
        if runtime.api_task.is_none() {
            let config = self.api.config_snapshot();
            let port = self.port_override.unwrap_or_else(|| {
                if self.profile.is_development() {
                    18795
                } else {
                    config.port
                }
            });
            self.publish(
                Health::Starting,
                false,
                Default::default(),
                msg(
                    "正在启动文件服务",
                    "Starting the file service",
                    "ファイルサービスを開始しています",
                    "파일 서비스를 시작하는 중입니다",
                ),
                port,
            );
            let listener = match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
                Ok(listener) => listener,
                Err(e) => {
                    self.logs.runtime_event(
                        RuntimeLogCategory::Service,
                        "error",
                        &msgf(
                            "内置 API 监听绑定失败（127.0.0.1:{}）：{}",
                            "Failed to bind the built-in API listener (127.0.0.1:{}): {}",
                            "組み込み API リスナーのバインドに失敗しました（127.0.0.1:{}）：{}",
                            "내장 API 리스너를 바인딩하지 못했습니다(127.0.0.1:{}): {}",
                            &[&port, &format_io_error(&e)],
                        ),
                    );
                    let message = if e.kind() == std::io::ErrorKind::AddrInUse {
                        msgf(
                            "端口 {} 被其他进程占用；本应用未取得服务归属",
                            "Port {} is occupied by another process; this app did not obtain service ownership",
                            "ポート {} は他のプロセスが使用中です。このアプリはサービスの所有権を取得できませんでした",
                            "포트 {}은(는) 다른 프로세스가 사용 중입니다. 이 앱이 서비스 소유권을 얻지 못했습니다",
                            &[&port],
                        )
                    } else {
                        msgf(
                            "文件服务无法监听：{}",
                            "The file service could not listen: {}",
                            "ファイルサービスはリッスンできませんでした: {}",
                            "파일 서비스를 수신 대기할 수 없습니다: {}",
                            &[&e.kind()],
                        )
                    };
                    self.publish(
                        if e.kind() == std::io::ErrorKind::AddrInUse {
                            Health::Conflict
                        } else {
                            Health::Down
                        },
                        false,
                        Default::default(),
                        message.clone(),
                        port,
                    );
                    return Err(message);
                }
            };
            runtime.actual_port = listener.local_addr().map_err(|e| e.to_string())?.port();
            let (tx, rx) = watch::channel(false);
            let api = self.api.clone();
            api.raw_uploads().resume();
            runtime.api_task = Some(tokio::spawn(async move {
                api::serve_listener(api, listener, rx).await
            }));
            runtime.shutdown = Some(tx);
        }
        if let Err(reason) = self.probe_owned(runtime.actual_port).await {
            self.logs.runtime_event(
                RuntimeLogCategory::Health,
                "error",
                &msgf(
                    "内置 API 鉴权健康检查失败（127.0.0.1:{}）：{}",
                    "Local API auth health check failed (127.0.0.1:{}): {}",
                    "ローカル API の認証ヘルスチェックに失敗しました（127.0.0.1:{}）：{}",
                    "로컬 API 인증 상태 검사에 실패했습니다(127.0.0.1:{}): {}",
                    &[&runtime.actual_port, &reason],
                ),
            );
            self.stop_api(runtime).await;
            self.publish(
                Health::Down,
                false,
                Default::default(),
                msg(
                    "内置 API 鉴权健康检查失败；已停止本应用监听",
                    "The built-in API auth health check failed; stopped this app's listener",
                    "組み込み API の認証ヘルスチェックに失敗しました。このアプリのリスナーを停止しました",
                    "내장 API 인증 상태 검사에 실패했습니다. 이 앱의 리스너를 중지했습니다",
                ),
                runtime.actual_port,
            );
            return Err(msg(
                "内置 API 健康检查失败",
                "The built-in API health check failed",
                "組み込み API のヘルスチェックに失敗しました",
                "내장 API 상태 검사에 실패했습니다",
            ));
        }
        let observed = runtime.tunnel.observe().await;
        self.reconcile_tunnel(runtime, observed, pin_https_port)
            .await
    }
    async fn reconcile_tunnel(
        &self,
        runtime: &mut Runtime,
        observed: Result<TunnelObservation, String>,
        pin_https_port: bool,
    ) -> Result<(), String> {
        let provider = self.desktop_state().provider;
        if provider.kind == ProviderKind::CloudflareNamed
            && runtime.tunnel.is_owned()
            && let Ok(observation) = &observed
            && !observation.configured
        {
            self.logs
                .runtime_event(RuntimeLogCategory::Tunnel, "warning", &observation.note);
            if let Some(diagnostic) = &observation.cloudflare_diagnostic {
                self.logs
                    .runtime_event(RuntimeLogCategory::Tunnel, "warning", &diagnostic.message);
            }
            if let Some(detail) = &observation.exit_detail {
                self.logs.runtime_event(
                    RuntimeLogCategory::Tunnel,
                    "warning",
                    &msgf(
                        "cloudflared 退出诊断：{}",
                        "cloudflared exit diagnostic: {}",
                        "cloudflared の終了診断：{}",
                        "cloudflared 종료 진단: {}",
                        &[&detail],
                    ),
                );
            }
        }
        let observed = match observed {
            Ok(o)
                if runtime.tunnel.is_borrowed()
                    || (runtime.tunnel.is_owned()
                        && o.configured
                        && (o.online || !provider.kind.is_tailscale())) =>
            {
                Ok(o)
            }
            Err(error) if runtime.tunnel.is_borrowed() => Err(error),
            _ => {
                runtime
                    .tunnel
                    .start(&provider, runtime.actual_port, pin_https_port)
                    .await
            }
        };
        match observed {
            Ok(mut observation) => {
                runtime.tunnel.apply_relocation_metadata(&mut observation);
                let health = if observation.configured && observation.online {
                    Health::Up
                } else {
                    Health::Degraded
                };
                let note = observation.note.clone();
                runtime.retries = if health == Health::Up {
                    0
                } else {
                    runtime.retries.saturating_add(1)
                };
                self.publish(health, true, observation, note, runtime.actual_port);
                Ok(())
            }
            Err(error) => {
                self.invalidate_tool_status();
                self.publish(
                    if runtime.tunnel.configuration_conflict {
                        Health::Conflict
                    } else {
                        Health::Degraded
                    },
                    true,
                    Default::default(),
                    msgf(
                        "本地 API 正常，隧道不可用：{}",
                        "The local API is healthy; the tunnel is unavailable: {}",
                        "ローカル API は正常ですが、トンネルを利用できません: {}",
                        "로컬 API는 정상이지만 터널을 사용할 수 없습니다: {}",
                        &[&error],
                    ),
                    runtime.actual_port,
                );
                Err(error)
            }
        }
    }
    async fn stop_api(&self, runtime: &mut Runtime) {
        self.api.pause_uploads().await;
        self.schedules().connection(false);
        if let Some(tx) = runtime.shutdown.take() {
            let _ = tx.send(true);
        }
        if let Some(mut task) = runtime.api_task.take() {
            if tokio::time::timeout(Duration::from_secs(2), &mut task)
                .await
                .is_err()
            {
                task.abort();
                let _ = task.await;
            }
        }
    }
    async fn stop_locked(&self, runtime: &mut Runtime) -> Result<(), String> {
        self.api.pause_uploads().await;
        self.schedules().connection(false);
        self.access.cancel_search();
        self.exec.abort_all(&msg(
            "连接已暂停",
            "Connection paused",
            "接続が一時停止しました",
            "연결이 일시 중지되었습니다",
        ));
        runtime.generation = runtime.generation.wrapping_add(1);
        self.publish(
            Health::Stopping,
            self.status().api_up,
            Default::default(),
            msg(
                "正在停止连接",
                "Stopping the connection",
                "接続を停止しています",
                "연결을 중지하는 중입니다",
            ),
            runtime.actual_port,
        );
        let result = runtime.tunnel.stop().await;
        self.stop_api(runtime).await;
        self.publish(
            if result.is_ok() {
                Health::Paused
            } else {
                Health::Degraded
            },
            false,
            Default::default(),
            match &result {
                Err(e) => msgf("文件服务已停止，隧道清理失败：{}", "The file service stopped; tunnel cleanup failed: {}", "ファイルサービスは停止しましたが、トンネルのクリーンアップに失敗しました: {}", "파일 서비스는 중지되었지만 터널 정리에 실패했습니다: {}", &[&e]),
                Ok(crate::tunnel::TunnelStopOutcome::PreservedBorrowed) => {
                    msg("连接已暂停。你手动配置的 Tailscale 映射已保留。", "Connection paused. Your manually configured Tailscale mapping was kept.", "接続を一時停止しました。手動で設定した Tailscale マッピングは保持されています。", "연결이 일시 중지되었습니다. 수동으로 구성한 Tailscale 매핑은 그대로 유지되었습니다.")
                }
                Ok(crate::tunnel::TunnelStopOutcome::PreservedExternal) => {
                    msg("连接已暂停。检测到 Tailscale 映射已被外部修改，已保留当前配置。", "Connection paused. The Tailscale mapping was modified externally; the current configuration was kept.", "接続を一時停止しました。Tailscale マッピングが外部から変更されたため、現在の設定を保持しました。", "연결이 일시 중지되었습니다. Tailscale 매핑이 외부에서 변경된 것이 감지되어 현재 구성을 유지했습니다.")
                }
                Ok(crate::tunnel::TunnelStopOutcome::Stopped) => msg("连接已暂停", "Connection paused", "接続が一時停止しました", "연결이 일시 중지되었습니다"),
            },
            runtime.actual_port,
        );
        result.map(|_| ())
    }
    fn persist_desktop(&self, next: &DesktopState) -> Result<(), String> {
        #[cfg(test)]
        if let Some(hook) = self.before_desktop_save.get() {
            hook();
        }
        self.profile.save_desktop(next)
    }

    fn update_desktop(
        &self,
        update: impl FnOnce(&mut DesktopState) -> Result<bool, String>,
    ) -> Result<bool, String> {
        let _writer = self.desktop_save_lock.lock().unwrap();
        let mut next = self.desktop_state();
        if !update(&mut next)? {
            return Ok(false);
        }
        self.persist_desktop(&next)?;
        // Publish the allowlist in the same serialized order as successful saves.
        if self.desktop.read().unwrap().exposed_custom_mcp_workers
            != next.exposed_custom_mcp_workers
        {
            self.agent_tasks
                .set_exposed_custom_mcp_workers(next.exposed_custom_mcp_workers.clone());
        }
        *self.desktop.write().unwrap() = next;
        Ok(true)
    }
    pub async fn toggle(&self, enable: bool) -> Result<TunnelStatus, String> {
        let mut runtime = self.runtime.lock().await;
        if enable
            && (self.maintenance.load(Ordering::Acquire) || self.exiting.load(Ordering::Acquire))
        {
            return Err(msg(
                "连接暂不可用",
                "The connection is temporarily unavailable",
                "接続は一時的に利用できません",
                "연결을 일시적으로 사용할 수 없습니다",
            ));
        }
        runtime.retries = 0;
        if enable {
            if let Some(error) = self.setup_error.read().unwrap().clone() {
                return Err(error);
            }
            self.update_desktop(|state| {
                state.desired_enabled = true;
                Ok(true)
            })?;
            self.start_locked(&mut runtime).await?;
        } else {
            // 即便磁盘失败也先停止服务，界面明确提示暂停偏好未保存。
            self.schedules().connection(false);
            let save = {
                let _writer = self.desktop_save_lock.lock().unwrap();
                let mut next = self.desktop_state();
                next.desired_enabled = false;
                self.desktop.write().unwrap().desired_enabled = false;
                self.persist_desktop(&next)
            };
            let stopped = self.stop_locked(&mut runtime).await;
            save?;
            stopped?;
        }
        Ok(self.status())
    }
    pub async fn configure(&self, mut config: BridgeConfig) -> Result<(), String> {
        if !self.api.legacy_api_enabled() {
            return Err(msg(
                "请先在「设置 → 兼容性」开启旧版 /api 接口",
                "Enable the legacy /api interface first in Settings \u{2192} Compatibility",
                "先に「設定 → 互換性」で旧版 /api インターフェースを有効にしてください",
                "먼저 「설정 → 호환성」에서 구버전 /api 인터페이스를 활성화하세요",
            ));
        }
        if self.profile.is_development() {
            config.port = 18795;
        }
        if config.port == 0 {
            return Err(msg(
                "端口必须在 1–65535 之间",
                "The port must be between 1 and 65535",
                "ポート番号は 1〜65535 の範囲で指定してください",
                "포트는 1~65535 사이여야 합니다",
            ));
        }
        if config.roots.keys().any(|k| {
            k.is_empty()
                || k.len() > 64
                || k.contains(['/', '\\', ':'])
                || k.chars().any(char::is_control)
        }) {
            return Err(msg(
                "目录别名不能为空或包含路径分隔符",
                "A folder alias cannot be empty or contain path separators",
                "フォルダーの別名は空にできず、パス区切り文字も含められません",
                "폴더 별칭은 비워 두거나 경로 구분자를 포함할 수 없습니다",
            ));
        }
        if config.roots.is_empty() {
            return Err(msg(
                "至少保留一个开放目录",
                "Keep at least one shared folder",
                "少なくとも 1 つの共有フォルダーを残してください",
                "최소 하나의 공유 폴더를 유지해야 합니다",
            ));
        }
        config.ensure_roots().map_err(|e| e.to_string())?;
        self.profile.validate_config_scope(&config)?;
        let mut runtime = self.runtime.lock().await;
        let old = self.api.config_snapshot();
        let resume = self.desktop.read().unwrap().desired_enabled;
        if runtime.api_task.is_some() {
            self.stop_locked(&mut runtime).await?;
        }
        let next_exec_limit = config.exec_concurrency_limit();
        let next_exec_memory_limit_mb = config.exec_memory_limit_mb;
        if let Err(e) = self.api.update_config(config) {
            if resume {
                let _ = self.start_locked(&mut runtime).await;
            }
            return Err(e);
        }
        self.exec.set_exec_concurrency_limit(next_exec_limit);
        self.exec
            .set_exec_memory_limit_mb(next_exec_memory_limit_mb);
        self.legacy_config_loaded.store(true, Ordering::Relaxed);
        if !self.initialized.load(Ordering::Relaxed) {
            if !self.profile.token_path().exists() {
                token::save(&self.profile.token_path(), &token::generate()).map_err(|_| {
                    msg(
                        "初始化令牌失败，请重试",
                        "Token initialization failed; try again",
                        "トークンの初期化に失敗しました。再試行してください",
                        "토큰 초기화에 실패했습니다. 다시 시도하세요",
                    )
                })?;
            }
            let loaded = token::load(&self.profile.token_path()).map_err(|_| {
                msg(
                    "无法读取本机令牌",
                    "Could not read the local token",
                    "ローカルトークンを読み取れませんでした",
                    "로컬 토큰을 읽지 못했습니다",
                )
            })?;
            self.api.set_token(loaded.clone());
            self.logs.protect_secret(&loaded);
            self.initialized.store(true, Ordering::Relaxed);
            *self.setup_error.write().unwrap() = None;
        }
        if resume && let Err(e) = self.start_locked(&mut runtime).await {
            let _ = self.stop_locked(&mut runtime).await;
            let old_exec_limit = old.exec_concurrency_limit();
            let old_exec_memory_limit_mb = old.exec_memory_limit_mb;
            if self.api.update_config(old).is_ok() {
                self.exec.set_exec_concurrency_limit(old_exec_limit);
                self.exec.set_exec_memory_limit_mb(old_exec_memory_limit_mb);
                let _ = self.start_locked(&mut runtime).await;
            }
            return Err(msgf(
                "新配置未能启用，已尝试恢复旧配置：{}",
                "The new configuration could not be activated; restoring the old configuration was attempted: {}",
                "新しい設定を有効にできなかったため、以前の設定への復元を試みました: {}",
                "새 구성을 활성화하지 못해 이전 구성 복원을 시도했습니다: {}",
                &[&e],
            ));
        }
        self.logs.runtime_entry(
            "info",
            &msg(
                "文件配置已保存；开放目录未被删除",
                "The file configuration was saved; shared folders were not deleted",
                "ファイル設定を保存しました。共有フォルダーは削除されていません",
                "파일 구성을 저장했습니다. 공유 폴더는 삭제되지 않았습니다",
            ),
        );
        Ok(())
    }
    pub async fn set_provider(
        &self,
        provider: ProviderSettings,
        pin_https_port: bool,
    ) -> Result<(), String> {
        crate::tunnel::validate_provider(&provider)?;
        let mut runtime = self.runtime.lock().await;
        let previous = self.desktop.read().unwrap().clone();
        if previous.provider == provider {
            return Ok(());
        }
        if runtime.api_task.is_some() {
            self.stop_locked(&mut runtime).await?;
        }
        if let Err(e) = self.update_desktop(|state| {
            if provider.kind == ProviderKind::CloudflareNamed {
                state.saved_cloudflare = Some(SavedCloudflareSettings {
                    tunnel_id: provider.tunnel_id.clone(),
                    hostname: provider.hostname.clone(),
                });
            }
            state.provider = provider;
            Ok(true)
        }) {
            if previous.desired_enabled {
                let _ = self.start_locked(&mut runtime).await;
            }
            return Err(e);
        }
        if previous.desired_enabled
            && let Err(e) = self.start_locked_pinned(&mut runtime, pin_https_port).await
        {
            let _ = self.stop_locked(&mut runtime).await;
            self.update_desktop(|state| {
                state.provider = previous.provider;
                Ok(true)
            })?;
            let restored = self.start_locked(&mut runtime).await;
            return Err(msgf(
                "切换失败：{}；{}",
                "Switch failed: {}; {}",
                "切り替えに失敗しました: {}。{}",
                "전환에 실패했습니다: {}; {}",
                &[
                    &e,
                    &if restored.is_ok() {
                        msg(
                            "原连接已恢复",
                            "The original connection was restored",
                            "元の接続を復元しました",
                            "원래 연결이 복원되었습니다",
                        )
                    } else {
                        msg(
                            "原连接恢复失败，请检查运行日志",
                            "Restoring the original connection failed; check the runtime logs",
                            "元の接続の復元に失敗しました。実行ログを確認してください",
                            "원래 연결 복원에 실패했습니다. 런타임 로그를 확인하세요",
                        )
                    },
                ],
            ));
        }
        Ok(())
    }
    pub async fn save_window_preferences(
        &self,
        close_to_tray: Option<bool>,
        start_minimized: Option<bool>,
        update_notifications_enabled: Option<bool>,
        task_notifications_enabled: Option<bool>,
    ) -> Result<(), String> {
        let _operation = self.runtime.lock().await;
        self.update_desktop(|state| {
            if let Some(value) = close_to_tray {
                state.close_to_tray = value;
            }
            if let Some(value) = start_minimized {
                state.start_minimized = value;
            }
            if let Some(value) = update_notifications_enabled {
                state.update_notifications_enabled = value;
            }
            if let Some(value) = task_notifications_enabled {
                state.task_notifications_enabled = value;
            }
            Ok(true)
        })?;
        Ok(())
    }
    pub async fn save_search_backend(
        &self,
        settings: crate::profile::SearchBackendSettings,
    ) -> Result<crate::profile::SearchBackendSettings, String> {
        let _operation = self.runtime.lock().await;
        let previous = self.access.search_backend();
        let access = self.access.clone();
        let applied = tauri::async_runtime::spawn_blocking(move || {
            access.apply_search_backend(settings, true)
        })
        .await
        .map_err(|_| {
            msg(
                "更新搜索引擎任务未完成",
                "Updating the search engine did not complete",
                "検索エンジンの更新が完了しませんでした",
                "검색 엔진 업데이트가 완료되지 않았습니다",
            )
        })??;
        if let Err(err) = self.update_desktop(|state| {
            state.search_backend = applied.clone();
            Ok(true)
        }) {
            let access = self.access.clone();
            let _ = tauri::async_runtime::spawn_blocking(move || {
                let _ = access.apply_search_backend(previous, false);
            })
            .await;
            return Err(err);
        }
        if applied.mode != crate::profile::SearchBackendMode::ExternalCommand {
            self.prewarm_file_search();
        }
        self.status.send_modify(|_| {});
        Ok(applied)
    }
    pub async fn test_external_search(
        &self,
        external: crate::profile::ExternalSearchConfig,
        query: Option<String>,
    ) -> Result<crate::core::external_search::ExternalSearchTestResult, String> {
        let access = self.access.clone();
        tauri::async_runtime::spawn_blocking(move || {
            access.test_external_search(&external, query.as_deref())
        })
        .await
        .map_err(|_| {
            msg(
                "测试外部搜索任务未完成",
                "Testing the external search command did not complete",
                "外部検索のテストが完了しませんでした",
                "외부 검색 테스트가 완료되지 않았습니다",
            )
        })
    }
    pub async fn save_language(&self, language: Language) -> Result<(), String> {
        let _operation = self.runtime.lock().await;
        self.update_desktop(|state| {
            state.language = language;
            Ok(true)
        })?;
        crate::profile::set_current_language(language);
        Ok(())
    }
    pub async fn save_device_name(
        &self,
        name: String,
        update_muse: bool,
    ) -> Result<Option<DeviceNameUpdate>, String> {
        if !valid_device_name(&name) {
            return Err(msg(
                "请输入 1–32 个字符，可用文字、0–9、空格、连字符和下划线，首尾不能有空格。",
                "Enter 1-32 characters: letters, digits, spaces, hyphens, and underscores; no leading or trailing spaces.",
                "1〜32 文字で入力してください（文字・0〜9・スペース・ハイフン・アンダースコア可、先頭・末尾のスペース不可）。",
                "1~32자로 입력하세요(문자, 0~9, 공백, 하이픈, 밑줄 사용 가능, 앞뒤 공백 불가).",
            ));
        }
        let mut receipt = None;
        let changed = self.update_desktop(|state| {
            if state.device_name == name {
                receipt = state.device_name_update.clone();
                return Ok(false);
            }
            // 保留无法读取的状态文件，等待用户修复。
            self.profile.load_desktop()?;
            let pending = state
                .device_name_update
                .as_ref()
                .is_some_and(|item| item.pending);
            receipt = (update_muse || pending).then(|| DeviceNameUpdate {
                id: token::generate(),
                pending: true,
            });
            state.device_name = name;
            state.device_name_update = receipt.clone();
            Ok(true)
        })?;
        if changed {
            self.exec.bump_external_event();
            self.status.send_modify(|_| {});
        }
        Ok(receipt)
    }
    pub(crate) fn confirm_device_name(&self, id: &str) -> Result<bool, String> {
        let mut matched = false;
        let changed = self.update_desktop(|state| {
            let Some(receipt) = state
                .device_name_update
                .as_mut()
                .filter(|item| token::constant_time_eq(&item.id, id))
            else {
                return Ok(false);
            };
            matched = true;
            let pending = receipt.pending;
            receipt.pending = false;
            Ok(pending)
        })?;
        if changed {
            self.status.send_modify(|_| {});
        }
        Ok(matched)
    }
    pub(crate) fn attach_approval_notifier(
        &self,
        notifier: Arc<dyn Fn(ApprovalEvent) + Send + Sync>,
    ) {
        self.exec.attach_notifier(notifier);
    }

    async fn probe_sandbox_async() -> crate::core::sandbox::SandboxProbe {
        #[cfg(test)]
        let test_override = crate::core::sandbox::TEST_BACKEND.get();
        #[cfg(not(test))]
        let test_override = None;
        tokio::time::timeout(
            Duration::from_secs(10),
            tauri::async_runtime::spawn_blocking(move || {
                crate::core::sandbox::probe_sandbox_with_override(test_override)
            }),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_else(|| {
            crate::core::sandbox::probe_sandbox_with_override(Some(
                crate::core::sandbox::SandboxBackend::Unsupported,
            ))
        })
    }

    pub fn agent_tasks(&self) -> &Arc<AgentTaskRuntime> {
        &self.agent_tasks
    }

    pub async fn sync_local_mcp_runtime(&self) {
        if self.exiting.load(Ordering::Relaxed) || self.maintenance.load(Ordering::Relaxed) {
            self.stop_local_mcp().await;
            return;
        }
        let should_run = self.agent_tasks.is_enabled();
        if should_run {
            let _ = self.start_local_mcp().await;
        } else {
            self.stop_local_mcp().await;
        }
    }

    async fn start_local_mcp(&self) -> Result<u16, String> {
        let mut guard = self.mcp_runtime.lock().await;
        if let Some(handle) = guard.as_ref() {
            return Ok(handle.port);
        }
        let preferred_port = if self.profile.is_development() {
            DEV_MCP_PORT
        } else {
            DEFAULT_MCP_PORT
        };
        let (listener, port) = mcp_server::bind_loopback(preferred_port)
            .await
            .map_err(|e| format!("failed to bind local MCP loopback port: {e}"))?;
        let (tx, rx) = watch::channel(false);
        let state = self.local_mcp.clone();
        let task = tauri::async_runtime::spawn(async move {
            mcp_server::serve_listener(state, listener, rx).await
        });
        *guard = Some(McpRuntimeHandle {
            task: Some(task),
            shutdown: tx,
            port,
        });
        self.agent_tasks
            .set_mcp_status(true, Some(port), Some(self.local_mcp.token_hint()));
        self.logs.runtime_event(
            RuntimeLogCategory::Service,
            "info",
            &format!("Local Agent MCP server listening on http://127.0.0.1:{port}/mcp"),
        );
        self.status.send_modify(|_| {});
        Ok(port)
    }

    pub async fn stop_local_mcp(&self) {
        self.cli_runner.stop_all();
        let handle = self.mcp_runtime.lock().await.take();
        if let Some(mut handle) = handle {
            let _ = handle.shutdown.send(true);
            if let Some(task) = handle.task.take() {
                task.abort();
                let _ = task.await;
            }
        }
        self.agent_tasks
            .set_mcp_status(false, None, Some(self.local_mcp.token_hint()));
        self.status.send_modify(|_| {});
    }

    fn hook_config(&self) -> Option<(EnqueueHooksConfig, watch::Receiver<bool>)> {
        let desktop = self.desktop.read().unwrap();
        if !desktop.agent_tasks_enabled || !desktop.enqueue_hooks.enabled {
            return None;
        }
        // Subscribe before checking the lifecycle flags so shutdown cannot miss this run.
        let stop = self.enqueue_hooks.subscribe();
        if self.maintenance.load(Ordering::Acquire) || self.exiting.load(Ordering::Acquire) {
            return None;
        }
        Some((desktop.enqueue_hooks.clone(), stop))
    }

    fn persist_enqueue_hooks(&self, config: EnqueueHooksConfig) -> Result<(), String> {
        let _writer = self.desktop_save_lock.lock().unwrap();
        let mut next = self.desktop_state();
        let previous = &next.enqueue_hooks;
        let config = if !config.enabled && previous.rules == config.rules {
            // The emergency off switch still works if a configured program disappeared.
            config
        } else {
            let validated = enqueue_hooks::validate_config(config)?;
            for rule in &validated.rules {
                if let enqueue_hooks::EnqueueHookAction::LocalCommand { program, args } =
                    &rule.action
                    && enqueue_hooks::referenced_paths(program, args)
                        .iter()
                        .any(|p| self.access.is_inside_writable_root(p))
                {
                    return Err(msg(
                        "入队通知程序及引用的本地脚本不能位于已授权的可写目录内，请将其放在可写工作区之外。",
                        "The enqueue hook program and any referenced local script cannot reside inside an authorized writable folder; place them outside writable workspaces.",
                        "キュー通知プログラムおよび参照されるローカルスクリプトは書き込み許可フォルダー内に配置できません。書き込み可能な作業領域外に置いてください。",
                        "대기열 알림 프로그램과 참조되는 로컬 스크립트는 쓰기 허용 폴더 안에 둘 수 없습니다. 쓰기 가능한 작업 공간 밖에 배치하세요.",
                    ));
                }
            }
            validated
        };
        let old = previous.protected_paths();
        let new = config.protected_paths();
        self.access
            .apply_hook_write_protection([old.clone(), new.clone()].concat());
        next.enqueue_hooks = config;
        if let Err(error) = self.persist_desktop(&next) {
            self.access.apply_hook_write_protection(old);
            return Err(error);
        }
        {
            let mut desktop = self.desktop.write().unwrap();
            self.enqueue_hooks.cancel();
            *desktop = next;
        }
        self.access.apply_hook_write_protection(new);
        Ok(())
    }

    pub async fn save_enqueue_hooks_config(
        self: &Arc<Self>,
        config: EnqueueHooksConfig,
    ) -> Result<EnqueueHooksSnapshot, String> {
        // Serialize publication through drain so a quick re-enable cannot
        // run against the previous configuration's barrier.
        let _settings = self.hook_settings_lock.lock().await;
        let ctrl = self.clone();
        let off = !config.enabled;
        tauri::async_runtime::spawn_blocking(move || ctrl.persist_enqueue_hooks(config))
            .await
            .map_err(|_| enqueue_hooks::unavailable())??;
        if off {
            self.enqueue_hooks.drain().await;
        }
        self.status.send_modify(|_| {});
        Ok(self
            .enqueue_hooks
            .snapshot(self.desktop.read().unwrap().enqueue_hooks.clone()))
    }

    pub async fn test_enqueue_hook(
        self: &Arc<Self>,
        rule_id: String,
    ) -> Result<EnqueueHookRunView, String> {
        let (config, stop) = self.hook_config().ok_or_else(enqueue_hooks::unavailable)?;
        let rule = config
            .rules
            .iter()
            .find(|r| r.enabled && r.id == rule_id)
            .ok_or_else(enqueue_hooks::unavailable)?;
        let run = self
            .enqueue_hooks
            .reserve(rule, EnqueueHookPayload::sample(), &stop)
            .ok_or_else(enqueue_hooks::unavailable)?;
        let ctrl = self.clone();
        tauri::async_runtime::spawn(async move { ctrl.run_hook(run, None).await })
            .await
            .map_err(|_| enqueue_hooks::unavailable())
    }

    fn dispatch_queued_hooks(self: &Arc<Self>) {
        let Some((config, stop)) = self.hook_config() else {
            return;
        };
        let ctrl = self.clone();
        tauri::async_runtime::spawn(async move {
            if *stop.borrow() || !ctrl.agent_tasks.is_enabled() {
                return;
            }
            let mut skipped = Vec::new();
            for candidate in ctrl.agent_tasks.queued_hook_candidates() {
                for rule in config.rules.iter().filter(|r| r.matches(&candidate)) {
                    let Some(mut run) =
                        ctrl.enqueue_hooks.reserve(rule, candidate.payload(), &stop)
                    else {
                        continue;
                    };
                    if run.busy() {
                        let view = run.execute(|| false, None).await;
                        ctrl.enqueue_hooks.remember(&view);
                        skipped.push(view.audit());
                        if !run.is_command() {
                            continue;
                        }
                    }
                    let owner = ctrl.clone();
                    let expected = candidate.clone();
                    tauri::async_runtime::spawn(async move {
                        if run.busy()
                            && !owner
                                .enqueue_hooks
                                .wait_for_command(&mut run, owner.hook_monitor(&expected))
                                .await
                        {
                            return;
                        }
                        owner.run_hook(run, Some(expected)).await;
                    });
                }
            }
            if !skipped.is_empty() {
                ctrl.status.send_modify(|_| {});
                tauri::async_runtime::spawn_blocking(move || {
                    for entry in skipped {
                        ctrl.api.audit().record(&entry);
                    }
                });
            }
        });
    }

    fn hook_monitor(&self, candidate: &QueuedHookCandidate) -> enqueue_hooks::HookTaskMonitor {
        let events = self.agent_tasks.subscribe();
        let tasks = Arc::clone(&self.agent_tasks);
        let task_id = candidate.task_id.clone();
        let expected_seq = candidate.queued_seq;
        enqueue_hooks::HookTaskMonitor {
            events,
            query: Box::new(move || tasks.hook_task_lifecycle(&task_id, expected_seq)),
        }
    }

    async fn run_hook(
        self: &Arc<Self>,
        mut run: HookRun,
        expected: Option<QueuedHookCandidate>,
    ) -> EnqueueHookRunView {
        let monitor = expected
            .as_ref()
            .filter(|_| run.is_command())
            .map(|candidate| self.hook_monitor(candidate));
        let hook_in_writable_root = run
            .local_command_paths()
            .iter()
            .any(|p| self.access.is_inside_writable_root(p));
        let view = if hook_in_writable_root {
            run.blocked_in_writable_root()
        } else {
            run.execute(
                || {
                    !self.maintenance.load(Ordering::Acquire)
                        && !self.exiting.load(Ordering::Acquire)
                        && self.agent_tasks.is_enabled()
                        && expected.as_ref().is_none_or(|candidate| {
                            self.agent_tasks
                                .queued_hook_candidates()
                                .contains(candidate)
                        })
                },
                monitor,
            )
            .await
        };
        self.enqueue_hooks.remember(&view);
        let entry = view.audit();
        let api = self.api.clone();
        let _ = tauri::async_runtime::spawn_blocking(move || api.audit().record(&entry)).await;
        self.status.send_modify(|_| {});
        drop(run);
        view
    }

    pub async fn set_agent_tasks_enabled(&self, enabled: bool) -> Result<(), String> {
        let _settings = self.hook_settings_lock.lock().await;
        self.update_desktop(|next| {
            next.agent_tasks_enabled = enabled;
            Ok(true)
        })?;
        if !enabled {
            self.enqueue_hooks.cancel();
            self.enqueue_hooks.drain().await;
        }
        self.agent_tasks.set_enabled(enabled);
        if enabled {
            self.start_local_mcp().await?;
        } else {
            self.stop_local_mcp().await;
        }
        self.status.send_modify(|_| {});
        Ok(())
    }

    pub async fn set_agent_task_workspace_mode(&self, mode: WorkspaceMode) -> Result<(), String> {
        self.update_desktop(|next| {
            next.agent_task_workspace_mode = mode;
            Ok(true)
        })?;
        self.agent_tasks.set_default_workspace_mode(mode);
        self.status.send_modify(|_| {});
        Ok(())
    }

    pub async fn set_agent_task_inbox_mode(
        &self,
        mode: crate::core::agent_tokens::AgentTaskInboxMode,
    ) -> Result<(), String> {
        self.update_desktop(|next| {
            next.agent_task_inbox_mode = mode;
            Ok(true)
        })?;
        self.agent_tasks.set_inbox_mode(mode);
        self.status.send_modify(|_| {});
        Ok(())
    }

    pub fn set_agent_task_allowed_auto_tools(
        &self,
        tools: Vec<LocalCliTool>,
    ) -> Result<(), String> {
        self.update_desktop(|next| {
            next.agent_task_allowed_auto_tools = Some(tools.into_iter().collect());
            Ok(true)
        })?;
        self.status.send_modify(|_| {});
        if self.desktop_state().agent_task_auto_run_enabled {
            self.schedule_auto_cli_dispatch();
        }
        Ok(())
    }

    pub async fn set_agent_task_cli_settings(
        &self,
        auto_run_enabled: bool,
        auto_run_tool: Option<LocalCliTool>,
        permission_mode: CliPermissionMode,
    ) -> Result<(), String> {
        let detected = self.cli_runner.detected_tools();
        self.update_desktop(|next| {
            // Materialize legacy implicit allow-list before applying explicit updates so
            // clearing `auto_run_tool` (switching to "targeted tasks only") actually takes
            // effect while preserving legacy authorization without expanding it.
            if next.agent_task_allowed_auto_tools.is_none() {
                let effective = next.effective_allowed_auto_tools();
                next.agent_task_allowed_auto_tools = Some(effective);
            }
            next.agent_task_auto_run_enabled = auto_run_enabled;
            next.agent_task_auto_run_tool = auto_run_tool;
            let allowed = next.effective_allowed_auto_tools();
            if auto_run_enabled
                && !detected
                    .iter()
                    .any(|item| item.available && allowed.contains(&item.tool))
            {
                if let Some(error) = detected
                    .iter()
                    .find(|d| Some(d.tool) == auto_run_tool && allowed.contains(&d.tool))
                    .and_then(|d| d.custom_path_error.as_ref())
                {
                    return Err(error.clone());
                }
                return Err(msg(
                    "请至少允许一个当前可用的命令行工具自动执行",
                    "Allow at least one available CLI tool to run automatically",
                    "使用可能な CLI ツールを少なくとも 1 つ自動実行できるようにしてください",
                    "사용 가능한 CLI 도구를 하나 이상 자동 실행하도록 허용하세요",
                ));
            }
            next.agent_task_cli_permission_mode = permission_mode;
            Ok(true)
        })?;
        self.status.send_modify(|_| {});
        if auto_run_enabled {
            self.schedule_auto_cli_dispatch();
        }
        Ok(())
    }

    pub fn set_cli_models(
        &self,
        changes: std::collections::BTreeMap<LocalCliTool, String>,
        effort_changes: std::collections::BTreeMap<LocalCliTool, String>,
    ) -> Result<(), String> {
        // update_desktop only commits the draft after every edited tool validates.
        let changed = self.update_desktop(|next| {
            for (tool, raw) in changes {
                let selection =
                    crate::core::cli_model::select_with_effort(None, Some(&raw), None, None)
                        .map_err(|error| format!("{} · {error}", tool.label()))?;
                if let Some(name) = selection.model {
                    next.agent_task_cli_models.insert(tool, name);
                } else {
                    next.agent_task_cli_models.remove(&tool);
                }
            }
            for (tool, raw) in effort_changes {
                let selection =
                    crate::core::cli_model::select_with_effort(None, None, None, Some(&raw))
                        .map_err(|error| format!("{} · {error}", tool.label()))?;
                if let Some(level) = selection.effort {
                    next.agent_task_cli_efforts.insert(tool, level);
                } else {
                    next.agent_task_cli_efforts.remove(&tool);
                }
            }
            Ok(true)
        })?;
        if changed {
            self.status.send_modify(|_| {});
        }
        Ok(())
    }

    pub fn cli_model_config(&self) -> crate::core::cli_model::ModelChoices {
        let preview = crate::core::cli_model::preview(
            &self.cli_runner.detected_tools(),
            self.cli_runner.cached_agy_models(),
        );
        crate::core::cli_model::ModelChoices {
            configured: preview.configured,
            recent: self.agent_tasks.recent_models(),
            available: preview.available,
            model_labels: preview.model_labels,
            effort_options: preview.effort_options,
        }
    }

    pub async fn agy_models(
        &self,
        force_refresh: bool,
    ) -> Vec<crate::core::cli_model::AgyModelEntry> {
        self.cli_runner.agy_models(force_refresh).await
    }

    pub async fn set_agent_task_cli_path(
        &self,
        tool: LocalCliTool,
        path: Option<String>,
    ) -> Result<Vec<DetectedCliTool>, String> {
        let trimmed = path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let probe_summary = if let Some(ref raw) = trimmed {
            let raw_owned = raw.clone();
            let valid_path =
                tauri::async_runtime::spawn_blocking(move || validate_custom_cli_path(&raw_owned))
                    .await
                    .map_err(|_| "failed to validate CLI path".to_owned())??;
            probe_custom_cli_executable(tool, &valid_path).await?
        } else {
            None
        };

        let _save_guard = self.cli_path_save_lock.lock().await;
        let current_detected = self.cli_runner.detected_tools();
        let (saved_paths, should_dispatch) =
            {
                let _writer = self.desktop_save_lock.lock().unwrap();
                let mut next = self.desktop_state();
                let old_paths = next.agent_task_cli_paths.clone();
                if let Some(ref custom) = trimmed {
                    next.agent_task_cli_paths.insert(tool, custom.clone());
                } else {
                    next.agent_task_cli_paths.remove(&tool);
                }
                let saved_paths = next.agent_task_cli_paths.clone();
                // Protect the union of old + new custom CLI paths and detected editor plugins while persisting, then tighten.
                let mut transition_paths =
                    protected_cli_write_paths_with_detected(&old_paths, &current_detected);
                transition_paths.extend(protected_cli_write_paths_with_detected(
                    &saved_paths,
                    &current_detected,
                ));
                self.access.apply_cli_write_protection(transition_paths);
                if let Err(err) = self.persist_desktop(&next) {
                    self.access.apply_cli_write_protection(
                        protected_cli_write_paths_with_detected(&old_paths, &current_detected),
                    );
                    return Err(err);
                }
                let should_dispatch = next.agent_task_auto_run_enabled
                    && next.effective_allowed_auto_tools().contains(&tool);
                *self.desktop.write().unwrap() = next;
                (saved_paths, should_dispatch)
            };
        let tools = self.cli_runner.set_custom_paths(saved_paths);
        self.apply_current_cli_protection();
        drop(_save_guard);
        if let Some(custom) = trimmed {
            let detail = match probe_summary {
                Some(summary) if !summary.is_empty() => format!(
                    "Saved custom {} CLI path: {} ({summary})",
                    tool.label(),
                    custom
                ),
                _ => format!("Saved custom {} CLI path: {}", tool.label(), custom),
            };
            self.logs
                .runtime_event(RuntimeLogCategory::Internal, "info", &detail);
        } else {
            self.logs.runtime_event(
                RuntimeLogCategory::Internal,
                "info",
                &format!(
                    "Cleared custom {} CLI path; restored auto-detection",
                    tool.label()
                ),
            );
        }
        self.status.send_modify(|_| {});
        if should_dispatch {
            self.schedule_auto_cli_dispatch();
        }
        Ok(tools)
    }

    fn apply_current_cli_protection(&self) {
        let _writer = self.desktop_save_lock.lock().unwrap();
        let saved = self.desktop_state().agent_task_cli_paths;
        // Do not replace a newer snapshot or narrow the transition union
        // while another path save is still detecting its new binaries.
        if let Some(tools) = self.cli_runner.cached_tools_for_paths(&saved) {
            self.access
                .apply_cli_write_protection(protected_cli_write_paths_with_detected(
                    &saved, &tools,
                ));
        }
    }

    pub fn refresh_local_cli_tools(&self) -> Vec<DetectedCliTool> {
        let tools = self.cli_runner.refresh_detected_tools();
        self.apply_current_cli_protection();
        self.schedule_auto_cli_dispatch();
        tools
    }

    fn build_cli_pickup_prompt_parts(
        tool: LocalCliTool,
        task_id: &str,
        title: &str,
        cwd: &str,
        is_resume: bool,
        effective_require_plan_review: bool,
    ) -> String {
        let mut lines = vec![
            format!(
                "Claim and complete MuseLink task `{task_id}` (\"{title}\") via the `muselink` MCP server."
            ),
            format!("- Working directory: {cwd}"),
        ];
        if effective_require_plan_review {
            lines.push(
                "- PLAN-FIRST: effective_require_plan_review is true; call `muselink_submit_plan` and wait for approval before editing files.".into(),
            );
        }
        if tool == LocalCliTool::Antigravity {
            lines.push(
                "- This is a non-interactive agy run. Your first tool call must be muselink_claim_task. Prefer built-in directory listing, file reading, and file editing tools over shell commands so headless permission prompts do not interrupt routine work.".into(),
            );
            if is_resume {
                lines.push(
                    "- Continue in the provided working directory. Inspect previous_attempt, failed_attempts, side_effects, clarifications, latest_revision_feedback, existing_handoff_files, plan, and existing git changes before editing, and preserve prior progress.".into(),
                );
            }
            lines.push(
                "- Respect effective_require_plan_review and out_of_scope. Run verification commands only if allowed in your agy permissions; if a required command is blocked by headless policy, use muselink_ask_clarification or record any skipped checks in unverified when calling muselink_submit_result.".into(),
            );
        } else if is_resume {
            lines.push(
                "- This task is resuming with its workspace and prior context preserved (after handoff or user approval/clarification/revision feedback). Call `muselink_claim_task` with this `task_id`, inspect `previous_attempt`, `plan`, `clarifications`, `latest_revision_feedback`, `existing_handoff_files`, and existing git changes before continuing."
                    .into(),
            );
        } else {
            lines.push(
                "- Call `muselink_claim_task` directly with this `task_id`, respect `effective_require_plan_review` and `out_of_scope` boundaries, and finish via `muselink_submit_result`."
                    .into(),
            );
        }
        lines.push("- If a managed worktree blocks git commit (index.lock), keep verified edits and call muselink_submit_result without releasing the task. MuseLink independently checks Git evidence and commits locally on the task branch if safe, without merge or push.".into());
        lines.join("\n")
    }

    fn launch_cli_for_task(
        &self,
        selection: crate::core::cli_model::Selection,
        task: &TaskDetailView,
        tool: LocalCliTool,
        permission_mode: CliPermissionMode,
        reservation: AutoDispatchReservation,
    ) -> Result<CliRunView, String> {
        if task.direction == crate::core::agent_tasks::model::TaskDirection::AgentToMuse {
            return Err("reverse handoff tasks cannot be executed by a local CLI".into());
        }
        if task.status != crate::core::agent_tasks::AgentTaskStatus::Queued {
            return Err("task is not waiting to be claimed".into());
        }
        let snap = self.agent_tasks.snapshot();
        if !snap.enabled || !snap.mcp_running {
            return Err("local Agent collaboration service is not running".into());
        }
        let prepared = self
            .agent_tasks
            .prepare_managed_worktree_for_cli(&task.task_id)
            .map_err(|e| e.message().to_owned())?;
        let cwd = prepared.effective_cwd;
        let cwd_display = cwd.to_string_lossy();
        let prompt = Self::build_cli_pickup_prompt_parts(
            tool,
            &task.task_id,
            &task.spec.title,
            &cwd_display,
            task.previous_attempt.is_some()
                || task.auto_continue_pending
                || task.auto_continue_count > 0,
            task.effective_require_plan_review
                && task.plan.as_ref().is_none_or(|p| p.approved != Some(true)),
        );
        let run_timeout = Duration::from_secs(task.spec.timeout_sec.clamp(60, 7200));
        let view = self.cli_runner.start_selected(
            selection,
            Arc::downgrade(&self.agent_tasks),
            reservation,
            || {
                if task
                    .effective_target_worker
                    .is_some_and(|target| target != TargetWorker::from(tool))
                {
                    return Err(AutoStartError::RouteChanged);
                }
                let access = self.access.legacy_requests.read().unwrap();
                let route = self.agent_tasks.cli_route_guard(
                    &task.task_id,
                    task.routing_generation,
                    task.effective_target_worker,
                    prepared.last_change_seq,
                    false,
                )?;
                Ok((route, access))
            },
            cwd,
            prompt,
            permission_mode,
            run_timeout,
        )?;
        self.logs.runtime_event(
            RuntimeLogCategory::Service,
            "info",
            &format!(
                "Started managed {} CLI run for task {}",
                tool.label(),
                task.task_id
            ),
        );
        Ok(view)
    }

    fn localize_task_override_error(err: &crate::core::agent_tasks::TaskError) -> String {
        match err.message() {
            "task changed; refresh and retry" => msg(
                "任务状态或执行人已变更，请刷新后重试",
                "Task changed; refresh and retry",
                "タスクの状態または担当ツールが変更されました。更新してから再試行してください",
                "작업 상태 또는 담당 도구가 변경되었습니다. 새로고침 후 다시 시도하세요",
            ),
            "stop or requeue active task before overriding worker" => msg(
                "请先停止当前执行或重新入队后再更改执行工具",
                "Stop or requeue the active task before overriding its worker",
                "実行ツールを変更する前に、進行中の実行を停止するか再キューしてください",
                "실행 도구를 변경하기 전에 진행 중인 실행을 중지하거나 다시 대기열에 넣으세요",
            ),
            "cannot override an archived task or reverse handoff" => msg(
                "已归档任务或逆向交接不支持更改执行工具",
                "Cannot override an archived task or reverse handoff",
                "アーカイブ済みタスクや逆方向ハンドオフの担当ツールは変更できません",
                "보관된 작업이나 역방향 핸드오프의 실행 도구는 변경할 수 없습니다",
            ),
            "task is being deleted" => msg(
                "任务正在删除中，无法操作",
                "Task is currently being deleted",
                "タスクは現在削除中のため操作できません",
                "작업이 현재 삭제 중이라 처리할 수 없습니다",
            ),
            other => other.to_owned(),
        }
    }

    pub fn override_agent_task_worker(
        &self,
        task_id: &str,
        new_tool: Option<TargetWorker>,
        expected_change_seq: u64,
    ) -> Result<TaskDetailView, String> {
        let task = self
            .agent_tasks
            .override_task_worker_if_idle(
                task_id,
                new_tool,
                expected_change_seq,
                "desktop:local",
                || {
                    !self
                        .cli_runner
                        .active_task_ids()
                        .iter()
                        .any(|id| id == task_id)
                },
            )
            .map_err(|err| Self::localize_task_override_error(&err))?;
        self.status.send_modify(|_| {});
        // finish() also notifies the background scheduler.
        if task.status == crate::core::agent_tasks::AgentTaskStatus::Queued {
            self.schedule_auto_cli_dispatch();
        }
        Ok(task)
    }

    pub fn run_agent_task_with_cli(
        &self,
        model: Option<&str>,
        effort: Option<&str>,
        task_id: &str,
        tool: Option<LocalCliTool>,
        expected_change_seq: Option<u64>,
    ) -> Result<CliRunView, String> {
        let task = self
            .agent_tasks
            .get_task_detail(task_id)
            .ok_or_else(|| "task not found".to_owned())?;
        if expected_change_seq.is_some_and(|seq| task.last_change_seq != seq) {
            return Err(msg(
                "任务状态或执行人已变更，请刷新后重试",
                "Task changed; refresh and retry",
                "タスクの状態または担当ツールが変更されました。更新してから再試行してください",
                "작업 상태 또는 담당 도구가 변경되었습니다. 새로고침 후 다시 시도하세요",
            ));
        }
        let desktop = self.desktop_state();
        let detected = self.cli_runner.detected_tools();
        let chosen = if let Some(explicit) = tool {
            explicit
        } else if let Some(target) = task.effective_target_worker {
            match target.as_managed_cli() {
                Some(managed) => managed,
                None => {
                    return Err(msgf(
                        "该任务指定由 {} 通过本机 MCP 接手，请复制任务指令发给对应客户端，或先改派给本机托管工具",
                        "This task is assigned to {} via local MCP. Copy the task prompt for that client, or reassign it to a managed local CLI first.",
                        "このタスクはローカル MCP 経由で {} に割り当てられています。タスク指示をコピーして該当クライアントへ渡すか、管理対象のローカル CLI へ変更してください",
                        "이 작업은 로컬 MCP를 통해 {}에 지정되어 있습니다. 작업 지시를 복사해 해당 클라이언트에 전달하거나 로컬 관리형 CLI로 먼저 변경하세요",
                        &[&target.label()],
                    ));
                }
            }
        } else {
            desktop
                .agent_task_auto_run_tool
                .or_else(|| detected.iter().find(|t| t.available).map(|t| t.tool))
                .ok_or_else(|| {
                    msg(
                        "未检测到已安装的 Claude Code、Codex 或 Antigravity 命令行工具",
                        "No supported local CLI tool (Claude Code, Codex, or Antigravity) was detected on this computer",
                        "Claude Code・Codex・Antigravity のいずれの CLI も見つかりませんでした",
                        "이 컴퓨터에서 Claude Code, Codex 또는 Antigravity CLI를 찾지 못했습니다",
                    )
                })?
        };
        // Verify the chosen tool is currently available before writing any persistent worker override.
        if let Some(item) = detected.iter().find(|t| t.tool == chosen)
            && !item.available
        {
            if let Some(ref custom_err) = item.custom_path_error {
                return Err(custom_err.clone());
            }
            return Err(format!(
                "{} CLI is not installed or not found in PATH",
                chosen.label()
            ));
        }
        let mut selection = crate::core::cli_model::select_with_effort(
            desktop.agent_task_cli_models.get(&chosen),
            model,
            desktop.agent_task_cli_efforts.get(&chosen),
            effort,
        )?;
        if let Some(validated) = crate::core::cli_model::validate_effort_for_launch(
            chosen,
            selection.model.as_deref(),
            selection.effort.take(),
        ) {
            selection.effort = Some(validated);
        } else {
            selection.effort_source = "cli";
        }
        if task.status != crate::core::agent_tasks::AgentTaskStatus::Queued {
            return Err("task is not waiting to be claimed".into());
        }
        let chosen_target = TargetWorker::from(chosen);
        let override_needed = task
            .effective_target_worker
            .is_some_and(|target| target != chosen_target);
        let generation = task
            .routing_generation
            .saturating_add(u64::from(override_needed));
        // Reserve before recording an override: its change notification can
        // otherwise start an automatic run ahead of the user's one-shot run.
        let reservation = self
            .cli_runner
            .reserve_manual(task_id, chosen, generation)?;
        let task = if override_needed {
            self.agent_tasks
                .override_task_worker(
                    task_id,
                    Some(chosen_target),
                    task.last_change_seq,
                    "desktop:local",
                )
                .map_err(|err| Self::localize_task_override_error(&err))?
        } else {
            task
        };
        self.launch_cli_for_task(
            selection,
            &task,
            chosen,
            desktop.agent_task_cli_permission_mode,
            reservation,
        )
    }

    pub fn stop_agent_task_cli_run(&self, task_id: &str) -> bool {
        let stopped = self.cli_runner.stop_run(task_id);
        self.agent_tasks.clear_managed_cli_session(task_id, None);
        if stopped {
            self.status.send_modify(|_| {});
        }
        stopped
    }

    fn reconcile_terminal_cli_runs(&self) {
        for task_id in self.cli_runner.active_task_ids() {
            if self.agent_tasks.is_task_terminal(&task_id) {
                self.cli_runner.stop_terminal_run(&task_id);
            }
        }
    }

    fn launch_auto_cli_for_candidate(
        &self,
        candidate: &QueuedAutoDispatchCandidate,
        tool: LocalCliTool,
        reservation: AutoDispatchReservation,
    ) -> Result<CliRunView, AutoStartError> {
        let prepared = self
            .agent_tasks
            .prepare_cli_workspace(&candidate.task_id, Some(candidate.last_change_seq))
            .map_err(|e| AutoStartError::Failed(e.message().to_owned()))?;
        let cwd = prepared.effective_cwd;
        let cwd_display = cwd.to_string_lossy();
        let prompt = Self::build_cli_pickup_prompt_parts(
            tool,
            &candidate.task_id,
            &candidate.title,
            &cwd_display,
            candidate.is_resume,
            candidate.effective_require_plan_review,
        );
        let run_timeout = Duration::from_secs(candidate.timeout_sec.clamp(60, 7200));
        let desktop_snap = self.desktop_state();
        let mut selection = crate::core::cli_model::select_with_effort(
            desktop_snap.agent_task_cli_models.get(&tool),
            None,
            desktop_snap.agent_task_cli_efforts.get(&tool),
            None,
        )
        .map_err(AutoStartError::Failed)?;
        if let Some(validated) = crate::core::cli_model::validate_effort_for_launch(
            tool,
            selection.model.as_deref(),
            selection.effort.take(),
        ) {
            selection.effort = Some(validated);
        } else {
            selection.effort_source = "cli";
        }
        let view = self.cli_runner.start_auto_selected(
            selection,
            Arc::downgrade(&self.agent_tasks),
            reservation,
            candidate.queued_seq,
            || {
                // Lock order for the short promotion: access, task, desktop, runner.
                let access = self.access.legacy_requests.read().unwrap();
                let route = self.agent_tasks.cli_route_guard(
                    &candidate.task_id,
                    candidate.routing_generation,
                    candidate.target_worker,
                    prepared.last_change_seq,
                    true,
                )?;
                let latest = self.desktop.read().unwrap();
                let expected_tool = match candidate.target_worker {
                    Some(target) => target.as_managed_cli(),
                    None if candidate.is_resume => Some(tool),
                    None => latest.agent_task_auto_run_tool,
                };
                if self.exiting.load(Ordering::Acquire)
                    || self.maintenance.load(Ordering::Acquire)
                    || !latest.agent_tasks_enabled
                    || !latest.agent_task_auto_run_enabled
                    || expected_tool != Some(tool)
                    || !latest.effective_allowed_auto_tools().contains(&tool)
                    || latest.agent_task_cli_permission_mode
                        != desktop_snap.agent_task_cli_permission_mode
                    || latest.agent_task_cli_paths.get(&tool)
                        != desktop_snap.agent_task_cli_paths.get(&tool)
                    || !self
                        .cli_runner
                        .cached_detected_tools()
                        .iter()
                        .any(|d| d.tool == tool && d.available)
                {
                    return Err(AutoStartError::RouteChanged);
                }
                Ok((latest, route, access))
            },
            cwd,
            prompt,
            desktop_snap.agent_task_cli_permission_mode,
            run_timeout,
        )?;
        self.logs.runtime_event(
            RuntimeLogCategory::Service,
            "info",
            &format!(
                "Started managed {} CLI run for task {}",
                tool.label(),
                candidate.task_id
            ),
        );
        Ok(view)
    }

    fn trigger_auto_cli_dispatch_coalesced(self: &Arc<Self>) {
        if self.exiting.load(Ordering::Acquire) || self.maintenance.load(Ordering::Acquire) {
            return;
        }
        {
            let desktop = self.desktop.read().unwrap();
            if !desktop.agent_tasks_enabled || !desktop.agent_task_auto_run_enabled {
                return;
            }
        }
        // Both flags participate in one handoff: the last reader must observe dirty
        // or the producer must observe the released running slot.
        self.auto_dispatch_dirty.store(true, Ordering::SeqCst);
        if self
            .auto_dispatch_running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        // Own the flag before spawning so cancellation before the first poll also resets it.
        struct RunningReset(Arc<ServiceController>);
        impl Drop for RunningReset {
            fn drop(&mut self) {
                self.0.auto_dispatch_running.store(false, Ordering::SeqCst);
            }
        }
        let ctrl = self.clone();
        let mut guard = RunningReset(ctrl.clone());
        tauri::async_runtime::spawn(async move {
            let _ = tauri::async_runtime::spawn_blocking(move || {
                loop {
                    while ctrl.auto_dispatch_dirty.swap(false, Ordering::SeqCst) {
                        if ctrl.exiting.load(Ordering::Acquire)
                            || ctrl.maintenance.load(Ordering::Acquire)
                        {
                            return;
                        }
                        ctrl.schedule_auto_cli_dispatch();
                    }
                    drop(guard);
                    // Re-check after releasing the slot so a concurrent signal is not stranded.
                    if !ctrl.auto_dispatch_dirty.load(Ordering::SeqCst)
                        || ctrl
                            .auto_dispatch_running
                            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                            .is_err()
                    {
                        break;
                    }
                    guard = RunningReset(ctrl.clone());
                }
            })
            .await;
        });
    }

    fn schedule_auto_cli_dispatch(&self) {
        if self.exiting.load(Ordering::Acquire) || self.maintenance.load(Ordering::Acquire) {
            return;
        }
        let desktop = self.desktop_state();
        let allowed = desktop.effective_allowed_auto_tools();
        if !desktop.agent_tasks_enabled
            || !desktop.agent_task_auto_run_enabled
            || allowed.is_empty()
            || !self.agent_tasks.cli_dispatch_enabled()
        {
            return;
        }
        if !self
            .cli_runner
            .check_capacity_or_register_wait(MAX_CONCURRENT_AUTO_RUNS)
        {
            return;
        }
        let detected = self.cli_runner.cached_detected_tools();
        let active_now = self.cli_runner.active_count();
        let mut remaining_slots = MAX_CONCURRENT_AUTO_RUNS.saturating_sub(active_now);
        let mut resume_tools: std::collections::HashMap<String, LocalCliTool> =
            std::collections::HashMap::new();
        for (resume_id, persisted_tool, persisted_clean_exit) in
            self.agent_tasks.list_managed_auto_continue_candidates()
        {
            if remaining_slots == 0 {
                break;
            }
            let Some(mem_tool) = self.cli_runner.can_auto_continue(&resume_id) else {
                continue;
            };
            // After restart (no in-memory run record), require persisted clean-exit evidence for this generation.
            if mem_tool.is_none() && !persisted_clean_exit {
                continue;
            }
            let Some(preferred) = mem_tool
                .or_else(|| persisted_tool.as_deref().and_then(LocalCliTool::from_key))
                .or(desktop.agent_task_auto_run_tool)
            else {
                continue;
            };
            if !allowed.contains(&preferred)
                || !detected.iter().any(|d| d.tool == preferred && d.available)
            {
                continue;
            }
            if matches!(
                self.agent_tasks
                    .prepare_auto_continue_if_eligible(&resume_id),
                Ok(true)
            ) {
                resume_tools.insert(resume_id, preferred);
                remaining_slots = remaining_slots.saturating_sub(1);
            }
        }
        let mut earliest: Option<Instant> = None;
        let mut retry_route = false;
        for candidate in self.agent_tasks.list_queued_auto_dispatch_candidates() {
            let Some(tool) = (match candidate.target_worker {
                Some(target) => target.as_managed_cli(),
                None if candidate.is_resume => resume_tools
                    .get(&candidate.task_id)
                    .copied()
                    .or_else(|| self.cli_runner.clean_exited_tool(&candidate.task_id))
                    .or(desktop.agent_task_auto_run_tool),
                None => desktop.agent_task_auto_run_tool,
            }) else {
                continue;
            };
            if !allowed.contains(&tool) || !detected.iter().any(|d| d.tool == tool && d.available) {
                continue;
            }
            // The reservation is the only cross-call exclusion during worktree I/O.
            let result = self
                .cli_runner
                .reserve_auto_dispatch(
                    &candidate.task_id,
                    tool,
                    candidate.routing_generation,
                    candidate.queued_seq,
                    MAX_CONCURRENT_AUTO_RUNS,
                )
                .and_then(|slot| self.launch_auto_cli_for_candidate(&candidate, tool, slot));
            match result {
                Ok(_) => {}
                Err(AutoStartError::AtCapacity) => {
                    break;
                }
                Err(AutoStartError::ToolCooldown(until)) => {
                    earliest = Some(earliest.map_or(until, |old| old.min(until)));
                }
                Err(AutoStartError::RouteChanged) => retry_route = true,
                Err(
                    AutoStartError::AlreadyActive
                    | AutoStartError::AlreadyDispatched
                    | AutoStartError::RetryExhausted,
                ) => continue,
                Err(AutoStartError::Failed(_)) => {
                    self.logs.runtime_event(
                        RuntimeLogCategory::Internal,
                        "warn",
                        &format!(
                            "Auto-dispatch preflight failed for task {}",
                            candidate.task_id
                        ),
                    );
                }
            }
        }
        if retry_route {
            // A change notification may have arrived while its old slot was held.
            self.wake_dispatch_at(Instant::now());
        } else if let Some(until) = earliest {
            self.wake_dispatch_at(until);
        }
    }

    fn wake_dispatch_at(&self, until: Instant) {
        let Some(owner) = self.dispatch_owner.get().cloned() else {
            return;
        };
        let (tx, cancelled) = tokio::sync::oneshot::channel();
        {
            let mut wake = self.cooldown_wake.lock().unwrap();
            if wake.as_ref().is_some_and(|(old, _)| *old <= until) {
                return;
            }
            // Dropping the previous sender cancels its later timer.
            *wake = Some((until, tx));
        }
        tauri::async_runtime::spawn(async move {
            tokio::select! {
                _ = cancelled => return,
                _ = tokio::time::sleep_until(until.into()) => {}
            }
            let Some(ctrl) = owner.upgrade() else { return };
            {
                let mut wake = ctrl.cooldown_wake.lock().unwrap();
                if !wake.as_ref().is_some_and(|(at, _)| *at == until) {
                    return;
                }
                *wake = None;
            }
            let _ = tauri::async_runtime::spawn_blocking(move || ctrl.schedule_auto_cli_dispatch())
                .await;
        });
    }

    pub async fn get_local_mcp_config(&self) -> LocalMcpConfigView {
        let snap = self.agent_tasks.snapshot();
        LocalMcpConfigView {
            enabled: snap.enabled,
            running: snap.mcp_running,
            port: snap.mcp_port,
            endpoint: snap.mcp_endpoint,
            token: self.local_mcp.token_secret(),
            token_hint: self.local_mcp.token_hint(),
            default_workspace_mode: snap.default_workspace_mode,
        }
    }

    pub async fn rotate_local_mcp_token(&self) -> Result<LocalMcpConfigView, String> {
        let next = self.local_mcp.rotate_token()?;
        self.api.audit().protect_secret(&next);
        self.logs.protect_secret(&next);
        self.agent_tasks.clear_mcp_clients();
        let snap = self.agent_tasks.snapshot();
        self.agent_tasks.set_mcp_status(
            snap.mcp_running,
            snap.mcp_port,
            Some(self.local_mcp.token_hint()),
        );
        self.status.send_modify(|_| {});
        Ok(self.get_local_mcp_config().await)
    }

    pub fn remove_mcp_client(&self, client_id: &str) {
        self.agent_tasks.remove_mcp_client(client_id);
        self.status.send_modify(|_| {});
    }

    pub fn clear_mcp_clients(&self) {
        self.agent_tasks.clear_mcp_clients();
        self.status.send_modify(|_| {});
    }

    pub fn desktop_task(&self, task: TaskDetailView) -> crate::core::cli_model::DesktopTask {
        let cli_executions = self.agent_tasks.executions(&task.task_id);
        let mcp_reported_model = self.agent_tasks.mcp_reported_model(&task.task_id);
        let cli_interrupted = crate::core::cli_model::interrupted(
            task.status,
            task.worker.as_ref(),
            task.handoff_count,
            &cli_executions,
        );
        crate::core::cli_model::DesktopTask {
            cli_executions,
            cli_interrupted,
            mcp_reported_model,
            task,
        }
    }

    pub fn list_agent_tasks(&self, space_id: Option<&str>) -> Vec<TaskDetailView> {
        self.agent_tasks.list_space_tasks(space_id)
    }

    pub fn list_agent_tasks_with_options(
        &self,
        space_id: Option<&str>,
        include_archived: bool,
        include_disk_usage: bool,
    ) -> Vec<TaskDetailView> {
        self.agent_tasks.list_space_tasks_with_options(
            space_id,
            include_archived,
            include_disk_usage,
        )
    }

    pub fn list_agent_tasks_for_notifications(&self) -> Vec<TaskDetailView> {
        self.agent_tasks.list_tasks_for_notifications()
    }

    pub fn get_agent_task(&self, task_id: &str) -> Option<TaskDetailView> {
        self.agent_tasks.get_task_detail(task_id)
    }

    pub fn decide_agent_task_approval(
        &self,
        task_id: &str,
        approve: bool,
        reason: Option<&str>,
    ) -> Result<AgentTaskStatusView, String> {
        let view = self
            .agent_tasks
            .decide_approval(task_id, approve, "desktop:local", reason)
            .map_err(|e| Self::localize_task_delete_error(&e))?;
        self.status.send_modify(|_| {});
        Ok(view)
    }

    pub fn reply_agent_task(
        &self,
        task_id: &str,
        req: AgentTaskReplyRequest,
    ) -> Result<AgentTaskStatusView, String> {
        let is_review_action = matches!(
            req.action,
            crate::core::agent_tasks::model::AgentTaskReplyAction::ApprovePlan
                | crate::core::agent_tasks::model::AgentTaskReplyAction::RejectPlan
                | crate::core::agent_tasks::model::AgentTaskReplyAction::Accept
                | crate::core::agent_tasks::model::AgentTaskReplyAction::RequestRevision
        );
        if is_review_action && req.expected_review_seq.is_none() {
            return Err(
                "review version is required; refresh to inspect the latest submission".to_owned(),
            );
        }
        let view = self
            .agent_tasks
            .reply_task(None, "desktop:local", task_id, req)
            .map_err(|e| e.message().to_owned())?;
        self.status.send_modify(|_| {});
        Ok(view)
    }

    pub fn post_agent_task_message(
        &self,
        task_id: &str,
        message: &str,
    ) -> Result<TaskDetailView, String> {
        self.reply_agent_task(
            task_id,
            AgentTaskReplyRequest {
                action: crate::core::agent_tasks::model::AgentTaskReplyAction::Comment,
                message: Some(message.into()),
                ..Default::default()
            },
        )?;
        self.get_agent_task(task_id)
            .ok_or_else(|| "task not found".to_owned())
    }

    pub fn requeue_agent_task(
        &self,
        task_id: &str,
        reason: Option<&str>,
        progress_summary: Option<&str>,
        expected_change_seq: Option<u64>,
    ) -> Result<TaskDetailView, String> {
        // 先完成参数校验、版本冲突检查与状态流转，确认成功后再停止对应 CLI 运行，
        // 避免超长备注失败或旧弹窗版本冲突时误发取消信号。
        self.agent_tasks
            .requeue_task_with_progress_checked(
                task_id,
                "desktop:local",
                reason
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("handed off by user to another agent"),
                progress_summary.map(str::trim).filter(|s| !s.is_empty()),
                expected_change_seq,
            )
            .map_err(|e| e.message().to_owned())?;
        self.cli_runner.stop_run(task_id);
        self.status.send_modify(|_| {});
        self.get_agent_task(task_id)
            .ok_or_else(|| "task not found".to_owned())
    }

    pub fn unblock_agent_task(&self, task_id: &str) -> Result<TaskDetailView, String> {
        let detail = self
            .agent_tasks
            .unblock_task(task_id, "desktop:local")
            .map_err(|e| e.message().to_owned())?;
        self.status.send_modify(|_| {});
        Ok(detail)
    }

    pub fn cancel_agent_task(
        &self,
        task_id: &str,
        reason: Option<&str>,
    ) -> Result<AgentTaskStatusView, String> {
        self.cli_runner.stop_run(task_id);
        let view = self
            .agent_tasks
            .cancel_task(None, "desktop:local", task_id, reason)
            .map_err(|e| Self::localize_task_delete_error(&e))?;
        self.status.send_modify(|_| {});
        Ok(view)
    }

    pub fn create_task_space(
        &self,
        name: &str,
        description: Option<&str>,
        governance: Option<SpaceGovernanceInput>,
    ) -> Result<TaskSpace, String> {
        let space = self
            .agent_tasks
            .create_space_with_governance(name, description, governance)
            .map_err(|e| e.message().to_owned())?;
        self.status.send_modify(|_| {});
        Ok(space)
    }

    pub fn set_task_space_policy(
        &self,
        space_id: &str,
        policy: Option<SpacePolicy>,
    ) -> Result<TaskSpace, String> {
        let space = self
            .agent_tasks
            .set_space_policy(space_id, policy)
            .map_err(|e| e.to_string())?;
        self.status.send_modify(|_| {});
        Ok(space)
    }

    pub fn batch_accept_agent_tasks(
        &self,
        items: &[crate::core::agent_tasks::BatchAcceptItem],
        note: Option<&str>,
    ) -> Result<BatchAcceptOutcome, String> {
        let outcome = self
            .agent_tasks
            .batch_accept_tasks(items, "desktop:local", note)
            .map_err(|e| e.to_string())?;
        if !outcome.accepted_ids.is_empty() {
            self.status.send_modify(|_| {});
        }
        Ok(outcome)
    }

    pub fn rename_task_space(
        &self,
        space_id: &str,
        name: &str,
        archived: Option<bool>,
    ) -> Result<TaskSpace, String> {
        let space = self
            .agent_tasks
            .rename_space(space_id, name, archived)
            .map_err(|e| e.message().to_owned())?;
        self.status.send_modify(|_| {});
        Ok(space)
    }

    pub fn update_task_space(
        &self,
        space_id: &str,
        name: Option<&str>,
        description: Option<&str>,
        governance: Option<SpaceGovernanceInput>,
        policy: Option<SpacePolicy>,
        update_policy: bool,
    ) -> Result<TaskSpace, String> {
        let space = self
            .agent_tasks
            .update_space_with_governance_and_policy(
                space_id,
                name,
                description,
                governance,
                policy,
                update_policy,
            )
            .map_err(|e| e.message().to_owned())?;
        self.status.send_modify(|_| {});
        Ok(space)
    }

    pub fn move_task_to_space(&self, task_id: &str, space_id: &str) -> Result<(), String> {
        self.agent_tasks
            .move_task_to_space(task_id, space_id)
            .map_err(|e| e.message().to_owned())?;
        self.status.send_modify(|_| {});
        Ok(())
    }

    pub fn merge_task_worktree(&self, task_id: &str) -> Result<String, String> {
        let out = self
            .agent_tasks
            .merge_worktree(task_id)
            .map_err(|e| Self::localize_task_delete_error(&e))?;
        self.status.send_modify(|_| {});
        Ok(out)
    }

    pub fn discard_task_worktree(
        &self,
        task_id: &str,
        force_unmerged: bool,
        expected_change_seq: Option<u64>,
    ) -> Result<(), String> {
        self.agent_tasks
            .discard_worktree_with_options(task_id, force_unmerged, expected_change_seq)
            .map_err(|e| Self::localize_task_delete_error(&e))?;
        self.status.send_modify(|_| {});
        Ok(())
    }

    pub fn set_agent_task_archived(
        &self,
        task_id: &str,
        archived: bool,
    ) -> Result<TaskDetailView, String> {
        let view = self
            .agent_tasks
            .set_task_archived(task_id, archived)
            .map_err(|e| Self::localize_task_delete_error(&e))?;
        self.status.send_modify(|_| {});
        Ok(view)
    }

    fn localize_task_delete_error(err: &crate::core::agent_tasks::TaskError) -> String {
        let raw = err.message();
        if let Some(kind) = raw.strip_prefix("worktree_patch_unsupported:") {
            return match kind {
                "detached_or_switched_head" => msg(
                    "隔离副本当前处于分离 HEAD 或已切换至其他分支，无法无损导出补丁，已保留副本与分支。请先在副本中核对提交，或关闭「同时清理隔离代码副本」仅移走任务记录。",
                    "The isolated worktree is on a detached HEAD or a different branch, so a lossless patch cannot be exported; both the worktree and branch were kept. Inspect the commits first, or turn off \"Also remove isolated worktree\" to recycle only the task record.",
                    "独立コピーが detached HEAD または別ブランチに切り替わっているためパッチを無損失出力できず、ワークツリーとブランチを保持しました。先にコミットを確認するか、「独立コピーも削除」をオフにしてタスク記録のみ削除してください。",
                    "격리 복사본이 detached HEAD 상태이거나 다른 브랜치로 전환되어 무손실 패치를 내보낼 수 없어 복사본과 브랜치를 유지했습니다. 먼저 커밋을 확인하거나 '격리 복사본 함께 정리'를 끄고 작업 기록만 삭제하세요.",
                ),
                "staged_and_unstaged" | "unmerged_index" => msg(
                    "隔离副本包含冲突或同时存在暂存区与工作区修改，无法无损导出纯文本补丁，已保留副本。可关闭「同时清理隔离代码副本」仅移走任务记录，或先在副本中核对并清理后再删除。",
                    "The isolated worktree has merge conflicts or both staged and unstaged changes that cannot be exported losslessly as a single patch, so the worktree was kept. Turn off \"Also remove isolated worktree\" to recycle only the task record, or inspect and clean up the worktree first.",
                    "独立コピーに競合またはステージ済みと未ステージの両方の変更が含まれるため、単一パッチとして無損失出力できずワークツリーを保持しました。「独立コピーも削除」をオフにしてタスク記録のみ削除するか、先にコピーを確認・整理してから削除してください。",
                    "격리 복사본에 충돌 또는 스테이징과 작업 트리의 이중 변경이 포함되어 무손실 패치로 내보낼 수 없어 복사본을 유지했습니다. '격리 복사본 함께 정리'를 끄고 작업 기록만 삭제하거나 먼저 복사본을 확인·정리한 뒤 삭제하세요.",
                ),
                _ => msg(
                    "隔离副本包含未跟踪、二进制或非 UTF-8 改动，无法无损导出纯文本补丁，已保留副本。可关闭「同时清理隔离代码副本」仅移走任务记录，或先在详情中确认并强制丢弃副本后再删除。",
                    "The isolated worktree contains untracked, binary, or non-UTF-8 changes that cannot be exported as a lossless text patch, so the worktree was kept. Turn off \"Also remove isolated worktree\" to recycle only the task record, or inspect and explicitly discard the worktree first.",
                    "独立コピーに未追跡・バイナリ・非 UTF-8 の変更が含まれるためテキストパッチを完全出力できず、ワークツリーを保持しました。「独立コピーも削除」をオフにしてタスク記録のみ削除するか、先に詳細画面で確認してコピーを破棄してから削除してください。",
                    "격리 복사본에 미추적·바이너리·비 UTF-8 변경 사항이 있어 무손실 텍스트 패치를 내보낼 수 없어 복사본을 유지했습니다. '격리 복사본 함께 정리'를 끄고 작업 기록만 삭제하거나, 먼저 상세 화면에서 확인 후 복사본을 폐기한 뒤 삭제하세요.",
                ),
            };
        }
        if raw.starts_with("worktree_patch_transient:") {
            return msg(
                "导出隔离副本补丁时 Git 超时或执行失败，为保护改动已保留副本。请稍后重试，或关闭「同时清理隔离代码副本」仅移走任务记录。",
                "Git timed out or failed while exporting the isolated worktree patch, so the worktree was kept to protect your changes. Retry later, or turn off \"Also remove isolated worktree\" to recycle only the task record.",
                "独立コピーのパッチ出力中に Git がタイムアウトまたは失敗したため、変更保護のためワークツリーを保持しました。時間をおいて再試行するか、「独立コピーも削除」をオフにしてタスク記録のみ削除してください。",
                "격리 복사본 패치를 내보내는 중 Git이 시간 초과되었거나 실패하여 변경 사항 보호를 위해 복사본을 유지했습니다. 잠시 후 다시 시도하거나 '격리 복사본 함께 정리'를 끄고 작업 기록만 삭제하세요.",
            );
        }
        match raw {
            "worktree_discard_has_unmerged" => msg(
                "隔离副本中仍有未合并的新增改动，已阻止安全清理。请刷新查看改动，或明确选择放弃未合并改动后再清理。",
                "The isolated worktree still has unmerged changes, so safe cleanup was blocked. Refresh to inspect the changes, or explicitly discard unmerged changes.",
                "独立コピーに未マージの変更が残っているため安全なクリーンアップを中止しました。更新して変更を確認するか、未マージ変更の破棄を明示的に選択してください。",
                "격리 복사본에 병합되지 않은 변경 사항이 남아 있어 안전 정리가 차단되었습니다. 새로고침해 변경 사항을 확인하거나 미병합 변경 폐기를 명시적으로 선택하세요.",
            ),
            "task is not awaiting approval" => msg(
                "该任务已完成确认或状态已变更，正在同步最新状态",
                "This task is no longer awaiting approval; syncing latest status",
                "このタスクはすでに確認済みか状態が変更されています。最新状態を同期しています",
                "이 작업은 이미 확인되었거나 상태가 변경되었습니다. 최신 상태를 동기화하는 중입니다",
            ),
            "task is already being deleted" | "task is being deleted" => msg(
                "任务正在删除中，请稍候",
                "Task is already being deleted",
                "タスクは現在削除中です",
                "작업이 이미 삭제 중입니다",
            ),
            "another worktree operation is in progress for this task" => msg(
                "该任务正在执行另一项隔离副本操作，请稍候重试",
                "Another worktree operation is already in progress for this task; retry shortly",
                "このタスクでは別の独立コピー操作が進行中です。少し待ってから再試行してください",
                "이 작업에서 다른 격리 복사본 작업이 진행 중입니다. 잠시 후 다시 시도하세요",
            ),
            "task changed; refresh and retry" | "task changed during deletion; retry" => msg(
                "任务状态刚刚发生变更，请刷新后重试",
                "Task state changed; refresh and retry",
                "タスクの状態が変更されました。更新してから再試行してください",
                "작업 상태가 변경되었습니다. 새로고침 후 다시 시도하세요",
            ),
            other => other.to_owned(),
        }
    }

    pub fn delete_agent_task_to_trash(
        &self,
        task_id: &str,
        include_worktree: bool,
        force_unmerged_worktree: bool,
    ) -> Result<TaskDeleteOutcome, String> {
        let out = self
            .agent_tasks
            .delete_task_to_trash(task_id, include_worktree, force_unmerged_worktree)
            .map_err(|e| Self::localize_task_delete_error(&e))?;
        self.status.send_modify(|_| {});
        Ok(out)
    }

    pub fn purge_archived_agent_tasks(
        &self,
        space_id: Option<&str>,
        include_unmerged_worktrees: bool,
    ) -> PurgeArchivedOutcome {
        let out = self
            .agent_tasks
            .purge_archived_tasks(space_id, include_unmerged_worktrees);
        self.status.send_modify(|_| {});
        out
    }

    pub fn delete_task_space(&self, space_id: &str) -> Result<(), String> {
        self.agent_tasks
            .delete_space(space_id)
            .map_err(|e| Self::localize_task_delete_error(&e))?;
        self.status.send_modify(|_| {});
        Ok(())
    }

    pub fn set_task_space_archived(
        &self,
        space_id: &str,
        archived: bool,
    ) -> Result<TaskSpace, String> {
        let space = self
            .agent_tasks
            .set_space_archived(space_id, archived)
            .map_err(|e| e.message().to_owned())?;
        self.status.send_modify(|_| {});
        Ok(space)
    }

    pub fn delete_archived_space_to_trash(
        &self,
        space_id: &str,
        include_unmerged_worktrees: bool,
    ) -> Result<PurgeArchivedOutcome, String> {
        let out = self
            .agent_tasks
            .delete_archived_space_to_trash(space_id, include_unmerged_worktrees)
            .map_err(|e| e.message().to_owned())?;
        self.status.send_modify(|_| {});
        Ok(out)
    }

    pub fn handoff_dir_for_task(&self, task_id: &str) -> Result<std::path::PathBuf, String> {
        self.agent_tasks
            .handoff_dir_for_task(task_id)
            .map_err(|e| e.message().to_owned())
    }

    pub fn get_agent_task_diff(
        &self,
        task_id: &str,
    ) -> Result<Vec<crate::core::agent_tasks::TaskFileDiff>, String> {
        self.agent_tasks
            .get_task_file_diffs(task_id)
            .map_err(|e| e.message().to_owned())
    }

    pub fn read_task_handoff_preview(
        &self,
        task_id: &str,
        rel_path: &str,
    ) -> Result<crate::core::agent_tasks::HandoffFilePreview, String> {
        self.agent_tasks
            .preview_handoff_file(task_id, rel_path)
            .map_err(|e| e.message().to_owned())
    }

    pub async fn recheck_sandbox(&self) -> bool {
        // 先在阻塞线程池执行探针，避免持异步锁阻塞 Tokio worker。
        let revision = self.exec.begin_probe();
        let probe = Self::probe_sandbox_async().await;
        let _operation = self.runtime.lock().await;
        let available = self
            .exec
            .apply_probe(revision, probe)
            .unwrap_or_else(|| self.exec.cached_probe().is_some());
        self.status.send_modify(|_| {});
        available
    }

    pub async fn set_exec_enabled(&self, enabled: bool) -> Result<(), String> {
        if enabled && !crate::core::sandbox::platform_exec_supported() {
            return Err(msg(
                "当前平台暂未开放本机命令执行",
                "Local command execution is not yet enabled on this platform",
                "ローカルコマンド実行はこのプラットフォームではまだ利用できません",
                "이 플랫폼에서는 아직 로컬 명령 실행을 지원하지 않습니다",
            ));
        }
        // Only claim a probe revision when actually probing; disabling execution
        // must never invalidate an unrelated concurrent `recheck_sandbox()`.
        let probe_with_rev = if enabled {
            let revision = self.exec.begin_probe();
            Some((revision, Self::probe_sandbox_async().await))
        } else {
            None
        };
        let _operation = self.runtime.lock().await;
        if let Some((revision, probe)) = probe_with_rev {
            let available = self.exec.apply_probe(revision, probe).ok_or_else(|| {
                msg(
                    "沙箱状态已变化，请重新检查。",
                    "The sandbox state changed. Check it again.",
                    "サンドボックスの状態が変わりました。再確認してください。",
                    "샌드박스 상태가 변경되었습니다. 다시 확인하세요.",
                )
            })?;
            if !available {
                self.status.send_modify(|_| {});
                if cfg!(windows) {
                    return Err(msg(
                        "无法创建 Windows 受限令牌，请检查系统权限。",
                        "Could not create a Windows restricted token. Check system permissions.",
                        "Windows の制限トークンを作成できません。システム権限を確認してください。",
                        "Windows 제한 토큰을 만들 수 없습니다. 시스템 권한을 확인하세요.",
                    ));
                }
                if cfg!(target_os = "macos") {
                    return Err(msg(
                        "未检测到可用的 macOS 系统沙箱（/usr/bin/sandbox-exec 不可用）",
                        "No supported macOS OS sandbox was detected (/usr/bin/sandbox-exec is unavailable)",
                        "利用可能な macOS サンドボックスが見つかりません（/usr/bin/sandbox-exec を利用できません）",
                        "사용 가능한 macOS 샌드박스를 찾을 수 없습니다(/usr/bin/sandbox-exec를 사용할 수 없음)",
                    ));
                }
                return Err(msg(
                    "未检测到可用的系统沙箱（请安装 bubblewrap 或使用支持 Landlock 的 Linux 内核）",
                    "No supported OS sandbox was detected (install bubblewrap or use a Linux kernel with Landlock enabled)",
                    "利用可能な OS サンドボックスが見つかりません（bubblewrap をインストールするか、Landlock 対応 Linux カーネルを使用してください）",
                    "사용 가능한 OS 샌드박스를 찾을 수 없습니다(bubblewrap을 설치하거나 Landlock이 활성화된 Linux 커널을 사용하세요)",
                ));
            }
        }
        self.update_desktop(|state| {
            state.exec_enabled = enabled;
            Ok(true)
        })?;
        self.exec.set_enabled(enabled);
        self.logs.runtime_entry(
            "info",
            &if enabled {
                msg(
                    "命令执行能力已开启（默认运行于写受限沙箱）",
                    "Command execution is on (runs in the write-restricted sandbox by default)",
                    "コマンド実行機能を有効にしました（既定では書き込み制限付きサンドボックス内で実行されます）",
                    "명령 실행 기능이 켜졌습니다(기본적으로 쓰기 제한 샌드박스에서 실행됩니다)",
                )
            } else {
                msg(
                    "命令执行能力已关闭，待审批项与运行中任务已中止",
                    "Command execution is off; pending approvals and running jobs were aborted",
                    "コマンド実行機能を無効にしました。承認待ち項目と実行中のジョブは中止されました",
                    "명령 실행 기능이 꺼졌습니다. 승인 대기 항목과 실행 중인 작업이 중단되었습니다",
                )
            },
        );
        self.status.send_modify(|_| {});
        Ok(())
    }

    pub async fn set_legacy_api_enabled(&self, enabled: bool) -> Result<(), String> {
        let _access_update = self.access_update.lock().await;
        let mut runtime = self.runtime.lock().await;
        if enabled {
            if let Some(error) = self.setup_error.read().unwrap().clone() {
                return Err(error);
            }
            if !self.legacy_config_loaded.load(Ordering::Relaxed) {
                let Some(policy) = self.access.policy().filter(|policy| {
                    policy.mode == ScopeMode::Folders
                        && policy.read == GrantScope::Folders
                        && !policy.roots.is_empty()
                }) else {
                    return Err(msg(
                        "请先在「文件权限」保存指定文件夹授权（旧版 /api 仅支持指定文件夹）",
                        "Save a specific-folder authorization in File Permissions first (the legacy /api only supports specific folders)",
                        "先に「ファイル権限」で指定フォルダーの許可を保存してください（旧版 /api は指定フォルダーのみ対応しています）",
                        "먼저 「파일 권한」에서 지정 폴더 권한을 저장하세요(구버전 /api는 지정 폴더만 지원합니다)",
                    ));
                };
                let snapshot_cfg = self.api.config_snapshot();
                let mut config = BridgeConfig {
                    port: snapshot_cfg.port,
                    exec_concurrency_limit: snapshot_cfg.exec_concurrency_limit,
                    exec_memory_limit_mb: snapshot_cfg.exec_memory_limit_mb,
                    roots: policy.roots.clone(),
                    read_only: true,
                };
                if self.profile.is_development() {
                    config.port = 18795;
                }
                config.ensure_roots().map_err(|e| e.to_string())?;
                self.profile.validate_config_scope(&config)?;
                self.api.update_config(config)?;
                self.legacy_config_loaded.store(true, Ordering::Relaxed);
            }
            let token_value = if self.profile.token_path().exists() {
                token::load(&self.profile.token_path()).map_err(|_| {
                    msg(
                        "无法读取本机令牌，请检查 token 文件。",
                        "Could not read the local token; check the token file.",
                        "ローカルトークンを読み取れませんでした。トークンファイルを確認してください。",
                        "로컬 토큰을 읽지 못했습니다. 토큰 파일을 확인하세요.",
                    )
                })?
            } else {
                let generated = token::generate();
                token::save(&self.profile.token_path(), &generated).map_err(|_| {
                    msg(
                        "初始化令牌失败，请重试",
                        "Token initialization failed; try again",
                        "トークンの初期化に失敗しました。再試行してください",
                        "토큰 초기화에 실패했습니다. 다시 시도하세요",
                    )
                })?;
                generated
            };
            self.update_desktop(|state| {
                state.legacy_api_enabled = true;
                Ok(true)
            })?;
            self.api.set_token(token_value.clone());
            self.logs.protect_secret(&token_value);
            self.initialized.store(true, Ordering::Relaxed);
            *self.setup_error.write().unwrap() = None;
            self.api.set_legacy_api_enabled(true);
            self.logs.runtime_entry(
                "info",
                &msg(
                    "旧版 /api 兼容接口已开启（使用独立文件令牌）",
                    "The legacy /api compatibility interface is on (using a separate file token)",
                    "旧版 /api 互換インターフェースを有効にしました（独立したファイルトークンを使用）",
                    "구버전 /api 호환 인터페이스가 켜졌습니다(별도의 파일 토큰 사용)",
                ),
            );
            self.status.send_modify(|status| {
                status.public_verified = None;
            });
            return Ok(());
        }

        let should_pause = !self.access.agent_enabled()
            && (self.desktop.read().unwrap().desired_enabled || runtime.api_task.is_some());
        self.update_desktop(|state| {
            state.legacy_api_enabled = false;
            if should_pause {
                state.desired_enabled = false;
            }
            Ok(true)
        })?;
        if should_pause {
            self.schedules().connection(false);
        }
        self.api.set_legacy_api_enabled(false);
        self.logs.runtime_entry(
            "info",
            &msg(
                "旧版 /api 兼容接口已关闭",
                "The legacy /api compatibility interface is off",
                "旧版 /api 互換インターフェースを無効にしました",
                "구버전 /api 호환 인터페이스가 꺼졌습니다",
            ),
        );
        if should_pause {
            self.stop_locked(&mut runtime).await.map_err(|error| {
                msgf("旧版 /api 兼容接口已关闭，暂停连接时遇到问题：{}", "The legacy /api compatibility interface is off; a problem occurred while pausing the connection: {}", "旧版 /api 互換インターフェースを無効にしましたが、接続の一時停止中に問題が発生しました: {}", "구버전 /api 호환 인터페이스를 껐으나 연결을 일시 중지하는 중 문제가 발생했습니다: {}", &[&error])
            })?;
        } else {
            self.status.send_modify(|status| {
                status.public_verified = None;
            });
        }
        Ok(())
    }

    pub fn resolve_exec_approval(
        &self,
        id: &str,
        decision: ApprovalDecision,
    ) -> Result<bool, String> {
        if decision != ApprovalDecision::Deny && self.remote_approval.is_remote_only_active() {
            let language = self.desktop.read().unwrap().language;
            return Err(language
                .text(
                    "当前已设为「仅远程网页」审批，禁止在本机放行；请在远程审批台批准，或切回「优先远程」/关闭远程审批后再由本机放行。",
                    "Remote Web Only mode is active; local desktop approval is disabled. Approve from the remote console, or switch back to Remote Preferred / disable remote approval first.",
                    "現在「リモート画面のみ」モードのため、この PC からの許可は無効です。リモート承認コンソールから承認するか、「リモート優先」へ戻す／リモート承認をオフにしてください。",
                    "현재 '원격 웹 페이지만' 모드가 활성화되어 이 PC에서의 승인이 비활성화되어 있습니다. 원격 승인 콘솔에서 승인하거나 '원격 우선'으로 전환 / 원격 승인을 끈 뒤 진행하세요.",
                )
                .to_owned());
        }
        let handled = self.exec.resolve_approval(id, decision)?;
        if handled {
            self.status.send_modify(|_| {});
        }
        Ok(handled)
    }

    pub fn revoke_exec_sessions(&self) {
        self.exec.revoke_sessions();
        self.logs.runtime_entry(
            "info",
            &msg(
                "已收回所有项目会话执行授权",
                "Revoked all project session execution grants",
                "すべてのプロジェクトセッション実行許可を取り消しました",
                "모든 프로젝트 세션 실행 권한을 회수했습니다",
            ),
        );
        self.status.send_modify(|_| {});
    }

    pub(crate) fn remote_host_name(&self) -> String {
        let desktop = self.desktop.read().unwrap();
        if !desktop.device_name.trim().is_empty() {
            return desktop.device_name.trim().to_owned();
        }
        suggested_device_name().unwrap_or_else(|| "MuseLink".to_owned())
    }

    pub(crate) fn language_code(&self) -> &'static str {
        self.desktop.read().unwrap().language.code()
    }

    pub async fn run_tailscale_mesh_audit(&self) -> crate::tunnel::MeshAuditReport {
        let status = self.status();
        let mode = if !status.enabled || !status.funnel_up || self.profile.is_development() {
            "none"
        } else {
            match self.desktop.read().unwrap().provider.kind {
                ProviderKind::Tailscale => "funnel",
                ProviderKind::TailscaleServe => "serve",
                ProviderKind::CloudflareNamed => "cloudflare",
            }
        };
        crate::tunnel::run_tailscale_mesh_audit(mode).await
    }

    pub(crate) fn exposure_info(&self) -> (&'static str, &'static str) {
        if self.profile.is_development() {
            return ("local", "local");
        }
        let provider = self.desktop.read().unwrap().provider.kind.clone();
        match provider {
            ProviderKind::TailscaleServe => ("tailnet", "tailscale_serve"),
            ProviderKind::Tailscale => ("public", "tailscale_funnel"),
            ProviderKind::CloudflareNamed => ("public", "cloudflare_named"),
        }
    }

    pub(crate) fn exec_enabled(&self) -> bool {
        self.exec.is_enabled()
    }

    fn fallback_needed(&self) -> bool {
        self.remote_approval.is_enabled()
            && self.remote_approval.mode() == RemoteApprovalMode::RemotePreferred
            && !self.remote_approval.has_active_client()
    }

    pub(crate) fn claim_local_prompt(&self, event: ApprovalEvent) -> bool {
        let eligible = match event {
            ApprovalEvent::RemoteFallback => self.fallback_needed(),
            ApprovalEvent::Requested => self.should_popup_local_desktop(),
            _ => false,
        };
        eligible && self.exec.claim_local_prompt()
    }

    pub(crate) fn should_popup_local_desktop(&self) -> bool {
        self.remote_approval.should_popup_local_desktop()
    }

    pub(crate) fn pending_approval_count(&self) -> usize {
        self.exec.pending_approvals().len()
    }

    pub(crate) fn active_timed_grant_summary(&self) -> (usize, bool) {
        let grants = self.exec.active_timed_grants();
        let has_full = grants.iter().any(|g| g.tier == TimedGrantTier::Full);
        (grants.len(), has_full)
    }

    pub async fn set_remote_approval_config(
        &self,
        enabled: bool,
        mode: RemoteApprovalMode,
    ) -> Result<(), String> {
        if enabled && !crate::core::sandbox::platform_exec_supported() {
            return Err(msg(
                "当前平台暂未开放跨设备远程命令审批",
                "Cross-device remote command approval is not yet enabled on this platform",
                "クロスデバイスリモートコマンド承認はこのプラットフォームではまだ利用できません",
                "이 플랫폼에서는 아직 기기 간 원격 명령 승인을 지원하지 않습니다",
            ));
        }
        let _operation = self.runtime.lock().await;
        self.update_desktop(|state| {
            state.remote_approval_enabled = enabled;
            state.remote_approval_mode = mode;
            Ok(true)
        })?;
        self.remote_approval.set_config(enabled, mode);
        self.exec.set_remote_approval_ttl(enabled);
        self.logs.runtime_entry(
            "info",
            &if enabled {
                msg("已开启跨设备远程审批控制台（独立于 Muse 令牌）", "The cross-device remote approval console is on (independent of Muse tokens)", "クロスデバイスリモート承認コンソールを有効にしました（Muse トークンとは独立）", "기기 간 원격 승인 콘솔이 켜졌습니다(Muse 토큰과 독립)")
            } else {
                msg("已关闭跨设备远程审批控制台，/approval 入口已停用", "The cross-device remote approval console is off; the /approval entry was disabled", "クロスデバイスリモート承認コンソールを無効にしました。/approval エントリは停止されました", "기기 간 원격 승인 콘솔이 꺼졌습니다. /approval 진입점이 비활성화되었습니다")
            },
        );
        self.status.send_modify(|_| {});
        Ok(())
    }

    pub fn create_remote_pairing_code(&self, label: &str) -> Result<IssuedPairingCode, String> {
        let issued = self.remote_approval.create_pairing_code(label)?;
        self.logs.runtime_entry(
            "info",
            &msg(
                "已生成 3 分钟一次性远程审批配对码",
                "Generated a 3-minute one-time remote approval pairing code",
                "3 分間有効なワンタイムリモート承認ペアリングコードを生成しました",
                "3분 동안 유효한 일회용 원격 승인 페어링 코드를 생성했습니다",
            ),
        );
        Ok(issued)
    }

    pub fn cancel_remote_pairing_code(&self) {
        self.remote_approval.cancel_pairing_code();
    }

    pub fn update_remote_approval_device_note(
        &self,
        device_id: &str,
        note: &str,
        icon: Option<&str>,
    ) -> Result<bool, String> {
        let updated = self
            .remote_approval
            .update_device_note(device_id, note, icon)?;
        if updated {
            self.logs.runtime_entry(
                "info",
                &msgf(
                    "已更新远程审批设备信息（{}）",
                    "Updated the remote approval device info ({})",
                    "リモート承認デバイスの情報を更新しました（{}）",
                    "원격 승인 기기 정보를 업데이트했습니다({})",
                    &[&device_id],
                ),
            );
        }
        Ok(updated)
    }

    pub fn revoke_remote_approval_device(&self, device_id: &str) -> Result<bool, String> {
        let removed = self.remote_approval.revoke_device(device_id)?;
        if removed {
            self.logs.runtime_entry(
                "info",
                &msgf(
                    "已解绑远程审批设备（{}）",
                    "Unbound the remote approval device ({})",
                    "リモート承認デバイスのペアリングを解除しました（{}）",
                    "원격 승인 기기 연결을 해제했습니다({})",
                    &[&device_id],
                ),
            );
        }
        Ok(removed)
    }

    pub fn revoke_all_remote_approval_devices(&self) -> Result<usize, String> {
        let count = self.remote_approval.revoke_all_devices()?;
        if count > 0 {
            self.logs.runtime_entry(
                "info",
                &msgf(
                    "已撤销全部 {} 台远程审批设备",
                    "Revoked all {} remote approval devices",
                    "全 {} 台のリモート承認デバイスを取り消しました",
                    "원격 승인 기기 {}대를 모두 취소했습니다",
                    &[&count],
                ),
            );
        }
        Ok(count)
    }

    pub fn set_remote_approval_pin(&self, pin: &str) -> Result<(), String> {
        {
            let _gate = self.exec.remote_pin_gate.lock().unwrap();
            self.remote_approval.set_pin(pin)?;
        }
        self.logs.runtime_entry(
            "info",
            &msg(
                "已更新跨设备远程审批独立 PIN",
                "Updated the cross-device remote approval PIN",
                "クロスデバイスリモート承認の独立 PIN を更新しました",
                "기기 간 원격 승인 독립 PIN을 업데이트했습니다",
            ),
        );
        Ok(())
    }

    pub fn clear_remote_approval_pin(&self) -> Result<(), String> {
        {
            let _gate = self.exec.remote_pin_gate.lock().unwrap();
            self.remote_approval.clear_pin()?;
        }
        self.logs.runtime_entry(
            "info",
            &msg(
                "已移除跨设备远程审批独立 PIN",
                "Removed the cross-device remote approval PIN",
                "クロスデバイスリモート承認の独立 PIN を削除しました",
                "기기 간 원격 승인 독립 PIN을 제거했습니다",
            ),
        );
        Ok(())
    }

    #[cfg(test)]
    pub fn grant_timed_auto_approve(
        &self,
        token_id: &str,
        tier: TimedGrantTier,
        duration_sec: u64,
    ) -> Result<TimedGrantView, String> {
        let mut views =
            self.grant_timed_auto_approve_batch(&[token_id.to_owned()], tier, duration_sec)?;
        Ok(views.remove(0))
    }

    #[cfg(test)]
    pub fn grant_timed_auto_approve_batch(
        &self,
        token_ids: &[String],
        tier: TimedGrantTier,
        duration_sec: u64,
    ) -> Result<Vec<TimedGrantView>, String> {
        let view = self.snapshot();
        let mut targets = serde_json::Map::new();
        for token in view
            .agent_tokens
            .iter()
            .filter(|t| token_ids.contains(&t.id))
        {
            let grant = view.timed_grants.iter().find(|g| g.token_id == token.id);
            targets.insert(
                token.id.clone(),
                serde_json::json!({
                    "grant_version": token.grant_version,
                    "grant_id": grant.map(|g| &g.grant_id),
                }),
            );
        }
        let expected = serde_json::from_value(serde_json::json!({
            "run_id": view.run_id,
            "targets": targets,
        }))
        .unwrap();
        self.grant_timed_checked(token_ids, tier, duration_sec, &expected)
    }

    pub(crate) fn grant_timed_checked(
        &self,
        token_ids: &[String],
        tier: TimedGrantTier,
        duration_sec: u64,
        expected: &crate::core::exec_runtime::GrantExpectation,
    ) -> Result<Vec<TimedGrantView>, String> {
        let views = self
            .exec
            .grant_timed_auto_approve_batch(
                token_ids,
                tier,
                duration_sec,
                ApprovalActor::LocalDesktop,
                expected,
            )
            .map_err(|error| {
                if error == crate::core::exec_runtime::ERR_GRANT_CHANGED {
                    grant_changed_msg()
                } else {
                    error
                }
            })?;
        for view in &views {
            self.logs.runtime_entry(
                "warning",
                &msgf(
                    "已为 {} 开启限时免审批（档位：{}，时长：{} 秒，仅存内存）",
                    "Enabled timed approval-free access for {} (tier: {}, duration: {} seconds, in memory only)",
                    "{} に時間制限付き自動承認を有効にしました（レベル: {}、期間: {} 秒、メモリ内のみ保持）",
                    "{}에 시간 제한 자동 승인을 활성화했습니다(등급: {}, 기간: {}초, 메모리 전용)",
                    &[&view.token_label, &tier.as_str(), &duration_sec],
                ),
            );
        }
        self.status.send_modify(|_| {});
        Ok(views)
    }

    pub(crate) fn revoke_timed_auto_approve_batch(
        &self,
        target: TimedRevokeTarget<'_>,
        abort_running: bool,
        clear_sessions: bool,
    ) -> RevokeTimedOutcome {
        let outcome = self.exec.revoke_timed_grants(
            target,
            abort_running,
            clear_sessions,
            ApprovalActor::LocalDesktop,
        );
        if outcome.revoked_grants > 0 || outcome.aborted_jobs > 0 || outcome.cleared_sessions > 0 {
            if outcome.aborted_jobs > 0 {
                self.logs.runtime_entry(
                    "info",
                    &msgf(
                        "已收回 {} 项限时免审批授权并中止 {} 个运行中任务",
                        "Revoked {} timed approval-free grant(s) and aborted {} running job(s)",
                        "{} 件の時間制限付き自動承認を取り消し、実行中のジョブ {} 件を中止しました",
                        "시간 제한 자동 승인 {}건을 회수하고 실행 중인 작업 {}건을 중단했습니다",
                        &[&outcome.revoked_grants, &outcome.aborted_jobs],
                    ),
                );
            } else {
                self.logs.runtime_entry(
                    "info",
                    &msgf(
                        "已收回 {} 项限时免审批授权",
                        "Revoked {} timed approval-free grant(s)",
                        "{} 件の時間制限付き自動承認を取り消しました",
                        "시간 제한 자동 승인 {}건을 회수했습니다",
                        &[&outcome.revoked_grants],
                    ),
                );
            }
            self.status.send_modify(|_| {});
        }
        outcome
    }

    pub fn revoke_timed_auto_approve(&self, grant_id: &str, abort_running: bool) -> bool {
        let res = self.revoke_timed_auto_approve_batch(
            TimedRevokeTarget::Selected(&[grant_id.to_owned()]),
            abort_running,
            false,
        );
        res.revoked_grants > 0 || res.aborted_jobs > 0
    }

    pub fn revoke_all_timed_auto_approve(&self, abort_running: bool) -> usize {
        self.revoke_timed_auto_approve_batch(TimedRevokeTarget::All, abort_running, false)
            .revoked_grants
    }

    pub fn abort_exec_job(&self, job_id: &str) -> bool {
        let aborted = self
            .exec
            .abort_running_job(job_id, ApprovalActor::LocalDesktop);
        if aborted {
            self.logs.runtime_entry(
                "info",
                &msgf(
                    "已手动中止运行中命令任务 {}",
                    "Aborted running command job {}",
                    "実行中のコマンドジョブ {} を手動で中止しました",
                    "실행 중인 명령 작업 {}을(를) 수동으로 중단했습니다",
                    &[&job_id],
                ),
            );
            self.status.send_modify(|_| {});
        }
        aborted
    }

    pub fn abort_running_exec_jobs(&self, token_id: &str) -> usize {
        let count = self
            .exec
            .abort_running_jobs_for_token(token_id, ApprovalActor::LocalDesktop);
        if count > 0 {
            self.logs.runtime_entry(
                "info",
                &msgf(
                    "已手动中止 {} 个运行中命令任务",
                    "Aborted {} running command job(s)",
                    "実行中のコマンドジョブ {} 件を手動で中止しました",
                    "실행 중인 명령 작업 {}건을 수동으로 중단했습니다",
                    &[&count],
                ),
            );
            self.status.send_modify(|_| {});
        }
        count
    }

    pub(crate) fn disable_agent_token_emergency(
        &self,
        token_id: &str,
        actor: &str,
    ) -> Result<bool, String> {
        let uploads_api = self.api.clone();
        let exec = self.exec.clone();
        let agent_tasks = self.agent_tasks.clone();
        let tid = token_id.to_owned();
        let revoke_err: Arc<std::sync::Mutex<Option<String>>> =
            Arc::new(std::sync::Mutex::new(None));
        let revoke_err_cb = revoke_err.clone();
        let agent_tasks_cb = agent_tasks.clone();
        let changed = self
            .access
            .disable_agent_token_and_reconcile(token_id, move || {
                uploads_api.raw_uploads().abort_token(&tid);
                exec.abort_token(
                    &tid,
                    &msg(
                        "Muse 专用令牌已被远程审批台紧急停用",
                        "The Muse token was emergency-disabled by the remote approval console",
                        "Muse 専用トークンがリモート承認コンソールから緊急無効化されました",
                        "Muse 전용 토큰이 원격 승인 콘솔에서 긴급 비활성화되었습니다",
                    ),
                );
                if let Err(err) =
                    agent_tasks_cb.revoke_token_tasks(&tid, "emergency disabled by remote approval")
                {
                    *revoke_err_cb.lock().unwrap() = Some(err.to_string());
                }
            })?;
        if changed.is_none() {
            if let Err(err) =
                agent_tasks.revoke_token_tasks(token_id, "emergency disabled by remote approval")
            {
                *revoke_err.lock().unwrap() = Some(err.to_string());
            }
        }
        if let Some(err) = revoke_err.lock().unwrap().take() {
            self.logs.runtime_entry(
                "warning",
                &msgf(
                    "远程审批台（{}）已紧急停用令牌，但取消关联活跃任务落盘失败：{}",
                    "Remote approval ({}) emergency-disabled the token, but cancelling active tasks could not be saved: {}",
                    "リモート承認コンソール（{}）がトークンを緊急無効化しましたが、関連アクティブタスクのキャンセル保存に失敗しました: {}",
                    "원격 승인 콘솔({})이 토큰을 긴급 비활성화했지만 관련 활성 작업 취소 저장에 실패했습니다: {}",
                    &[&actor, &err],
                ),
            );
        }
        if let Some(label) = changed {
            self.connection_switch
                .abort_token(token_id, "token disabled");
            self.reset_agent_public_result();
            self.logs.runtime_entry(
                "warning",
                &msgf(
                    "远程审批台（{}）已紧急停用 Muse 令牌：{}",
                    "The remote approval console ({}) emergency-disabled the Muse token: {}",
                    "リモート承認コンソール（{}）が Muse トークンを緊急無効化しました: {}",
                    "원격 승인 콘솔({})이 Muse 토큰을 긴급 비활성화했습니다: {}",
                    &[&actor, &label],
                ),
            );
            self.status.send_modify(|_| {});
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub async fn shutdown(&self) {
        self.exiting.store(true, Ordering::Release);
        self.api.pause_uploads().await;
        self.schedules().set_lifecycle_offline(true);
        self.enqueue_hooks.cancel();
        self.enqueue_hooks.drain().await;
        self.connection_switch
            .abort_pending("service shutting down");
        self.stop_local_mcp().await;
        {
            let mut runtime = self.runtime.lock().await;
            let _ = self.stop_locked(&mut runtime).await;
        }
        let access = self.access.clone();
        let agent_tasks = self.agent_tasks.clone();
        let logs = self.logs.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Err(err) = agent_tasks.flush_pending_revocations() {
                logs.runtime_entry(
                    "warning",
                    &msgf(
                        "关闭服务前未能保存待补偿撤销账本，将在下次启动时继续对账：{}",
                        "Could not save pending task revocations before shutdown; reconciliation will retry on next startup: {}",
                        "サービス終了前に未処理のタスク取り消し記録を保存できませんでした。次回起動時に再度整合します: {}",
                        "서비스 종료 전에 보류 중인 작업 취소 기록을 저장하지 못했습니다. 다음 시작 시 다시 정합합니다: {}",
                        &[&err],
                    ),
                );
            }
            access.clear_pending_secrets();
            access.flush_token_metadata();
            access.shutdown_index();
        })
        .await;
    }

    pub fn prewarm_file_search(&self) {
        let access = self.access.clone();
        tauri::async_runtime::spawn_blocking(move || access.prewarm_search());
    }
    pub async fn suspend_for_update(&self) -> Result<(), String> {
        self.maintenance.store(true, Ordering::Release);
        self.api.pause_uploads().await;
        self.schedules().set_lifecycle_offline(true);
        self.exec.revoke_timed_grants(
            TimedRevokeTarget::All,
            false,
            false,
            ApprovalActor::LocalDesktop,
        );
        self.enqueue_hooks.cancel();
        self.enqueue_hooks.drain().await;
        self.connection_switch.abort_pending("suspended for update");
        self.stop_local_mcp().await;
        {
            let mut runtime = self.runtime.lock().await;
            if let Err(error) = self.stop_locked(&mut runtime).await {
                self.maintenance.store(false, Ordering::Release);
                if !self.exiting.load(Ordering::Acquire) {
                    self.schedules().set_lifecycle_offline(false);
                }
                return Err(error);
            }
        }
        let access = self.access.clone();
        let agent_tasks = self.agent_tasks.clone();
        let logs = self.logs.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Err(err) = agent_tasks.flush_pending_revocations() {
                logs.runtime_entry(
                    "warning",
                    &msgf(
                        "更新暂停前未能保存待补偿撤销账本，将在下次启动时继续对账：{}",
                        "Could not save pending task revocations before suspending for update; reconciliation will retry on next startup: {}",
                        "アップデート一時停止前に未処理のタスク取り消し記録を保存できませんでした。次回起動時に再度整合します: {}",
                        "업데이트 일시 중지 전에 보류 중인 작업 취소 기록을 저장하지 못했습니다. 다음 시작 시 다시 정합합니다: {}",
                        &[&err],
                    ),
                );
            }
            access.suspend_index_for_update();
        })
        .await;
        Ok(())
    }
    pub async fn resume_after_update_failure(&self) {
        {
            let mut runtime = self.runtime.lock().await;
            self.maintenance.store(false, Ordering::Release);
            if !self.exiting.load(Ordering::Acquire) {
                self.schedules().set_lifecycle_offline(false);
            }
            if self.desktop.read().unwrap().desired_enabled {
                let _ = self.start_locked(&mut runtime).await;
            }
        }
        self.sync_local_mcp_runtime().await;
        self.prewarm_file_search();
    }
    pub fn mark_public_result(
        &self,
        expected: &TunnelStatus,
        success: bool,
        note: &str,
    ) -> Result<(), String> {
        self.record_public_result(expected, |status| {
            status.public_verified = Some(success);
            status.note = note.into();
        })
    }

    fn reset_agent_public_result(&self) {
        self.status.send_if_modified(|status| {
            let verified = status.agent_public_verified.take().is_some();
            let probe_at = status.agent_probe_at.take().is_some();
            let inconclusive = std::mem::take(&mut status.agent_probe_inconclusive);
            verified || probe_at || inconclusive
        });
    }

    pub async fn mark_agent_public_result(
        &self,
        expected: &TunnelStatus,
        token_version: Option<&str>,
        policy: &AccessPolicy,
        success: bool,
        inconclusive: bool,
        failure_detail: Option<&str>,
    ) -> Result<(), String> {
        let _update = self.access_update.lock().await;
        if self.access.policy().as_ref() != Some(policy)
            || !self.access.agent_ready()
            || self.access.agent_token_version().as_deref() != token_version
        {
            return Err(msg(
                "授权或令牌在测试期间已变化，请重新测试",
                "The authorization or token changed during the test; test again",
                "テスト中に権限またはトークンが変更されました。もう一度テストしてください",
                "테스트 중 권한 또는 토큰이 변경되었습니다. 다시 테스트하세요",
            ));
        }
        self.record_public_result(expected, |status| {
            status.agent_probe_at = Some(now_iso());
            status.agent_public_verified = Some(success);
            status.agent_probe_inconclusive = !success && inconclusive;
        })?;
        let message = if success {
            msg(
                "入口健康检查已通过",
                "Entry health check passed",
                "エントリのヘルスチェックに合格しました",
                "진입점 상태 검사를 통과했습니다",
            )
        } else if inconclusive {
            if let Some(detail) = failure_detail.filter(|s| !s.is_empty()) {
                msgf(
                    "本机入口自检未能确认（{}）；不代表对端不可达，请以 Muse 实测为准",
                    "Local entry self-check was inconclusive ({}); this does not mean peers cannot connect—verify from Muse directly",
                    "ローカルの疎通自己チェックで確認できませんでした（{}）。外部から接続できないとは限らないため、Muse からの実接続で確認してください",
                    "로컬 진입점 자가 진단을 확인할 수 없습니다({}). 원격 연결 불가를 의미하지 않으므로 Muse에서 직접 연결해 확인하세요",
                    &[&detail],
                )
            } else {
                msg(
                    "本机入口自检未能确认；不代表对端不可达，请以 Muse 实测为准",
                    "Local entry self-check was inconclusive; this does not mean peers cannot connect—verify from Muse directly",
                    "ローカルの疎通自己チェックで確認できませんでした。外部から接続できないとは限らないため、Muse からの実接続で確認してください",
                    "로컬 진입점 자가 진단을 확인할 수 없습니다. 원격 연결 불가를 의미하지 않으므로 Muse에서 직접 연결해 확인하세요",
                )
            }
        } else if let Some(detail) = failure_detail.filter(|s| !s.is_empty()) {
            msgf(
                "入口健康检查未通过（{}）",
                "Entry health check failed ({})",
                "エントリのヘルスチェックに失敗しました（{}）",
                "진입점 상태 검사에 실패했습니다({})",
                &[&detail],
            )
        } else {
            msg(
                "入口健康检查未通过",
                "Entry health check failed",
                "エントリのヘルスチェックに失敗しました",
                "진입점 상태 검사에 실패했습니다",
            )
        };
        self.logs.runtime_event(
            RuntimeLogCategory::Health,
            if success { "info" } else { "warning" },
            &message,
        );
        Ok(())
    }

    fn record_public_result(
        &self,
        expected: &TunnelStatus,
        record: impl FnOnce(&mut TunnelStatus),
    ) -> Result<(), String> {
        let saved = self.status.send_if_modified(|status| {
            if status.url != expected.url
                || status.api_port != expected.api_port
                || !status.api_up
                || !status.funnel_up
            {
                return false;
            }
            record(status);
            true
        });
        saved.then_some(()).ok_or_else(|| {
            msg(
                "连接在测试期间已变化，请重新测试当前入口",
                "The connection changed during the test; test the current entry again",
                "テスト中に接続が変更されました。現在のエントリをもう一度テストしてください",
                "테스트 중 연결이 변경되었습니다. 현재 진입점을 다시 테스트하세요",
            )
        })
    }
}
fn suggested_device_name() -> Option<String> {
    #[cfg(windows)]
    let name = std::env::var("COMPUTERNAME").ok()?;
    #[cfg(unix)]
    let name = {
        let mut bytes = [0u8; 256];
        if unsafe { libc::gethostname(bytes.as_mut_ptr().cast(), bytes.len()) } != 0 {
            return None;
        }
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        std::str::from_utf8(&bytes[..end])
            .ok()?
            .split('.')
            .next()?
            .to_owned()
    };
    valid_device_name(&name).then_some(name)
}

fn initialization_files_absent(profile: &RuntimeProfile) -> bool {
    [profile.config_path(), profile.token_path()]
        .into_iter()
        .all(|path| matches!(path.try_exists(), Ok(false)))
}

const LOCAL_API_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const LOCAL_API_PROBE_MAX_BYTES: usize = 16384;

fn find_header_end(bytes: &[u8]) -> Option<usize> {
    bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|pos| pos + 4)
}

fn parse_content_length(header_text: &str) -> Option<usize> {
    header_text.lines().skip(1).find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse::<usize>().ok())
            .flatten()
    })
}

fn is_chunked_transfer(header_text: &str) -> bool {
    header_text.lines().skip(1).any(|line| {
        let Some((name, value)) = line.split_once(':') else {
            return false;
        };
        name.trim().eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
    })
}

fn decode_chunked_body(mut raw: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line_end = raw.windows(2).position(|w| w == b"\r\n")?;
        let size_str = std::str::from_utf8(&raw[..line_end]).ok()?;
        let size_hex = size_str.split(';').next()?.trim();
        let size = usize::from_str_radix(size_hex, 16).ok()?;
        raw = &raw[line_end + 2..];
        if size == 0 {
            return Some(out);
        }
        if raw.len() < size + 2 || &raw[size..size + 2] != b"\r\n" {
            return None;
        }
        out.extend_from_slice(&raw[..size]);
        raw = &raw[size + 2..];
    }
}

fn sanitize_probe_status_line(bytes: &[u8]) -> String {
    let first_line = bytes
        .split(|&b| b == b'\r' || b == b'\n')
        .next()
        .unwrap_or(&[]);
    let cleaned: String = String::from_utf8_lossy(first_line)
        .chars()
        .filter(|ch| ch.is_ascii_graphic() || *ch == ' ')
        .take(64)
        .collect();
    if cleaned.is_empty() {
        "<empty>".into()
    } else {
        cleaned
    }
}

fn format_io_error(err: &std::io::Error) -> String {
    match err.raw_os_error() {
        Some(code) => format!("{:?} (os={code})", err.kind()),
        None => format!("{:?}", err.kind()),
    }
}

async fn probe_local_http_health<F>(
    port: u16,
    path: &str,
    token: &str,
    timeout: Duration,
    validator: F,
) -> Result<(), String>
where
    F: Fn(&Value) -> bool,
{
    let mut stage = "connect";
    let mut bytes: Vec<u8> = Vec::with_capacity(512);
    let io_result: Result<Result<(), String>, _> = tokio::time::timeout(timeout, async {
        let mut connection = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .map_err(|e| format!("stage=connect error={}", format_io_error(&e)))?;
        stage = "write";
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        );
        connection
            .write_all(request.as_bytes())
            .await
            .map_err(|e| format!("stage=write error={}", format_io_error(&e)))?;
        connection
            .flush()
            .await
            .map_err(|e| format!("stage=write error={}", format_io_error(&e)))?;

        stage = "read";
        let mut chunk = [0u8; 2048];
        let mut header_end: Option<usize> = None;
        let mut expected_total: Option<usize> = None;
        let mut chunked = false;

        while bytes.len() < LOCAL_API_PROBE_MAX_BYTES {
            let remaining = LOCAL_API_PROBE_MAX_BYTES - bytes.len();
            let to_read = remaining.min(chunk.len());
            let n = connection
                .read(&mut chunk[..to_read])
                .await
                .map_err(|e| {
                    format!(
                        "stage=read received={}B error={}",
                        bytes.len(),
                        format_io_error(&e)
                    )
                })?;
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..n]);
            if header_end.is_none()
                && let Some(end) = find_header_end(&bytes)
            {
                header_end = Some(end);
                let header_text = String::from_utf8_lossy(&bytes[..end]);
                chunked = is_chunked_transfer(&header_text);
                if let Some(len) = parse_content_length(&header_text) {
                    expected_total = end.checked_add(len);
                }
            }
            if let Some(total) = expected_total
                && bytes.len() >= total
            {
                break;
            }
            if chunked
                && let Some(end) = header_end
                && decode_chunked_body(&bytes[end..]).is_some()
            {
                break;
            }
        }
        Ok(())
    })
    .await;

    match io_result {
        Err(_) => {
            let status_hint = if bytes.is_empty() {
                String::new()
            } else {
                format!(", status=\"{}\"", sanitize_probe_status_line(&bytes))
            };
            return Err(format!(
                "timeout after {}ms at stage={stage} (path={path}, received={}B{status_hint})",
                timeout.as_millis(),
                bytes.len()
            ));
        }
        Ok(Err(detail)) => {
            return Err(format!("{detail} (path={path})"));
        }
        Ok(Ok(())) => {}
    }

    let Some(end) = find_header_end(&bytes) else {
        return Err(format!(
            "stage=status incomplete HTTP response (path={path}, received={}B, status=\"{}\")",
            bytes.len(),
            sanitize_probe_status_line(&bytes)
        ));
    };
    let header_text = String::from_utf8_lossy(&bytes[..end]);
    let status_line = sanitize_probe_status_line(&bytes[..end]);
    if !status_line.starts_with("HTTP/1.1 200") && !status_line.starts_with("HTTP/1.0 200") {
        return Err(format!(
            "stage=status unexpected HTTP status \"{status_line}\" (path={path})"
        ));
    }
    let raw_body = &bytes[end..];
    let body_slice: std::borrow::Cow<'_, [u8]> = if is_chunked_transfer(&header_text) {
        match decode_chunked_body(raw_body) {
            Some(decoded) => std::borrow::Cow::Owned(decoded),
            None => {
                return Err(format!(
                    "stage=body incomplete chunked payload ({}B, path={path})",
                    raw_body.len()
                ));
            }
        }
    } else if let Some(len) = parse_content_length(&header_text) {
        if raw_body.len() < len {
            return Err(format!(
                "stage=body truncated payload (got {}B, expected {len}B, path={path})",
                raw_body.len()
            ));
        }
        std::borrow::Cow::Borrowed(&raw_body[..len])
    } else {
        std::borrow::Cow::Borrowed(raw_body)
    };
    let valid = serde_json::from_slice::<Value>(&body_slice)
        .ok()
        .is_some_and(|v| validator(&v));
    if !valid {
        return Err(format!(
            "stage=body invalid health payload ({}B, path={path})",
            body_slice.len()
        ));
    }
    Ok(())
}

async fn probe_owned_api_detail(port: u16, token: &str) -> Result<(), String> {
    probe_local_http_health(
        port,
        "/api/health?compact=1",
        token,
        LOCAL_API_PROBE_TIMEOUT,
        |v| v["ok"] == true && v["version"] == "0.3",
    )
    .await
}

#[cfg(test)]
async fn probe_owned_api(port: u16, token: &str) -> bool {
    probe_owned_api_detail(port, token).await.is_ok()
}

async fn probe_owned_agent_api_detail(port: u16, token: &str) -> Result<(), String> {
    probe_local_http_health(
        port,
        "/agent/v1/health",
        token,
        LOCAL_API_PROBE_TIMEOUT,
        api::matches_agent_health,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn agy_pickup_sets_noninteractive_limits_before_claim_and_resume() {
        for resume in [false, true] {
            let prompt = |tool| {
                ServiceController::build_cli_pickup_prompt_parts(
                    tool, "test-id", "sample", "test-dir", resume, false,
                )
            };
            let agy = prompt(LocalCliTool::Antigravity);
            assert!(agy.contains("first tool call must be muselink_claim_task"));
            assert!(
                agy.contains("Prefer built-in directory listing")
                    && agy.contains("blocked by headless policy")
            );
            assert!(!agy.contains("Do not invoke Bash"));
            assert!(agy.contains("muselink_submit_result") && agy.contains("require_plan_review"));
            assert_eq!(agy.contains("previous_attempt"), resume);
            assert_eq!(agy.contains("failed_attempts"), resume);
            assert_eq!(agy.contains("side_effects"), resume);
            for tool in [LocalCliTool::Claude, LocalCliTool::Codex] {
                let other = prompt(tool);
                assert!(!other.contains("non-interactive agy run"));
                assert!(other.contains("muselink_claim_task"));
                assert!(
                    other.contains("index.lock") && other.contains("without releasing the task")
                );
            }
        }
    }

    fn profile() -> RuntimeProfile {
        RuntimeProfile {
            kind: crate::profile::ProfileKind::Development,
            home: std::env::temp_dir().join(format!("muse-service-{}", token::generate())),
            onboarding_qa: false,
        }
    }

    #[tokio::test]
    async fn phase4c_07_11_controller_reclaims_staged_files() {
        use axum::body::{Body, to_bytes};
        use axum::http::Request;
        use tower::ServiceExt;
        async fn send(
            ctrl: &ServiceController,
            key: &str,
            method: &str,
            url: &str,
            data: &str,
            code: u16,
        ) -> Value {
            let req = Request::builder()
                .method(method)
                .uri(url)
                .header("authorization", format!("Bearer {key}"))
                .header("content-type", "application/octet-stream")
                .body(Body::from(data.to_owned()))
                .unwrap();
            let resp = api::router(ctrl.api.clone()).oneshot(req).await.unwrap();
            let status = resp.status().as_u16();
            let body: Value =
                serde_json::from_slice(&to_bytes(resp.into_body(), 8192).await.unwrap()).unwrap();
            assert_eq!(status, code, "{method} {url} {body}");
            body
        }

        let mut p = profile();
        p.onboarding_qa = true;
        let root = p.home.join("files/work");
        std::fs::create_dir_all(&root).unwrap();
        let ctrl = ServiceController::open_inner(p.clone(), Some(0));
        ctrl.save_file_access(AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [("work".into(), root.clone())].into(),
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            search: GrantScope::Folders,
            ..Default::default()
        })
        .await
        .unwrap();
        let base = "/agent/v1/write/uploads";
        for action in [
            "rotate",
            "disable",
            "narrow_roots",
            "policy_read_only",
            "emergency",
            "revoke",
            "all",
            "pause",
            "update",
            "exit",
        ] {
            if action == "policy_read_only" || action == "emergency" {
                ctrl.save_file_access(AccessPolicy {
                    mode: ScopeMode::Folders,
                    roots: [
                        ("work".into(), root.clone()),
                        ("other".into(), p.home.join("files/other")),
                    ]
                    .into_iter()
                    .inspect(|(_, dir)| {
                        let _ = std::fs::create_dir_all(dir);
                    })
                    .collect(),
                    read: GrantScope::Folders,
                    write: GrantScope::Folders,
                    search: GrantScope::Folders,
                    ..Default::default()
                })
                .await
                .unwrap();
            }
            let issued = ctrl
                .create_agent_token(AgentTokenDraft::default())
                .await
                .unwrap();
            let key = &issued.secret;
            let id = &issued.token.id;
            if matches!(action, "pause" | "update" | "exit") {
                ctrl.toggle(true).await.unwrap();
            }
            if action == "narrow_roots" {
                let other = p.home.join("files/other");
                std::fs::create_dir_all(&other).unwrap();
                ctrl.save_file_access(AccessPolicy {
                    mode: ScopeMode::Folders,
                    roots: [("work".into(), root.clone()), ("other".into(), other)].into(),
                    read: GrantScope::Folders,
                    write: GrantScope::Folders,
                    search: GrantScope::Folders,
                    ..Default::default()
                })
                .await
                .unwrap();
            }
            let data = send(
                &ctrl,
                key,
                "POST",
                base,
                r#"{"root":"work","path":"out","total_bytes":1}"#,
                201,
            )
            .await;
            let url = format!("{base}/{}", data["upload_id"].as_str().unwrap());
            send(&ctrl, key, "PUT", &format!("{url}?offset=0"), "a", 200).await;
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
            match action {
                "rotate" => {
                    let next = ctrl.rotate_agent_token(id).await.unwrap();
                    send(&ctrl, &next.secret, "GET", &url, "", 404).await;
                }
                "disable" => {
                    ctrl.update_agent_token(
                        id,
                        AgentTokenUpdate {
                            enabled: false,
                            scopes: Default::default(),
                            note: String::new(),
                            roots: None,
                            agent_task_inbox_mode: Default::default(),
                            agent_task_role: Default::default(),
                            require_task_approval: false,
                        },
                    )
                    .await
                    .unwrap();
                }
                "narrow_roots" => {
                    ctrl.update_agent_token(
                        id,
                        AgentTokenUpdate {
                            enabled: true,
                            scopes: Default::default(),
                            note: String::new(),
                            roots: Some(["other".into()].into()),
                            agent_task_inbox_mode: Default::default(),
                            agent_task_role: Default::default(),
                            require_task_approval: false,
                        },
                    )
                    .await
                    .unwrap();
                }
                "policy_read_only" => {
                    ctrl.save_file_access(AccessPolicy {
                        mode: ScopeMode::Folders,
                        roots: [("work".into(), root.clone())].into(),
                        read: GrantScope::Folders,
                        write: GrantScope::Off,
                        search: GrantScope::Folders,
                        ..Default::default()
                    })
                    .await
                    .unwrap();
                }
                "emergency" => {
                    assert!(ctrl.disable_agent_token_emergency(id, "test").unwrap());
                }
                "revoke" => ctrl.revoke_agent_token(id).await.unwrap(),
                "all" => ctrl.revoke_all_agent_tokens().await.unwrap(),
                "pause" => {
                    ctrl.toggle(false).await.unwrap();
                }
                "update" => {
                    ctrl.suspend_for_update().await.unwrap();
                    ctrl.resume_after_update_failure().await;
                }
                _ => ctrl.shutdown().await,
            }
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0, "{action}");
            let code = if matches!(
                action,
                "pause" | "update" | "exit" | "narrow_roots" | "policy_read_only"
            ) {
                404
            } else {
                401
            };
            send(&ctrl, key, "PUT", &format!("{url}?offset=1"), "", code).await;
            send(&ctrl, key, "POST", &format!("{url}/commit"), "", code).await;
        }
        drop(ctrl);
        let _ = std::fs::remove_dir_all(p.home);
    }

    mod phase4b {
        use super::*;
        use crate::core::agent_tasks::{
            AgentTaskStatus, PlanSubmitInput, ResultSubmitInput, WorkerIdentity,
        };
        use crate::core::agent_tokens::{AgentTaskInboxMode, AgentTokenScopes};
        use crate::core::enqueue_hooks::{EnqueueHookAction, EnqueueHookRule, validate_config};
        use tokio::net::{TcpListener, TcpStream};

        async fn setup() -> (Arc<ServiceController>, AgentPrincipal) {
            let mut p = profile();
            p.onboarding_qa = true;
            let root = p.home.join("files/work");
            std::fs::create_dir_all(&root).unwrap();
            let ctrl = ServiceController::open_inner(p, Some(0));
            ctrl.save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), root)].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..Default::default()
            })
            .await
            .unwrap();
            ctrl.update_desktop(|d| {
                d.agent_tasks_enabled = true;
                Ok(true)
            })
            .unwrap();
            ctrl.agent_tasks.set_enabled(true);
            ctrl.agent_tasks
                .set_inbox_mode(AgentTaskInboxMode::NotifyDirect);
            ctrl.agent_tasks.set_mcp_status(true, Some(18796), None);
            let token = ctrl
                .create_agent_token(AgentTokenDraft {
                    note: "hook-fixture".into(),
                    scopes: AgentTokenScopes {
                        search: true,
                        read: true,
                        write: true,
                        exec: false,
                        agent_tasks: true,
                    },
                    ..Default::default()
                })
                .await
                .unwrap();
            let principal = ctrl
                .access
                .authenticate_agent(Some(&format!("Bearer {}", token.secret)))
                .unwrap();
            (ctrl, principal)
        }

        async fn cleanup(ctrl: Arc<ServiceController>) {
            ctrl.shutdown().await;
            let home = ctrl.profile.home.clone();
            drop(ctrl);
            for _ in 0..20 {
                if std::fs::remove_dir_all(&home).is_ok() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            std::fs::remove_dir_all(home).unwrap();
        }

        fn config(action: EnqueueHookAction) -> EnqueueHooksConfig {
            EnqueueHooksConfig {
                enabled: true,
                rules: vec![EnqueueHookRule {
                    id: "ehk_queue".into(),
                    label: "Local queue".into(),
                    enabled: true,
                    space_ids: vec![],
                    target_workers: vec![],
                    cooldown_sec: 30,
                    action,
                }],
            }
        }
        fn web(url: impl Into<String>) -> EnqueueHooksConfig {
            config(EnqueueHookAction::LoopbackWebhook { url: url.into() })
        }
        fn local(path: &std::path::Path, args: Vec<String>) -> EnqueueHooksConfig {
            config(EnqueueHookAction::LocalCommand {
                program: path.display().to_string(),
                args,
            })
        }
        async fn server() -> (TcpListener, EnqueueHooksConfig) {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let cfg = web(format!("http://{}/hook", listener.local_addr().unwrap()));
            (listener, cfg)
        }
        async fn request(listener: &TcpListener) -> (TcpStream, Value) {
            tokio::time::timeout(Duration::from_secs(4), async {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut data = Vec::new();
                loop {
                    assert!(data.len() < 8192);
                    data.push(stream.read_u8().await.unwrap());
                    if data.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                let headers = String::from_utf8(data).unwrap().to_ascii_lowercase();
                assert!(headers.starts_with("post /hook http/1.1\r\n"));
                assert!(headers.contains("content-type: application/json\r\n"));
                assert!(!headers.contains("authorization:"));
                let size: usize = headers
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length: "))
                    .unwrap()
                    .parse()
                    .unwrap();
                assert!(size <= 2048);
                let mut body = vec![0; size];
                stream.read_exact(&mut body).await.unwrap();
                (stream, serde_json::from_slice(&body).unwrap())
            })
            .await
            .unwrap()
        }
        async fn accept(listener: &TcpListener) -> Value {
            let (mut stream, body) = request(listener).await;
            stream
                .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
            body
        }
        async fn silent(listener: &TcpListener) {
            assert!(
                tokio::time::timeout(Duration::from_millis(160), listener.accept())
                    .await
                    .is_err()
            );
        }
        fn recent(ctrl: &ServiceController) -> Vec<EnqueueHookRunView> {
            ctrl.enqueue_hooks.snapshot(Default::default()).recent_runs
        }
        fn claim(ctrl: &ServiceController, id: &str) {
            claim_as(ctrl, id, "external");
        }
        fn claim_as(ctrl: &ServiceController, id: &str, worker: &str) {
            ctrl.agent_tasks
                .claim_task(
                    id,
                    WorkerIdentity {
                        worker_kind: "codex".into(),
                        worker_id: worker.into(),
                        worker_name: None,
                        worker_session_id: None,
                        external_ref: None,
                        identity_verified: false,
                        identity_source: "self_reported".into(),
                    },
                    None,
                )
                .unwrap();
        }

        #[tokio::test]
        async fn phase4b_01_disabled_by_default() {
            let state: DesktopState = serde_json::from_str("{}").unwrap();
            assert!(!state.enqueue_hooks.enabled && state.enqueue_hooks.rules.is_empty());
            let (ctrl, p) = setup().await;
            let (listener, mut cfg) = server().await;
            cfg.enabled = false;
            ctrl.save_enqueue_hooks_config(cfg).await.unwrap();
            p2_queue(&ctrl, &p, None, false);
            assert_eq!(ctrl.agent_tasks.queued_hook_candidates().len(), 1);
            silent(&listener).await;
            assert!(recent(&ctrl).is_empty());
            assert!(ctrl.test_enqueue_hook("ehk_queue".into()).await.is_err());
            cleanup(ctrl).await;
        }

        #[tokio::test]
        async fn phase4b_02_loopback_literals_and_no_redirect() {
            for addr in [
                "http://127.0.0.1:8080/hook",
                "http://[::1]:8080/hook",
                "http://127.0.0.1:80/hook",
            ] {
                assert!(validate_config(web(addr)).is_ok(), "{addr}");
            }
            for addr in [
                "https://127.0.0.1:80/",
                "http://localhost:80",
                "http://example.com:80",
                "http://192.0.2.1:80",
                "http://[::2]:80",
                "http://u:p@127.0.0.1:80",
                "http://@127.0.0.1:80",
                "http://127.0.0.1",
                "http://[::1]:0",
                "http://127.1:80",
                "http://2130706433:80",
                "http://127.0.0.1:65536",
                "http://0177.0.0.1:80",
            ] {
                assert!(validate_config(web(addr)).is_err(), "{addr}");
            }
            let (ctrl, _) = setup().await;
            let (listener, cfg) = server().await;
            let (target, _) = server().await;
            ctrl.save_enqueue_hooks_config(cfg).await.unwrap();
            let respond = async {
                let (mut stream, _) = request(&listener).await;
                let reply = format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://{}/hook\r\nContent-Length: 0\r\n\r\n",
                    target.local_addr().unwrap()
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
            };
            let (result, _) = tokio::join!(ctrl.test_enqueue_hook("ehk_queue".into()), respond);
            assert_eq!(result.unwrap().status, "failed");
            silent(&target).await;
            // Accept the request but hold the connection without responding.
            let (result, _socket) = tokio::join!(
                ctrl.test_enqueue_hook("ehk_queue".into()),
                request(&listener)
            );
            let timed = result.unwrap();
            assert_eq!(timed.status, "timed_out");
            assert!((4900..9000).contains(&timed.duration_ms));
            cleanup(ctrl).await;
        }

        #[tokio::test]
        async fn phase4b_03_program_validation_and_protection() {
            let (ctrl, _) = setup().await;
            let writable_dir = ctrl.profile.home.join("files/work");
            let writable_exe = writable_dir.join("in_workspace.exe");
            std::fs::write(&writable_exe, b"validation only").unwrap();
            let dir = ctrl.profile.home.join("hook_bin");
            std::fs::create_dir_all(&dir).unwrap();
            let exe = dir.join("fixed.exe");
            std::fs::write(&exe, b"validation only").unwrap();
            // v0.8.0 Audit #5: Hook program or referenced script arg inside an authorized writable root must be rejected on save.
            assert!(
                ctrl.save_enqueue_hooks_config(local(&writable_exe, vec![]))
                    .await
                    .is_err()
            );
            let writable_script = writable_dir.join("hook.py");
            std::fs::write(&writable_script, b"print('hi')").unwrap();
            assert!(
                ctrl.save_enqueue_hooks_config(local(
                    &exe,
                    vec![writable_script.display().to_string()],
                ))
                .await
                .is_err()
            );
            assert!(
                ctrl.save_enqueue_hooks_config(local(
                    &exe,
                    vec![format!("--script={}", writable_script.display())],
                ))
                .await
                .is_err()
            );
            for bad in ["fixed.exe", r"\\host\share\a.exe", "//host/share/a.exe", ""] {
                assert!(validate_config(local(bad.as_ref(), vec![])).is_err());
            }
            for bad in ["script.BaT", "script.CMD"] {
                let path = dir.join(bad);
                std::fs::write(&path, b"").unwrap();
                assert!(validate_config(local(&path, vec![])).is_err());
            }
            assert!(validate_config(local(&dir.join("../hook_bin/fixed.exe"), vec![])).is_err());
            let link = ctrl.profile.home.join("alias");
            #[cfg(windows)]
            let symlink = std::os::windows::fs::symlink_dir(&dir, &link);
            #[cfg(unix)]
            let symlink = std::os::unix::fs::symlink(&dir, &link);
            if symlink.is_ok() {
                assert!(validate_config(local(&link.join("fixed.exe"), vec![])).is_err());
            } else {
                assert!(
                    cfg!(windows)
                        && std::env::var_os("MUSE_CONNECTOR_REQUIRE_SYMLINK_TESTS").is_none()
                );
            }
            for args in [
                vec!["a".into(); 33],
                vec!["a".repeat(513)],
                vec!["a\0b".into()],
            ] {
                assert!(validate_config(local(&exe, args)).is_err());
            }
            let mut cfg = local(&exe, vec!["a".repeat(512); 32]);
            cfg.enabled = false;
            assert!(!ctrl.access.is_write_protected_path(&exe));
            ctrl.save_enqueue_hooks_config(cfg).await.unwrap();
            ctrl.apply_current_cli_protection();
            assert!(ctrl.access.is_write_protected_path(&exe));
            assert!(
                ctrl.access
                    .is_write_protected_path(&exe.canonicalize().unwrap())
            );
            let p = ctrl.profile.clone();
            ctrl.shutdown().await;
            drop(ctrl);
            let ctrl = ServiceController::open_inner(p, Some(0));
            assert!(ctrl.access.is_write_protected_path(&exe));
            ctrl.save_enqueue_hooks_config(Default::default())
                .await
                .unwrap();
            assert!(!ctrl.access.is_write_protected_path(&exe));
            cleanup(ctrl).await;
        }

        #[tokio::test]
        async fn phase4b_04_queue_post_contains_only_metadata() {
            let (ctrl, mut p) = setup().await;
            std::fs::create_dir_all(ctrl.profile.home.join("files/work/PrivateSubdir")).unwrap();
            p.roots = Some(["work/PrivateSubdir".to_owned()].into());
            let (listener, cfg) = server().await;
            ctrl.set_task_space_policy(
                "default",
                Some(SpacePolicy {
                    disable_auto_cli: Some(true),
                    ..Default::default()
                }),
            )
            .unwrap();
            ctrl.save_enqueue_hooks_config(cfg).await.unwrap();
            let req = serde_json::from_value(json!({
                "title":"PrivateTitle", "goal":"PrivateGoal", "instructions":"PrivateInstructions",
                "root":"work/PrivateSubdir", "target_worker":"codex",
                "acceptance_criteria":["ok"], "out_of_scope":["no network"],
                "workspace_mode":"inplace", "require_plan_review":false, "idempotency_key":token::generate()
            })).unwrap();
            let (_, task) = ctrl.agent_tasks.submit_task(&p, req, "127.0.0.1").unwrap();
            assert!(
                ctrl.agent_tasks
                    .list_queued_auto_dispatch_candidates()
                    .is_empty()
            );
            let body = accept(&listener).await;
            chrono::DateTime::parse_from_rfc3339(body["timestamp"].as_str().unwrap()).unwrap();
            assert_eq!(
                body,
                json!({
                    "event":"task_queued","schema_version":1,"task_id":task.task_id,"space_id":"default",
                    "root":"work","target_worker":"codex","workspace_mode":"inplace",
                    "queued_seq":task.last_change_seq,"timestamp":body["timestamp"]
                })
            );
            assert!(
                !body.to_string().contains("Private") && !body.to_string().contains(&p.token_id)
            );
            p2_wait(&ctrl, || !recent(&ctrl).is_empty()).await;
            assert_eq!(recent(&ctrl)[0].status, "ok");
            cleanup(ctrl).await;
        }

        const FIXTURE: &str = "service::tests::phase4b::hook_fixture";
        const LITERAL: &str = "literal \"arg\" & | $HOME $(noop) {task_id} %PATH%";

        fn publish_fixture(path: std::path::PathBuf, contents: &str) {
            let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
            std::fs::write(&tmp, contents).unwrap();
            std::fs::rename(tmp, path).unwrap();
        }

        // Re-enter just this test in a private copy of the native test executable.
        #[test]
        fn hook_fixture() {
            let exe = std::env::current_exe().unwrap();
            if exe.file_name().unwrap() != "queue-fixture.exe" {
                return;
            }
            let dir = exe.parent().unwrap();
            let args: Vec<_> = std::env::args().skip(1).collect();
            if args.last().is_some_and(|s| s == "ignore-stdin") {
                return;
            }
            if args.iter().any(|s| s == "descendant") {
                let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                let addr = socket.local_addr().unwrap().to_string();
                let tag = args.last().unwrap();
                assert!(tag.starts_with("tsk_"));
                publish_fixture(dir.join(format!("child-{tag}.port")), &addr);
                std::thread::sleep(Duration::from_secs(30));
                return;
            }
            let body: Value = serde_json::from_reader(std::io::stdin().lock()).unwrap();
            let tag = body["task_id"].as_str().unwrap().to_owned();
            assert!(tag.starts_with("tsk_"));
            publish_fixture(
                dir.join(format!("received-{tag}.json")),
                &json!({"args":args,"body":body}).to_string(),
            );
            if args.last().is_some_and(|s| s == "hold") {
                let deadline = Instant::now() + Duration::from_secs(30);
                while !dir.join(format!("release-{tag}")).exists() {
                    assert!(Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            if args.last().is_some_and(|s| s == "slow") {
                let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                let addr = socket.local_addr().unwrap().to_string();
                publish_fixture(dir.join(format!("parent-{tag}.port")), &addr);
                let mut child = std::process::Command::new(&exe)
                    .args(["--exact", FIXTURE, "descendant", &tag])
                    .spawn()
                    .unwrap();
                child.wait().unwrap();
            }
        }

        fn fixture(ctrl: &ServiceController) -> std::path::PathBuf {
            let exe = ctrl.profile.home.join("queue-fixture.exe");
            let src = std::env::current_exe().unwrap();
            if std::fs::hard_link(&src, &exe).is_err() {
                std::fs::copy(&src, &exe).unwrap();
            }
            exe
        }

        async fn verify_tagged_tree_gone(ctrl: &ServiceController, task_id: &str) {
            for prefix in ["parent", "child"] {
                let path = ctrl.profile.home.join(format!("{prefix}-{task_id}.port"));
                p2_wait(ctrl, || path.is_file()).await;
                let addr = std::fs::read_to_string(&path).unwrap();
                p2_wait(ctrl, || std::net::TcpListener::bind(&addr).is_ok()).await;
            }
        }

        #[tokio::test]
        async fn phase4b_05_native_argv_stdin_and_timeout_tree() {
            let (ctrl, p) = setup().await;
            let exe = fixture(&ctrl);
            let args = vec!["--exact".into(), FIXTURE.into(), LITERAL.into()];
            ctrl.save_enqueue_hooks_config(local(&exe, args.clone()))
                .await
                .unwrap();
            let id = p2_queue(&ctrl, &p, None, false);
            p2_wait(&ctrl, || !recent(&ctrl).is_empty()).await;
            assert_eq!(recent(&ctrl)[0].status, "ok");
            let data: Value = serde_json::from_slice(
                &std::fs::read(ctrl.profile.home.join(format!("received-{id}.json"))).unwrap(),
            )
            .unwrap();
            assert_eq!(data["args"], json!(args));
            assert_eq!(data["body"]["task_id"], id);
            assert_eq!(data["body"]["event"], "task_queued");
            assert!(data["body"].get("title").is_none());
            ctrl.save_enqueue_hooks_config(local(
                &exe,
                vec!["--exact".into(), FIXTURE.into(), "slow".into()],
            ))
            .await
            .unwrap();
            let run = ctrl.test_enqueue_hook("ehk_queue".into()).await.unwrap();
            assert_eq!(run.status, "timed_out");
            assert!((9900..15000).contains(&run.duration_ms));
            assert_eq!(recent(&ctrl)[0], run);
            verify_tagged_tree_gone(&ctrl, "tsk_test").await;
            cleanup(ctrl).await;
        }

        #[tokio::test]
        async fn phase4b_06_only_approved_queue_not_review_nodes() {
            let (ctrl, p) = setup().await;
            ctrl.agent_tasks
                .set_inbox_mode(AgentTaskInboxMode::StrictApproval);
            let (listener, cfg) = server().await;
            ctrl.save_enqueue_hooks_config(cfg).await.unwrap();
            let id = p2_queue(&ctrl, &p, None, false);
            let tasks = &ctrl.agent_tasks;
            assert_eq!(
                tasks.get_task_detail(&id).unwrap().status,
                AgentTaskStatus::AwaitingApproval
            );
            assert!(tasks.queued_hook_candidates().is_empty());
            silent(&listener).await;
            assert_eq!(
                ctrl.decide_agent_task_approval(&id, true, None)
                    .unwrap()
                    .status,
                AgentTaskStatus::Queued
            );
            assert_eq!(accept(&listener).await["task_id"], id);
            p2_wait(&ctrl, || !recent(&ctrl).is_empty()).await;
            claim(&ctrl, &id);
            assert!(tasks.queued_hook_candidates().is_empty());
            let plan = tasks
                .submit_plan(
                    &id,
                    "external",
                    PlanSubmitInput {
                        summary: "plan".into(),
                        files_to_touch: vec![],
                        risks: vec![],
                    },
                )
                .unwrap();
            assert_eq!(plan.status, AgentTaskStatus::AwaitingPlanReview);
            assert!(tasks.queued_hook_candidates().is_empty());
            silent(&listener).await;
            tasks
                .reply_task(
                    None,
                    "desktop:local",
                    &id,
                    serde_json::from_value(json!({"action":"approve_plan"})).unwrap(),
                )
                .unwrap();
            let result = tasks
                .submit_result(
                    &id,
                    "external",
                    ResultSubmitInput {
                        summary: "done".into(),
                        ..Default::default()
                    },
                )
                .unwrap();
            assert_eq!(result.status, AgentTaskStatus::AwaitingReview);
            assert!(tasks.queued_hook_candidates().is_empty());
            silent(&listener).await;
            assert_eq!(recent(&ctrl).len(), 1);
            cleanup(ctrl).await;
        }

        #[tokio::test]
        async fn phase4b_07_filters_dedup_and_requeue_cooldown() {
            let (ctrl, p) = setup().await;
            let (listener, mut cfg) = server().await;
            let rule = &mut cfg.rules[0];
            rule.target_workers = vec![" Codex ".into(), "codex".into()];
            rule.space_ids = vec!["default".into(), " default ".into()];
            let mut other = rule.clone();
            other.id = "ehk_other".into();
            other.space_ids = vec!["elsewhere".into()];
            cfg.rules.push(other);
            let saved = ctrl.save_enqueue_hooks_config(cfg).await.unwrap();
            assert_eq!(saved.config.rules[0].target_workers, ["codex"]);
            assert_eq!(saved.config.rules[0].space_ids, ["default"]);
            p2_queue(&ctrl, &p, Some(LocalCliTool::Claude), false);
            p2_queue(&ctrl, &p, None, false);
            silent(&listener).await;
            let id = p2_queue(&ctrl, &p, Some(LocalCliTool::Codex), false);
            let body = accept(&listener).await;
            assert_eq!(body["task_id"], id);
            p2_wait(&ctrl, || !recent(&ctrl).is_empty()).await;
            ctrl.dispatch_queued_hooks();
            silent(&listener).await;
            claim(&ctrl, &id);
            ctrl.agent_tasks
                .release_claim(&id, "external", "handoff", None)
                .unwrap();
            let next = ctrl
                .agent_tasks
                .queued_hook_candidates()
                .into_iter()
                .find(|c| c.task_id == id)
                .unwrap();
            assert!(next.queued_seq > body["queued_seq"].as_u64().unwrap());
            assert!(saved.config.rules[0].matches(&next));
            silent(&listener).await;
            assert_eq!(recent(&ctrl).len(), 1);
            cleanup(ctrl).await;
        }

        #[tokio::test]
        async fn phase4b_08_busy_is_immediate_history_bounded_and_audited() {
            let (ctrl, p) = setup().await;
            let (listener, cfg) = server().await;
            ctrl.save_enqueue_hooks_config(cfg).await.unwrap();
            p2_queue(&ctrl, &p, None, false);
            let first = request(&listener).await;
            p2_queue(&ctrl, &p, None, false);
            let second = request(&listener).await;
            let started = Instant::now();
            let third = p2_queue(&ctrl, &p, None, false);
            p2_wait(&ctrl, || !recent(&ctrl).is_empty()).await;
            assert!(started.elapsed() < Duration::from_secs(2));
            assert_eq!(recent(&ctrl)[0].task_id, third);
            for _ in 0..21 {
                assert_eq!(
                    ctrl.test_enqueue_hook("ehk_queue".into())
                        .await
                        .unwrap()
                        .status,
                    "skipped_busy"
                );
            }
            let runs = recent(&ctrl);
            assert_eq!(runs.len(), 20);
            assert!(
                runs.iter()
                    .all(|r| r.status == "skipped_busy" && r.detail.is_none())
            );
            p2_wait(&ctrl, || {
                ctrl.api.audit().recent(None, 100).entries.iter().any(|e| {
                    e.text.contains("enqueue_hook")
                        && e.text.contains("skipped_busy")
                        && e.text.contains(&third)
                })
            })
            .await;
            silent(&listener).await;
            drop((first, second));
            cleanup(ctrl).await;
        }

        #[tokio::test]
        async fn phase4b_09_suspend_shutdown_and_disable_cancel_inflight() {
            for mode in 0..4 {
                let (ctrl, p) = setup().await;
                let (listener, mut cfg) = server().await;
                if mode == 2 {
                    cfg = local(
                        &fixture(&ctrl),
                        vec!["--exact".into(), FIXTURE.into(), "slow".into()],
                    );
                }
                ctrl.save_enqueue_hooks_config(cfg.clone()).await.unwrap();
                let queued = p2_queue(&ctrl, &p, None, false);
                let stream = if mode == 2 {
                    p2_wait(&ctrl, || {
                        ctrl.profile
                            .home
                            .join(format!("child-{queued}.port"))
                            .is_file()
                    })
                    .await;
                    None
                } else {
                    Some(request(&listener).await.0)
                };
                match mode {
                    0 => ctrl.suspend_for_update().await.unwrap(),
                    1 => ctrl.shutdown().await,
                    2 => {
                        cfg.enabled = false;
                        ctrl.save_enqueue_hooks_config(cfg.clone()).await.unwrap();
                    }
                    _ => ctrl.set_agent_tasks_enabled(false).await.unwrap(),
                }
                assert_eq!(recent(&ctrl)[0].status, "cancelled");
                if let Some(mut stream) = stream {
                    let mut one = [0];
                    assert!(!matches!(
                        tokio::time::timeout(Duration::from_secs(1), stream.read(&mut one))
                            .await
                            .unwrap(),
                        Ok(1)
                    ));
                } else {
                    verify_tagged_tree_gone(&ctrl, &queued).await;
                }
                assert_eq!(ctrl.profile.load_desktop().unwrap().enqueue_hooks, cfg);
                assert!(ctrl.test_enqueue_hook("ehk_queue".into()).await.is_err());
                ctrl.dispatch_queued_hooks();
                silent(&listener).await;
                assert_eq!(recent(&ctrl).len(), 1);
                cleanup(ctrl).await;
            }
        }

        #[tokio::test]
        async fn phase4b_10_manual_probe_and_rule_bounds() {
            let (ctrl, _) = setup().await;
            let (listener, mut cfg) = server().await;
            let rule = &cfg.rules[0];
            let mut raw = json!(rule);
            for key in ["id", "enabled", "cooldown_sec"] {
                raw.as_object_mut().unwrap().remove(key);
            }
            let default_rule: EnqueueHookRule = serde_json::from_value(raw).unwrap();
            assert!(!default_rule.enabled);
            assert_eq!(default_rule.cooldown_sec, 30);
            let mut duplicated = cfg.clone();
            duplicated.rules.push(rule.clone());
            assert!(validate_config(duplicated).is_err());
            for cooldown in [9, 10, 3600, 3601] {
                let mut next = cfg.clone();
                next.rules[0].cooldown_sec = cooldown;
                assert_eq!(
                    validate_config(next).is_ok(),
                    (10..=3600).contains(&cooldown)
                );
            }
            for label in ["   ".to_owned(), "a".repeat(49)] {
                let mut next = cfg.clone();
                next.rules[0].label = label;
                assert!(validate_config(next).is_err());
            }
            cfg.rules[0].id.clear();
            let mut too_many = cfg.clone();
            too_many.rules = vec![cfg.rules[0].clone(); 17];
            assert!(validate_config(too_many).is_err());
            let saved = ctrl.save_enqueue_hooks_config(cfg).await.unwrap();
            let id = saved.config.rules[0].id.clone();
            assert!(id.starts_with("ehk_"));
            let (run, body) = tokio::join!(ctrl.test_enqueue_hook(id), accept(&listener));
            let run = run.unwrap();
            assert_eq!(run.status, "ok");
            assert_eq!(body["event"], "hook_test");
            assert_eq!(body["task_id"], "tsk_test");
            assert_eq!(body["schema_version"], 1);
            assert_eq!(ctrl.snapshot().enqueue_hooks.recent_runs, [run]);
            cleanup(ctrl).await;
        }

        #[tokio::test]
        async fn phase4b_11_command_auto_extends_on_claim_isolates_webhooks_and_wakes_queued() {
            let (ctrl, p) = setup().await;
            // Generous startup margin for slower CI runners while staying fast.
            ctrl.enqueue_hooks
                .set_test_timings(Duration::from_millis(1800), Duration::from_millis(800));
            let exe = fixture(&ctrl);
            let (listener, mut cfg) = server().await;
            cfg.rules[0].id = "ehk_wh".into();
            cfg.rules[0].target_workers = vec!["claude".into()];
            let mut cmd_rule = local(&exe, vec!["--exact".into(), FIXTURE.into(), "slow".into()])
                .rules
                .pop()
                .unwrap();
            cmd_rule.id = "ehk_cmd".into();
            cmd_rule.target_workers = vec!["codex".into()];
            cfg.rules.push(cmd_rule);
            ctrl.save_enqueue_hooks_config(cfg).await.unwrap();

            // 1) Unclaimed slow command waits until tree is up, times out after claim_grace, and reaps tree.
            let t_unclaimed = p2_queue(&ctrl, &p, Some(LocalCliTool::Codex), false);
            let unclaimed_child = ctrl.profile.home.join(format!("child-{t_unclaimed}.port"));
            p2_wait(&ctrl, || unclaimed_child.is_file()).await;
            p2_wait(&ctrl, || {
                recent(&ctrl).iter().any(|r| r.task_id == t_unclaimed)
            })
            .await;
            let unclaimed_run = recent(&ctrl)
                .into_iter()
                .find(|r| r.task_id == t_unclaimed)
                .unwrap();
            assert_eq!(unclaimed_run.status, "timed_out");
            verify_tagged_tree_gone(&ctrl, &t_unclaimed).await;

            // 2) Fill BOTH command slots with 2 claimed slow commands past claim_grace.
            let t1 = p2_queue(&ctrl, &p, Some(LocalCliTool::Codex), false);
            let t1_child = ctrl.profile.home.join(format!("child-{t1}.port"));
            p2_wait(&ctrl, || t1_child.is_file()).await;
            claim(&ctrl, &t1);

            let t2 = p2_queue(&ctrl, &p, Some(LocalCliTool::Codex), false);
            let t2_child = ctrl.profile.home.join(format!("child-{t2}.port"));
            p2_wait(&ctrl, || t2_child.is_file()).await;
            claim(&ctrl, &t2);

            // Wait past claim_grace to prove BOTH claimed commands auto-extended.
            tokio::time::sleep(Duration::from_millis(2100)).await;
            assert!(
                recent(&ctrl)
                    .iter()
                    .all(|r| r.task_id != t1 && r.task_id != t2),
                "both claimed commands must stay alive past 1800ms claim_grace"
            );

            // 3) While BOTH command slots are full:
            //    (a) a 3rd command task records skipped_busy (without permanently burning seen),
            //    (b) a webhook task STILL fires promptly through the isolated webhook pool!
            let t3 = p2_queue(&ctrl, &p, Some(LocalCliTool::Codex), false);
            p2_wait(&ctrl, || {
                recent(&ctrl)
                    .iter()
                    .any(|r| r.task_id == t3 && r.status == "skipped_busy")
            })
            .await;

            let t_wh = p2_queue(&ctrl, &p, Some(LocalCliTool::Claude), false);
            let body = accept(&listener).await;
            assert_eq!(body["task_id"], t_wh);

            // 4) Cancel t1 -> t1's tree is immediately reaped AND releasing its command slot
            //    automatically wakes t3!
            ctrl.agent_tasks
                .cancel_task(None, "desktop:local", &t1, Some("stop hook"))
                .unwrap();
            p2_wait(&ctrl, || {
                recent(&ctrl)
                    .iter()
                    .any(|r| r.task_id == t1 && r.status == "cancelled")
            })
            .await;
            verify_tagged_tree_gone(&ctrl, &t1).await;

            let t3_child = ctrl.profile.home.join(format!("child-{t3}.port"));
            p2_wait(&ctrl, || t3_child.is_file()).await;
            ctrl.agent_tasks
                .cancel_task(None, "desktop:local", &t2, Some("cleanup"))
                .unwrap();
            ctrl.agent_tasks
                .cancel_task(None, "desktop:local", &t3, Some("cleanup"))
                .unwrap();
            verify_tagged_tree_gone(&ctrl, &t2).await;
            verify_tagged_tree_gone(&ctrl, &t3).await;
            cleanup(ctrl).await;
        }

        #[tokio::test]
        async fn phase4b_12_command_graceful_finish_and_superseded_reclaim_isolation() {
            let (ctrl, p) = setup().await;
            ctrl.enqueue_hooks
                .set_test_timings(Duration::from_millis(1800), Duration::from_millis(800));
            let exe = fixture(&ctrl);
            ctrl.save_enqueue_hooks_config(local(
                &exe,
                vec!["--exact".into(), FIXTURE.into(), "slow".into()],
            ))
            .await
            .unwrap();

            // 1) GracefulFinish after submit_result: survives initial portion of 800ms grace,
            //    then gets reaped when hung past 800ms.
            let id = p2_queue(&ctrl, &p, None, false);
            let id_child = ctrl.profile.home.join(format!("child-{id}.port"));
            p2_wait(&ctrl, || id_child.is_file()).await;
            claim(&ctrl, &id);
            tokio::time::sleep(Duration::from_millis(2000)).await;
            assert!(
                recent(&ctrl).iter().all(|r| r.task_id != id),
                "claimed command must auto-extend past claim_grace"
            );
            let submitted = Instant::now();
            ctrl.agent_tasks
                .submit_result(
                    &id,
                    "external",
                    ResultSubmitInput {
                        summary: "done".into(),
                        ..Default::default()
                    },
                )
                .unwrap();
            p2_wait(&ctrl, || recent(&ctrl).iter().any(|r| r.task_id == id)).await;
            let run = recent(&ctrl).into_iter().find(|r| r.task_id == id).unwrap();
            assert_eq!(run.status, "timed_out");
            assert!(submitted.elapsed() >= Duration::from_millis(800));
            verify_tagged_tree_gone(&ctrl, &id).await;

            // 2) Superseded round: release_claim + immediate re-claim by another worker MUST lock
            //    the old hook's exit grace so it cannot piggyback on the new round!
            let id2 = p2_queue(&ctrl, &p, None, false);
            let id2_child = ctrl.profile.home.join(format!("child-{id2}.port"));
            p2_wait(&ctrl, || id2_child.is_file()).await;
            claim(&ctrl, &id2);
            let released = Instant::now();
            ctrl.agent_tasks
                .release_claim(&id2, "external", "handoff", None)
                .unwrap();
            // Immediately re-claim with a distinct worker.
            claim_as(&ctrl, &id2, "next-worker");
            p2_wait(&ctrl, || recent(&ctrl).iter().any(|r| r.task_id == id2)).await;
            let run2 = recent(&ctrl)
                .into_iter()
                .find(|r| r.task_id == id2)
                .unwrap();
            assert_eq!(run2.status, "timed_out");
            assert!(released.elapsed() >= Duration::from_millis(800));
            verify_tagged_tree_gone(&ctrl, &id2).await;
            cleanup(ctrl).await;
        }

        #[tokio::test]
        async fn phase4b_13_proxy_sanitization_and_broken_pipe_exit_ok() {
            for valid in [
                "http://127.0.0.1:7890",
                "https://proxy.local:8443/",
                "socks5h://127.0.0.1:1080",
                "http://[::1]:8080",
            ] {
                assert!(enqueue_hooks::safe_proxy_url(valid).is_some(), "{valid}");
            }
            for invalid in [
                "http://user:secret@127.0.0.1:7890",
                "http://token@127.0.0.1:7890",
                "http://127.0.0.1:7890/path?auth=1",
                "http://proxy.invalid/demo-token/../",
                "https://proxy.invalid/secret/%2e%2e",
                "http://proxy.invalid/?auth=1",
                "http://proxy.invalid/#secret",
                "http://proxy.invalid/path",
                r"http://proxy.invalid\secret\..",
                "not-a-url",
            ] {
                assert_eq!(enqueue_hooks::safe_proxy_url(invalid), None, "{invalid}");
            }

            // A command that exits 0 immediately without reading stdin must still report "ok".
            let (ctrl, _) = setup().await;
            let exe = fixture(&ctrl);
            ctrl.save_enqueue_hooks_config(local(
                &exe,
                vec!["--exact".into(), FIXTURE.into(), "ignore-stdin".into()],
            ))
            .await
            .unwrap();
            let run = ctrl.test_enqueue_hook("ehk_queue".into()).await.unwrap();
            assert_eq!(run.status, "ok", "{run:?}");
            cleanup(ctrl).await;
        }

        #[tokio::test]
        async fn phase4b_14_probe_and_config_change_never_dispatch_unrelated_hooks() {
            let (ctrl, p) = setup().await;
            let id = p2_queue(&ctrl, &p, None, false);
            let exe = fixture(&ctrl);
            let (listener, mut cfg) = server().await;
            cfg.rules[0].id = "ehk_unrelated".into();
            let mut probe = local(
                &exe,
                vec!["--exact".into(), FIXTURE.into(), "ignore-stdin".into()],
            );
            cfg.rules.push(probe.rules.pop().unwrap());
            ctrl.save_enqueue_hooks_config(cfg).await.unwrap();
            let run = ctrl.test_enqueue_hook("ehk_queue".into()).await.unwrap();
            assert_eq!(run.status, "ok", "{run:?}");
            silent(&listener).await;
            assert_eq!(recent(&ctrl), [run]);

            ctrl.save_enqueue_hooks_config(local(
                &exe,
                vec!["--exact".into(), FIXTURE.into(), "hold".into()],
            ))
            .await
            .unwrap();
            let owner = ctrl.clone();
            let task = tauri::async_runtime::spawn(async move {
                owner.test_enqueue_hook("ehk_queue".into()).await.unwrap()
            });
            p2_wait(&ctrl, || {
                ctrl.profile.home.join("received-tsk_test.json").is_file()
            })
            .await;
            let (new_listener, replacement) = server().await;
            let mut replacement = replacement;
            replacement.rules[0].id = "ehk_new".into();
            ctrl.save_enqueue_hooks_config(replacement).await.unwrap();
            assert_eq!(task.await.unwrap().status, "cancelled");
            silent(&new_listener).await;
            assert!(recent(&ctrl).iter().all(|run| run.task_id != id));
            cleanup(ctrl).await;
        }

        #[tokio::test]
        async fn phase4b_15_natural_release_wakes_only_waiters_once() {
            let (ctrl, p) = setup().await;
            let exe = fixture(&ctrl);
            let cfg = local(&exe, vec!["--exact".into(), FIXTURE.into(), "hold".into()]);
            ctrl.save_enqueue_hooks_config(cfg).await.unwrap();
            let ready = |id: &str| {
                ctrl.profile
                    .home
                    .join(format!("received-{id}.json"))
                    .is_file()
            };
            let release = |id: &str| {
                std::fs::write(ctrl.profile.home.join(format!("release-{id}")), []).unwrap()
            };
            let mut ids = Vec::new();
            for _ in 0..4 {
                let id = p2_queue(&ctrl, &p, None, false);
                if ids.len() < 2 {
                    p2_wait(&ctrl, || ready(&id)).await;
                } else {
                    p2_wait(&ctrl, || {
                        recent(&ctrl)
                            .iter()
                            .any(|r| r.task_id == id && r.status == "skipped_busy")
                    })
                    .await;
                }
                ids.push(id);
            }
            // No task transition or explicit dispatch after this point.
            release(&ids[0]);
            p2_wait(&ctrl, || ready(&ids[2]) || ready(&ids[3])).await;
            assert_ne!(ready(&ids[2]), ready(&ids[3]));
            release(&ids[1]);
            p2_wait(&ctrl, || ready(&ids[2]) && ready(&ids[3])).await;
            for id in &ids[2..] {
                release(id);
            }
            p2_wait(&ctrl, || {
                recent(&ctrl).iter().filter(|r| r.status == "ok").count() == 4
            })
            .await;
            let runs = recent(&ctrl);
            assert_eq!(runs.len(), 6);
            for id in &ids[2..] {
                let busy = runs
                    .iter()
                    .find(|r| r.task_id == *id && r.status == "skipped_busy")
                    .unwrap();
                let ok = runs
                    .iter()
                    .find(|r| r.task_id == *id && r.status == "ok")
                    .unwrap();
                assert_ne!(busy.queued_seq, 0);
                assert_eq!(busy.queued_seq, ok.queued_seq);
                assert!(
                    ok.audit()
                        .path
                        .unwrap()
                        .contains(&format!("queued_seq={}", ok.queued_seq))
                );
            }
            cleanup(ctrl).await;
        }

        #[tokio::test]
        async fn phase4b_16_disable_drains_before_reenable_and_discards_stale_waiters() {
            let (ctrl, p) = setup().await;
            let exe = fixture(&ctrl);
            let cfg = local(&exe, vec!["--exact".into(), FIXTURE.into(), "hold".into()]);
            ctrl.save_enqueue_hooks_config(cfg.clone()).await.unwrap();
            let mut stop = ctrl.enqueue_hooks.subscribe();
            let reserve = || {
                ctrl.enqueue_hooks
                    .reserve(&cfg.rules[0], EnqueueHookPayload::sample(), &stop)
                    .unwrap()
            };
            let permits = [reserve(), reserve()];
            assert!(permits.iter().all(|run| !run.busy()));
            let waiting = p2_queue(&ctrl, &p, None, false);
            p2_wait(&ctrl, || {
                recent(&ctrl)
                    .iter()
                    .any(|r| r.task_id == waiting && r.status == "skipped_busy")
            })
            .await;
            let mut off = cfg.clone();
            off.enabled = false;
            let owner = ctrl.clone();
            let disabling = tauri::async_runtime::spawn(async move {
                owner.save_enqueue_hooks_config(off).await.unwrap()
            });
            tokio::time::timeout(Duration::from_secs(5), stop.changed())
                .await
                .unwrap()
                .unwrap();
            assert!(*stop.borrow());
            let enable_owner = ctrl.clone();
            let enabling = enable_owner.save_enqueue_hooks_config(cfg);
            tokio::pin!(enabling);
            tokio::select! {
                biased;
                _ = &mut enabling => panic!("re-enable passed the active drain"),
                _ = tokio::task::yield_now() => {}
            }
            drop(permits);
            assert!(!disabling.await.unwrap().config.enabled);
            assert!(enabling.await.unwrap().config.enabled);
            // A fresh dispatch of the same key must survive old waiter cancellation.
            ctrl.dispatch_queued_hooks();
            p2_wait(&ctrl, || {
                ctrl.profile
                    .home
                    .join(format!("received-{waiting}.json"))
                    .is_file()
            })
            .await;
            std::fs::write(ctrl.profile.home.join(format!("release-{waiting}")), []).unwrap();
            p2_wait(&ctrl, || {
                recent(&ctrl)
                    .iter()
                    .any(|r| r.task_id == waiting && r.status == "ok")
            })
            .await;
            assert_eq!(recent(&ctrl).len(), 2);
            cleanup(ctrl).await;
        }

        #[tokio::test]
        async fn phase4b_17_legacy_v075_queued_task_claim_extends_instead_of_superseding() {
            let (ctrl, p) = setup().await;
            let id = p2_queue(&ctrl, &p, None, false);
            let saved_profile = ctrl.profile.clone();
            ctrl.shutdown().await;
            drop(ctrl);

            // Simulate a v0.7.5 persisted Queued task whose meta.json has no queued_seq field.
            let meta_path = saved_profile
                .home
                .join("agent-tasks")
                .join("tasks")
                .join(&id)
                .join("meta.json");
            let mut meta: Value =
                serde_json::from_slice(&std::fs::read(&meta_path).unwrap()).unwrap();
            meta.as_object_mut().unwrap().remove("queued_seq");
            std::fs::write(&meta_path, serde_json::to_vec_pretty(&meta).unwrap()).unwrap();

            let ctrl = ServiceController::open_inner(saved_profile, Some(0));
            ctrl.agent_tasks.set_enabled(true);
            ctrl.agent_tasks.set_mcp_status(true, Some(18796), None);
            let candidate = ctrl
                .agent_tasks
                .queued_hook_candidates()
                .into_iter()
                .find(|c| c.task_id == id)
                .expect("legacy queued task must remain dispatchable after upgrade");
            assert!(candidate.queued_seq > 0);

            ctrl.enqueue_hooks
                .set_test_timings(Duration::from_millis(400), Duration::from_millis(300));
            let exe = fixture(&ctrl);
            let cfg = local(&exe, vec!["--exact".into(), FIXTURE.into(), "hold".into()]);
            ctrl.save_enqueue_hooks_config(cfg).await.unwrap();
            ctrl.dispatch_queued_hooks();
            let received = ctrl.profile.home.join(format!("received-{id}.json"));
            p2_wait(&ctrl, || received.is_file()).await;

            claim(&ctrl, &id);
            assert!(
                matches!(
                    ctrl.agent_tasks
                        .hook_task_lifecycle(&id, candidate.queued_seq),
                    enqueue_hooks::HookTaskLifecycle::Active { .. }
                ),
                "claiming a legacy v0.7.5 queued task must enter Active, not Superseded"
            );

            // Wait past claim_grace + finish_grace to prove the hook was extended, not killed.
            tokio::time::sleep(Duration::from_millis(900)).await;
            assert!(
                recent(&ctrl).iter().all(|r| r.task_id != id),
                "legacy queued task hook must stay alive after claim"
            );

            std::fs::write(ctrl.profile.home.join(format!("release-{id}")), []).unwrap();
            p2_wait(&ctrl, || {
                recent(&ctrl)
                    .iter()
                    .any(|r| r.task_id == id && r.status == "ok")
            })
            .await;
            let run = recent(&ctrl).into_iter().find(|r| r.task_id == id).unwrap();
            assert_eq!(run.queued_seq, candidate.queued_seq);
            cleanup(ctrl).await;
        }
    }
    #[tokio::test]
    async fn phase4_05_health_base_and_recovery_backoff() {
        let old: DesktopState = serde_json::from_str("{}").unwrap();
        assert_eq!(old.health_poll_interval_sec, None);
        assert_eq!(old.effective_health_poll_interval_sec(), 15);
        for base in [15, 30, 60, 120] {
            for (failures, expected) in [base, 15, 30, 60, 120, 120].into_iter().enumerate() {
                assert_eq!(
                    supervisor_interval_with_base(base, failures as u32).as_secs(),
                    expected
                );
            }
        }
        let p = profile();
        let ctrl = ServiceController::open_inner(p.clone(), Some(0));
        for (value, expected) in [(5, 15), (999, 120)] {
            let state = DesktopState {
                health_poll_interval_sec: Some(value),
                ..Default::default()
            };
            assert_eq!(state.effective_health_poll_interval_sec(), expected);
            assert!(ctrl.set_health_poll_interval(Some(value)).is_err());
        }
        assert!(ctrl.desktop_state().health_poll_interval_sec.is_none());
        drop(ctrl);
        std::fs::remove_dir_all(p.home).unwrap();
    }

    #[tokio::test]
    async fn phase4_06_health_save_and_wake() {
        let p = profile();
        let ctrl = ServiceController::open_inner(p.clone(), Some(0));
        let wake = ctrl.health_poll_changed.notified();
        assert_eq!(ctrl.set_health_poll_interval(Some(60)).unwrap(), 60);
        tokio::time::timeout(Duration::from_secs(1), wake)
            .await
            .unwrap();
        assert_eq!(p.load_desktop().unwrap().health_poll_interval_sec, Some(60));
        assert_eq!(ctrl.set_health_poll_interval(None).unwrap(), 15);
        assert_eq!(p.load_desktop().unwrap().health_poll_interval_sec, None);
        drop(ctrl);
        std::fs::remove_dir_all(p.home).unwrap();
    }

    #[tokio::test]
    async fn phase4_09_desktop_exposure_persist_ttl_and_revoke() {
        use crate::core::agent_tokens::AgentTokenScopes;
        use axum::{
            body::{Body, to_bytes},
            http::Request,
        };
        use tower::ServiceExt;
        let p = profile();
        p.initialize_development().unwrap();
        let ctrl = ServiceController::open_inner(p.clone(), Some(0));
        ctrl.save_file_access(AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [("work".into(), p.home.join("files"))].into(),
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            search: GrantScope::Folders,
            ..Default::default()
        })
        .await
        .unwrap();
        ctrl.agent_tasks.set_enabled(true);
        let auth = ctrl
            .create_agent_token(AgentTokenDraft {
                note: "phase4".into(),
                scopes: AgentTokenScopes {
                    read: true,
                    write: true,
                    search: true,
                    exec: false,
                    agent_tasks: true,
                },
                ..Default::default()
            })
            .await
            .unwrap();
        let caps = || async {
            let response = api::router(ctrl.api.clone())
                .oneshot(
                    Request::builder()
                        .uri("/agent/v1/agent-tasks/capabilities")
                        .header("authorization", format!("Bearer {}", auth.secret))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), 200);
            let body: Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap())
                    .unwrap();
            body["custom_mcp_workers"].clone()
        };
        let slug = "local-editor";
        let announce = || {
            ctrl.agent_tasks
                .record_mcp_client_activity(Some("Local Editor"), Some("1.0"), None)
        };
        announce();
        assert_eq!(caps().await, json!([]));
        assert!(
            ctrl.set_custom_mcp_worker_exposed("codex".into(), true)
                .is_err()
        );
        assert_eq!(
            ctrl.set_custom_mcp_worker_exposed(slug.into(), true)
                .unwrap(),
            vec![slug]
        );
        assert!(
            p.load_desktop()
                .unwrap()
                .exposed_custom_mcp_workers
                .contains(slug)
        );
        assert!(ctrl.snapshot().agent_tasks.discovered_mcp_clients[0].exposed_to_muse);
        assert_eq!(caps().await, json!([slug]));
        ctrl.agent_tasks
            .backdate_mcp_client_for_test("Local Editor", "2020-01-01T00:00:00Z");
        ctrl.agent_tasks
            .record_mcp_client_activity_with_eligibility(
                Some("Local Editor"),
                None,
                None,
                false,
                false,
            );
        assert_eq!(caps().await, json!([]));
        announce();
        assert_eq!(caps().await, json!([slug]));
        ctrl.set_custom_mcp_worker_exposed(slug.into(), false)
            .unwrap();
        assert_eq!(caps().await, json!([]));
        assert!(
            p.load_desktop()
                .unwrap()
                .exposed_custom_mcp_workers
                .is_empty()
        );
        for i in 0..16 {
            ctrl.set_custom_mcp_worker_exposed(format!("client-{i}"), true)
                .unwrap();
        }
        assert!(
            ctrl.set_custom_mcp_worker_exposed("overflow".into(), true)
                .is_err()
        );
        drop(ctrl);
        let reopened = ServiceController::open_inner(p.clone(), Some(0));
        assert!(
            reopened
                .agent_tasks
                .exposed_active_custom_mcp_workers()
                .is_empty()
        );
        reopened
            .agent_tasks
            .record_mcp_client_activity(Some("client-1"), None, None);
        assert_eq!(
            reopened.agent_tasks.exposed_active_custom_mcp_workers(),
            vec!["client-1"]
        );
        drop(reopened);
        std::fs::remove_dir_all(p.home).unwrap();
    }

    #[tokio::test]
    async fn desktop_saves_serialize_without_blocking_readers() {
        use std::sync::mpsc;
        let profile = profile();
        profile.initialize_development().unwrap();
        let mut initial = profile.load_desktop().unwrap();
        initial
            .agent_task_cli_paths
            .insert(LocalCliTool::Claude, "/demo/bin/claude".into());
        initial.device_name = "before".into();
        profile.save_desktop(&initial).unwrap();
        let ctrl = ServiceController::open_inner(profile.clone(), Some(0));

        let (entered, ready) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        let wait = std::sync::Mutex::new(wait);
        let first = AtomicBool::new(true);
        assert!(
            ctrl.before_desktop_save
                .set(Box::new(move || {
                    if first.swap(false, Ordering::SeqCst) {
                        entered.send(()).unwrap();
                        wait.lock()
                            .unwrap()
                            .recv_timeout(Duration::from_secs(15))
                            .unwrap();
                    }
                }))
                .is_ok()
        );

        let writer = ctrl.clone();
        let clear = tauri::async_runtime::spawn(async move {
            writer
                .set_agent_task_cli_path(LocalCliTool::Claude, None)
                .await
                .unwrap()
        });
        ready.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(ctrl.desktop_save_lock.try_lock().is_err());
        let other = ctrl.clone();
        let (attempt, started) = mpsc::channel();
        let update = std::thread::spawn(move || {
            attempt.send(()).unwrap();
            other
                .update_desktop(|state| {
                    state.device_name = "after".into();
                    Ok(true)
                })
                .unwrap()
        });
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        let reader = ctrl.clone();
        let (sent, read) = mpsc::channel();
        let reads = std::thread::spawn(move || {
            for _ in 0..1000 {
                let state = reader.desktop_state();
                assert_eq!(state.device_name, "before");
                assert!(
                    state
                        .agent_task_cli_paths
                        .contains_key(&LocalCliTool::Claude)
                );
            }
            sent.send(()).unwrap();
        });
        read.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!update.is_finished());
        resume.send(()).unwrap();
        reads.join().unwrap();
        clear.await.unwrap();
        assert!(update.join().unwrap());
        ctrl.shutdown().await;
        drop(ctrl);
        let saved = profile.load_desktop().unwrap();
        assert_eq!(saved.device_name, "after");
        assert!(
            !saved
                .agent_task_cli_paths
                .contains_key(&LocalCliTool::Claude)
        );
        std::fs::remove_dir_all(profile.home).unwrap();
    }

    #[tokio::test]
    async fn device_name_preserves_legacy_state_and_rejects_invalid_saves() {
        let profile = profile();
        profile.initialize_development().unwrap();
        std::fs::write(
            profile.state_path(),
            r#"{"start_minimized":true,"extra":"keep"}"#,
        )
        .unwrap();
        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        assert!(controller.snapshot().desktop.device_name.is_empty());

        let name = "测试笔记本 2_A-𠀀";
        assert!(
            controller
                .save_device_name(name.into(), false)
                .await
                .unwrap()
                .is_none()
        );
        controller.save_language(Language::English).await.unwrap();
        let saved = std::fs::read_to_string(profile.state_path()).unwrap();
        for invalid in [
            "",
            " leading",
            "trailing ",
            "bad/name",
            "bad\nname",
            "bad😃",
            &"机".repeat(33),
        ] {
            assert!(
                controller
                    .save_device_name(invalid.into(), false)
                    .await
                    .is_err()
            );
        }
        assert!(valid_device_name(&"𠀀".repeat(32)));
        assert_eq!(controller.snapshot().desktop.device_name, name);
        assert_eq!(
            std::fs::read_to_string(profile.state_path()).unwrap(),
            saved
        );
        assert_eq!(
            serde_json::from_str::<Value>(&saved).unwrap()["extra"],
            "keep"
        );
        drop(controller);

        let reopened = ServiceController::open_inner(profile.clone(), Some(0));
        let state = reopened.snapshot().desktop;
        assert_eq!(state.device_name, name);
        assert_eq!(state.language, Language::English);
        assert!(state.start_minimized);
        assert!(state.close_to_tray);
        drop(reopened);
        std::fs::remove_dir_all(profile.home).unwrap();
    }
    #[tokio::test]
    async fn muse_can_confirm_only_the_current_rename_with_its_own_credential() {
        let profile = profile();
        profile.initialize_development().unwrap();
        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("fixture".into(), profile.home.join("files"))].into(),
                read: GrantScope::Folders,
                ..AccessPolicy::default()
            })
            .await
            .unwrap();
        let issued = controller
            .create_agent_token(AgentTokenDraft::default())
            .await
            .unwrap();
        let previous = controller
            .save_device_name("笔记本".into(), true)
            .await
            .unwrap()
            .unwrap();
        let current = controller
            .save_device_name("工作笔记本".into(), true)
            .await
            .unwrap()
            .unwrap();
        let agent = issued.secret;
        let legacy = controller.api.token();
        let port = controller.toggle(true).await.unwrap().api_port;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let confirm = |id: &str, credential: &str| {
            client
                .post(format!(
                    "http://127.0.0.1:{port}/agent/v1/device-name/confirm"
                ))
                .bearer_auth(credential)
                .header("Content-Type", "application/json")
                .body(json!({"update_id": id}).to_string())
                .send()
        };
        assert_eq!(confirm(&current.id, &legacy).await.unwrap().status(), 401);
        assert_eq!(confirm(&previous.id, &agent).await.unwrap().status(), 409);
        assert!(
            profile
                .load_desktop()
                .unwrap()
                .device_name_update
                .unwrap()
                .pending
        );
        assert_eq!(confirm(&current.id, &agent).await.unwrap().status(), 200);
        assert_eq!(confirm(&current.id, &agent).await.unwrap().status(), 200);
        let stored = profile.load_desktop().unwrap();
        assert_eq!(stored.device_name, "工作笔记本");
        assert!(!stored.device_name_update.unwrap().pending);
        controller.shutdown().await;
        drop(controller);
        let reopened = ServiceController::open_inner(profile.clone(), Some(0));
        assert!(
            !reopened
                .snapshot()
                .desktop
                .device_name_update
                .unwrap()
                .pending
        );
        drop(reopened);
        std::fs::remove_dir_all(profile.home).unwrap();
    }

    #[tokio::test]
    async fn fresh_setup_is_distinct_from_repair_and_token_version_survives_restart() {
        let mut profile = profile();
        profile.onboarding_qa = true;
        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        let first = controller.snapshot();
        assert!(first.fresh_setup && !first.initialized);
        assert!(first.file_token_version.is_none());
        assert!(!first.legacy_api_enabled && !first.legacy_api_can_enable);
        assert!(profile.home.join("files/hello.txt").is_file());

        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("qa".into(), profile.home.join("files"))].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..AccessPolicy::default()
            })
            .await
            .unwrap();
        assert!(!controller.snapshot().initialized);
        assert!(controller.snapshot().legacy_api_can_enable);
        controller.set_legacy_api_enabled(true).await.unwrap();
        let saved = controller.snapshot();
        assert!(saved.initialized && !saved.fresh_setup && saved.legacy_api_enabled);
        assert!(saved.file_token_version.is_some());
        controller.shutdown().await;
        drop(controller);

        let reopened = ServiceController::open_inner(profile.clone(), Some(0));
        assert!(reopened.snapshot().legacy_api_enabled);
        assert_eq!(
            reopened.snapshot().file_token_version,
            saved.file_token_version
        );
        reopened.rotate_file_token().await.unwrap();
        assert_ne!(
            reopened.snapshot().file_token_version,
            saved.file_token_version
        );
        reopened.shutdown().await;
        drop(reopened);

        std::fs::write(profile.config_path(), "invalid config").unwrap();
        let broken = ServiceController::open_inner(profile.clone(), Some(0));
        let snapshot = broken.snapshot();
        assert!(!snapshot.fresh_setup && !snapshot.initialized);
        assert!(snapshot.setup_error.unwrap().contains("config.json"));
        broken.shutdown().await;
        drop(broken);
        std::fs::remove_dir_all(profile.home).unwrap();
    }
    #[tokio::test]
    async fn agent_only_setup_serves_authorized_files_and_revokes_without_a_legacy_token() {
        let mut profile = profile();
        profile.onboarding_qa = true;
        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Full,
                search: GrantScope::AllLocal,
                read: GrantScope::AllLocal,
                write: GrantScope::AllLocal,
                ..AccessPolicy::default()
            })
            .await
            .unwrap();
        assert!(!controller.snapshot().connection_configured);
        let issued = controller
            .create_agent_token(AgentTokenDraft::default())
            .await
            .unwrap();
        let key = issued.secret;
        assert!(controller.snapshot().connection_configured && controller.snapshot().agent_ready);
        assert!(!profile.token_path().exists());
        let started = controller.toggle(true).await.unwrap();
        assert!(started.api_up);
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let origin = format!("http://127.0.0.1:{}", started.api_port);

        let desktop: Value = client
            .get(format!("{origin}/agent/v1/locations/desktop"))
            .bearer_auth(&key)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(desktop["root"], "test-disk");
        assert_eq!(desktop["path"], "");
        let search: Value = client
            .post(format!("{origin}/agent/v1/search"))
            .bearer_auth(&key)
            .json(&json!({"name": "hello.txt"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(search["hits"][0]["root"], "test-disk");
        assert_eq!(search["hits"][0]["path"], "hello.txt");

        controller
            .rotate_agent_token(&issued.token.id)
            .await
            .unwrap();
        let obsolete = client
            .get(format!("{origin}/agent/v1/roots"))
            .bearer_auth(&key)
            .send()
            .await
            .unwrap();
        assert_eq!(obsolete.status(), reqwest::StatusCode::UNAUTHORIZED);
        controller.revoke_all_agent_tokens().await.unwrap();
        assert!(!controller.snapshot().agent_enabled && !controller.status().api_up);
        controller.shutdown().await;
        drop(controller);

        let reopened = ServiceController::open_inner(profile.clone(), Some(0));
        assert!(!reopened.snapshot().agent_enabled && !reopened.desktop_state().desired_enabled);
        assert!(!profile.token_path().exists());
        reopened.shutdown().await;
        drop(reopened);
        std::fs::remove_dir_all(profile.home).unwrap();
    }
    #[tokio::test]
    async fn full_access_can_initialize_and_search_without_a_legacy_token() {
        let mut profile = profile();
        profile.onboarding_qa = true;
        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        let policy = AccessPolicy {
            mode: ScopeMode::Full,
            search: GrantScope::AllLocal,
            ..AccessPolicy::default()
        };
        controller.save_file_access(policy.clone()).await.unwrap();
        let snapshot = controller.snapshot();
        assert!(snapshot.access_configured && !snapshot.initialized && !snapshot.fresh_setup);
        assert!(snapshot.setup_error.is_none());
        assert!(!profile.token_path().exists());
        let result = controller
            .search_local_files(SearchRequest {
                name: "hello".into(),
                ..SearchRequest::default()
            })
            .await
            .unwrap();
        assert_eq!(result.hits.len(), 1);
        assert_eq!(result.hits[0].root, "test-disk");
        controller.shutdown().await;
        drop(controller);

        let reopened = ServiceController::open_inner(profile.clone(), Some(0));
        assert_eq!(reopened.snapshot().file_access, Some(policy));
        assert!(reopened.snapshot().setup_error.is_none());
        reopened
            .save_file_access(AccessPolicy::default())
            .await
            .unwrap();
        assert!(
            reopened
                .search_local_files(SearchRequest::default())
                .await
                .is_err()
        );
        reopened.shutdown().await;
        drop(reopened);
        std::fs::remove_dir_all(profile.home).unwrap();
    }
    #[tokio::test]
    async fn folders_can_bootstrap_legacy_but_full_mode_does_not_expand_it() {
        let mut profile = profile();
        profile.onboarding_qa = true;
        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        let folders = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [("files".into(), profile.home.join("files"))].into(),
            network_roots: Default::default(),
            folder_grants: None,
            disks: None,
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
        };
        controller.save_file_access(folders.clone()).await.unwrap();
        assert!(!controller.snapshot().initialized);
        assert!(!profile.config_path().exists());
        assert!(!profile.token_path().exists());
        controller.set_legacy_api_enabled(true).await.unwrap();
        assert!(controller.snapshot().initialized);
        assert!(!controller.api.file_view().read_only);
        let full = AccessPolicy {
            mode: ScopeMode::Full,
            search: GrantScope::AllLocal,
            read: GrantScope::AllLocal,
            ..AccessPolicy::default()
        };
        assert!(controller.save_file_access(full.clone()).await.is_err());
        assert_eq!(controller.snapshot().file_access.as_ref(), Some(&folders));
        controller
            .save_file_access_edit(
                full,
                Some(FileAccessEdit {
                    expected_mode: Some(ScopeMode::Folders),
                    enable_all_operations: true,
                }),
            )
            .await
            .unwrap();
        let narrowed = controller.api.file_view();
        assert_eq!(narrowed.roots, folders.roots);
        assert!(narrowed.read_only);
        controller
            .save_file_access(AccessPolicy::default())
            .await
            .unwrap();
        assert!(controller.api.file_view().roots.is_empty());
        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(profile.home).unwrap();
    }
    #[tokio::test]
    async fn saved_scope_and_handle_io_agree_after_rejected_edits_and_two_to_one() {
        let mut profile = profile();
        profile.onboarding_qa = true;
        profile.initialize_development().unwrap();
        let home = profile.home.clone();
        let controller = ServiceController::open_inner(profile, Some(0));
        let full = AccessPolicy {
            mode: ScopeMode::Full,
            read: GrantScope::AllLocal,
            write: GrantScope::AllLocal,
            disks: Some(["test-disk".into()].into()),
            ..Default::default()
        };
        controller.save_file_access(full.clone()).await.unwrap();
        let issued = controller
            .create_agent_token(AgentTokenDraft::default())
            .await
            .unwrap();
        let port = controller.toggle(true).await.unwrap().api_port;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let origin = format!("http://127.0.0.1:{port}/agent/v1");
        let check = |alias: &'static str, expected: u16| {
            let write = client
                .post(format!("{origin}/write"))
                .bearer_auth(&issued.secret)
                .json(&json!({"root":alias,"path":"scope.txt","content":"test"}));
            let read = client
                .get(format!("{origin}/read?root={alias}&path=scope.txt"))
                .bearer_auth(&issued.secret);
            async move {
                for req in [write, read] {
                    assert_eq!(req.send().await.unwrap().status(), expected, "{alias}");
                }
            }
        };
        let empty = AccessPolicy {
            mode: ScopeMode::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..Default::default()
        };
        for invalid in [
            AccessPolicy {
                disks: Some(Default::default()),
                ..full.clone()
            },
            empty.clone(),
        ] {
            assert!(controller.save_file_access(invalid).await.is_err());
            assert_eq!(
                controller.snapshot().file_access.unwrap().mode,
                ScopeMode::Full
            );
            check("test-disk", 200).await;
        }
        let mut folders = empty.clone();
        for alias in ["one", "two"] {
            let dir = home.join("files").join(alias);
            std::fs::create_dir_all(&dir).unwrap();
            folders.roots.insert(alias.into(), dir);
        }
        controller.save_file_access(folders.clone()).await.unwrap();
        check("one", 200).await;
        check("two", 200).await;
        folders.roots.remove("two");
        controller.save_file_access(folders.clone()).await.unwrap();
        assert!(controller.save_file_access(empty).await.is_err());
        assert_eq!(
            controller.snapshot().file_access.unwrap().roots,
            folders.roots
        );
        check("one", 200).await;
        check("two", 403).await;
        check("test-disk", 403).await;
        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn switching_to_folders_keeps_only_the_saved_file_permissions() {
        use crate::core::access::FolderGrant;

        let mut profile = profile();
        profile.onboarding_qa = true;
        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        // This test asserts the Chinese form of a localized error. Drive
        // the language through the production path: save_language persists
        // it and updates the shared cell, while open_inner re-seeds the
        // cell from the loaded desktop state (whose default follows the
        // system locale).
        controller
            .save_language(crate::profile::Language::Chinese)
            .await
            .unwrap();
        let inside = profile.home.join("files/inside");
        let restricted = inside.join("restricted");
        let outside = profile.home.join("outside");
        std::fs::create_dir_all(&restricted).unwrap();
        std::fs::create_dir(&outside).unwrap();

        let initial = AccessPolicy {
            mode: ScopeMode::Full,
            roots: [
                ("inside".into(), inside.clone()),
                ("restricted".into(), restricted.clone()),
                ("outside".into(), outside.clone()),
            ]
            .into(),
            network_roots: Default::default(),
            disks: Some(["test-disk".into()].into()),
            folder_grants: Some(
                [
                    (
                        "inside".into(),
                        FolderGrant {
                            search: true,
                            ..Default::default()
                        },
                    ),
                    ("restricted".into(), FolderGrant::default()),
                    (
                        "outside".into(),
                        FolderGrant {
                            search: true,
                            ..Default::default()
                        },
                    ),
                ]
                .into(),
            ),
            search: GrantScope::Folders,
            read: GrantScope::Off,
            write: GrantScope::AllLocal,
        };
        controller.save_file_access(initial.clone()).await.unwrap();

        let mut folders = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: initial.roots.clone(),
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..Default::default()
        };
        let denied_change = AccessPolicy {
            roots: [("outside".into(), outside.clone())].into(),
            search: GrantScope::Off,
            ..folders.clone()
        };
        assert!(controller.save_file_access(denied_change).await.is_err());
        assert_eq!(controller.snapshot().file_access.as_ref(), Some(&initial));

        folders.roots.remove("restricted");
        folders.roots.insert("renamed".into(), restricted);
        let switch = Some(FileAccessEdit {
            expected_mode: Some(ScopeMode::Full),
            enable_all_operations: false,
        });
        controller
            .save_file_access_edit(folders.clone(), switch)
            .await
            .unwrap();
        assert_eq!(
            controller
                .save_file_access_edit(folders.clone(), switch)
                .await,
            Err("文件权限已变更，请检查后重新保存。".into())
        );
        let token = controller
            .create_agent_token(AgentTokenDraft::default())
            .await
            .unwrap()
            .secret;
        let port = controller.toggle(true).await.unwrap().api_port;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let base = format!("http://127.0.0.1:{port}/agent/v1");
        let roots = || {
            client
                .get(format!("{base}/roots"))
                .bearer_auth(&token)
                .send()
        };
        let write = |root| {
            client
                .post(format!("{base}/write"))
                .bearer_auth(&token)
                .json(&json!({"root": root, "path": "sample.txt", "content": "fixture"}))
                .send()
        };
        let reply = roots().await.unwrap().error_for_status().unwrap();
        let reply = reply.json::<serde_json::Value>().await.unwrap();
        assert_eq!(
            reply["roots"],
            json!({"search": ["inside", "outside"], "read": [], "write": ["inside", "renamed"]})
        );
        assert_eq!(write("outside").await.unwrap().status(), 403);
        assert!(!outside.join("sample.txt").exists());
        assert_eq!(write("inside").await.unwrap().status(), 200);
        assert_eq!(
            std::fs::read_to_string(inside.join("sample.txt")).unwrap(),
            "fixture"
        );

        controller
            .save_file_access_edit(
                folders,
                Some(FileAccessEdit {
                    expected_mode: Some(ScopeMode::Folders),
                    enable_all_operations: true,
                }),
            )
            .await
            .unwrap();
        assert_eq!(write("outside").await.unwrap().status(), 200);
        assert_eq!(
            std::fs::read_to_string(outside.join("sample.txt")).unwrap(),
            "fixture"
        );
        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(profile.home).unwrap();
    }
    #[tokio::test]
    async fn first_muse_grant_preserves_existing_legacy_read_only() {
        use crate::core::access::Operation;

        let profile = profile();
        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        let config = controller.api.config_snapshot();
        assert!(controller.snapshot().initialized);
        assert!(config.read_only);
        assert!(controller.access.policy().is_none());

        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: config.roots.clone(),
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..AccessPolicy::default()
        };
        controller.save_file_access(policy.clone()).await.unwrap();
        controller.shutdown().await;
        drop(controller);

        let reopened = ServiceController::open_inner(profile.clone(), Some(0));
        assert_eq!(reopened.api.file_view().roots, config.roots);
        assert!(reopened.api.file_view().read_only);
        assert_eq!(reopened.access.policy().as_ref(), Some(&policy));
        assert!(
            reopened
                .access
                .resolve_agent_target(Operation::Write, "development", "sample.txt")
                .is_ok()
        );
        reopened.shutdown().await;
        drop(reopened);
        std::fs::remove_dir_all(profile.home).unwrap();
    }

    #[tokio::test]
    async fn legacy_http_checks_each_folders_write_permission_and_revocation() {
        use crate::core::access::FolderGrant;

        let mut profile = profile();
        profile.onboarding_qa = true;
        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        let input = profile.home.join("files/input");
        let output = profile.home.join("files/output");
        std::fs::create_dir(&input).unwrap();
        std::fs::create_dir(&output).unwrap();
        let mut policy = AccessPolicy {
            mode: ScopeMode::Folders,
            disks: None,
            roots: [
                ("input".into(), input.clone()),
                ("output".into(), output.clone()),
            ]
            .into(),
            network_roots: Default::default(),
            folder_grants: Some(
                [
                    (
                        "input".into(),
                        FolderGrant {
                            search: true,
                            read: true,
                            write: false,
                        },
                    ),
                    (
                        "output".into(),
                        FolderGrant {
                            search: true,
                            read: true,
                            write: true,
                        },
                    ),
                ]
                .into(),
            ),
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
        };
        controller.save_file_access(policy.clone()).await.unwrap();
        controller.set_legacy_api_enabled(true).await.unwrap();
        let status = controller.toggle(true).await.unwrap();
        let url = format!("http://127.0.0.1:{}/api/write", status.api_port);
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let token = controller.api.token();
        let write = |root| {
            client
                .post(&url)
                .bearer_auth(&token)
                .json(&json!({
                    "root": root, "path": "sample.txt", "content": "fixture"
                }))
                .send()
        };
        assert_eq!(write("input").await.unwrap().status(), 403);
        assert!(!input.join("sample.txt").exists());
        assert_eq!(write("output").await.unwrap().status(), 200);
        assert_eq!(
            std::fs::read_to_string(output.join("sample.txt")).unwrap(),
            "fixture"
        );
        policy
            .folder_grants
            .as_mut()
            .unwrap()
            .get_mut("output")
            .unwrap()
            .write = false;
        controller.save_file_access(policy).await.unwrap();
        assert_eq!(write("output").await.unwrap().status(), 403);
        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(profile.home).unwrap();
    }
    #[tokio::test]
    async fn pause_and_shutdown_wait_for_a_request_already_receiving_its_body() {
        for exit in [false, true] {
            let profile = profile();
            let home = profile.home.clone();
            let controller = ServiceController::open_inner(profile, Some(0));
            assert!(controller.snapshot().legacy_api_enabled);
            let mut config = controller.api.config_snapshot();
            config.read_only = false;
            let (root, path) = config.roots.first_key_value().unwrap();
            let target = path.join("pending.txt");
            std::fs::write(&target, "old").unwrap();
            let body =
                json!({"root":root,"path":"pending.txt","content":"replacement"}).to_string();
            controller.configure(config).await.unwrap();
            let started = controller.toggle(true).await.unwrap();
            let before = controller.api.stats_snapshot()["total"].clone();
            let mut tcp = tokio::net::TcpStream::connect(("127.0.0.1", started.api_port))
                .await
                .unwrap();
            let headers = format!(
                "POST /api/write HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                controller.api.token(),
                body.len()
            );
            tcp.write_all(headers.as_bytes()).await.unwrap();
            let (partial, end) = body.as_bytes().split_at(body.len() - 1);
            tcp.write_all(partial).await.unwrap();
            let wait_for_file_request = async {
                while controller.api.stats_snapshot()["total"] == before {
                    tokio::task::yield_now().await;
                }
            };
            tokio::time::timeout(Duration::from_secs(1), wait_for_file_request)
                .await
                .unwrap();
            assert_eq!(controller.api.stats_snapshot()["file_activity"]["total"], 0);
            assert_eq!(std::fs::read_to_string(&target).unwrap(), "old");

            let mut status = controller.subscribe();
            let stop = tokio::spawn({
                let controller = controller.clone();
                async move {
                    if exit {
                        controller.exiting.store(true, Ordering::SeqCst);
                        controller.shutdown().await;
                    } else {
                        controller.toggle(false).await.unwrap();
                    }
                }
            });
            tokio::time::timeout(
                Duration::from_secs(1),
                status.wait_for(|s| s.health == Health::Stopping),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(!stop.is_finished());
            tcp.write_all(end).await.unwrap();
            let mut response = Vec::new();
            tokio::time::timeout(Duration::from_secs(1), tcp.read_to_end(&mut response))
                .await
                .unwrap()
                .unwrap();
            assert!(response.starts_with(b"HTTP/1.1 200"));
            stop.await.unwrap();
            assert!(!probe_owned_api(started.api_port, &controller.api.token()).await);
            assert_eq!(std::fs::read_to_string(&target).unwrap(), "replacement");
            assert_eq!(controller.desktop_state().desired_enabled, exit);
            drop(controller);
            std::fs::remove_dir_all(home).unwrap();
        }
    }

    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    #[tokio::test]
    async fn old_exec_preference_cannot_advertise_an_unsupported_runtime() {
        let profile = profile();
        let home = profile.home.clone();
        profile.initialize_development().unwrap();
        let mut desktop = profile.load_desktop().unwrap();
        desktop.exec_enabled = true;
        profile.save_desktop(&desktop).unwrap();
        let controller = ServiceController::open_inner(profile, Some(0));
        let snapshot = controller.snapshot();
        assert!(!snapshot.exec_supported);
        assert!(!snapshot.exec_enabled);
        assert!(!snapshot.exec_available);
        assert!(!snapshot.capabilities.tools.contains(&"exec"));
        assert!(controller.set_exec_enabled(true).await.is_err());
        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn unavailable_sandbox_keeps_preference_and_blocks_tools_tokens_and_requests_until_retry()
    {
        use crate::core::sandbox::{SandboxBackend, TEST_BACKEND};
        let profile = profile();
        profile.initialize_development().unwrap();
        let home = profile.home.clone();
        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), home.join("files"))].into(),
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..Default::default()
            })
            .await
            .unwrap();
        let issued = controller
            .create_agent_token(AgentTokenDraft::default())
            .await
            .unwrap();
        controller.set_exec_enabled(true).await.unwrap();
        controller.shutdown().await;
        drop(controller);
        TEST_BACKEND.set(Some(SandboxBackend::Unsupported));
        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        let port = controller.toggle(true).await.unwrap().api_port;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let origin = format!("http://127.0.0.1:{port}/agent/v1");
        let assert_effective = |enabled| {
            let s = controller.snapshot();
            assert_eq!(s.exec_enabled, enabled);
            assert_eq!(s.exec_available, enabled);
            assert_eq!(s.agent_tokens[0].effective_exec, enabled);
            assert_eq!(s.capabilities.tools.contains(&"exec"), enabled);
            let req = client
                .get(format!("{origin}/roots"))
                .bearer_auth(&issued.secret);
            async move {
                let roots: Value = req.send().await.unwrap().json().await.unwrap();
                assert_eq!(roots["exec"], enabled);
            }
        };
        assert!(!controller.recheck_sandbox().await);
        assert_effective(false).await;
        assert!(controller.set_exec_enabled(true).await.is_err());
        assert!(profile.load_desktop().unwrap().exec_enabled);
        assert!(
            controller
                .grant_timed_auto_approve(&issued.token.id, TimedGrantTier::Sandbox, 900)
                .is_err()
        );
        let res = client.post(format!("{origin}/exec")).bearer_auth(&issued.secret)
            .json(&json!({"mode": if cfg!(windows) {"cmd"} else {"sh"}, "command":"echo blocked","root":"work","cwd":"."}))
            .send().await.unwrap();
        assert_eq!(res.status(), 403);
        assert!(controller.snapshot().pending_approvals.is_empty());
        for backend in [
            SandboxBackend::MacosSeatbelt,
            SandboxBackend::LinuxBubblewrap,
            SandboxBackend::LinuxLandlock,
        ] {
            TEST_BACKEND.set(Some(backend));
            assert!(controller.recheck_sandbox().await);
            assert_eq!(controller.snapshot().sandbox_backend, backend);
            assert_effective(true).await;
            TEST_BACKEND.set(Some(SandboxBackend::Unsupported));
            assert!(controller.set_exec_enabled(true).await.is_err());
            assert_effective(false).await;
        }
        controller.set_exec_enabled(false).await.unwrap();
        assert!(!profile.load_desktop().unwrap().exec_enabled);
        TEST_BACKEND.set(Some(SandboxBackend::MacosSeatbelt));
        assert!(controller.recheck_sandbox().await);
        assert_effective(false).await;
        assert!(!profile.load_desktop().unwrap().exec_enabled);
        TEST_BACKEND.set(None);
        controller.set_exec_enabled(true).await.unwrap();
        assert_effective(true).await;
        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn exec_availability_requires_readable_and_writable_scope() {
        let profile = profile();
        let home = profile.home.clone();
        let controller = ServiceController::open_inner(profile, Some(0));
        let read_only_policy = AccessPolicy {
            mode: ScopeMode::Full,
            read: GrantScope::AllLocal,
            ..Default::default()
        };
        controller.save_file_access(read_only_policy).await.unwrap();
        controller.set_agent_access(true).await.unwrap();
        controller.set_exec_enabled(true).await.unwrap();

        let snapshot = controller.snapshot();
        assert!(snapshot.exec_supported);
        assert!(snapshot.exec_enabled);
        assert!(!snapshot.exec_available);
        assert!(!snapshot.capabilities.tools.contains(&"exec"));

        let read_write_policy = AccessPolicy {
            mode: ScopeMode::Full,
            read: GrantScope::AllLocal,
            write: GrantScope::AllLocal,
            ..Default::default()
        };
        controller
            .save_file_access(read_write_policy)
            .await
            .unwrap();
        let snapshot = controller.snapshot();
        assert!(snapshot.exec_enabled);
        assert!(snapshot.exec_available);
        assert!(snapshot.capabilities.tools.contains(&"exec"));

        controller
            .update_agent_token(
                &snapshot.agent_tokens[0].id,
                AgentTokenUpdate {
                    note: String::new(),
                    enabled: true,
                    scopes: crate::core::agent_tokens::AgentTokenScopes {
                        exec: false,
                        ..Default::default()
                    },
                    agent_task_inbox_mode: Default::default(),
                    roots: None,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let snapshot = controller.snapshot();
        assert!(snapshot.exec_available);
        assert!(!snapshot.agent_tokens[0].effective_exec);
        assert!(!snapshot.capabilities.tools.contains(&"exec"));

        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn supervisor_recovers_after_six_failures_and_preserves_manual_mapping() {
        let profile = profile();
        let home = profile.home.clone();
        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        let port = controller.toggle(true).await.unwrap().api_port;
        let mut tools_profile = profile;
        tools_profile.kind = crate::profile::ProfileKind::Production;
        let online = Arc::new(AtomicBool::new(false));
        let mut tunnel = TunnelManager::new(tools_profile);
        tunnel.test_cli = Some(Box::new({
            let online = online.clone();
            move |args| {
                assert_eq!(args, ["funnel", "status", "--json"]);
                if !online.load(Ordering::Acquire) {
                    return Err("test network offline".into());
                }
                Ok(serde_json::json!({
                    "TCP": {"443": {"HTTPS": true}},
                    "Web": {"fixture.ts.net:443": {"Handlers": {"/": {"Proxy": format!("http://127.0.0.1:{port}")}}}},
                    "AllowFunnel": {"fixture.ts.net:443": true}
                })
                .to_string())
            }
        }));
        controller.runtime.lock().await.tunnel = tunnel;
        for failures in 1..=6 {
            controller.supervise().await;
            assert_eq!(controller.runtime.lock().await.retries, failures);
            assert_eq!(
                supervisor_interval_with_base(15, failures).as_secs(),
                [15, 30, 60, 120, 120, 120][(failures - 1) as usize]
            );
        }
        online.store(true, Ordering::Release);
        controller.supervise().await;
        assert_eq!(controller.status().health, Health::Up);
        assert_eq!(controller.status().api_port, port);
        assert!(controller.runtime.lock().await.tunnel.is_borrowed());
        assert_eq!(controller.runtime.lock().await.retries, 0);
        controller.toggle(false).await.unwrap();
        controller.supervise().await;
        assert_eq!(controller.status().health, Health::Paused);
        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn supervisor_tick_preserves_relocation_metadata() {
        use crate::profile::ProviderKind;

        // Aenvo R2 finding 1: a supervisor tick must not reset the
        // relocation fields the manager's observe() published at startup.
        let profile = profile();
        let home = profile.home.clone();
        let controller = ServiceController::open_inner(profile, Some(0));
        controller
            .set_provider(
                ProviderSettings {
                    kind: ProviderKind::Tailscale,
                    https_port: 10000,
                    ..Default::default()
                },
                false,
            )
            .await
            .unwrap();
        controller.toggle(true).await.unwrap();
        {
            let mut runtime = controller.runtime.lock().await;
            runtime.tunnel.set_relocation_for_test(443, 10000);
        }
        // The standalone supervisor probe returns both relocation fields
        // as None, exactly like observe_tailscale_target does.
        controller
            .supervise_with(|_, _, _| async {
                Some(Ok(TunnelObservation {
                    cloudflare_diagnostic: None,
                    configured: true,
                    online: true,
                    url: Some("https://test.ts.net".into()),
                    note: "configured".into(),
                    ..Default::default()
                }))
            })
            .await;
        let status = controller.status();
        assert_eq!(status.effective_https_port, Some(10000));
        assert_eq!(status.relocated_from, Some(443));
        assert_eq!(status.health, Health::Up);
        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn slow_observation_does_not_delay_controls_or_restore_old_state() {
        use crate::profile::ProviderKind;

        let profile = profile();
        let home = profile.home.clone();
        let controller = ServiceController::open_inner(profile, Some(0));

        for action in ["pause", "switch", "exit"] {
            controller
                .set_provider(ProviderSettings::default(), false)
                .await
                .unwrap();
            controller.toggle(true).await.unwrap();
            let (started, wait_for_probe) = tokio::sync::oneshot::channel();
            let (complete, pending) = tokio::sync::oneshot::channel();
            let probe = tokio::spawn({
                let controller = controller.clone();
                async move {
                    controller
                        .supervise_with(|_, _, _| async {
                            started.send(()).unwrap();
                            pending.await.unwrap()
                        })
                        .await;
                }
            });

            tokio::time::timeout(Duration::from_secs(2), wait_for_probe)
                .await
                .expect("periodic probe should start")
                .unwrap();
            let start = Instant::now();
            tokio::time::timeout(Duration::from_secs(2), async {
                match action {
                    "pause" => {
                        controller.toggle(false).await.unwrap();
                    }
                    "switch" => {
                        controller
                            .set_provider(
                                ProviderSettings {
                                    kind: ProviderKind::CloudflareNamed,
                                    tunnel_id: "test-tunnel".into(),
                                    hostname: "muse.example.com".into(),
                                    ..ProviderSettings::default()
                                },
                                false,
                            )
                            .await
                            .unwrap();
                    }
                    "exit" => {
                        controller.exiting.store(true, Ordering::SeqCst);
                        controller.shutdown().await;
                    }
                    _ => unreachable!(),
                }
            })
            .await
            .expect("control should finish while probe is pending");
            let current = controller.status();
            assert_eq!(current.api_up, action == "switch");
            eprintln!(
                "{action}: {:.2?} with the probe still pending",
                start.elapsed()
            );
            complete.send(Some(Err("stale probe".into()))).unwrap();
            probe.await.unwrap();
            assert_eq!(controller.status().health, current.health);
            assert_eq!(controller.status().note, current.note);
        }
        drop(controller);
        let _ = std::fs::remove_dir_all(home);
    }

    #[tokio::test]
    async fn public_result_survives_polling_but_cannot_cross_a_restart() {
        let profile = profile();
        let home = profile.home.clone();
        let controller = ServiceController::open_inner(profile, Some(0));
        let observation = TunnelObservation {
            cloudflare_diagnostic: None,
            configured: true,
            online: true,
            url: Some("https://test.ts.net".into()),
            note: "configured".into(),
            ..Default::default()
        };
        controller.publish(
            Health::Up,
            true,
            observation.clone(),
            "configured".into(),
            1234,
        );
        let expected = controller.status();
        controller
            .mark_public_result(&expected, true, "verified")
            .unwrap();
        controller.publish(
            Health::Up,
            true,
            observation.clone(),
            "configured".into(),
            1234,
        );
        assert_eq!(controller.status().public_verified, Some(true));
        assert_eq!(controller.status().note, "verified");
        controller.publish(
            Health::Paused,
            false,
            Default::default(),
            "paused".into(),
            1234,
        );
        assert!(
            controller
                .mark_public_result(&expected, true, "stale")
                .is_err()
        );
        controller.publish(Health::Up, true, observation, "configured".into(), 1234);
        assert_eq!(controller.status().public_verified, None);
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn agent_public_result_is_separate_and_expires_on_credential_change() {
        let profile = profile();
        let home = profile.home.clone();
        let controller = ServiceController::open_inner(profile, Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("files".into(), home.join("files"))].into(),
                read: GrantScope::Folders,
                ..Default::default()
            })
            .await
            .unwrap();
        controller.set_agent_access(true).await.unwrap();
        let (_probe_secret, _probe_guard, token_version, policy) =
            controller.agent_probe_context().await.unwrap();
        let observation = TunnelObservation {
            cloudflare_diagnostic: None,
            configured: true,
            online: true,
            url: Some("https://test.ts.net".into()),
            note: "configured".into(),
            ..Default::default()
        };
        controller.publish(
            Health::Up,
            true,
            observation.clone(),
            "configured".into(),
            1234,
        );
        let expected = controller.status();
        controller
            .mark_public_result(&expected, false, "legacy failed")
            .unwrap();
        controller
            .mark_agent_public_result(
                &expected,
                token_version.as_deref(),
                &policy,
                true,
                false,
                None,
            )
            .await
            .unwrap();
        controller.publish(Health::Up, true, observation, "configured".into(), 1234);
        let verified = controller.status();
        assert_eq!(verified.agent_public_verified, Some(true));
        assert_eq!(verified.public_verified, Some(false));

        controller.set_agent_access(true).await.unwrap();
        assert_eq!(controller.status().agent_public_verified, None);
        assert!(
            controller
                .mark_agent_public_result(
                    &expected,
                    token_version.as_deref(),
                    &policy,
                    true,
                    false,
                    None
                )
                .await
                .is_err()
        );
        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn inconclusive_probe_and_peer_activity_track_connection_lifecycle() {
        let profile = profile();
        let home = profile.home.clone();
        let controller = ServiceController::open(profile);
        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [("work".into(), home.join("files"))].into(),
            read: GrantScope::Folders,
            ..Default::default()
        };
        controller.save_file_access(policy.clone()).await.unwrap();
        controller.set_agent_access(true).await.unwrap();
        let observation = TunnelObservation {
            cloudflare_diagnostic: None,
            configured: true,
            online: true,
            url: Some("https://test.ts.net".into()),
            note: "configured".into(),
            ..Default::default()
        };
        controller.publish(
            Health::Up,
            true,
            observation.clone(),
            "configured".into(),
            1234,
        );
        let expected = controller.status();
        let (_, guard, token_version, _) = controller.agent_probe_context().await.unwrap();
        drop(guard);

        controller
            .mark_agent_public_result(
                &expected,
                token_version.as_deref(),
                &policy,
                false,
                true,
                Some("stage=connect kind=timeout"),
            )
            .await
            .unwrap();
        let after_inconclusive = controller.status();
        assert_eq!(after_inconclusive.agent_public_verified, Some(false));
        assert!(after_inconclusive.agent_probe_inconclusive);
        assert!(after_inconclusive.agent_peer_verified_at.is_none());

        controller.notify_agent_authenticated(true);
        let after_peer = controller.status();
        assert!(after_peer.agent_peer_verified_at.is_some());

        // Same active connection preserves both fields across periodic publish.
        controller.publish(Health::Up, true, observation, "configured".into(), 1234);
        let preserved = controller.status();
        assert!(preserved.agent_probe_inconclusive);
        assert!(preserved.agent_peer_verified_at.is_some());

        // Changing endpoint URL resets peer/probe verification state.
        let switched = TunnelObservation {
            cloudflare_diagnostic: None,
            configured: true,
            online: true,
            url: Some("https://other.ts.net".into()),
            note: "configured".into(),
            ..Default::default()
        };
        controller.publish(Health::Up, true, switched, "configured".into(), 1234);
        let reset = controller.status();
        assert_eq!(reset.agent_public_verified, None);
        assert!(!reset.agent_probe_inconclusive);
        assert!(reset.agent_peer_verified_at.is_none());

        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn runtime_logs_record_health_levels_public_probe_detail_and_setup_errors() {
        let profile = profile();
        let home = profile.home.clone();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("desktop-state.json"), "{broken-json").unwrap();
        let broken = ServiceController::open_inner(profile.clone(), Some(0));
        let startup_entries = broken.logs.recent(None, 50).entries;
        assert!(startup_entries.iter().any(|r| {
            r.text.contains("\"category\":\"service\"")
                && r.text.contains("\"level\":\"error\"")
                && (r.text.contains("启动配置检查失败")
                    || r.text.contains("Startup configuration check failed"))
        }));
        drop(broken);
        std::fs::remove_dir_all(&home).unwrap();

        let clean_profile = super::tests::profile();
        let clean_home = clean_profile.home.clone();
        let controller = ServiceController::open_inner(clean_profile, Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("files".into(), clean_home.join("files"))].into(),
                read: GrantScope::Folders,
                ..Default::default()
            })
            .await
            .unwrap();
        controller.set_agent_access(true).await.unwrap();
        let (_probe_secret, _probe_guard, token_version, policy) =
            controller.agent_probe_context().await.unwrap();
        let observation = TunnelObservation {
            cloudflare_diagnostic: None,
            configured: true,
            online: true,
            url: Some("https://test.ts.net".into()),
            note: "configured".into(),
            ..Default::default()
        };
        controller.publish(
            Health::Up,
            true,
            observation.clone(),
            "configured".into(),
            1234,
        );
        let expected = controller.status();
        controller
            .mark_agent_public_result(
                &expected,
                token_version.as_deref(),
                &policy,
                false,
                false,
                Some("stage=status http=502"),
            )
            .await
            .unwrap();
        controller.publish(
            Health::Degraded,
            true,
            Default::default(),
            "degraded-note".into(),
            1234,
        );
        controller.publish(
            Health::Down,
            false,
            Default::default(),
            "down-note".into(),
            1234,
        );
        let entries = controller.logs.recent(None, 100).entries;
        assert!(entries.iter().any(|r| {
            r.text.contains("\"category\":\"health\"")
                && r.text.contains("\"level\":\"warning\"")
                && r.text.contains("stage=status http=502")
        }));
        assert!(entries.iter().any(|r| {
            r.text.contains("\"category\":\"tunnel\"")
                && r.text.contains("\"level\":\"warning\"")
                && r.text.contains("degraded-note")
        }));
        assert!(entries.iter().any(|r| {
            r.text.contains("\"category\":\"tunnel\"")
                && r.text.contains("\"level\":\"error\"")
                && r.text.contains("down-note")
        }));
        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(clean_home).unwrap();
    }
    #[tokio::test]
    async fn phase2_10_stop_maintenance_exec_off_revoke_and_preserve_rules() {
        use crate::core::{agent_tokens::AgentTokenScopes, scheduled_grants::SchedulePattern};
        let profile = profile();
        profile.initialize_development().unwrap();
        let home = profile.home.clone();
        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), home.join("files"))].into(),
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                search: GrantScope::Folders,
                ..Default::default()
            })
            .await
            .unwrap();
        controller.set_exec_enabled(true).await.unwrap();
        let id = controller
            .create_agent_token(AgentTokenDraft {
                note: "scheduled".into(),
                scopes: AgentTokenScopes {
                    search: true,
                    read: true,
                    write: true,
                    exec: true,
                    agent_tasks: false,
                },
                ..Default::default()
            })
            .await
            .unwrap()
            .token
            .id;
        let v = controller
            .upsert_scheduled_grant(ScheduledGrantDraft {
                id: None,
                label: None,
                token_id: id.clone(),
                tier: TimedGrantTier::Sandbox,
                pattern: SchedulePattern::Once {
                    start_at_ms: chrono::Utc::now().timestamp_millis() + 600000,
                    duration_sec: 600,
                },
                mute_pre_alert: false,
                expected_revision: None,
                expected_updated_at_ms: None,
            })
            .await
            .unwrap();
        assert_eq!(
            profile
                .load_desktop()
                .unwrap()
                .scheduled_grants_min_revision,
            1
        );
        let activate = || {
            controller.exec.activate_scheduled_grant(
                &v.id,
                &id,
                v.tier,
                600,
                &controller.exec.schedule_scope(&id).unwrap(),
                chrono::Utc::now().timestamp_millis(),
            )
        };
        assert!(activate().is_err());
        controller.toggle(true).await.unwrap();
        for step in 0..3 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            activate().unwrap();
            assert_eq!(controller.exec.active_timed_grants().len(), 1);
            match step {
                0 => {
                    controller.toggle(false).await.unwrap();
                }
                1 => controller.suspend_for_update().await.unwrap(),
                _ => controller.set_exec_enabled(false).await.unwrap(),
            }
            assert!(controller.exec.active_timed_grants().is_empty());
            assert!(activate().is_err());
            assert_eq!(
                controller.snapshot().scheduled_grants.rules,
                vec![v.clone()]
            );
            match step {
                0 => {
                    controller.toggle(true).await.unwrap();
                }
                1 => controller.resume_after_update_failure().await,
                _ => {}
            }
        }
        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn failed_installer_can_restore_the_persisted_connection_intent() {
        let profile = profile();
        let home = profile.home.clone();
        let controller = ServiceController::open_inner(profile, Some(0));
        controller.toggle(true).await.unwrap();
        controller.suspend_for_update().await.unwrap();
        assert!(!controller.status().api_up);
        assert!(controller.snapshot().desktop.desired_enabled);
        assert!(controller.maintenance.load(Ordering::Relaxed));
        controller.resume_after_update_failure().await;
        assert!(controller.status().api_up);
        assert!(!controller.maintenance.load(Ordering::Relaxed));
        controller.toggle(false).await.unwrap();
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }
    #[tokio::test]
    async fn shutdown_stops_local_mcp_server() {
        let profile = profile();
        let home = profile.home.clone();
        let controller = ServiceController::open_inner(profile, Some(0));
        controller.set_agent_tasks_enabled(true).await.unwrap();
        let mcp_endpoint = controller
            .snapshot()
            .agent_tasks
            .mcp_endpoint
            .expect("mcp endpoint should be populated when enabled");
        assert!(controller.snapshot().agent_tasks.mcp_running);
        let mcp_port: u16 = mcp_endpoint
            .trim_start_matches("http://127.0.0.1:")
            .trim_end_matches("/mcp")
            .parse()
            .expect("valid loopback mcp port");
        assert!(
            tokio::net::TcpStream::connect(("127.0.0.1", mcp_port))
                .await
                .is_ok()
        );
        controller.shutdown().await;
        assert!(!controller.snapshot().agent_tasks.mcp_running);
        assert!(
            tokio::net::TcpStream::connect(("127.0.0.1", mcp_port))
                .await
                .is_err()
        );
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }
    #[tokio::test]
    async fn owned_listener_pause_and_restart_stay_isolated() {
        let profile = profile();
        let home = profile.home.clone();
        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        controller.toggle(true).await.unwrap();
        let port = controller.status().api_port;
        assert!(port > 0);
        assert!(controller.status().api_up);
        assert!(probe_owned_api(port, &controller.api.token()).await);
        assert!(controller.status().url.is_none());
        controller.toggle(false).await.unwrap();
        assert!(
            tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_err()
        );
        assert!(!profile.load_desktop().unwrap().desired_enabled);
        drop(controller);
        let reopened = ServiceController::open_inner(profile, Some(0));
        assert!(!reopened.snapshot().desktop.desired_enabled);
        assert!(!reopened.status().api_up);
        drop(reopened);
        std::fs::remove_dir_all(home).unwrap();
    }
    #[tokio::test]
    async fn saving_the_current_provider_does_not_restart_or_write_state() {
        let profile = profile();
        let home = profile.home.clone();
        let controller = ServiceController::open_inner(profile, Some(0));
        controller.toggle(true).await.unwrap();
        let port = controller.status().api_port;
        let status_before = controller.status().last_check;
        let logs_before = controller.logs.recent(None, 1000).last_seq;
        let state_before = std::fs::read(controller.profile.state_path()).unwrap();
        controller
            .set_provider(controller.snapshot().desktop.provider, false)
            .await
            .unwrap();
        assert_eq!(controller.status().api_port, port);
        assert_eq!(controller.status().last_check, status_before);
        assert_eq!(controller.logs.recent(None, 1000).last_seq, logs_before);
        assert_eq!(
            std::fs::read(controller.profile.state_path()).unwrap(),
            state_before
        );
        assert!(probe_owned_api(port, &controller.api.token()).await);
        controller.toggle(false).await.unwrap();
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }
    #[tokio::test]
    async fn unrelated_listener_is_never_reported_as_owned_api() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let profile = profile();
        let home = profile.home.clone();
        let controller = ServiceController::open_inner(profile, Some(port));
        assert!(controller.toggle(true).await.is_err());
        assert_eq!(controller.status().health, Health::Conflict);
        assert!(!controller.status().api_up);
        controller.toggle(false).await.unwrap();
        assert!(
            tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_ok()
        );
        drop(controller);
        drop(listener);
        std::fs::remove_dir_all(home).unwrap();
    }
    #[tokio::test]
    async fn crashed_api_task_is_restarted_by_supervisor() {
        let profile = profile();
        let home = profile.home.clone();
        let controller = ServiceController::open_inner(profile, Some(0));
        controller.toggle(true).await.unwrap();
        {
            let mut runtime = controller.runtime.lock().await;
            runtime.api_task.as_ref().unwrap().abort();
            let _ = runtime.api_task.take().unwrap().await;
            controller.start_locked(&mut runtime).await.unwrap();
        }
        assert!(controller.status().api_up);
        controller.toggle(false).await.unwrap();
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn exec_ceiling_busy_gate_is_global_across_principals() {
        use crate::core::exec_policy::{ExecMode, ExecRequest};
        use crate::core::exec_runtime::{ExecJobStatus, ExecSubmitError};
        let (shell_mode, sleep_cmd) = if cfg!(windows) {
            (ExecMode::Cmd, "ping -n 30 127.0.0.1")
        } else {
            (ExecMode::Sh, "sleep 30")
        };
        let profile = profile();
        let home = profile.home.clone();
        let controller = ServiceController::open_inner(profile, Some(0));
        let mut policy = AccessPolicy {
            mode: ScopeMode::Folders,
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..Default::default()
        };
        for alias in ["a", "b"] {
            let path = home.join("files").join(alias);
            std::fs::create_dir_all(&path).unwrap();
            policy.roots.insert(alias.into(), path);
        }
        controller.save_file_access(policy).await.unwrap();
        let issued_a = controller
            .create_agent_token(AgentTokenDraft::default())
            .await
            .unwrap();
        let issued_b = controller
            .create_agent_token(AgentTokenDraft::default())
            .await
            .unwrap();
        let principal_a = controller
            .access
            .principal_by_id(&issued_a.token.id)
            .unwrap();
        let principal_b = controller
            .access
            .principal_by_id(&issued_b.token.id)
            .unwrap();
        controller.set_exec_enabled(true).await.unwrap();
        controller.exec.set_exec_concurrency_limit(2);
        let submit_ping = |principal: &crate::core::agent_tokens::AgentPrincipal, alias: &str| {
            controller.exec.submit(
                principal,
                ExecRequest {
                    root: alias.into(),
                    mode: shell_mode,
                    command: Some(sleep_cmd.into()),
                    ..Default::default()
                },
                controller.access.legacy_requests.read().unwrap(),
                "test",
            )
        };
        let wait_running = |token_id: &str, job_id: &str| {
            for _ in 0..40 {
                if controller
                    .exec
                    .get_job_for(token_id, job_id)
                    .map(|view| view.status == ExecJobStatus::Running)
                    .unwrap_or(false)
                {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            panic!("job {job_id} did not reach Running");
        };
        // First job (principal A) is approved and starts running.
        let first = submit_ping(&principal_a, "a").unwrap().1;
        controller
            .resolve_exec_approval(&first.approval.unwrap().id, ApprovalDecision::AllowOnce)
            .unwrap();
        wait_running(&principal_a.token_id, &first.job_id);
        // Second job (principal B) fills the shared pool.
        let second = submit_ping(&principal_b, "b").unwrap().1;
        controller
            .resolve_exec_approval(&second.approval.unwrap().id, ApprovalDecision::AllowOnce)
            .unwrap();
        wait_running(&principal_b.token_id, &second.job_id);
        // The pool is global: the next submit is Busy, whichever principal asks.
        assert!(matches!(
            submit_ping(&principal_a, "a"),
            Err(ExecSubmitError::Busy)
        ));
        assert!(matches!(
            submit_ping(&principal_b, "b"),
            Err(ExecSubmitError::Busy)
        ));
        // Cancel the two running jobs and wait for them to terminate, so
        // their processes no longer hold the fixture directory open.
        controller
            .exec
            .cancel_job_for(&principal_a.token_id, &first.job_id);
        controller
            .exec
            .cancel_job_for(&principal_b.token_id, &second.job_id);
        for (token_id, job_id) in [
            (&principal_a.token_id, &first.job_id),
            (&principal_b.token_id, &second.job_id),
        ] {
            for _ in 0..40 {
                if controller
                    .exec
                    .get_job_for(token_id, job_id)
                    .map(|view| view.status.is_terminal())
                    .unwrap_or(true)
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
        drop(controller);
        // Windows releases the cancelled jobs' file handles asynchronously;
        // retry the fixture cleanup briefly instead of racing it.
        for attempt in 0..20 {
            match std::fs::remove_dir_all(&home) {
                Ok(()) => break,
                Err(_) if attempt < 19 => std::thread::sleep(std::time::Duration::from_millis(250)),
                Err(err) => panic!("failed to remove fixture dir: {err}"),
            }
        }
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn exec_submit_returns_promptly_despite_large_wait_ms() {
        use crate::core::exec_policy::{ExecMode, ExecRequest};
        use crate::core::exec_runtime::ExecJobStatus;
        let (shell_mode, sleep_cmd) = if cfg!(windows) {
            (ExecMode::Cmd, "ping -n 30 127.0.0.1")
        } else {
            (ExecMode::Sh, "sleep 30")
        };
        let profile = profile();
        let home = profile.home.clone();
        let controller = ServiceController::open_inner(profile, Some(0));
        let mut policy = AccessPolicy {
            mode: ScopeMode::Folders,
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..Default::default()
        };
        let path = home.join("files").join("a");
        std::fs::create_dir_all(&path).unwrap();
        policy.roots.insert("a".into(), path);
        controller.save_file_access(policy).await.unwrap();
        let issued = controller
            .create_agent_token(AgentTokenDraft::default())
            .await
            .unwrap();
        let principal = controller.access.principal_by_id(&issued.token.id).unwrap();
        controller.set_exec_enabled(true).await.unwrap();
        let started = std::time::Instant::now();
        let view = controller
            .exec
            .submit(
                &principal,
                ExecRequest {
                    root: "a".into(),
                    mode: shell_mode,
                    command: Some(sleep_cmd.into()),
                    wait_ms: Some(10_000),
                    ..Default::default()
                },
                controller.access.legacy_requests.read().unwrap(),
                "test",
            )
            .unwrap()
            .1;
        // The short-wait no longer runs inside submit: an approval-bound job
        // returns at once instead of burning the full wait_ms on a completion
        // signal that cannot fire yet. (Before the relocation this took the
        // full ~10 s, holding a file_jobs permit the whole time.)
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(view.status, ExecJobStatus::AwaitingApproval);
        // The relocated wait itself still waits: on a job that has not
        // finished, wait_for_job returns only after roughly the requested
        // wait, not instantly.
        let wait_started = std::time::Instant::now();
        controller
            .exec
            .wait_for_job(&principal.token_id, &view.job_id, Some(300));
        assert!(wait_started.elapsed() >= std::time::Duration::from_millis(250));
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn agent_exec_submit_awaiting_approval_returns_promptly_despite_large_wait_ms() {
        let (shell_mode, grandchild_cmd) = if cfg!(windows) {
            (
                "cmd",
                "start /b cmd /c \"ping -n 30 127.0.0.1 >nul\" & echo longpoll-ok",
            )
        } else {
            ("sh", "sleep 30 & echo longpoll-ok")
        };
        let profile = profile();
        let home = profile.home.clone();
        profile.initialize_development().unwrap();
        let project = home.join("files/demo-longpoll");
        std::fs::create_dir_all(&project).unwrap();

        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), home.join("files"))].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..AccessPolicy::default()
            })
            .await
            .unwrap();
        let agent_key = controller
            .create_agent_token(AgentTokenDraft::default())
            .await
            .unwrap()
            .secret;
        controller.set_exec_enabled(true).await.unwrap();
        let port = controller.toggle(true).await.unwrap().api_port;

        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap();
        let origin = format!("http://127.0.0.1:{port}");

        // An approval-bound submission with a large wait_ms must return 202
        // promptly: the relocated wait in agent_exec_submit runs only for
        // jobs that actually started executing (Running), never for
        // AwaitingApproval. (Without the sink gate this POST blocks ~10 s.)
        let started = std::time::Instant::now();
        let resp = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&agent_key)
            .json(&json!({
                "root": "work",
                "cwd": "demo-longpoll",
                "mode": shell_mode,
                "command": grandchild_cmd,
                "wait_ms": 10000
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 202);
        let submit: Value = resp.json().await.unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(submit["status"], "awaiting_approval");
        assert_eq!(
            submit["poll_url"].as_str(),
            Some(
                format!(
                    "/agent/v1/exec/{}?wait_ms=20000",
                    submit["job_id"].as_str().unwrap()
                )
                .as_str()
            )
        );
        assert_eq!(submit["next_action"], "poll_until_terminal");
        assert_eq!(controller.snapshot().pending_approvals.len(), 1);
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn agent_exec_submit_wait_for_approval_and_dedup_end_to_end() {
        let (shell_mode, ok_cmd, deny_cmd, revoke_cmd) = if cfg!(windows) {
            (
                "cmd",
                "echo approve-wait-ok",
                "echo approve-wait-deny",
                "echo approve-wait-revoke",
            )
        } else {
            (
                "sh",
                "echo approve-wait-ok",
                "echo approve-wait-deny",
                "echo approve-wait-revoke",
            )
        };
        let profile = profile();
        let home = profile.home.clone();
        profile.initialize_development().unwrap();
        let project = home.join("files/demo-wait-approval");
        std::fs::create_dir_all(&project).unwrap();

        let controller = Arc::new(ServiceController::open_inner(profile.clone(), Some(0)));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), home.join("files"))].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..AccessPolicy::default()
            })
            .await
            .unwrap();
        let issued = controller
            .create_agent_token(AgentTokenDraft::default())
            .await
            .unwrap();
        let agent_key = issued.secret.clone();
        let token_id = issued.token.id.clone();
        controller.set_exec_enabled(true).await.unwrap();
        let port = controller.toggle(true).await.unwrap().api_port;

        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap();
        let origin = format!("http://127.0.0.1:{port}");

        // 1. Short wait_for_approval timeout returns 202 with poll_url/next_action, and identical retry deduplicates.
        let r1 = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&agent_key)
            .json(&json!({
                "root": "work",
                "cwd": "demo-wait-approval",
                "mode": shell_mode,
                "command": ok_cmd,
                "wait_for_approval": true,
                "wait_ms": 150
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r1.status().as_u16(), 202);
        let j1: Value = r1.json().await.unwrap();
        assert_eq!(j1["status"], "awaiting_approval");
        let job_id = j1["job_id"].as_str().unwrap().to_owned();
        let approval_id = j1["approval"]["id"].as_str().unwrap().to_owned();
        assert_eq!(
            j1["poll_url"].as_str(),
            Some(format!("/agent/v1/exec/{job_id}?wait_ms=20000").as_str())
        );
        assert_eq!(j1["next_action"], "poll_until_terminal");

        // 2. Resubmitting the identical command with wait_for_approval reuses the same approval and completes inline once approved.
        let ctrl_approve = controller.clone();
        let approval_to_allow = approval_id.clone();
        let approver = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            assert!(
                ctrl_approve
                    .exec
                    .resolve_approval(&approval_to_allow, ApprovalDecision::AllowOnce)
                    .unwrap()
            );
        });
        let r2 = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&agent_key)
            .json(&json!({
                "root": "work",
                "cwd": "demo-wait-approval",
                "mode": shell_mode,
                "command": ok_cmd,
                "wait_for_approval": true,
                "wait_ms": 15000
            }))
            .send()
            .await
            .unwrap();
        approver.await.unwrap();
        assert_eq!(r2.status().as_u16(), 200);
        let j2: Value = r2.json().await.unwrap();
        assert_eq!(j2["job_id"], job_id);
        assert_eq!(j2["status"], "completed");
        assert!(
            j2["stdout"]
                .as_str()
                .unwrap_or("")
                .contains("approve-wait-ok")
        );
        assert!(j2.get("poll_url").is_none());
        assert!(j2.get("next_action").is_none());
        assert!(controller.snapshot().pending_approvals.is_empty());

        // 3. Denying during wait_for_approval returns 200 terminal denied promptly.
        let ctrl_deny = controller.clone();
        let denier = tokio::spawn(async move {
            for _ in 0..40 {
                if let Some(p) = ctrl_deny.snapshot().pending_approvals.into_iter().next() {
                    let _ = ctrl_deny
                        .exec
                        .resolve_approval(&p.id, ApprovalDecision::Deny);
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        });
        let r3 = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&agent_key)
            .json(&json!({
                "root": "work",
                "cwd": "demo-wait-approval",
                "mode": shell_mode,
                "command": deny_cmd,
                "wait_for_approval": true,
                "wait_ms": 10000
            }))
            .send()
            .await
            .unwrap();
        denier.await.unwrap();
        assert_eq!(r3.status().as_u16(), 200);
        let j3: Value = r3.json().await.unwrap();
        assert_eq!(j3["status"], "denied");
        assert!(j3.get("poll_url").is_none());

        // 4. Disabling the token while waiting for approval rejects with 401.
        let ctrl_revoke = controller.clone();
        let tid = token_id.clone();
        let revoker = tokio::spawn(async move {
            for _ in 0..40 {
                if !ctrl_revoke.snapshot().pending_approvals.is_empty() {
                    let _ = ctrl_revoke.disable_agent_token_emergency(&tid, "test");
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        });
        let r4 = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&agent_key)
            .json(&json!({
                "root": "work",
                "cwd": "demo-wait-approval",
                "mode": shell_mode,
                "command": revoke_cmd,
                "wait_for_approval": true,
                "wait_ms": 10000
            }))
            .send()
            .await
            .unwrap();
        revoker.await.unwrap();
        assert_eq!(r4.status().as_u16(), 401);

        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn tightening_access_only_revokes_affected_jobs() {
        use crate::core::exec_policy::{ExecMode, ExecRequest};
        use crate::core::exec_runtime::ExecJobStatus;
        let (shell_mode, sleep_cmd) = if cfg!(windows) {
            (ExecMode::Cmd, "ping -n 30 127.0.0.1")
        } else {
            (ExecMode::Sh, "sleep 30")
        };
        let profile = profile();
        let home = profile.home.clone();
        let controller = ServiceController::open_inner(profile, Some(0));
        let mut policy = AccessPolicy {
            mode: ScopeMode::Folders,
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..Default::default()
        };
        for alias in ["a", "b"] {
            let path = home.join("files").join(alias);
            std::fs::create_dir_all(&path).unwrap();
            policy.roots.insert(alias.into(), path);
        }
        controller.save_file_access(policy.clone()).await.unwrap();
        let issued = controller
            .create_agent_token(AgentTokenDraft::default())
            .await
            .unwrap();
        let principal = controller.access.principal_by_id(&issued.token.id).unwrap();
        controller.set_exec_enabled(true).await.unwrap();
        let submit = |alias: &str, cmd: &str| {
            controller
                .exec
                .submit(
                    &principal,
                    ExecRequest {
                        root: alias.into(),
                        mode: shell_mode,
                        command: Some(cmd.into()),
                        ..Default::default()
                    },
                    controller.access.legacy_requests.read().unwrap(),
                    "test",
                )
                .unwrap()
                .1
        };
        let sleep_cmd_2 = if cfg!(windows) {
            "ping -n 31 127.0.0.1"
        } else {
            "sleep 31"
        };
        let pending = submit("a", sleep_cmd);
        let running = submit("a", sleep_cmd_2);
        let other = submit("b", sleep_cmd);
        let approval = pending.approval.unwrap().id;
        controller
            .resolve_exec_approval(
                &running.approval.unwrap().id,
                ApprovalDecision::AllowSession,
            )
            .unwrap();
        assert_eq!(controller.snapshot().exec_sessions.len(), 1);
        policy.search = GrantScope::Off;
        controller.save_file_access(policy.clone()).await.unwrap();
        assert_eq!(controller.snapshot().pending_approvals.len(), 2);
        policy.roots.remove("a");
        controller.save_file_access(policy).await.unwrap();
        assert!(
            !controller
                .resolve_exec_approval(&approval, ApprovalDecision::AllowOnce)
                .unwrap()
        );
        assert_eq!(
            controller
                .exec
                .get_job_for(&principal.token_id, &pending.job_id)
                .unwrap()
                .status,
            ExecJobStatus::Denied
        );
        assert_eq!(
            controller
                .exec
                .get_job_for(&principal.token_id, &running.job_id)
                .unwrap()
                .status,
            ExecJobStatus::Cancelled
        );
        assert_eq!(
            controller
                .exec
                .get_job_for(&principal.token_id, &other.job_id)
                .unwrap()
                .status,
            ExecJobStatus::AwaitingApproval
        );
        assert!(controller.snapshot().exec_sessions.is_empty());
        tokio::time::timeout(Duration::from_secs(10), async {
            while controller
                .exec
                .get_job_for(&principal.token_id, &running.job_id)
                .unwrap()
                .duration_ms
                .is_none()
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        controller.shutdown().await;
        std::fs::remove_dir_all(home).unwrap();
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn agent_exec_enforces_toggle_approval_session_and_sandbox_boundary() {
        let profile = profile();
        let home = profile.home.clone();
        profile.initialize_development().unwrap();
        let project = home.join("files/demo-project");
        let outside = home.join("outside-sibling");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let (direct_prog, direct_arg, shell_mode) = if cfg!(windows) {
            ("where", "cmd.exe", "cmd")
        } else {
            ("which", "sh", "sh")
        };

        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), home.join("files"))].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..AccessPolicy::default()
            })
            .await
            .unwrap();
        let agent_key = controller
            .create_agent_token(AgentTokenDraft::default())
            .await
            .unwrap()
            .secret;
        let legacy_key = controller.api.token();
        let port = controller.toggle(true).await.unwrap().api_port;

        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap();
        let origin = format!("http://127.0.0.1:{port}");

        async fn wait_auto_exec_terminal(
            client: &reqwest::Client,
            origin: &str,
            agent_key: &str,
            resp: reqwest::Response,
        ) -> Value {
            let status = resp.status();
            assert!(
                status == 200 || status == 202,
                "expected 200 or 202 for auto-allowed exec, got {status}"
            );
            let mut body: Value = resp.json().await.unwrap();
            if status == 200 {
                return body;
            }
            assert_eq!(
                body["status"], "running",
                "auto-allowed exec should run without approval, got {body}"
            );
            let job_id = body["job_id"].as_str().unwrap().to_owned();
            for _ in 0..3 {
                body = client
                    .get(format!("{origin}/agent/v1/exec/{job_id}?wait_ms=10000"))
                    .bearer_auth(agent_key)
                    .send()
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                if body["status"] != "running" {
                    return body;
                }
            }
            body
        }

        // 1) 默认关闭：返回 403
        let disabled_resp = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&agent_key)
            .json(&json!({
                "root": "work",
                "cwd": "demo-project",
                "mode": "direct",
                "program": direct_prog,
                "args": [direct_arg]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(disabled_resp.status(), 403);

        // 2) 开启总开关，但旧版 file token 依然 401
        controller.set_exec_enabled(true).await.unwrap();
        assert!(controller.snapshot().exec_enabled);
        let legacy_resp = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&legacy_key)
            .json(&json!({
                "root": "work",
                "cwd": "demo-project",
                "mode": "direct",
                "program": direct_prog,
                "args": [direct_arg]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(legacy_resp.status(), 401);

        // 2b) 跨平台模式防护：拒绝当前平台不支持的 shell 模式（如 Linux 传 cmd、Windows 传 sh）
        let wrong_shell = if cfg!(windows) { "sh" } else { "cmd" };
        let wrong_mode_resp = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&agent_key)
            .json(&json!({
                "root": "work",
                "cwd": "demo-project",
                "mode": wrong_shell,
                "command": "echo hi"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(wrong_mode_resp.status(), 400);

        // 3) Direct 常规只读工具：无感自动放行并短等待直返 200（CI 慢启动时允许 202 running 后长轮询收尾）
        let direct_resp = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&agent_key)
            .json(&json!({
                "root": "work",
                "cwd": "demo-project",
                "mode": "direct",
                "program": direct_prog,
                "args": [direct_arg],
                "wait_ms": 10000
            }))
            .send()
            .await
            .unwrap();
        let direct_body = wait_auto_exec_terminal(&client, &origin, &agent_key, direct_resp).await;
        assert_eq!(direct_body["status"], "completed");
        assert_eq!(direct_body["exit_code"], 0);
        assert_eq!(direct_body["sandboxed"], true);

        // 4) 首次在该项目使用 Shell：进入 202 awaiting_approval，并出现在 pending_approvals
        let first_cmd = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&agent_key)
            .json(&json!({
                "root": "work",
                "cwd": "demo-project",
                "mode": shell_mode,
                "command": "echo inside-ok> inside.txt",
                "reason": "write test marker"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(first_cmd.status(), 202);
        let first_body: Value = first_cmd.json().await.unwrap();
        assert_eq!(first_body["status"], "awaiting_approval");
        let job_id = first_body["job_id"].as_str().unwrap().to_owned();
        let approvals = controller.snapshot().pending_approvals;
        assert_eq!(approvals.len(), 1);
        assert!(approvals[0].allow_session);

        // 5) 桌面端批准「本会话允许此项目」，等待作业完成
        assert!(
            controller
                .resolve_exec_approval(&approvals[0].id, ApprovalDecision::AllowSession)
                .unwrap()
        );
        assert!(controller.snapshot().pending_approvals.is_empty());
        assert_eq!(controller.snapshot().exec_sessions.len(), 1);
        let mut finished = Value::Null;
        for _ in 0..3 {
            let poll: Value = client
                .get(format!("{origin}/agent/v1/exec/{job_id}?wait_ms=10000"))
                .bearer_auth(&agent_key)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if poll["status"] != "running" {
                finished = poll;
                break;
            }
        }
        assert_eq!(finished["status"], "completed");
        assert_eq!(finished["exit_code"], 0);
        assert!(project.join("inside.txt").is_file());

        // 6) 同一项目第二次 Shell：命中本会话豁免直接无感放行，但尝试写工作区外仍被写受限沙箱拦截
        let escaped_file = outside.join("nope.txt");
        let second_cmd = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&agent_key)
            .json(&json!({
                "root": "work",
                "cwd": "demo-project",
                "mode": shell_mode,
                "command": format!("echo nope> \"{}\"", escaped_file.display()),
                "wait_ms": 10000
            }))
            .send()
            .await
            .unwrap();
        let second_body = wait_auto_exec_terminal(&client, &origin, &agent_key, second_cmd).await;
        assert_eq!(second_body["status"], "completed");
        assert_ne!(second_body["exit_code"], 0);
        assert!(!escaped_file.exists());

        // 7) 关闭命令执行总开关：立即熔断并清空会话授权
        controller.set_exec_enabled(false).await.unwrap();
        assert!(controller.snapshot().exec_sessions.is_empty());
        let after_off = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&agent_key)
            .json(&json!({
                "root": "work",
                "cwd": "demo-project",
                "mode": "direct",
                "program": direct_prog,
                "args": [direct_arg]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(after_off.status(), 403);

        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn agent_exec_long_poll_wakes_on_approval_denial_and_grandchild_exit() {
        let profile = profile();
        let home = profile.home.clone();
        profile.initialize_development().unwrap();
        let project = home.join("files/demo-longpoll");
        std::fs::create_dir_all(&project).unwrap();
        let (shell_mode, grandchild_cmd) = if cfg!(windows) {
            (
                "cmd",
                "start /b cmd /c \"ping -n 30 127.0.0.1 >nul\" & echo longpoll-ok",
            )
        } else {
            ("sh", "sleep 30 & echo longpoll-ok")
        };

        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), home.join("files"))].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..AccessPolicy::default()
            })
            .await
            .unwrap();
        let agent_key = controller
            .create_agent_token(AgentTokenDraft::default())
            .await
            .unwrap()
            .secret;
        controller.set_exec_enabled(true).await.unwrap();
        let port = controller.toggle(true).await.unwrap().api_port;

        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap();
        let origin = format!("http://127.0.0.1:{port}");

        // 1) 提交需审批命令（含继承管道的后台孙进程，验证长轮询实时唤醒且不会因孙进程卡死在 running）
        let submit: Value = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&agent_key)
            .json(&json!({
                "root": "work",
                "cwd": "demo-longpoll",
                "mode": shell_mode,
                "command": grandchild_cmd
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(submit["status"], "awaiting_approval");
        let job_id = submit["job_id"].as_str().unwrap().to_owned();
        let approval_id = controller.snapshot().pending_approvals[0].id.clone();

        // 2) 短 wait_ms 未审批时应按时返回 awaiting_approval
        let t0 = std::time::Instant::now();
        let waiting: Value = client
            .get(format!("{origin}/agent/v1/exec/{job_id}?wait_ms=150"))
            .bearer_auth(&agent_key)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(waiting["status"], "awaiting_approval");
        assert!(t0.elapsed() >= Duration::from_millis(120));

        // 3) 发起长轮询（wait_ms=15000），150ms 后桌面端批准，应迅速一步返回 completed 且不被 30s 孙进程阻塞
        let approver = controller.clone();
        let aid = approval_id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let _ = approver.resolve_exec_approval(&aid, ApprovalDecision::AllowOnce);
        });
        let t1 = std::time::Instant::now();
        let done: Value = client
            .get(format!("{origin}/agent/v1/exec/{job_id}?wait_ms=15000"))
            .bearer_auth(&agent_key)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(done["status"], "completed");
        assert_eq!(done["exit_code"], 0);
        assert!(
            done["stdout"]
                .as_str()
                .unwrap_or("")
                .contains("longpoll-ok")
        );
        assert!(
            t1.elapsed() < Duration::from_secs(15),
            "long poll or detached grandchild stalled: {:?}",
            t1.elapsed()
        );

        // 4) 再提交一条审批命令，长轮询期间点击拒绝，应毫秒级立刻返回 denied
        let submit2: Value = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&agent_key)
            .json(&json!({
                "root": "work",
                "cwd": "demo-longpoll",
                "mode": shell_mode,
                "command": "echo should-deny"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(submit2["status"], "awaiting_approval");
        let job_id2 = submit2["job_id"].as_str().unwrap().to_owned();
        let approval_id2 = controller.snapshot().pending_approvals[0].id.clone();

        let denier = controller.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let _ = denier.resolve_exec_approval(&approval_id2, ApprovalDecision::Deny);
        });
        let t2 = std::time::Instant::now();
        let denied: Value = client
            .get(format!("{origin}/agent/v1/exec/{job_id2}?wait_ms=10000"))
            .bearer_auth(&agent_key)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(denied["status"], "denied");
        assert!(
            t2.elapsed() < Duration::from_secs(5),
            "long poll did not wake promptly on denial: {:?}",
            t2.elapsed()
        );

        // 5) 并发长轮询（超过 control_jobs 4 槽位）不得阻塞其他接口，且令牌撤销后长轮询返回 401
        let submit3: Value = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&agent_key)
            .json(&json!({
                "root": "work",
                "cwd": "demo-longpoll",
                "mode": shell_mode,
                "command": "echo concurrent-and-revoke"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(submit3["status"], "awaiting_approval");
        let job_id3 = submit3["job_id"].as_str().unwrap().to_owned();

        let mut waiters = Vec::new();
        for _ in 0..5 {
            let c = client.clone();
            let url = format!("{origin}/agent/v1/exec/{job_id3}?wait_ms=10000");
            let key = agent_key.clone();
            waiters.push(tokio::spawn(async move {
                c.get(url).bearer_auth(&key).send().await.unwrap().status()
            }));
        }
        tokio::time::sleep(Duration::from_millis(120)).await;

        let roots_t0 = std::time::Instant::now();
        let roots_resp = client
            .get(format!("{origin}/agent/v1/roots"))
            .bearer_auth(&agent_key)
            .send()
            .await
            .unwrap();
        assert_eq!(roots_resp.status(), 200);
        assert!(
            roots_t0.elapsed() < Duration::from_secs(5),
            "long polling blocked /agent/v1/roots: {:?}",
            roots_t0.elapsed()
        );

        // 撤销 Muse 专用令牌：会清空待审批并唤醒长轮询，唤醒后凭证复核返回 401
        controller.set_agent_access(false).await.unwrap();
        for waiter in waiters {
            let code = tokio::time::timeout(Duration::from_secs(5), waiter)
                .await
                .expect("waiter should wake after token revoke")
                .unwrap();
            assert_eq!(code, 401);
        }

        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn fresh_folders_setup_survives_restart_without_legacy_files_and_opts_in_cleanly() {
        let mut folders_profile = profile();
        folders_profile.onboarding_qa = true;
        let home = folders_profile.home.clone();
        let controller = ServiceController::open_inner(folders_profile.clone(), Some(0));
        assert!(!folders_profile.state_path().exists());
        assert!(!controller.snapshot().legacy_api_enabled);
        assert!(controller.rotate_file_token().await.is_err());

        // 1) 新用户选择「指定文件夹模式」：不应提前生成 config.json 或旧版 token。
        let folders = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [("qa".into(), home.join("files"))].into(),
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..AccessPolicy::default()
        };
        controller.save_file_access(folders).await.unwrap();
        assert!(!folders_profile.config_path().exists());
        assert!(!folders_profile.token_path().exists());
        assert!(controller.snapshot().setup_error.is_none());
        assert!(!controller.snapshot().connection_configured);
        controller.shutdown().await;
        drop(controller);

        // 2) 重启后不应报 token 缺失错误，且可正常生成 Muse 专用令牌并启动服务。
        let reopened = ServiceController::open_inner(folders_profile.clone(), Some(0));
        let snap = reopened.snapshot();
        assert!(snap.setup_error.is_none());
        assert!(!snap.fresh_setup && !snap.legacy_api_enabled && snap.legacy_api_can_enable);
        let agent_key = reopened
            .create_agent_token(AgentTokenDraft::default())
            .await
            .unwrap()
            .secret;
        let started = reopened.toggle(true).await.unwrap();
        assert!(started.api_up);

        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let origin = format!("http://127.0.0.1:{}", started.api_port);
        assert_eq!(
            client
                .get(format!("{origin}/agent/v1/roots"))
                .bearer_auth(&agent_key)
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(
            client
                .get(format!("{origin}/api/health"))
                .bearer_auth(&reopened.api.token())
                .send()
                .await
                .unwrap()
                .status(),
            404
        );

        // 3) 运行中显式开启旧版 /api：自动从指定文件夹初始化 config.json 与 token，并立即生效。
        reopened.set_legacy_api_enabled(true).await.unwrap();
        assert!(folders_profile.config_path().exists() && folders_profile.token_path().exists());
        let legacy_key = token::load(&folders_profile.token_path()).unwrap();
        assert_eq!(
            client
                .get(format!("{origin}/api/health"))
                .bearer_auth(&legacy_key)
                .send()
                .await
                .unwrap()
                .status(),
            200
        );

        // 4) 轮换旧版令牌：旧令牌失效、新令牌生效；随后撤销 Agent 令牌时服务仍靠旧版表面维持。
        reopened.rotate_file_token().await.unwrap();
        let rotated_key = token::load(&folders_profile.token_path()).unwrap();
        assert_ne!(rotated_key, legacy_key);
        assert_eq!(
            client
                .get(format!("{origin}/api/health"))
                .bearer_auth(&legacy_key)
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        assert_eq!(
            client
                .get(format!("{origin}/api/health"))
                .bearer_auth(&rotated_key)
                .send()
                .await
                .unwrap()
                .status(),
            200
        );

        // 5) 撤销 Agent 后再关闭旧版 /api：因双表面均关闭，连接自动暂停。
        reopened.set_agent_access(false).await.unwrap();
        assert!(reopened.status().api_up);
        reopened.set_legacy_api_enabled(false).await.unwrap();
        assert!(!reopened.snapshot().legacy_api_enabled);
        assert!(!reopened.status().api_up);
        assert!(!reopened.desktop_state().desired_enabled);
        assert!(folders_profile.token_path().exists());
        reopened.shutdown().await;
        drop(reopened);

        // 6) 纯整机模式（无 config.json）禁止开启旧版 /api。
        let mut full_profile = profile();
        full_profile.onboarding_qa = true;
        let full_home = full_profile.home.clone();
        let full_ctrl = ServiceController::open_inner(full_profile, Some(0));
        full_ctrl
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Full,
                search: GrantScope::AllLocal,
                read: GrantScope::AllLocal,
                write: GrantScope::AllLocal,
                ..AccessPolicy::default()
            })
            .await
            .unwrap();
        assert!(!full_ctrl.snapshot().legacy_api_can_enable);
        assert!(full_ctrl.set_legacy_api_enabled(true).await.is_err());
        full_ctrl.shutdown().await;
        drop(full_ctrl);

        std::fs::remove_dir_all(home).unwrap();
        std::fs::remove_dir_all(full_home).unwrap();
    }

    #[tokio::test]
    async fn legacy_opt_in_migration_keeps_pure_legacy_users_on_and_tightens_v03_agent_users() {
        // 1) 纯旧版存量用户：存在 config.json + token、无 agent-token、desktop-state 未含该字段 -> 自动开启且不提前写盘。
        let legacy_profile = profile();
        let legacy_home = legacy_profile.home.clone();
        legacy_profile.initialize_development().unwrap();
        let legacy_ctrl = ServiceController::open_inner(legacy_profile.clone(), Some(0));
        assert!(legacy_ctrl.snapshot().legacy_api_enabled);
        assert!(legacy_ctrl.snapshot().connection_configured);
        assert!(!legacy_profile.state_path().exists());
        // 显式关闭后重启保持关闭，不再被自动开启。
        legacy_ctrl.set_legacy_api_enabled(false).await.unwrap();
        legacy_ctrl.shutdown().await;
        drop(legacy_ctrl);
        let legacy_reopened = ServiceController::open_inner(legacy_profile.clone(), Some(0));
        assert!(!legacy_reopened.snapshot().legacy_api_enabled);
        assert!(!legacy_reopened.snapshot().connection_configured);
        legacy_reopened.shutdown().await;
        drop(legacy_reopened);

        // 2) v0.3.x 文件夹模式 Agent 用户：有 config.json + token + agent-token，desktop-state 未含该字段 -> 自动收紧关闭。
        let agent_profile = profile();
        let agent_home = agent_profile.home.clone();
        agent_profile.initialize_development().unwrap();
        let bootstrap = ServiceController::open_inner(agent_profile.clone(), Some(0));
        bootstrap
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("development".into(), agent_home.join("files"))].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..AccessPolicy::default()
            })
            .await
            .unwrap();
        bootstrap.set_agent_access(true).await.unwrap();
        bootstrap.shutdown().await;
        drop(bootstrap);
        // 模拟从旧版本升级：desktop-state.json 存在但尚未记录 legacy_api_enabled 字段。
        std::fs::write(agent_profile.state_path(), r#"{"desired_enabled":false}"#).unwrap();
        let upgraded = ServiceController::open_inner(agent_profile.clone(), Some(0));
        assert!(!upgraded.snapshot().legacy_api_enabled);
        assert!(upgraded.snapshot().legacy_api_can_enable);
        assert!(upgraded.snapshot().connection_configured);
        let started = upgraded.toggle(true).await.unwrap();
        assert!(started.api_up);

        // 撤销 Agent 令牌后自动暂停，且重启时不会把残留的旧 token 误判回开启状态。
        upgraded.set_agent_access(false).await.unwrap();
        assert!(!upgraded.status().api_up);
        assert!(!upgraded.snapshot().connection_configured);
        upgraded.shutdown().await;
        drop(upgraded);

        let after_revoke = ServiceController::open_inner(agent_profile.clone(), Some(0));
        assert!(!after_revoke.snapshot().legacy_api_enabled);
        assert!(!after_revoke.snapshot().connection_configured);
        assert!(after_revoke.snapshot().setup_error.is_none());
        after_revoke.shutdown().await;
        drop(after_revoke);

        std::fs::remove_dir_all(legacy_home).unwrap();
        std::fs::remove_dir_all(agent_home).unwrap();
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn multi_token_exec_isolates_jobs_sessions_and_single_token_revocation() {
        use crate::core::agent_tokens::AgentTokenScopes;
        let shell_mode = if cfg!(windows) { "cmd" } else { "sh" };

        let profile = profile();
        let home = profile.home.clone();
        profile.initialize_development().unwrap();
        let project = home.join("files/team-proj");
        std::fs::create_dir_all(&project).unwrap();

        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), home.join("files"))].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..AccessPolicy::default()
            })
            .await
            .unwrap();
        controller.set_exec_enabled(true).await.unwrap();

        let tok_a = controller
            .create_agent_token(AgentTokenDraft {
                note: "backend".into(),
                scopes: AgentTokenScopes::default(),
                roots: None,
                agent_task_inbox_mode: Default::default(),
                ..Default::default()
            })
            .await
            .unwrap();
        let tok_b = controller
            .create_agent_token(AgentTokenDraft {
                note: "frontend".into(),
                scopes: AgentTokenScopes::default(),
                roots: None,
                agent_task_inbox_mode: Default::default(),
                ..Default::default()
            })
            .await
            .unwrap();
        let tok_no_exec = controller
            .create_agent_token(AgentTokenDraft {
                note: "reviewer".into(),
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
            })
            .await
            .unwrap();

        let port = controller.toggle(true).await.unwrap().api_port;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap();
        let origin = format!("http://127.0.0.1:{port}");

        // Sync Muse name for Token A
        assert_eq!(
            client
                .post(format!("{origin}/agent/v1/client/identity"))
                .bearer_auth(&tok_a.secret)
                .json(&json!({"name": "BackendMuse"}))
                .send()
                .await
                .unwrap()
                .status(),
            200
        );

        // 1) Token with exec=false is rejected 403
        assert_eq!(
            client
                .post(format!("{origin}/agent/v1/exec"))
                .bearer_auth(&tok_no_exec.secret)
                .json(&json!({
                    "root": "work",
                    "cwd": "team-proj",
                    "mode": shell_mode,
                    "command": "echo hi",
                }))
                .send()
                .await
                .unwrap()
                .status(),
            403
        );

        // 2) Token A submits Session-tier command -> 202 awaiting_approval with requester identity
        let sub_a: Value = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&tok_a.secret)
            .json(&json!({
                "root": "work",
                "cwd": "team-proj",
                "mode": shell_mode,
                "command": "echo from-a",
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let job_a = sub_a["job_id"].as_str().unwrap().to_owned();
        let approvals = controller.snapshot().pending_approvals;
        assert_eq!(approvals.len(), 1);
        assert_eq!(approvals[0].token_id, tok_a.token.id);
        assert_eq!(approvals[0].muse_name.as_deref(), Some("BackendMuse"));
        assert_eq!(approvals[0].token_note, "backend");

        // 3) Token B cannot read or cancel Token A's job (404)
        assert_eq!(
            client
                .get(format!("{origin}/agent/v1/exec/{job_a}"))
                .bearer_auth(&tok_b.secret)
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
        assert_eq!(
            client
                .post(format!("{origin}/agent/v1/exec/{job_a}/cancel"))
                .bearer_auth(&tok_b.secret)
                .json(&json!({}))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );

        // 4) Approve Token A with AllowSession -> Token B still requires approval in same workspace
        controller
            .resolve_exec_approval(&approvals[0].id, ApprovalDecision::AllowSession)
            .unwrap();
        let sub_b: Value = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&tok_b.secret)
            .json(&json!({
                "root": "work",
                "cwd": "team-proj",
                "mode": shell_mode,
                "command": "echo from-b",
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(sub_b["status"], "awaiting_approval");
        let job_b = sub_b["job_id"].as_str().unwrap().to_owned();

        // 5) Revoking Token A only clears Token A's session & does NOT affect Token B's pending approval
        controller
            .revoke_agent_token(&tok_a.token.id)
            .await
            .unwrap();
        assert!(controller.snapshot().exec_sessions.is_empty());
        assert_eq!(controller.snapshot().pending_approvals.len(), 1);
        assert_eq!(
            controller.snapshot().pending_approvals[0].token_id,
            tok_b.token.id
        );
        let status_b: Value = client
            .get(format!("{origin}/agent/v1/exec/{job_b}"))
            .bearer_auth(&tok_b.secret)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(status_b["status"], "awaiting_approval");

        // Wait for Token A's cancelled worker thread & child process to release Windows handles before removing `home`.
        tokio::time::timeout(Duration::from_secs(10), async {
            while controller
                .exec
                .get_job_for(&tok_a.token.id, &job_a)
                .is_some_and(|job| job.duration_ms.is_none())
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();

        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn remote_preferred_rechecks_live_requests_once_after_last_client_grace() {
        let profile = profile();
        profile.initialize_development().unwrap();
        let home = profile.home.clone();
        std::fs::create_dir_all(home.join("files/project")).unwrap();
        let controller = ServiceController::open_inner(profile, Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), home.join("files"))].into(),
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..Default::default()
            })
            .await
            .unwrap();
        controller.set_exec_enabled(true).await.unwrap();
        let tok = controller
            .create_agent_token(AgentTokenDraft::default())
            .await
            .unwrap();
        let port = controller.toggle(true).await.unwrap().api_port;
        let remote = &controller.remote_approval;
        remote.set_config(true, RemoteApprovalMode::RemotePreferred);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let weak = Arc::downgrade(&controller);
        controller.attach_approval_notifier(Arc::new(move |event| {
            if let Some(ctrl) = weak.upgrade()
                && ctrl.claim_local_prompt(event)
            {
                let _ = tx.send(event);
            }
        }));
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let submit = || {
            let req = client.post(format!("http://127.0.0.1:{port}/agent/v1/exec?wait_ms=0"))
                .bearer_auth(&tok.secret)
                .json(&json!({"root":"work","cwd":"project","mode":if cfg!(windows) {"cmd"} else {"sh"},"command":"echo pending"}));
            async move {
                let body: Value = req.send().await.unwrap().json().await.unwrap();
                assert_eq!(body["status"], "awaiting_approval");
            }
        };

        let a = remote.register_active_client_with_grace("phone");
        let tab = remote.register_active_client_with_grace("phone");
        let b = remote.register_active_client_with_grace("tablet");
        submit().await;
        let handled = controller.snapshot().pending_approvals[0].id.clone();
        drop(a);
        drop(tab);
        let reconnect = remote.register_active_client_with_grace("phone");
        drop(b);
        assert_eq!(remote.snapshot().active_clients, 2);
        controller
            .exec
            .resolve_approval_by(
                &handled,
                ApprovalDecision::Deny,
                ApprovalActor::RemoteWeb {
                    device_id: "tablet".into(),
                    label: "QA".into(),
                },
            )
            .unwrap();
        assert!(!controller.claim_local_prompt(ApprovalEvent::RemoteFallback));
        submit().await;
        let pending = controller.snapshot().pending_approvals[0].id.clone();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let last_drop = Instant::now();
        drop(reconnect);
        assert!(!controller.should_popup_local_desktop());
        let event = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event, ApprovalEvent::RemoteFallback);
        assert!(last_drop.elapsed() >= Duration::from_secs(6));
        assert_eq!(remote.snapshot().active_clients, 0);
        drop(remote.register_active_client("reconnected"));
        assert!(!controller.claim_local_prompt(ApprovalEvent::Requested));
        controller
            .resolve_exec_approval(&pending, ApprovalDecision::Deny)
            .unwrap();

        remote.set_config(true, RemoteApprovalMode::RemoteOnly);
        let c = remote.register_active_client("phone");
        submit().await;
        drop(c);
        assert!(!controller.claim_local_prompt(ApprovalEvent::RemoteFallback));
        assert!(rx.try_recv().is_err());
        let id = controller.snapshot().pending_approvals[0].id.clone();
        controller
            .resolve_exec_approval(&id, ApprovalDecision::Deny)
            .unwrap();
        remote.set_config(true, RemoteApprovalMode::RemotePreferred);
        assert!(rx.try_recv().is_err());
        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn remote_approval_isolation_pairing_csrf_pin_and_routing_work_end_to_end() {
        use crate::core::agent_tokens::{AgentTokenDraft, AgentTokenScopes};
        use crate::core::remote_approval::RemoteApprovalMode;
        use reqwest::header::{COOKIE, HeaderValue};
        let shell_mode = if cfg!(windows) {
            "cmd"
        } else if cfg!(target_os = "macos") {
            "zsh"
        } else {
            "sh"
        };

        let profile = profile();
        let home = profile.home.clone();
        profile.initialize_development().unwrap();
        let proj = home.join("files/diag-proj");
        std::fs::create_dir_all(&proj).unwrap();

        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), home.join("files"))].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..AccessPolicy::default()
            })
            .await
            .unwrap();
        controller.set_exec_enabled(true).await.unwrap();
        let tok = controller
            .create_agent_token(AgentTokenDraft {
                note: "remote-helper".into(),
                scopes: AgentTokenScopes {
                    search: true,
                    read: true,
                    write: true,
                    exec: true,
                    agent_tasks: false,
                },
                roots: None,
                agent_task_inbox_mode: Default::default(),
                ..Default::default()
            })
            .await
            .unwrap();

        let port = controller.toggle(true).await.unwrap().api_port;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap();
        let origin = format!("http://127.0.0.1:{port}");

        // 1) Disabled by default -> /approval and /approval/api/state return 404
        assert_eq!(
            client
                .get(format!("{origin}/approval"))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
        assert_eq!(
            client
                .get(format!("{origin}/approval/api/state"))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
        assert!(controller.should_popup_local_desktop());

        // 2) Enable remote approval in RemotePreferred mode
        controller
            .set_remote_approval_config(true, RemoteApprovalMode::RemotePreferred)
            .await
            .unwrap();
        // Agent token MUST be rejected on /approval/*
        assert_eq!(
            client
                .get(format!("{origin}/approval/api/state"))
                .bearer_auth(&tok.secret)
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
        // Unauthenticated HTML page serves with strict CSP & no-store
        let html_resp = client
            .get(format!("{origin}/approval"))
            .send()
            .await
            .unwrap();
        assert_eq!(html_resp.status(), 200);
        assert_eq!(
            html_resp
                .headers()
                .get("x-frame-options")
                .and_then(|v| v.to_str().ok()),
            Some("DENY")
        );
        assert!(html_resp.headers().get("content-security-policy").is_some());

        // 3) Pair with 3-min one-time code
        let issued = controller.create_remote_pairing_code("Mac Safari").unwrap();
        let pair_resp = client
            .post(format!("{origin}/approval/api/pair"))
            .json(&json!({"code": issued.code, "label": "My Mac"}))
            .send()
            .await
            .unwrap();
        assert_eq!(pair_resp.status(), 200);
        let set_cookie = pair_resp
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .unwrap()
            .to_owned();
        assert!(set_cookie.contains("HttpOnly"));
        assert!(set_cookie.contains("SameSite=Strict"));
        let cookie_pair = set_cookie.split(';').next().unwrap().to_owned();
        let raw_sid = cookie_pair.strip_prefix("ml_approval_sid=").unwrap();
        assert!(raw_sid.starts_with("mas_"));
        let pair_json: Value = pair_resp.json().await.unwrap();
        assert_eq!(pair_json["authenticated"], true);
        let csrf = pair_json["csrf_token"].as_str().unwrap().to_owned();

        // Reusing the one-time pairing code fails with 401
        assert_eq!(
            client
                .post(format!("{origin}/approval/api/pair"))
                .json(&json!({"code": issued.code}))
                .send()
                .await
                .unwrap()
                .status(),
            401
        );

        // Approval session secret MUST NOT work on /agent/v1/* (neither Bearer nor Cookie)
        assert_eq!(
            client
                .get(format!("{origin}/agent/v1/roots"))
                .bearer_auth(raw_sid)
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        assert_eq!(
            client
                .get(format!("{origin}/agent/v1/roots"))
                .header(COOKIE, &cookie_pair)
                .send()
                .await
                .unwrap()
                .status(),
            401
        );

        // 4) Start active long-poll -> RemotePreferred suppresses local popup
        let seq = pair_json["seq"].as_u64().unwrap_or(0);
        let poll_client = client.clone();
        let poll_url = format!("{origin}/approval/api/poll?since={seq}&wait_ms=10000");
        let poll_cookie = cookie_pair.clone();
        let poll_task = tokio::spawn(async move {
            poll_client
                .get(poll_url)
                .header(COOKIE, HeaderValue::from_str(&poll_cookie).unwrap())
                .send()
                .await
                .unwrap()
        });
        for _ in 0..30 {
            if !controller.should_popup_local_desktop() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            !controller.should_popup_local_desktop(),
            "active remote approval client should suppress local focus-stealing popup"
        );

        // 5) Submit Session command -> wakes remote long-poll -> CSRF enforced -> remote AllowOnce succeeds
        let sub: Value = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&tok.secret)
            .json(&json!({
                "root": "work",
                "cwd": "diag-proj",
                "mode": shell_mode,
                "command": "echo remote-ok",
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(sub["status"], "awaiting_approval");
        let job_id = sub["job_id"].as_str().unwrap().to_owned();

        let poll_resp = poll_task.await.unwrap();
        assert_eq!(poll_resp.status(), 200);
        let poll_body: Value = poll_resp.json().await.unwrap();
        let approval_id = poll_body["pending_approvals"][0]["id"]
            .as_str()
            .unwrap()
            .to_owned();

        // Missing CSRF header -> 403
        assert_eq!(
            client
                .post(format!(
                    "{origin}/approval/api/approvals/{approval_id}/decide"
                ))
                .header(COOKIE, &cookie_pair)
                .json(&json!({"decision": "allow_once"}))
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
        // Wrong CSRF header -> 403
        assert_eq!(
            client
                .post(format!(
                    "{origin}/approval/api/approvals/{approval_id}/decide"
                ))
                .header(COOKIE, &cookie_pair)
                .header("x-muselink-csrf", "wrong-csrf-token")
                .json(&json!({"decision": "allow_once"}))
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
        // Cross-site header -> 403
        assert_eq!(
            client
                .post(format!(
                    "{origin}/approval/api/approvals/{approval_id}/decide"
                ))
                .header(COOKIE, &cookie_pair)
                .header("x-muselink-csrf", &csrf)
                .header("sec-fetch-site", "cross-site")
                .json(&json!({"decision": "allow_once"}))
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
        // Valid CSRF + cookie -> 200
        assert_eq!(
            client
                .post(format!(
                    "{origin}/approval/api/approvals/{approval_id}/decide"
                ))
                .header(COOKIE, &cookie_pair)
                .header("x-muselink-csrf", &csrf)
                .json(&json!({"decision": "allow_once"}))
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        // Agent exec long-poll observes completion
        let done: Value = client
            .get(format!("{origin}/agent/v1/exec/{job_id}?wait_ms=10000"))
            .bearer_auth(&tok.secret)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(done["status"], "completed");
        assert!(done["stdout"].as_str().unwrap().contains("remote-ok"));

        // 6) PIN enforcement on Always / unsandboxed remote approval; Deny never requires PIN
        controller.set_remote_approval_pin("246810").unwrap();
        let high_sub: Value = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&tok.secret)
            .json(&json!({
                "root": "work",
                "cwd": "diag-proj",
                "mode": shell_mode,
                "command": "echo unsandboxed-check",
                "unsandboxed": true,
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(high_sub["status"], "awaiting_approval");
        let high_approval_id = controller.snapshot().pending_approvals[0].id.clone();

        // Approving without PIN -> 403 pin_required
        let no_pin = client
            .post(format!(
                "{origin}/approval/api/approvals/{high_approval_id}/decide"
            ))
            .header(COOKIE, &cookie_pair)
            .header("x-muselink-csrf", &csrf)
            .json(&json!({"decision": "allow_once"}))
            .send()
            .await
            .unwrap();
        assert_eq!(no_pin.status(), 403);
        let no_pin_body: Value = no_pin.json().await.unwrap();
        assert_eq!(no_pin_body["error"], "pin_required");

        // Wrong PIN -> 403 pin_invalid
        let bad_pin = client
            .post(format!(
                "{origin}/approval/api/approvals/{high_approval_id}/decide"
            ))
            .header(COOKIE, &cookie_pair)
            .header("x-muselink-csrf", &csrf)
            .json(&json!({"decision": "allow_once", "pin": "000000"}))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_pin.status(), 403);
        let bad_pin_body: Value = bad_pin.json().await.unwrap();
        assert_eq!(bad_pin_body["error"], "pin_invalid");

        // Deny without PIN -> 200 immediately
        assert_eq!(
            client
                .post(format!(
                    "{origin}/approval/api/approvals/{high_approval_id}/decide"
                ))
                .header(COOKIE, &cookie_pair)
                .header("x-muselink-csrf", &csrf)
                .json(&json!({"decision": "deny"}))
                .send()
                .await
                .unwrap()
                .status(),
            200
        );

        // 7) L1 remote emergency disable disables the Muse token immediately
        assert_eq!(
            client
                .post(format!(
                    "{origin}/approval/api/tokens/{}/disable",
                    tok.token.id
                ))
                .header(COOKIE, &cookie_pair)
                .header("x-muselink-csrf", &csrf)
                .json(&json!({}))
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(
            client
                .get(format!("{origin}/agent/v1/roots"))
                .bearer_auth(&tok.secret)
                .send()
                .await
                .unwrap()
                .status(),
            401
        );

        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn timed_auto_approve_tiers_hard_floor_and_memory_only() {
        use crate::core::agent_tokens::{AgentTokenDraft, AgentTokenScopes};
        use crate::core::exec_runtime::TimedGrantTier;
        let shell_mode = if cfg!(windows) { "cmd" } else { "sh" };

        let profile = profile();
        let home = profile.home.clone();
        profile.initialize_development().unwrap();
        let proj = home.join("files/ops-proj");
        std::fs::create_dir_all(&proj).unwrap();

        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), home.join("files"))].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..AccessPolicy::default()
            })
            .await
            .unwrap();
        controller.set_exec_enabled(true).await.unwrap();
        let tok = controller
            .create_agent_token(AgentTokenDraft {
                note: "ops-muse".into(),
                scopes: AgentTokenScopes {
                    search: true,
                    read: true,
                    write: true,
                    exec: true,
                    agent_tasks: false,
                },
                roots: None,
                agent_task_inbox_mode: Default::default(),
                ..Default::default()
            })
            .await
            .unwrap();

        let port = controller.toggle(true).await.unwrap().api_port;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap();
        let origin = format!("http://127.0.0.1:{port}");

        // Reject duration > 72h
        assert!(
            controller
                .grant_timed_auto_approve(&tok.token.id, TimedGrantTier::Full, 72 * 3600 + 1)
                .is_err()
        );

        // 1) Tier 2 (Sandbox): auto-approves sandboxed Session cmd, still prompts on unsandboxed
        controller
            .grant_timed_auto_approve(&tok.token.id, TimedGrantTier::Sandbox, 900)
            .unwrap();
        let s_res: Value = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&tok.secret)
            .json(&json!({
                "root": "work",
                "cwd": "ops-proj",
                "mode": shell_mode,
                "command": "echo tier2-ok",
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_ne!(s_res["status"], "awaiting_approval");

        let unsand_res: Value = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&tok.secret)
            .json(&json!({
                "root": "work",
                "cwd": "ops-proj",
                "mode": shell_mode,
                "command": "echo need-prompt",
                "unsandboxed": true,
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(unsand_res["status"], "awaiting_approval");
        let pending_id = controller.snapshot().pending_approvals[0].id.clone();
        controller
            .resolve_exec_approval(&pending_id, ApprovalDecision::Deny)
            .unwrap();

        // Tier 2 (Sandbox) still requires manual approval for obfuscated_command.
        // Use a benign shell echo containing `-enc` instead of spawning real `powershell -enc`,
        // so Windows AV/HIPS (e.g. Huorong) never flags `cargo test` as suspicious PowerShell.
        let obf_tier2: Value = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&tok.secret)
            .json(&json!({
                "root": "work",
                "cwd": "ops-proj",
                "mode": shell_mode,
                "command": "echo -enc benign-fixture",
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(obf_tier2["status"], "awaiting_approval");
        let pending_obf = controller.snapshot().pending_approvals[0].clone();
        assert!(pending_obf.risk_tags.contains(&"obfuscated_command"));
        controller
            .resolve_exec_approval(&pending_obf.id, ApprovalDecision::Deny)
            .unwrap();

        // 2) Tier 3 (Full): auto-approves unsandboxed & high-risk commands without prompting
        controller
            .grant_timed_auto_approve(&tok.token.id, TimedGrantTier::Full, 900)
            .unwrap();
        let full_res: Value = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&tok.secret)
            .json(&json!({
                "root": "work",
                "cwd": "ops-proj",
                "mode": shell_mode,
                "command": "echo tier3-ok",
                "unsandboxed": true,
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_ne!(full_res["status"], "awaiting_approval");

        let obf_res: Value = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&tok.secret)
            .json(&json!({
                "root": "work",
                "cwd": "ops-proj",
                "mode": shell_mode,
                "command": "echo -enc benign-fixture",
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_ne!(obf_res["status"], "awaiting_approval");

        // Wait for spawned cmd jobs to release Windows directory handles before cleanup.
        let launched_jobs = [
            s_res["job_id"].as_str().unwrap().to_owned(),
            full_res["job_id"].as_str().unwrap().to_owned(),
            obf_res["job_id"].as_str().unwrap().to_owned(),
        ];
        tokio::time::timeout(Duration::from_secs(15), async {
            while launched_jobs.iter().any(|job_id| {
                controller
                    .exec
                    .get_job_for(&tok.token.id, job_id)
                    .is_some_and(|job| job.duration_ms.is_none())
            }) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();

        // 3) Pause / restart clears all timed grants (memory-only)
        controller.shutdown().await;
        drop(controller);

        let reopened = ServiceController::open_inner(profile.clone(), Some(0));
        assert!(reopened.snapshot().timed_grants.is_empty());
        reopened.shutdown().await;
        drop(reopened);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn concurrent_per_token_timed_grants_seven_day_cap_and_selective_revoke() {
        use crate::core::agent_tokens::{AgentTokenDraft, AgentTokenScopes};
        use crate::core::exec_runtime::TimedGrantTier;
        use crate::core::remote_approval::RemoteApprovalMode;
        use reqwest::header::COOKIE;

        let profile = profile();
        let home = profile.home.clone();
        profile.initialize_development().unwrap();
        let proj = home.join("files/multi-muse");
        std::fs::create_dir_all(&proj).unwrap();

        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), home.join("files"))].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..AccessPolicy::default()
            })
            .await
            .unwrap();
        controller.set_exec_enabled(true).await.unwrap();
        controller
            .set_remote_approval_config(true, RemoteApprovalMode::Both)
            .await
            .unwrap();
        controller.set_remote_approval_pin("9527").unwrap();

        let make_token = |note: &str| AgentTokenDraft {
            note: note.into(),
            scopes: AgentTokenScopes {
                search: true,
                read: true,
                write: true,
                exec: true,
                agent_tasks: false,
            },
            roots: None,
            agent_task_inbox_mode: Default::default(),
            ..Default::default()
        };
        let tok_a = controller
            .create_agent_token(make_token("muse-a"))
            .await
            .unwrap();
        let tok_b = controller
            .create_agent_token(make_token("muse-b"))
            .await
            .unwrap();
        let tok_c = controller
            .create_agent_token(make_token("muse-c"))
            .await
            .unwrap();

        let port = controller.toggle(true).await.unwrap().api_port;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap();
        let origin = format!("http://127.0.0.1:{port}");

        // 1) Duration caps & Tier 3 single-token floor
        assert!(
            controller
                .grant_timed_auto_approve_batch(
                    &[tok_a.token.id.clone()],
                    TimedGrantTier::Sandbox,
                    7 * 86400 + 1,
                )
                .is_err()
        );
        assert!(
            controller
                .grant_timed_auto_approve_batch(
                    &[tok_a.token.id.clone()],
                    TimedGrantTier::Full,
                    72 * 3600 + 1,
                )
                .is_err()
        );
        assert!(
            controller
                .grant_timed_auto_approve_batch(
                    &[tok_a.token.id.clone(), tok_b.token.id.clone()],
                    TimedGrantTier::Full,
                    1800,
                )
                .is_err()
        );

        // 2) Batch grant Tier 2 up to 7 days for Muse A and Muse B concurrently
        let granted = controller
            .grant_timed_auto_approve_batch(
                &[tok_a.token.id.clone(), tok_b.token.id.clone()],
                TimedGrantTier::Sandbox,
                7 * 86400,
            )
            .unwrap();
        assert_eq!(granted.len(), 2);
        assert_eq!(controller.snapshot().timed_grants.len(), 2);

        // 3) Remote approval console: Tier 2 > 24h requires configured PIN; <= 24h does not
        let pairing = controller.create_remote_pairing_code("QA-Phone").unwrap();
        let pair_resp = client
            .post(format!("{origin}/approval/api/pair"))
            .json(&json!({ "code": pairing.code, "label": "QA-Phone" }))
            .send()
            .await
            .unwrap();
        assert_eq!(pair_resp.status(), 200);
        let cookie_pair = pair_resp
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let pair_body: Value = pair_resp.json().await.unwrap();
        let csrf = pair_body["csrf_token"].as_str().unwrap().to_owned();

        let mut targets = serde_json::Map::new();
        for grant in &granted {
            let token = pair_body["tokens"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["id"] == grant.token_id)
                .unwrap();
            targets.insert(
                grant.token_id.clone(),
                json!({
                    "grant_version": token["grant_version"],
                    "grant_id": grant.grant_id,
                }),
            );
        }
        let expected = json!({
            "run_id": pair_body["run_id"],
            "targets": targets,
        });
        assert_eq!(expected["run_id"], controller.snapshot().run_id);

        // Missing expected intent -> 409 grant_changed
        let no_intent = client
            .post(format!("{origin}/approval/api/timed-grants"))
            .header(COOKIE, &cookie_pair)
            .header("x-muselink-csrf", &csrf)
            .json(&json!({
                "token_ids": [tok_a.token.id],
                "tier": "sandbox",
                "duration_sec": 61,
                "confirmed": true,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(no_intent.status(), 409);
        assert_eq!(
            no_intent.json::<Value>().await.unwrap()["error"],
            "grant_changed"
        );

        // One stale target rejects the entire batch atomically.
        for case in 0..4 {
            let mut stale = expected.clone();
            match case {
                0 => stale["run_id"] = json!("old-service"),
                1 => stale["targets"][&tok_b.token.id]["grant_version"] = json!("old-credential"),
                2 => stale["targets"][&tok_b.token.id]["grant_id"] = json!("old-grant"),
                _ => {
                    stale["targets"]
                        .as_object_mut()
                        .unwrap()
                        .remove(&tok_b.token.id);
                }
            }
            let parsed = serde_json::from_value(stale).unwrap();
            assert!(
                controller
                    .grant_timed_checked(
                        &[tok_a.token.id.clone(), tok_b.token.id.clone()],
                        TimedGrantTier::Sandbox,
                        61,
                        &parsed,
                    )
                    .is_err()
            );
        }

        // Tier 2 > 24h without PIN -> 403 pin_required
        let no_pin = client
            .post(format!("{origin}/approval/api/timed-grants"))
            .header(COOKIE, &cookie_pair)
            .header("x-muselink-csrf", &csrf)
            .json(&json!({
                "token_ids": [tok_a.token.id, tok_b.token.id],
                "tier": "sandbox",
                "duration_sec": 3 * 86400,
                "expected": expected,
                "confirmed": true,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(no_pin.status(), 403);
        let no_pin_body: Value = no_pin.json().await.unwrap();
        assert_eq!(no_pin_body["error"], "pin_required");

        // Tier 2 > 24h with valid PIN -> 200
        let with_pin = client
            .post(format!("{origin}/approval/api/timed-grants"))
            .header(COOKIE, &cookie_pair)
            .header("x-muselink-csrf", &csrf)
            .json(&json!({
                "token_ids": [tok_a.token.id, tok_b.token.id],
                "tier": "sandbox",
                "duration_sec": 3 * 86400,
                "expected": expected,
                "confirmed": true,
                "pin": "9527",
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(with_pin.status(), 200);

        // Replaying the previous expected intent after renewal -> 409 grant_changed
        let replay = client
            .post(format!("{origin}/approval/api/timed-grants"))
            .header(COOKIE, &cookie_pair)
            .header("x-muselink-csrf", &csrf)
            .json(&json!({
                "token_ids": [tok_a.token.id, tok_b.token.id],
                "tier": "sandbox",
                "duration_sec": 61,
                "expected": expected,
                "confirmed": true,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(replay.status(), 409);
        assert_eq!(
            replay.json::<Value>().await.unwrap()["error"],
            "grant_changed"
        );

        // A stale dialog, an empty selection and a legacy request must not revoke renewals.
        let remote_revoke = |body: Value| {
            client
                .post(format!("{origin}/approval/api/timed-grants/revoke"))
                .header(COOKIE, &cookie_pair)
                .header("x-muselink-csrf", &csrf)
                .json(&body)
                .send()
        };
        for body in [
            json!({}),
            json!({"token_ids":[tok_a.token.id]}),
            json!({"grant_ids":null}),
        ] {
            assert!(
                remote_revoke(body)
                    .await
                    .unwrap()
                    .status()
                    .is_client_error()
            );
        }
        for ids in [vec![], vec![granted[0].grant_id.clone()]] {
            let result: Value =
                remote_revoke(json!({"grant_ids":ids,"abort_running":true,"clear_sessions":true}))
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
            assert_eq!(result["outcome"]["revoked_grants"], 0);
            assert_eq!(result["outcome"]["skipped_grants"], ids.len());
        }
        assert_eq!(controller.snapshot().timed_grants.len(), 2);
        let current_a = controller
            .snapshot()
            .timed_grants
            .into_iter()
            .find(|g| g.token_id == tok_a.token.id)
            .unwrap();
        let rev_a = controller.revoke_timed_auto_approve_batch(
            TimedRevokeTarget::Selected(&[current_a.grant_id, granted[1].grant_id.clone()]),
            false,
            false,
        );
        assert_eq!(rev_a.revoked_grants, 1);
        assert_eq!(rev_a.skipped_grants, 1);
        let remaining = controller.snapshot().timed_grants;
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].token_id, tok_b.token.id);

        // The old view of B must not affect a different tier, a post-expiry
        // grant on the same token, or its running command. A is added later.
        let stale_b = remaining[0].grant_id.clone();
        let changed = controller
            .grant_timed_auto_approve(&tok_b.token.id, TimedGrantTier::Full, 900)
            .unwrap();
        assert!(!controller.revoke_timed_auto_approve(&stale_b, true));
        controller.exec.expire_timed_for_test(&tok_b.token.id);
        let renewed = controller
            .grant_timed_auto_approve(&tok_b.token.id, TimedGrantTier::Sandbox, 900)
            .unwrap();
        let late_a = controller
            .grant_timed_auto_approve(&tok_a.token.id, TimedGrantTier::Sandbox, 900)
            .unwrap();
        let running: Value = client.post(format!("{origin}/agent/v1/exec?wait_ms=0"))
            .bearer_auth(&tok_b.secret)
            .json(&json!({"root":"work", "cwd":"multi-muse", "mode": if cfg!(windows) {"cmd"} else {"sh"},
                "command":if cfg!(windows) {"ping -n 10 127.0.0.1 >nul"} else {"sleep 8"}}))
            .send().await.unwrap().json().await.unwrap();
        assert_eq!(running["status"], "running");
        let res: Value = remote_revoke(
            json!({"grant_ids":[changed.grant_id], "abort_running":true, "clear_sessions":true}),
        )
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        assert_eq!(res["outcome"]["skipped_grants"], 1);
        assert_eq!(res["outcome"]["aborted_jobs"], 0);
        assert_eq!(controller.snapshot().timed_grants.len(), 2);
        let rev = controller.revoke_timed_auto_approve_batch(
            TimedRevokeTarget::Selected(&[renewed.grant_id]),
            true,
            false,
        );
        assert_eq!(rev.aborted_jobs, 1);
        assert_eq!(
            controller.snapshot().timed_grants[0].grant_id,
            late_a.grant_id
        );

        // 5) Revoking all timed grants does NOT abort an unrelated token's (Muse C) running job
        let (shell_mode, sleep_cmd) = if cfg!(windows) {
            ("cmd", "ping -n 4 127.0.0.1 >nul")
        } else {
            ("sh", "sleep 2")
        };
        let submit_c: Value = client
            .post(format!("{origin}/agent/v1/exec?wait_ms=0"))
            .bearer_auth(&tok_c.secret)
            .json(&json!({
                "root": "work",
                "cwd": "multi-muse",
                "mode": shell_mode,
                "command": sleep_cmd,
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(submit_c["status"], "awaiting_approval");
        let job_c_id = submit_c["job_id"].as_str().unwrap().to_owned();
        let apr_c_id = controller.snapshot().pending_approvals[0].id.clone();
        controller
            .resolve_exec_approval(&apr_c_id, ApprovalDecision::AllowOnce)
            .unwrap();

        let rev_all =
            controller.revoke_timed_auto_approve_batch(TimedRevokeTarget::All, true, false);
        assert_eq!(rev_all.revoked_grants, 1);
        assert_eq!(rev_all.aborted_jobs, 0);
        assert!(controller.snapshot().timed_grants.is_empty());

        let job_c_after = controller
            .exec
            .get_job_for(&tok_c.token.id, &job_c_id)
            .unwrap();
        assert_ne!(
            job_c_after.status,
            crate::core::exec_runtime::ExecJobStatus::Cancelled
        );

        // Wait for Muse C job to finish cleanly before teardown
        tokio::time::timeout(Duration::from_secs(15), async {
            while controller
                .exec
                .get_job_for(&tok_c.token.id, &job_c_id)
                .is_some_and(|job| job.duration_ms.is_none())
            {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();

        // 6) Memory-only across restart even for 7-day sandbox grant
        controller
            .grant_timed_auto_approve_batch(
                &[tok_a.token.id.clone()],
                TimedGrantTier::Sandbox,
                7 * 86400,
            )
            .unwrap();
        assert_eq!(controller.snapshot().timed_grants.len(), 1);
        controller.shutdown().await;
        drop(controller);

        let reopened = ServiceController::open_inner(profile.clone(), Some(0));
        assert!(reopened.snapshot().timed_grants.is_empty());
        reopened.shutdown().await;
        drop(reopened);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn remote_approval_v051_hardening_r7_r8_audit_and_env_scrub() {
        use crate::core::agent_tokens::{AgentTokenDraft, AgentTokenScopes};
        use crate::core::remote_approval::RemoteApprovalMode;
        use reqwest::header::COOKIE;
        let (shell_mode, env_echo_cmd) = if cfg!(windows) {
            ("cmd", "echo KEY=[%MUSE_R14_TEST_API_KEY%]")
        } else {
            ("sh", "echo KEY=[$MUSE_R14_TEST_API_KEY]")
        };

        let profile = profile();
        let home = profile.home.clone();
        profile.initialize_development().unwrap();
        let proj = home.join("files/hardening-proj");
        std::fs::create_dir_all(&proj).unwrap();

        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), home.join("files"))].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..AccessPolicy::default()
            })
            .await
            .unwrap();
        controller.set_exec_enabled(true).await.unwrap();
        controller
            .set_remote_approval_config(true, RemoteApprovalMode::RemoteOnly)
            .await
            .unwrap();

        let tok_a = controller
            .create_agent_token(AgentTokenDraft {
                note: "token-alpha".into(),
                scopes: AgentTokenScopes {
                    search: true,
                    read: true,
                    write: true,
                    exec: true,
                    agent_tasks: false,
                },
                roots: None,
                agent_task_inbox_mode: Default::default(),
                ..Default::default()
            })
            .await
            .unwrap();
        let tok_b = controller
            .create_agent_token(AgentTokenDraft {
                note: "token-beta".into(),
                scopes: AgentTokenScopes {
                    search: true,
                    read: true,
                    write: true,
                    exec: true,
                    agent_tasks: false,
                },
                roots: None,
                agent_task_inbox_mode: Default::default(),
                ..Default::default()
            })
            .await
            .unwrap();

        let port = controller.toggle(true).await.unwrap().api_port;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap();
        let origin = format!("http://127.0.0.1:{port}");

        // #1: Unauthenticated /approval/api/state returns ONLY {"authenticated": false}
        let unauth_state: Value = client
            .get(format!("{origin}/approval/api/state"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(unauth_state, json!({"authenticated": false}));

        // #6 (R7): RemoteOnly with no active remote client never pops up local desktop
        assert!(!controller.should_popup_local_desktop());

        // #3: Pairing lockout returns 429 with retry_after_sec > 0
        let _ = controller.create_remote_pairing_code("Lock Test").unwrap();
        for _ in 0..4 {
            assert_eq!(
                client
                    .post(format!("{origin}/approval/api/pair"))
                    .json(&json!({"code": "XXXX-YYYY-ZZZZ"}))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                401
            );
        }
        let locked_resp = client
            .post(format!("{origin}/approval/api/pair"))
            .json(&json!({"code": "XXXX-YYYY-ZZZZ"}))
            .send()
            .await
            .unwrap();
        assert_eq!(locked_resp.status(), 429);
        let locked_body: Value = locked_resp.json().await.unwrap();
        assert_eq!(locked_body["error"], "pairing_locked");
        assert!(locked_body["retry_after_sec"].as_u64().unwrap_or(0) > 0);

        // Fresh pairing code resets lockout and pairs cleanly
        let issued = controller.create_remote_pairing_code("QA Browser").unwrap();
        let pair_resp = client
            .post(format!("{origin}/approval/api/pair"))
            .json(&json!({"code": issued.code, "label": "QA-Edge"}))
            .send()
            .await
            .unwrap();
        assert_eq!(pair_resp.status(), 200);
        let cookie_pair = pair_resp
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let pair_json: Value = pair_resp.json().await.unwrap();
        let csrf = pair_json["csrf_token"].as_str().unwrap().to_owned();

        // #10: Invalid decision returns 400 invalid_decision with allowed values
        let bad_dec = client
            .post(format!("{origin}/approval/api/approvals/apr_fake/decide"))
            .header(COOKIE, &cookie_pair)
            .header("x-muselink-csrf", &csrf)
            .json(&json!({"decision": "allow_forever"}))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_dec.status(), 400);
        let bad_dec_body: Value = bad_dec.json().await.unwrap();
        assert_eq!(bad_dec_body["error"], "invalid_decision");
        assert_eq!(
            bad_dec_body["allowed"],
            json!(["deny", "allow_once", "allow_session"])
        );

        // #4: Unknown approval decide returns 404 and writes an audit record
        let miss_dec = client
            .post(format!(
                "{origin}/approval/api/approvals/apr_nonexistent/decide"
            ))
            .header(COOKIE, &cookie_pair)
            .header("x-muselink-csrf", &csrf)
            .json(&json!({"decision": "allow_once"}))
            .send()
            .await
            .unwrap();
        assert_eq!(miss_dec.status(), 404);
        let audit_raw = std::fs::read_to_string(home.join("audit.log")).unwrap();
        assert!(
            audit_raw.contains("rejected:apr_nonexistent") && audit_raw.contains("\"code\":404"),
            "rejected decide attempt should be audited"
        );

        // #5 (R8) + #14 (env scrub on remote approval):
        // Submit concurrent pending approvals for token A and token B.
        let sub_a: Value = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&tok_a.secret)
            .json(&json!({
                "root": "work",
                "cwd": "hardening-proj",
                "mode": shell_mode,
                "command": "echo token-a-cmd",
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(sub_a["status"], "awaiting_approval");
        let job_a = sub_a["job_id"].as_str().unwrap().to_owned();

        // Inject a sensitive env var into our own process temporarily to verify remote-approved child scrubs it
        // SAFETY: test-scoped unique key checked only by this spawned child.
        unsafe {
            std::env::set_var("MUSE_R14_TEST_API_KEY", "sk-secret-do-not-leak");
        }
        let sub_b: Value = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&tok_b.secret)
            .json(&json!({
                "root": "work",
                "cwd": "hardening-proj",
                "mode": shell_mode,
                "command": env_echo_cmd,
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(sub_b["status"], "awaiting_approval");
        let job_b = sub_b["job_id"].as_str().unwrap().to_owned();
        let approval_b = sub_b["approval"]["id"].as_str().unwrap().to_owned();

        // Emergency-disable token A via remote approval API
        assert_eq!(
            client
                .post(format!(
                    "{origin}/approval/api/tokens/{}/disable",
                    tok_a.token.id
                ))
                .header(COOKIE, &cookie_pair)
                .header("x-muselink-csrf", &csrf)
                .json(&json!({}))
                .send()
                .await
                .unwrap()
                .status(),
            200
        );

        // Token A's pending approval must vanish immediately; Token B's remains intact
        let pending = controller.snapshot().pending_approvals;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, approval_b);
        assert_eq!(pending[0].token_id, tok_b.token.id);
        let job_a_state = controller
            .exec
            .get_job_for(&tok_a.token.id, &job_a)
            .unwrap();
        assert_eq!(
            job_a_state.status,
            crate::core::exec_runtime::ExecJobStatus::Denied
        );

        // A7: In RemoteOnly mode, local desktop allow decisions must be blocked while pending stays intact
        assert!(
            controller
                .resolve_exec_approval(&approval_b, ApprovalDecision::AllowOnce)
                .is_err()
        );
        assert!(
            controller
                .resolve_exec_approval(&approval_b, ApprovalDecision::AllowSession)
                .is_err()
        );
        assert_eq!(controller.snapshot().pending_approvals.len(), 1);

        // Approve token B remotely and verify sensitive env var was scrubbed (#14)
        assert_eq!(
            client
                .post(format!(
                    "{origin}/approval/api/approvals/{approval_b}/decide"
                ))
                .header(COOKIE, &cookie_pair)
                .header("x-muselink-csrf", &csrf)
                .json(&json!({"decision": "allow_once"}))
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        let done_b: Value = client
            .get(format!("{origin}/agent/v1/exec/{job_b}?wait_ms=10000"))
            .bearer_auth(&tok_b.secret)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        unsafe {
            std::env::remove_var("MUSE_R14_TEST_API_KEY");
        }
        assert_eq!(done_b["status"], "completed");
        let stdout_b = done_b["stdout"].as_str().unwrap_or("");
        assert!(
            !stdout_b.contains("sk-secret-do-not-leak"),
            "remote-approved command must scrub sensitive env vars, got: {stdout_b}"
        );

        // A7: Local desktop Deny remains permitted in RemoteOnly mode as an emergency stop
        let sub_deny: Value = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&tok_b.secret)
            .json(&json!({
                "root": "work",
                "cwd": "hardening-proj",
                "mode": shell_mode,
                "command": "echo local-deny-ok",
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(sub_deny["status"], "awaiting_approval");
        let deny_approval_id = sub_deny["approval"]["id"].as_str().unwrap().to_owned();
        assert_eq!(
            controller
                .resolve_exec_approval(&deny_approval_id, ApprovalDecision::Deny)
                .unwrap(),
            true
        );

        // #6 (R7): Turning remote approval off returns 404 on /approval/* and restores local popup
        controller
            .set_remote_approval_config(false, RemoteApprovalMode::RemoteOnly)
            .await
            .unwrap();
        assert_eq!(
            client
                .get(format!("{origin}/approval"))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
        assert_eq!(
            client
                .get(format!("{origin}/approval/api/state"))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
        assert!(controller.should_popup_local_desktop());

        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn agent_connection_endpoint_reports_readonly_posture_across_providers() {
        use crate::core::access::{AccessPolicy, GrantScope, ScopeMode};
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        use crate::core::remote_approval::RemoteApprovalMode;

        let home = std::env::temp_dir().join(format!("muse-conn-posture-{}", token::generate()));
        let profile = RuntimeProfile {
            kind: crate::profile::ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        };
        profile.initialize_development().unwrap();
        let workspace = home.join("files");
        std::fs::create_dir_all(&workspace).unwrap();

        let controller = ServiceController::open_inner(profile, Some(0));
        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [("work".into(), workspace)].into(),
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..Default::default()
        };
        controller
            .save_file_access_edit(policy, None)
            .await
            .unwrap();
        let issued = controller
            .create_agent_token(AgentTokenDraft {
                note: "posture-test".into(),
                scopes: crate::core::agent_tokens::AgentTokenScopes::default(),
                roots: None,
                agent_task_inbox_mode: Default::default(),
                ..Default::default()
            })
            .await
            .unwrap();

        // 默认 Tailscale Funnel + 远程审批关闭
        controller
            .set_provider(
                ProviderSettings {
                    kind: ProviderKind::Tailscale,
                    https_port: 8443,
                    ..Default::default()
                },
                false,
            )
            .await
            .unwrap();
        controller.toggle(true).await.unwrap();
        let port = controller.status().api_port;
        let origin = format!("http://127.0.0.1:{port}");
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let resp = client
            .get(format!("{origin}/agent/v1/connection"))
            .bearer_auth(&issued.secret)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["version"], "1");
        assert_eq!(body["provider"], "tailscale_funnel");
        assert_eq!(body["exposure"], "public");
        assert_eq!(body["tailnet_only"], false);
        assert_eq!(body["https_port"], 8443);
        assert_eq!(body["tunnel_enabled"], true);
        assert_eq!(body["remote_approval"]["enabled"], false);
        assert_eq!(body["remote_approval"]["pin_configured"], false);

        // 切换为 Tailscale Serve（Windows 下同步开启远程审批与 PIN）
        controller
            .set_provider(
                ProviderSettings {
                    kind: ProviderKind::TailscaleServe,
                    https_port: 443,
                    ..Default::default()
                },
                false,
            )
            .await
            .unwrap();
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        {
            controller.set_exec_enabled(true).await.unwrap();
            controller
                .set_remote_approval_config(true, RemoteApprovalMode::RemotePreferred)
                .await
                .unwrap();
            controller.set_remote_approval_pin("9876").unwrap();
        }
        let origin = format!("http://127.0.0.1:{}", controller.status().api_port);

        let body: Value = client
            .get(format!("{origin}/agent/v1/connection"))
            .bearer_auth(&issued.secret)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(body["provider"], "tailscale_serve");
        assert_eq!(body["exposure"], "tailnet");
        assert_eq!(body["tailnet_only"], true);
        assert_eq!(body["https_port"], 443);
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        {
            assert_eq!(body["remote_approval"]["enabled"], true);
            assert_eq!(body["remote_approval"]["mode"], "remote_preferred");
            assert_eq!(body["remote_approval"]["pin_configured"], true);
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            assert_eq!(body["remote_approval"]["enabled"], false);
            assert_eq!(body["remote_approval"]["pin_configured"], false);
        }
        // 绝不泄露私密域名或隧道 ID
        assert!(body.get("hostname").is_none());
        assert!(body.get("tunnel_id").is_none());

        // 切换为 Cloudflare 命名隧道（公网，无 https_port）
        controller
            .set_provider(
                ProviderSettings {
                    kind: ProviderKind::CloudflareNamed,
                    tunnel_id: "cf_secret_tunnel_id".into(),
                    hostname: "private.example.com".into(),
                    ..Default::default()
                },
                false,
            )
            .await
            .unwrap();
        let origin = format!("http://127.0.0.1:{}", controller.status().api_port);
        let body: Value = client
            .get(format!("{origin}/agent/v1/connection"))
            .bearer_auth(&issued.secret)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(body["provider"], "cloudflare_named");
        assert_eq!(body["exposure"], "public");
        assert_eq!(body["tailnet_only"], false);
        assert_eq!(body["https_port"], Value::Null);
        let serialized = body.to_string();
        assert!(!serialized.contains("cf_secret_tunnel_id"));
        assert!(!serialized.contains("private.example.com"));

        // 只读端点拒绝 POST
        assert_eq!(
            client
                .post(format!("{origin}/agent/v1/connection"))
                .bearer_auth(&issued.secret)
                .json(&json!({"provider": "tailscale_serve"}))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );

        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn agent_connection_switch_request_requires_local_confirmation_and_guides_cloudflare() {
        let profile = profile();
        let home = profile.home.clone();
        profile.initialize_development().unwrap();

        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), home.join("files"))].into(),
                read: GrantScope::Folders,
                ..AccessPolicy::default()
            })
            .await
            .unwrap();
        let tok_a = controller
            .create_agent_token(AgentTokenDraft {
                note: "primary-muse".into(),
                scopes: crate::core::agent_tokens::AgentTokenScopes::default(),
                roots: None,
                agent_task_inbox_mode: Default::default(),
                ..Default::default()
            })
            .await
            .unwrap();
        let tok_b = controller
            .create_agent_token(AgentTokenDraft {
                note: "other-muse".into(),
                scopes: crate::core::agent_tokens::AgentTokenScopes::default(),
                roots: None,
                agent_task_inbox_mode: Default::default(),
                ..Default::default()
            })
            .await
            .unwrap();

        let port = controller.toggle(true).await.unwrap().api_port;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap();
        let origin = format!("http://127.0.0.1:{port}");

        // 1. Posture reports readiness flags without leaking any secrets
        let posture: Value = client
            .get(format!("{origin}/agent/v1/connection"))
            .bearer_auth(&tok_a.secret)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(posture["provider"], "tailscale_funnel");
        assert_eq!(posture["tailscale_cli_ready"], true);
        assert_eq!(posture["cloudflare_configured"], false);
        assert!(posture["pending_switch"].is_null());

        // 2. Unconfigured Cloudflare switch request returns 409 guidance and does NOT pop confirmation
        let cf_resp = client
            .post(format!("{origin}/agent/v1/connection/switch-request"))
            .bearer_auth(&tok_a.secret)
            .json(&json!({
                "provider": "cloudflare_named",
                "reason": "Want to switch to Cloudflare custom domain"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(cf_resp.status(), 409);
        let cf_body: Value = cf_resp.json().await.unwrap();
        assert_eq!(cf_body["error"], "cloudflare_not_configured");
        assert_eq!(cf_body["manual_setup_required"], true);
        assert!(cf_body["steps"].as_array().is_some_and(|s| !s.is_empty()));
        assert!(controller.snapshot().pending_connection_switch.is_none());

        // 3. Even lowering exposure (Funnel -> Serve) requires local confirmation and returns 202
        let resp = client
            .post(format!("{origin}/agent/v1/connection/switch-request"))
            .bearer_auth(&tok_a.secret)
            .json(&json!({
                "provider": "tailscale_serve",
                "reason": "Reduce exposure to Tailnet only"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 202);
        let accepted: Value = resp.json().await.unwrap();
        let req_id = accepted["request_id"].as_str().unwrap().to_owned();
        assert_eq!(accepted["status"], "awaiting_confirmation");
        assert_eq!(accepted["exposure_change"], "narrow_to_tailnet");
        assert_eq!(accepted["address_will_change"], false);
        // Provider has NOT switched silently
        assert_eq!(
            controller.desktop_state().provider.kind,
            ProviderKind::Tailscale
        );
        let pending = controller.snapshot().pending_connection_switch.unwrap();
        assert_eq!(pending.id, req_id);
        assert_eq!(pending.to_provider, "tailscale_serve");

        // 4. Duplicate request returns 409; other token cannot inspect request status
        assert_eq!(
            client
                .post(format!("{origin}/agent/v1/connection/switch-request"))
                .bearer_auth(&tok_b.secret)
                .json(&json!({
                    "provider": "tailscale_serve",
                    "reason": "Another switch"
                }))
                .send()
                .await
                .unwrap()
                .status(),
            409
        );
        assert_eq!(
            client
                .get(format!(
                    "{origin}/agent/v1/connection/switch-request/{req_id}"
                ))
                .bearer_auth(&tok_b.secret)
                .send()
                .await
                .unwrap()
                .status(),
            404
        );

        // 5. Local deny keeps current provider intact
        assert_eq!(
            controller
                .resolve_connection_switch(&req_id, false)
                .unwrap(),
            true
        );
        assert!(controller.snapshot().pending_connection_switch.is_none());
        assert_eq!(
            controller.desktop_state().provider.kind,
            ProviderKind::Tailscale
        );
        let status_body: Value = client
            .get(format!(
                "{origin}/agent/v1/connection/switch-request/{req_id}"
            ))
            .bearer_auth(&tok_a.secret)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(status_body["status"], "denied");

        // 6. Approved switch to Tailscale Serve :8443 waits ~500ms then applies
        let resp2 = client
            .post(format!("{origin}/agent/v1/connection/switch-request"))
            .bearer_auth(&tok_a.secret)
            .json(&json!({
                "provider": "tailscale_serve",
                "https_port": 8443,
                "reason": "Switch to Tailnet Serve on 8443"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp2.status(), 202);
        let accepted2: Value = resp2.json().await.unwrap();
        let req2_id = accepted2["request_id"].as_str().unwrap().to_owned();
        assert_eq!(accepted2["address_will_change"], true);
        // Call from a plain OS thread (no Tokio context) to prove approval never panics
        // when invoked outside a Tokio reactor (e.g. a synchronous Tauri/UI thread).
        let resolver = Arc::clone(&controller);
        let req2_for_thread = req2_id.clone();
        assert_eq!(
            std::thread::spawn(move || resolver.resolve_connection_switch(&req2_for_thread, true))
                .join()
                .expect("resolve_connection_switch must not panic off a Tokio thread")
                .unwrap(),
            true
        );
        // Immediately after approval (< 500ms), status is applying and old provider still active
        let mid_status = controller
            .get_connection_switch_status(&tok_a.token.id, &req2_id)
            .unwrap();
        assert_eq!(
            mid_status.status,
            crate::core::tunnel_switch::SwitchRequestStatus::Applying
        );
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let st = controller
                    .get_connection_switch_status(&tok_a.token.id, &req2_id)
                    .unwrap();
                if st.status == crate::core::tunnel_switch::SwitchRequestStatus::Completed {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
        let after_provider = controller.desktop_state().provider;
        assert_eq!(after_provider.kind, ProviderKind::TailscaleServe);
        assert_eq!(after_provider.https_port, 8443);

        // 7. Configuring Cloudflare once and switching back to Serve preserves saved_cloudflare
        controller
            .set_provider(
                ProviderSettings {
                    kind: ProviderKind::CloudflareNamed,
                    tunnel_id: "cf_saved_tunnel_01".into(),
                    hostname: "muse-secret.example.com".into(),
                    https_port: 443,
                },
                false,
            )
            .await
            .unwrap();
        controller
            .set_provider(
                ProviderSettings {
                    kind: ProviderKind::TailscaleServe,
                    tunnel_id: String::new(),
                    hostname: String::new(),
                    https_port: 443,
                },
                false,
            )
            .await
            .unwrap();
        let origin = format!("http://127.0.0.1:{}", controller.status().api_port);
        let posture2: Value = client
            .get(format!("{origin}/agent/v1/connection"))
            .bearer_auth(&tok_a.secret)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(posture2["cloudflare_configured"], true);
        assert!(!posture2.to_string().contains("cf_saved_tunnel_01"));
        assert!(!posture2.to_string().contains("muse-secret.example.com"));

        // Now switch-request to cloudflare_named succeeds with 202 and completes on approval
        let resp3 = client
            .post(format!("{origin}/agent/v1/connection/switch-request"))
            .bearer_auth(&tok_a.secret)
            .json(&json!({
                "provider": "cloudflare_named",
                "reason": "Switch back to configured Cloudflare tunnel"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp3.status(), 202);
        let accepted3: Value = resp3.json().await.unwrap();
        let req3_id = accepted3["request_id"].as_str().unwrap().to_owned();
        assert_eq!(accepted3["exposure_change"], "expand_to_public");
        assert_eq!(accepted3["address_will_change"], true);
        assert_eq!(
            controller
                .resolve_connection_switch(&req3_id, true)
                .unwrap(),
            true
        );
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let st = controller
                    .get_connection_switch_status(&tok_a.token.id, &req3_id)
                    .unwrap();
                if st.status == crate::core::tunnel_switch::SwitchRequestStatus::Completed {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
        let final_provider = controller.desktop_state().provider;
        assert_eq!(final_provider.kind, ProviderKind::CloudflareNamed);
        assert_eq!(final_provider.tunnel_id, "cf_saved_tunnel_01");
        assert_eq!(final_provider.hostname, "muse-secret.example.com");

        controller.shutdown().await;
        drop(controller);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn local_health_probe_handles_keepalive_chunked_and_reports_diagnostic_stages() {
        // 1. Keep-alive server that sends full Content-Length body without closing TCP FIN
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let (hold_tx, hold_rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut req_buf = [0u8; 1024];
            let _ = socket.read(&mut req_buf).await;
            let body = r#"{"ok":true,"version":"1"}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                body.len(),
                body
            );
            socket.write_all(resp.as_bytes()).await.unwrap();
            socket.flush().await.unwrap();
            // Intentionally keep socket open until client finishes
            let _ = hold_rx.await;
        });
        let started = std::time::Instant::now();
        let res = probe_local_http_health(
            port,
            "/agent/v1/health",
            "secret-probe-token-never-log",
            Duration::from_secs(3),
            api::matches_agent_health,
        )
        .await;
        assert!(
            res.is_ok(),
            "keep-alive Content-Length response failed: {res:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "probe should not wait for TCP FIN when Content-Length is satisfied"
        );
        let _ = hold_tx.send(());
        let _ = server.await;

        // 2. HTTP/1.0 + Transfer-Encoding: chunked without TCP FIN
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let (hold_tx, hold_rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut req_buf = [0u8; 1024];
            let _ = socket.read(&mut req_buf).await;
            let body = r#"{"ok":true,"version":"1"}"#;
            let resp = format!(
                "HTTP/1.0 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
                body.len(),
                body
            );
            socket.write_all(resp.as_bytes()).await.unwrap();
            socket.flush().await.unwrap();
            let _ = hold_rx.await;
        });
        let res = probe_local_http_health(
            port,
            "/agent/v1/health",
            "secret-probe-token-never-log",
            Duration::from_secs(3),
            api::matches_agent_health,
        )
        .await;
        assert!(res.is_ok(), "chunked HTTP/1.0 response failed: {res:?}");
        let _ = hold_tx.send(());
        let _ = server.await;

        // 3. Stalled server produces stage=read timeout diagnostic with received=0B
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let (hold_tx, hold_rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            let (_socket, _) = listener.accept().await.unwrap();
            let _ = hold_rx.await;
        });
        let err = probe_local_http_health(
            port,
            "/agent/v1/health",
            "secret-probe-token-never-log",
            Duration::from_millis(200),
            api::matches_agent_health,
        )
        .await
        .unwrap_err();
        assert!(err.contains("timeout"), "unexpected error: {err}");
        assert!(err.contains("stage=read"), "unexpected error: {err}");
        assert!(err.contains("received=0B"), "unexpected error: {err}");
        assert!(!err.contains("secret-probe-token"));
        let _ = hold_tx.send(());
        let _ = server.await;

        // 4. Non-200 status produces stage=status diagnostic without leaking token
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut req_buf = [0u8; 1024];
            let _ = socket.read(&mut req_buf).await;
            let _ = socket
                .write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\n\r\n{}")
                .await;
        });
        let err = probe_local_http_health(
            port,
            "/agent/v1/health",
            "secret-probe-token-never-log",
            Duration::from_secs(2),
            api::matches_agent_health,
        )
        .await
        .unwrap_err();
        assert!(err.contains("stage=status"), "unexpected error: {err}");
        assert!(err.contains("HTTP/1.1 401"), "unexpected error: {err}");
        assert!(!err.contains("secret-probe-token"));
        let _ = server.await;

        // 5. Invalid payload produces stage=body diagnostic without leaking foreign body content
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut req_buf = [0u8; 1024];
            let _ = socket.read(&mut req_buf).await;
            let body = r#"{"secret_foreign_service":"do-not-leak"}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        });
        let err = probe_local_http_health(
            port,
            "/agent/v1/health",
            "secret-probe-token-never-log",
            Duration::from_secs(2),
            api::matches_agent_health,
        )
        .await
        .unwrap_err();
        assert!(err.contains("stage=body"), "unexpected error: {err}");
        assert!(!err.contains("do-not-leak"));
        let _ = server.await;

        // 6. Unbound port produces stage=connect diagnostic
        let temp_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let closed_port = temp_listener.local_addr().unwrap().port();
        drop(temp_listener);
        let err = probe_local_http_health(
            closed_port,
            "/agent/v1/health",
            "secret-probe-token-never-log",
            Duration::from_secs(2),
            api::matches_agent_health,
        )
        .await
        .unwrap_err();
        assert!(err.contains("stage=connect"), "unexpected error: {err}");
    }

    #[tokio::test]
    async fn security_card_root_probe_and_agent_registration_work_end_to_end() {
        use crate::core::access::{AccessPolicy, GrantScope, ScopeMode};
        use crate::core::agent_tokens::AgentTokenDraft;
        use crate::profile::ProviderKind;

        let home = std::env::temp_dir().join(format!("muse-issue41-e2e-{}", token::generate()));
        let profile = RuntimeProfile {
            kind: crate::profile::ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        };
        profile.initialize_development().unwrap();
        let workspace = home.join("files");
        std::fs::create_dir_all(&workspace).unwrap();

        let controller = ServiceController::open_inner(profile, Some(0));
        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [("work".into(), workspace)].into(),
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..Default::default()
        };
        controller
            .save_file_access_edit(policy, None)
            .await
            .unwrap();
        let issued = controller
            .create_agent_token(AgentTokenDraft {
                note: "issue41-card".into(),
                scopes: crate::core::agent_tokens::AgentTokenScopes::default(),
                roots: None,
                agent_task_inbox_mode: Default::default(),
                ..Default::default()
            })
            .await
            .unwrap();
        // Match default production posture: legacy /api compatibility stays disabled.
        controller.set_legacy_api_enabled(false).await.unwrap();
        controller
            .set_provider(
                ProviderSettings {
                    kind: ProviderKind::Tailscale,
                    https_port: 443,
                    ..Default::default()
                },
                false,
            )
            .await
            .unwrap();
        controller.toggle(true).await.unwrap();

        let port = controller.status().api_port;
        let origin = format!("http://127.0.0.1:{port}");
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // 1. Security card connectivity check hits GET / (without auth and with auth) and HEAD /
        let root_no_auth = client.get(format!("{origin}/")).send().await.unwrap();
        assert_eq!(root_no_auth.status(), 200);
        assert_eq!(
            root_no_auth
                .headers()
                .get(reqwest::header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        let root_body: Value = root_no_auth.json().await.unwrap();
        assert_eq!(root_body, json!({"ok": true}));

        let root_with_auth = client
            .get(format!("{origin}/"))
            .bearer_auth(&issued.secret)
            .send()
            .await
            .unwrap();
        assert_eq!(root_with_auth.status(), 200);
        assert_eq!(
            root_with_auth.json::<Value>().await.unwrap(),
            json!({"ok": true})
        );

        let root_head = client.head(format!("{origin}/")).send().await.unwrap();
        assert_eq!(root_head.status(), 200);
        assert!(root_head.bytes().await.unwrap().is_empty());

        // Probing / must NOT consume or mark the dedicated agent token as used.
        let tok_before = controller
            .snapshot()
            .agent_tokens
            .into_iter()
            .find(|t| t.id == issued.token.id)
            .unwrap();
        assert!(tok_before.last_used_at.is_none());

        // Closed surfaces remain untouched.
        assert_eq!(
            client
                .post(format!("{origin}/"))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
        assert_eq!(
            client
                .get(format!("{origin}/api/health"))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
        assert_eq!(
            client
                .get(format!("{origin}/agent/v1/connection"))
                .send()
                .await
                .unwrap()
                .status(),
            401
        );

        // 2. After / passes, Muse proceeds to /agent/v1/* with the dedicated token.
        let conn = client
            .get(format!("{origin}/agent/v1/connection"))
            .bearer_auth(&issued.secret)
            .send()
            .await
            .unwrap();
        assert_eq!(conn.status(), 200);
        let roots = client
            .get(format!("{origin}/agent/v1/roots"))
            .bearer_auth(&issued.secret)
            .send()
            .await
            .unwrap();
        assert_eq!(roots.status(), 200);
        let roots_body: Value = roots.json().await.unwrap();
        assert_eq!(roots_body["roots"]["read"], json!(["work"]));

        // Token is now marked used.
        let tok_after = controller
            .snapshot()
            .agent_tokens
            .into_iter()
            .find(|t| t.id == issued.token.id)
            .unwrap();
        assert!(tok_after.last_used_at.is_some());

        // 3. Per-token diagnostic logs remain isolated from anonymous GET / probes.
        let logs_resp: Value = client
            .get(format!("{origin}/agent/v1/logs?kind=audit&limit=30"))
            .bearer_auth(&issued.secret)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let entries = logs_resp["entries"].as_array().unwrap();
        assert!(
            entries
                .iter()
                .all(|e| e.get("endpoint").and_then(Value::as_str) != Some("/")),
            "anonymous GET / entries must not appear in per-token /agent/v1/logs"
        );

        controller.shutdown().await;
        drop(controller);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[tokio::test]
    async fn backend_messages_follow_saved_language_across_all_four_locales() {
        let profile = profile();
        let home = profile.home.clone();
        profile.initialize_development().unwrap();
        let controller = ServiceController::open_inner(profile, Some(0));

        let cases = [
            (Language::Chinese, "请输入 1–32 个字符"),
            (Language::English, "Enter 1-32 characters"),
            (Language::Japanese, "1〜32 文字で入力してください"),
            (Language::Korean, "1~32자로 입력하세요"),
        ];
        for (lang, expected_prefix) in cases {
            controller.save_language(lang).await.unwrap();
            let err = controller
                .save_device_name("bad/name".into(), false)
                .await
                .unwrap_err();
            assert!(
                err.contains(expected_prefix),
                "expected {lang:?} error containing {expected_prefix:?}, got {err:?}"
            );
        }

        controller.shutdown().await;
        drop(controller);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[tokio::test]
    async fn early_startup_access_error_uses_saved_desktop_language() {
        let profile = profile();
        let home = profile.home.clone();
        std::fs::create_dir_all(&home).unwrap();
        // 保存日语界面偏好，并制造损坏的 file-access.json 触发 AccessRuntime::open 早期报错。
        let mut desktop = crate::profile::DesktopState::default();
        desktop.language = Language::Japanese;
        profile.save_desktop(&desktop).unwrap();
        std::fs::write(home.join("file-access.json"), "{corrupted").unwrap();

        // 模拟进程刚启动时线程语言尚处于默认英文，验证 open_inner 先加载已保存语言再初始化 AccessRuntime。
        crate::profile::set_current_language(Language::English);
        let controller = ServiceController::open_inner(profile, Some(0));
        let setup_error = controller
            .snapshot()
            .setup_error
            .expect("corrupted file-access.json should surface setup_error");
        assert!(
            setup_error.contains("ローカルファイルの認可設定を読み取れませんでした"),
            "expected Japanese early startup error, got: {setup_error:?}"
        );

        controller.shutdown().await;
        drop(controller);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn linux_remote_approval_exec_and_sandbox_work_end_to_end() {
        use crate::core::agent_tokens::{AgentTokenDraft, AgentTokenScopes};
        use crate::core::remote_approval::RemoteApprovalMode;
        use reqwest::header::COOKIE;

        let profile = profile();
        let home = profile.home.clone();
        profile.initialize_development().unwrap();
        let proj = home.join("files/linux-remote-proj");
        std::fs::create_dir_all(&proj).unwrap();

        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), home.join("files"))].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..AccessPolicy::default()
            })
            .await
            .unwrap();
        controller.set_exec_enabled(true).await.unwrap();
        controller
            .set_remote_approval_config(true, RemoteApprovalMode::RemoteOnly)
            .await
            .unwrap();
        controller.set_remote_approval_pin("246810").unwrap();

        let tok = controller
            .create_agent_token(AgentTokenDraft {
                note: "linux-remote-muse".into(),
                scopes: AgentTokenScopes {
                    search: true,
                    read: true,
                    write: true,
                    exec: true,
                    agent_tasks: false,
                },
                roots: None,
                agent_task_inbox_mode: Default::default(),
                ..Default::default()
            })
            .await
            .unwrap();

        let port = controller.toggle(true).await.unwrap().api_port;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap();
        let origin = format!("http://127.0.0.1:{port}");

        // 1) 生成一次性配对码并完成远程审批浏览器配对
        let issued = controller
            .create_remote_pairing_code("Phone Browser")
            .unwrap();
        let pair_resp = client
            .post(format!("{origin}/approval/api/pair"))
            .json(&json!({"code": issued.code, "label": "Phone Browser"}))
            .send()
            .await
            .unwrap();
        assert_eq!(pair_resp.status(), 200);
        let cookie_pair = pair_resp
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find_map(|s| s.split(';').next().map(str::to_owned))
            .expect("missing approval session cookie");
        let pair_body: Value = pair_resp.json().await.unwrap();
        let csrf = pair_body["csrf_token"].as_str().unwrap().to_owned();

        // 2) 提交一条 bash 命令（进入待审批）
        let exec_resp = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&tok.secret)
            .json(&json!({
                "root": "work",
                "cwd": "linux-remote-proj",
                "mode": "bash",
                "command": "echo remote-linux-ok > remote.txt",
                "reason": "verify linux remote approval"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(exec_resp.status(), 202);
        let exec_body: Value = exec_resp.json().await.unwrap();
        assert_eq!(exec_body["status"], "awaiting_approval");
        let job_id = exec_body["job_id"].as_str().unwrap().to_owned();
        let approval_id = exec_body["approval"]["id"].as_str().unwrap().to_owned();

        // RemoteOnly 模式下禁止本机直接放行
        assert!(
            controller
                .resolve_exec_approval(&approval_id, ApprovalDecision::AllowOnce)
                .is_err()
        );

        // 3) 经远程审批台批准该命令
        let decide_resp = client
            .post(format!(
                "{origin}/approval/api/approvals/{approval_id}/decide"
            ))
            .header(COOKIE, &cookie_pair)
            .header("X-MuseLink-CSRF", &csrf)
            .json(&json!({"decision": "allow_once"}))
            .send()
            .await
            .unwrap();
        assert_eq!(decide_resp.status(), 200);

        // 4) 轮询作业完成并验证沙箱内写入成功
        let mut finished = Value::Null;
        for _ in 0..5 {
            let poll: Value = client
                .get(format!("{origin}/agent/v1/exec/{job_id}?wait_ms=10000"))
                .bearer_auth(&tok.secret)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if poll["status"] != "running" {
                finished = poll;
                break;
            }
        }
        assert_eq!(finished["status"], "completed");
        assert_eq!(finished["exit_code"], 0);
        assert!(
            std::fs::read_to_string(proj.join("remote.txt"))
                .unwrap()
                .contains("remote-linux-ok")
        );

        controller.shutdown().await;
        drop(controller);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn macos_remote_approval_exec_and_sandbox_work_end_to_end() {
        use crate::core::agent_tokens::{AgentTokenDraft, AgentTokenScopes};
        use crate::core::remote_approval::RemoteApprovalMode;
        use crate::core::sandbox::SandboxBackend;
        use reqwest::header::COOKIE;

        let profile = profile();
        let home = profile.home.clone();
        profile.initialize_development().unwrap();
        let proj = home.join("files/macos-remote-proj");
        let outside = home.join("outside-macos");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        assert_eq!(
            controller.snapshot().sandbox_backend,
            SandboxBackend::MacosSeatbelt
        );
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), home.join("files"))].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..AccessPolicy::default()
            })
            .await
            .unwrap();
        controller.set_exec_enabled(true).await.unwrap();
        controller
            .set_remote_approval_config(true, RemoteApprovalMode::RemoteOnly)
            .await
            .unwrap();
        controller.set_remote_approval_pin("246810").unwrap();

        let tok = controller
            .create_agent_token(AgentTokenDraft {
                note: "macos-remote-muse".into(),
                scopes: AgentTokenScopes {
                    search: true,
                    read: true,
                    write: true,
                    exec: true,
                    agent_tasks: false,
                },
                roots: None,
                agent_task_inbox_mode: Default::default(),
                ..Default::default()
            })
            .await
            .unwrap();

        let port = controller.toggle(true).await.unwrap().api_port;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap();
        let origin = format!("http://127.0.0.1:{port}");

        // 1) 生成一次性配对码并完成远程审批浏览器配对
        let issued = controller.create_remote_pairing_code("Mac Safari").unwrap();
        let pair_resp = client
            .post(format!("{origin}/approval/api/pair"))
            .json(&json!({"code": issued.code, "label": "Mac Safari"}))
            .send()
            .await
            .unwrap();
        assert_eq!(pair_resp.status(), 200);
        let cookie_pair = pair_resp
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find_map(|s| s.split(';').next().map(str::to_owned))
            .expect("missing approval session cookie");
        let pair_body: Value = pair_resp.json().await.unwrap();
        let csrf = pair_body["csrf_token"].as_str().unwrap().to_owned();

        // 2) 提交一条 zsh 命令（进入待审批）
        let exec_resp = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&tok.secret)
            .json(&json!({
                "root": "work",
                "cwd": "macos-remote-proj",
                "mode": "zsh",
                "command": "echo remote-macos-ok > remote.txt",
                "reason": "verify macos remote approval"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(exec_resp.status(), 202);
        let exec_body: Value = exec_resp.json().await.unwrap();
        assert_eq!(exec_body["status"], "awaiting_approval");
        let job_id = exec_body["job_id"].as_str().unwrap().to_owned();
        let approval_id = exec_body["approval"]["id"].as_str().unwrap().to_owned();

        // RemoteOnly 模式下禁止本机直接放行
        assert!(
            controller
                .resolve_exec_approval(&approval_id, ApprovalDecision::AllowOnce)
                .is_err()
        );

        // 3) 经远程审批台批准该命令（校验 CSRF）
        let decide_resp = client
            .post(format!(
                "{origin}/approval/api/approvals/{approval_id}/decide"
            ))
            .header(COOKIE, &cookie_pair)
            .header("X-MuseLink-CSRF", &csrf)
            .json(&json!({"decision": "allow_once"}))
            .send()
            .await
            .unwrap();
        assert_eq!(decide_resp.status(), 200);

        let mut finished = Value::Null;
        for _ in 0..5 {
            let poll: Value = client
                .get(format!("{origin}/agent/v1/exec/{job_id}?wait_ms=10000"))
                .bearer_auth(&tok.secret)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if poll["status"] != "running" {
                finished = poll;
                break;
            }
        }
        assert_eq!(finished["status"], "completed");
        assert_eq!(finished["exit_code"], 0);
        assert_eq!(finished["sandboxed"], true);
        assert!(
            std::fs::read_to_string(proj.join("remote.txt"))
                .unwrap()
                .contains("remote-macos-ok")
        );

        // 4) 高风险命令（写工作区外且触发 Always 档）经远程审批必须验证 PIN，且放行后仍被 Seatbelt 拦截写工作区外
        let escaped_file = outside.join("macos-escaped.txt");
        let high_resp = client
            .post(format!("{origin}/agent/v1/exec"))
            .bearer_auth(&tok.secret)
            .json(&json!({
                "root": "work",
                "cwd": "macos-remote-proj",
                "mode": "zsh",
                "command": format!("rm -rf nonexistent_tmp && echo escape > \"{}\"", escaped_file.display()),
                "reason": "verify high-risk PIN and Seatbelt boundary"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(high_resp.status(), 202);
        let high_body: Value = high_resp.json().await.unwrap();
        assert_eq!(high_body["status"], "awaiting_approval");
        let high_job_id = high_body["job_id"].as_str().unwrap().to_owned();
        let high_apr_id = high_body["approval"]["id"].as_str().unwrap().to_owned();

        // 缺少 PIN 必须被拒绝
        let no_pin_resp = client
            .post(format!(
                "{origin}/approval/api/approvals/{high_apr_id}/decide"
            ))
            .header(COOKIE, &cookie_pair)
            .header("X-MuseLink-CSRF", &csrf)
            .json(&json!({"decision": "allow_once"}))
            .send()
            .await
            .unwrap();
        assert_eq!(no_pin_resp.status(), 403);

        // 带正确 PIN 放行后，Seatbelt 仍拒绝写工作区外部路径
        let with_pin_resp = client
            .post(format!(
                "{origin}/approval/api/approvals/{high_apr_id}/decide"
            ))
            .header(COOKIE, &cookie_pair)
            .header("X-MuseLink-CSRF", &csrf)
            .json(&json!({"decision": "allow_once", "pin": "246810"}))
            .send()
            .await
            .unwrap();
        assert_eq!(with_pin_resp.status(), 200);

        let mut high_finished = Value::Null;
        for _ in 0..5 {
            let poll: Value = client
                .get(format!(
                    "{origin}/agent/v1/exec/{high_job_id}?wait_ms=10000"
                ))
                .bearer_auth(&tok.secret)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if poll["status"] != "running" {
                high_finished = poll;
                break;
            }
        }
        assert_eq!(high_finished["status"], "completed");
        assert_ne!(high_finished["exit_code"], 0);
        assert!(!escaped_file.exists());

        controller.shutdown().await;
        drop(controller);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[tokio::test]
    async fn stale_file_access_root_keeps_api_serving_and_repair_save_clears_warning() {
        let mut profile = profile();
        profile.onboarding_qa = true;
        let valid_dir = profile.home.join("files/valid");
        let missing_dir = profile.home.join("files/deleted");
        std::fs::create_dir_all(&valid_dir).unwrap();
        let raw_settings = json!({
            "version": 1,
            "policy": {
                "mode": "folders",
                "roots": {
                    "valid": valid_dir,
                    "deleted": missing_dir,
                },
                "search": "folders",
                "read": "folders",
                "write": "folders",
            },
            "preserve_legacy_read_only": false,
        });
        std::fs::write(
            profile.home.join("file-access.json"),
            serde_json::to_vec_pretty(&raw_settings).unwrap(),
        )
        .unwrap();

        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        let snap = controller.snapshot();
        assert!(
            snap.setup_error.is_none(),
            "stale root must not cause setup_error"
        );
        assert_eq!(snap.file_access_warnings.len(), 1);
        let active_policy = snap
            .file_access
            .clone()
            .expect("valid root should stay active");
        assert!(active_policy.roots.contains_key("valid"));
        assert!(!active_policy.roots.contains_key("deleted"));

        // Re-saving the sanitized in-memory policy must NOT short-circuit while load warnings exist.
        controller.save_file_access(active_policy).await.unwrap();
        assert!(controller.snapshot().file_access_warnings.is_empty());
        controller.shutdown().await;
        drop(controller);

        // Reopening after repair must be completely clean.
        let reopened = ServiceController::open_inner(profile.clone(), Some(0));
        let reopened_snap = reopened.snapshot();
        assert!(reopened_snap.setup_error.is_none());
        assert!(reopened_snap.file_access_warnings.is_empty());
        assert!(
            reopened_snap
                .file_access
                .unwrap()
                .roots
                .contains_key("valid")
        );
        reopened.shutdown().await;
        drop(reopened);
        let _ = std::fs::remove_dir_all(&profile.home);
    }

    #[tokio::test]
    async fn revoking_agent_tasks_scope_cancels_only_that_tokens_active_tasks() {
        use crate::core::agent_tasks::{AgentTaskStatus, AgentTaskSubmitRequest};
        use crate::core::agent_tokens::{
            AgentTaskInboxMode, AgentTokenDraft, AgentTokenScopes, AgentTokenUpdate,
        };

        let mut profile = profile();
        profile.onboarding_qa = true;
        let work_dir = profile.home.join("files/work");
        let repo_dir = work_dir.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();

        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), work_dir.clone())].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..Default::default()
            })
            .await
            .unwrap();
        controller.set_agent_tasks_enabled(true).await.unwrap();
        controller
            .agent_tasks
            .set_inbox_mode(AgentTaskInboxMode::StrictApproval);

        let issue = |note: &str| AgentTokenDraft {
            note: note.into(),
            scopes: AgentTokenScopes {
                search: true,
                read: true,
                write: true,
                exec: false,
                agent_tasks: true,
            },
            ..Default::default()
        };
        let token_a = controller
            .create_agent_token(issue("Muse A"))
            .await
            .unwrap();
        let token_b = controller
            .create_agent_token(issue("Muse B"))
            .await
            .unwrap();

        let p_a = controller
            .access
            .authenticate_agent_readonly(Some(&format!("Bearer {}", token_a.secret)))
            .unwrap();
        let p_b = controller
            .access
            .authenticate_agent_readonly(Some(&format!("Bearer {}", token_b.secret)))
            .unwrap();

        let make_req = |key: &str| AgentTaskSubmitRequest {
            target_worker: None,
            title: format!("Task {key}"),
            goal: "Verify selective scope revocation".into(),
            root: "work".into(),
            cwd: "repo".into(),
            acceptance_criteria: vec!["ok".into()],
            out_of_scope: vec!["none".into()],
            scope_paths: vec![],
            context_refs: vec![],
            instructions: None,
            require_plan_review: true,
            workspace_mode: Some(WorkspaceMode::Inplace),
            space: None,
            parent_task_id: None,
            depends_on: vec![],
            timeout_sec: None,
            max_revisions: None,
            idempotency_key: key.into(),
        };
        let (_, view_a) = controller
            .agent_tasks
            .submit_task(&p_a, make_req("tok-a"), "127.0.0.1")
            .unwrap();
        let (_, view_b) = controller
            .agent_tasks
            .submit_task(&p_b, make_req("tok-b"), "127.0.0.1")
            .unwrap();
        assert_eq!(view_a.status, AgentTaskStatus::AwaitingApproval);
        assert_eq!(view_b.status, AgentTaskStatus::AwaitingApproval);

        // Revoke ONLY `agent_tasks` scope on token A while keeping read+write enabled.
        controller
            .update_agent_token(
                &token_a.token.id,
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
            )
            .await
            .unwrap();

        let after_a = controller
            .agent_tasks
            .get_task_detail(&view_a.task_id)
            .unwrap();
        let after_b = controller
            .agent_tasks
            .get_task_detail(&view_b.task_id)
            .unwrap();
        assert_eq!(after_a.status, AgentTaskStatus::Cancelled);
        assert!(
            after_a
                .terminal_reason
                .as_deref()
                .unwrap_or("")
                .contains("agent_tasks")
        );
        assert_eq!(after_b.status, AgentTaskStatus::AwaitingApproval);

        controller.shutdown().await;
        drop(controller);
        let _ = std::fs::remove_dir_all(&profile.home);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn token_revocation_failure_reconciles_on_retry_restart_and_reenable() {
        use std::os::windows::fs::OpenOptionsExt;

        use crate::core::agent_tasks::{AgentTaskStatus, model::MuseResultOutcome};
        use crate::core::agent_tokens::{
            AgentTaskInboxMode, AgentTokenDraft, AgentTokenScopes, AgentTokenUpdate,
        };
        use serde_json::json;

        let mut profile = profile();
        profile.onboarding_qa = true;
        let work_dir = profile.home.join("files/work");
        std::fs::create_dir_all(&work_dir).unwrap();

        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), work_dir.clone())].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..Default::default()
            })
            .await
            .unwrap();
        controller.agent_tasks.set_enabled(true);
        controller
            .agent_tasks
            .set_inbox_mode(AgentTaskInboxMode::StrictApproval);

        let full_scopes = AgentTokenScopes {
            search: true,
            read: true,
            write: true,
            exec: false,
            agent_tasks: true,
        };
        let tok_revoke = controller
            .create_agent_token(AgentTokenDraft {
                note: "RevokeTarget".into(),
                scopes: full_scopes,
                ..Default::default()
            })
            .await
            .unwrap();
        let tok_scope = controller
            .create_agent_token(AgentTokenDraft {
                note: "ScopeTarget".into(),
                scopes: full_scopes,
                ..Default::default()
            })
            .await
            .unwrap();
        let tok_keep = controller
            .create_agent_token(AgentTokenDraft {
                note: "Unaffected".into(),
                scopes: full_scopes,
                ..Default::default()
            })
            .await
            .unwrap();

        let make_handoff = |ctrl: &ServiceController, token_id: &str, title: &str| {
            let req = serde_json::from_value(json!({
                "worker_kind": "test",
                "worker_id": "local",
                "target_token_id": token_id,
                "title": title,
                "summary": "payload"
            }))
            .unwrap();
            ctrl.agent_tasks.handoff_to_muse(req).unwrap()["task_id"]
                .as_str()
                .unwrap()
                .to_owned()
        };

        let rev_await = make_handoff(&controller, &tok_revoke.token.id, "revoke awaiting");
        let rev_done = make_handoff(&controller, &tok_revoke.token.id, "revoke done");
        let scope_await = make_handoff(&controller, &tok_scope.token.id, "scope awaiting");
        let keep_await = make_handoff(&controller, &tok_keep.token.id, "keep awaiting");
        for id in [&rev_await, &rev_done, &scope_await, &keep_await] {
            controller
                .agent_tasks
                .decide_approval(id, true, "desktop", None)
                .unwrap();
        }
        controller
            .agent_tasks
            .submit_muse_result(
                &tok_revoke.token.id,
                &rev_done,
                MuseResultOutcome::Completed,
                "finished before revoke",
            )
            .unwrap();

        // 1) Revoke while meta.json is locked -> token removed, error surfaced; retry after unlock clears it.
        let rev_meta = profile
            .home
            .join("agent-tasks")
            .join("tasks")
            .join(&rev_await)
            .join("meta.json");
        let rev_lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&rev_meta)
            .unwrap();
        assert!(
            controller
                .revoke_agent_token(&tok_revoke.token.id)
                .await
                .is_err()
        );
        assert!(
            controller
                .access
                .principal_by_id(&tok_revoke.token.id)
                .is_none()
        );
        drop(rev_lock);

        controller
            .revoke_agent_token(&tok_revoke.token.id)
            .await
            .unwrap();
        assert_eq!(
            controller
                .agent_tasks
                .get_task_detail(&rev_await)
                .unwrap()
                .status,
            AgentTaskStatus::Cancelled
        );
        // Historical MuseAcked result and unrelated token's active handoff remain untouched.
        assert_eq!(
            controller
                .agent_tasks
                .get_task_detail(&rev_done)
                .unwrap()
                .status,
            AgentTaskStatus::MuseAcked
        );
        assert_eq!(
            controller
                .agent_tasks
                .get_task_detail(&keep_await)
                .unwrap()
                .status,
            AgentTaskStatus::AwaitingMuseAck
        );

        // 2) Revoke agent_tasks scope while locked -> re-enabling while still locked is blocked;
        //    once unlocked, re-enabling reconciles and cancels the stale task before granting scope again.
        let scope_meta = profile
            .home
            .join("agent-tasks")
            .join("tasks")
            .join(&scope_await)
            .join("meta.json");
        let scope_lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&scope_meta)
            .unwrap();
        let mut no_tasks = full_scopes;
        no_tasks.agent_tasks = false;
        assert!(
            controller
                .update_agent_token(
                    &tok_scope.token.id,
                    AgentTokenUpdate {
                        note: "ScopeTarget".into(),
                        enabled: true,
                        scopes: no_tasks,
                        roots: None,
                        agent_task_inbox_mode: Default::default(),
                        ..Default::default()
                    },
                )
                .await
                .is_err()
        );
        // While file is still locked, attempting to re-enable must fail rather than resurrecting the stale task.
        assert!(
            controller
                .update_agent_token(
                    &tok_scope.token.id,
                    AgentTokenUpdate {
                        note: "ScopeTarget".into(),
                        enabled: true,
                        scopes: full_scopes,
                        roots: None,
                        agent_task_inbox_mode: Default::default(),
                        ..Default::default()
                    },
                )
                .await
                .is_err()
        );
        drop(scope_lock);

        // Restarting ServiceController automatically reconciles leftover active tasks of disabled-scope tokens.
        controller.shutdown().await;
        drop(controller);
        let restarted = ServiceController::open_inner(profile.clone(), Some(0));
        restarted.agent_tasks.set_enabled(true);
        assert_eq!(
            restarted
                .agent_tasks
                .get_task_detail(&scope_await)
                .unwrap()
                .status,
            AgentTaskStatus::Cancelled
        );
        assert_eq!(
            restarted
                .agent_tasks
                .get_task_detail(&keep_await)
                .unwrap()
                .status,
            AgentTaskStatus::AwaitingMuseAck
        );
        let (_, awaiting, recent) = restarted.agent_tasks.remote_approval_views();
        assert_eq!(awaiting.len(), 1);
        assert_eq!(awaiting[0].task_id, keep_await);
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].task_id, rev_done);

        restarted.shutdown().await;
        drop(restarted);
        let _ = std::fs::remove_dir_all(&profile.home);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn locked_restart_blocks_reenable_rotation_compensates_old_task_and_keeps_peer_unblocked()
    {
        use std::os::windows::fs::OpenOptionsExt;

        use crate::core::agent_tasks::AgentTaskStatus;
        use crate::core::agent_tokens::{
            AgentTaskInboxMode, AgentTokenDraft, AgentTokenScopes, AgentTokenUpdate,
        };
        use serde_json::json;

        let mut profile = profile();
        profile.onboarding_qa = true;
        let work_dir = profile.home.join("files/work");
        std::fs::create_dir_all(&work_dir).unwrap();

        let controller = ServiceController::open_inner(profile.clone(), Some(0));
        controller
            .save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), work_dir.clone())].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..Default::default()
            })
            .await
            .unwrap();
        controller.agent_tasks.set_enabled(true);
        controller
            .agent_tasks
            .set_inbox_mode(AgentTaskInboxMode::StrictApproval);

        let full_scopes = AgentTokenScopes {
            search: true,
            read: true,
            write: true,
            exec: false,
            agent_tasks: true,
        };
        let tok_a = controller
            .create_agent_token(AgentTokenDraft {
                note: "TokenA".into(),
                scopes: full_scopes,
                ..Default::default()
            })
            .await
            .unwrap();
        let tok_b = controller
            .create_agent_token(AgentTokenDraft {
                note: "TokenB".into(),
                scopes: full_scopes,
                ..Default::default()
            })
            .await
            .unwrap();
        let tok_rot = controller
            .create_agent_token(AgentTokenDraft {
                note: "TokenRot".into(),
                scopes: full_scopes,
                ..Default::default()
            })
            .await
            .unwrap();

        let make_handoff = |ctrl: &ServiceController, token_id: &str, title: &str| {
            let req = serde_json::from_value(json!({
                "worker_kind": "test",
                "worker_id": "local",
                "target_token_id": token_id,
                "title": title,
                "summary": "payload"
            }))
            .unwrap();
            let id = ctrl.agent_tasks.handoff_to_muse(req).unwrap()["task_id"]
                .as_str()
                .unwrap()
                .to_owned();
            ctrl.agent_tasks
                .decide_approval(&id, true, "desktop", None)
                .unwrap();
            id
        };

        let task_a = make_handoff(&controller, &tok_a.token.id, "A locked across restart");
        let task_rot_old = make_handoff(&controller, &tok_rot.token.id, "Rot old task");

        // 1) Disable token A while task_a/meta.json is locked, keep lock held across restart!
        let meta_a = profile
            .home
            .join("agent-tasks")
            .join("tasks")
            .join(&task_a)
            .join("meta.json");
        let lock_a = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&meta_a)
            .unwrap();
        assert!(
            controller
                .update_agent_token(
                    &tok_a.token.id,
                    AgentTokenUpdate {
                        note: "TokenA".into(),
                        enabled: false,
                        scopes: full_scopes,
                        roots: None,
                        agent_task_inbox_mode: Default::default(),
                        ..Default::default()
                    },
                )
                .await
                .is_err()
        );

        // 2) Rotate tok_rot while task_rot_old/meta.json is locked; create a brand-new task with the rotated token.
        let meta_rot_old = profile
            .home
            .join("agent-tasks")
            .join("tasks")
            .join(&task_rot_old)
            .join("meta.json");
        let lock_rot = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&meta_rot_old)
            .unwrap();
        let rotated = controller
            .rotate_agent_token(&tok_rot.token.id)
            .await
            .unwrap();
        assert_eq!(rotated.token.id, tok_rot.token.id);
        let task_rot_new = make_handoff(&controller, &tok_rot.token.id, "Rot new task");

        // 3) Restart while lock_a is STILL held -> task_a is omitted from initial load_all(),
        //    yet pending-revocations.json MUST still block re-enabling token A!
        //    Meanwhile, updating peer token B's note MUST NOT be blocked.
        controller.shutdown().await;
        drop(controller);

        let restarted_locked = ServiceController::open_inner(profile.clone(), Some(0));
        restarted_locked.agent_tasks.set_enabled(true);
        assert!(
            restarted_locked
                .update_agent_token(
                    &tok_a.token.id,
                    AgentTokenUpdate {
                        note: "TokenA".into(),
                        enabled: true,
                        scopes: full_scopes,
                        roots: None,
                        agent_task_inbox_mode: Default::default(),
                        ..Default::default()
                    },
                )
                .await
                .is_err(),
            "re-enabling token A while task_a is still locked across restart must be rejected"
        );
        restarted_locked
            .update_agent_token(
                &tok_b.token.id,
                AgentTokenUpdate {
                    note: "TokenB-Renamed".into(),
                    enabled: true,
                    scopes: full_scopes,
                    roots: None,
                    agent_task_inbox_mode: Default::default(),
                    ..Default::default()
                },
            )
            .await
            .expect("peer token B note update must not be blocked by token A's locked task");

        // 4) Release lock_a and lock_rot, then re-enable token A directly (without needing another restart first).
        //    Token A's leftover task_a must be reloaded & cancelled before re-enabling succeeds!
        drop(lock_a);
        drop(lock_rot);
        restarted_locked
            .update_agent_token(
                &tok_a.token.id,
                AgentTokenUpdate {
                    note: "TokenA".into(),
                    enabled: true,
                    scopes: full_scopes,
                    roots: None,
                    agent_task_inbox_mode: Default::default(),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(
            restarted_locked
                .agent_tasks
                .get_task_detail(&task_a)
                .unwrap()
                .status,
            AgentTaskStatus::Cancelled
        );

        // 5) Final restart: task_a stays Cancelled (never resurrects), task_rot_old is precisely cancelled
        //    via pending-revocations.json, while task_rot_new created after rotation stays AwaitingMuseAck!
        restarted_locked.shutdown().await;
        drop(restarted_locked);

        let final_ctrl = ServiceController::open_inner(profile.clone(), Some(0));
        final_ctrl.agent_tasks.set_enabled(true);
        assert_eq!(
            final_ctrl
                .agent_tasks
                .get_task_detail(&task_a)
                .unwrap()
                .status,
            AgentTaskStatus::Cancelled
        );
        assert_eq!(
            final_ctrl
                .agent_tasks
                .get_task_detail(&task_rot_old)
                .unwrap()
                .status,
            AgentTaskStatus::Cancelled
        );
        assert_eq!(
            final_ctrl
                .agent_tasks
                .get_task_detail(&task_rot_new)
                .unwrap()
                .status,
            AgentTaskStatus::AwaitingMuseAck
        );

        final_ctrl.shutdown().await;
        drop(final_ctrl);
        let _ = std::fs::remove_dir_all(&profile.home);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn startup_unloaded_tasks_and_unreadable_revocation_ledger_never_lose_cancellations() {
        use std::os::windows::fs::OpenOptionsExt;

        use crate::core::agent_tasks::AgentTaskStatus;
        use crate::core::agent_tokens::{
            AgentTaskInboxMode, AgentTokenDraft, AgentTokenScopes, AgentTokenUpdate,
        };
        use serde_json::json;

        let full_scopes = AgentTokenScopes {
            search: true,
            read: true,
            write: true,
            exec: false,
            agent_tasks: true,
        };

        let make_handoff = |ctrl: &ServiceController, token_id: &str, title: &str| {
            let req = serde_json::from_value(json!({
                "worker_kind": "test",
                "worker_id": "local",
                "target_token_id": token_id,
                "title": title,
                "summary": "payload"
            }))
            .unwrap();
            let id = ctrl.agent_tasks.handoff_to_muse(req).unwrap()["task_id"]
                .as_str()
                .unwrap()
                .to_owned();
            ctrl.agent_tasks
                .decide_approval(&id, true, "desktop", None)
                .unwrap();
            id
        };

        // --- Part 1 (P1-1): Task X is locked during startup (omitted by load_all) BEFORE any token change ---
        for unlock_before_change in [true, false] {
            let mut profile = profile();
            profile.onboarding_qa = true;
            let work_dir = profile.home.join("files/work");
            std::fs::create_dir_all(&work_dir).unwrap();

            let ctrl = ServiceController::open_inner(profile.clone(), Some(0));
            ctrl.save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), work_dir.clone())].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..Default::default()
            })
            .await
            .unwrap();
            ctrl.agent_tasks.set_enabled(true);
            ctrl.agent_tasks
                .set_inbox_mode(AgentTaskInboxMode::StrictApproval);

            let tok = ctrl
                .create_agent_token(AgentTokenDraft {
                    note: "UnloadedTarget".into(),
                    scopes: full_scopes,
                    ..Default::default()
                })
                .await
                .unwrap();
            let task_x = make_handoff(&ctrl, &tok.token.id, "X unloaded at startup");
            let task_y = make_handoff(&ctrl, &tok.token.id, "Y loaded normally");
            ctrl.shutdown().await;
            drop(ctrl);

            let meta_x = profile
                .home
                .join("agent-tasks")
                .join("tasks")
                .join(&task_x)
                .join("meta.json");
            let mut lock_x = Some(
                std::fs::OpenOptions::new()
                    .read(true)
                    .share_mode(0)
                    .open(&meta_x)
                    .unwrap(),
            );

            // Restart while X is exclusively locked -> X is not in initial memory state.
            let restarted = ServiceController::open_inner(profile.clone(), Some(0));
            restarted.agent_tasks.set_enabled(true);
            assert!(restarted.agent_tasks.get_task_detail(&task_x).is_none());
            assert!(restarted.agent_tasks.get_task_detail(&task_y).is_some());

            if unlock_before_change {
                lock_x.take();
                // Even though X was missed at startup, disabling the token must discover and cancel both X and Y.
                restarted
                    .update_agent_token(
                        &tok.token.id,
                        AgentTokenUpdate {
                            note: "UnloadedTarget".into(),
                            enabled: false,
                            scopes: full_scopes,
                            roots: None,
                            agent_task_inbox_mode: Default::default(),
                            ..Default::default()
                        },
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    restarted
                        .agent_tasks
                        .get_task_detail(&task_x)
                        .unwrap()
                        .status,
                    AgentTaskStatus::Cancelled
                );
                assert_eq!(
                    restarted
                        .agent_tasks
                        .get_task_detail(&task_y)
                        .unwrap()
                        .status,
                    AgentTaskStatus::Cancelled
                );
            } else {
                // Keep X locked across disable & re-enable attempt: Y cancels, disable errors, re-enable is blocked!
                assert!(
                    restarted
                        .update_agent_token(
                            &tok.token.id,
                            AgentTokenUpdate {
                                note: "UnloadedTarget".into(),
                                enabled: false,
                                scopes: full_scopes,
                                roots: None,
                                agent_task_inbox_mode: Default::default(),
                                ..Default::default()
                            },
                        )
                        .await
                        .is_err()
                );
                assert_eq!(
                    restarted
                        .agent_tasks
                        .get_task_detail(&task_y)
                        .unwrap()
                        .status,
                    AgentTaskStatus::Cancelled
                );
                assert!(
                    restarted
                        .update_agent_token(
                            &tok.token.id,
                            AgentTokenUpdate {
                                note: "UnloadedTarget".into(),
                                enabled: true,
                                scopes: full_scopes,
                                roots: None,
                                agent_task_inbox_mode: Default::default(),
                                ..Default::default()
                            },
                        )
                        .await
                        .is_err()
                );
                // Unlock X, then re-enabling reconciles and cancels X before restoring eligibility.
                lock_x.take();
                restarted
                    .update_agent_token(
                        &tok.token.id,
                        AgentTokenUpdate {
                            note: "UnloadedTarget".into(),
                            enabled: true,
                            scopes: full_scopes,
                            roots: None,
                            agent_task_inbox_mode: Default::default(),
                            ..Default::default()
                        },
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    restarted
                        .agent_tasks
                        .get_task_detail(&task_x)
                        .unwrap()
                        .status,
                    AgentTaskStatus::Cancelled
                );
            }

            restarted.shutdown().await;
            drop(restarted);
            let _ = std::fs::remove_dir_all(&profile.home);
        }

        // --- Part 2 (P1-2): Unreadable pending-revocations.json at startup must NOT be overwritten by another token ---
        {
            let mut profile = profile();
            profile.onboarding_qa = true;
            let work_dir = profile.home.join("files/work");
            std::fs::create_dir_all(&work_dir).unwrap();

            let ctrl = ServiceController::open_inner(profile.clone(), Some(0));
            ctrl.save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), work_dir.clone())].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..Default::default()
            })
            .await
            .unwrap();
            ctrl.agent_tasks.set_enabled(true);
            ctrl.agent_tasks
                .set_inbox_mode(AgentTaskInboxMode::StrictApproval);

            let tok_a = ctrl
                .create_agent_token(AgentTokenDraft {
                    note: "TokenA".into(),
                    scopes: full_scopes,
                    ..Default::default()
                })
                .await
                .unwrap();
            let tok_b = ctrl
                .create_agent_token(AgentTokenDraft {
                    note: "TokenB".into(),
                    scopes: full_scopes,
                    ..Default::default()
                })
                .await
                .unwrap();

            let task_x = make_handoff(&ctrl, &tok_a.token.id, "A rotated old");
            let task_y = make_handoff(&ctrl, &tok_b.token.id, "B disabled old");

            // Rotate A while task_x is locked -> pending-revocations.json records task_x.
            let meta_x = profile
                .home
                .join("agent-tasks")
                .join("tasks")
                .join(&task_x)
                .join("meta.json");
            let lock_x = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&meta_x)
                .unwrap();
            ctrl.rotate_agent_token(&tok_a.token.id).await.unwrap();
            let task_a_new = make_handoff(&ctrl, &tok_a.token.id, "A rotated new");
            drop(lock_x);
            ctrl.shutdown().await;
            drop(ctrl);

            // Restart while pending-revocations.json is exclusively locked, then unlock it immediately after startup.
            let ledger_path = profile
                .home
                .join("agent-tasks")
                .join("pending-revocations.json");
            let lock_ledger = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&ledger_path)
                .unwrap();
            let restarted = ServiceController::open_inner(profile.clone(), Some(0));
            restarted.agent_tasks.set_enabled(true);
            drop(lock_ledger);

            // Now lock task_y and disable token B -> recording Y must merge with disk X rather than overwriting X!
            let meta_y = profile
                .home
                .join("agent-tasks")
                .join("tasks")
                .join(&task_y)
                .join("meta.json");
            let lock_y = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&meta_y)
                .unwrap();
            assert!(
                restarted
                    .update_agent_token(
                        &tok_b.token.id,
                        AgentTokenUpdate {
                            note: "TokenB".into(),
                            enabled: false,
                            scopes: full_scopes,
                            roots: None,
                            agent_task_inbox_mode: Default::default(),
                            ..Default::default()
                        },
                    )
                    .await
                    .is_err()
            );
            drop(lock_y);

            // Restart cleanly: BOTH task_x (from A's rotation) and task_y (from B's disable) must cancel,
            // while task_a_new created after rotation stays AwaitingMuseAck!
            restarted.shutdown().await;
            drop(restarted);

            let final_ctrl = ServiceController::open_inner(profile.clone(), Some(0));
            final_ctrl.agent_tasks.set_enabled(true);
            assert_eq!(
                final_ctrl
                    .agent_tasks
                    .get_task_detail(&task_x)
                    .unwrap()
                    .status,
                AgentTaskStatus::Cancelled
            );
            assert_eq!(
                final_ctrl
                    .agent_tasks
                    .get_task_detail(&task_y)
                    .unwrap()
                    .status,
                AgentTaskStatus::Cancelled
            );
            assert_eq!(
                final_ctrl
                    .agent_tasks
                    .get_task_detail(&task_a_new)
                    .unwrap()
                    .status,
                AgentTaskStatus::AwaitingMuseAck
            );

            // Also verify corrupted ledger fails closed when re-enabling disabled token B.
            std::fs::write(&ledger_path, b"{not valid json").unwrap();
            final_ctrl.shutdown().await;
            drop(final_ctrl);

            let corrupt_ctrl = ServiceController::open_inner(profile.clone(), Some(0));
            corrupt_ctrl.agent_tasks.set_enabled(true);
            assert!(
                corrupt_ctrl
                    .update_agent_token(
                        &tok_b.token.id,
                        AgentTokenUpdate {
                            note: "TokenB".into(),
                            enabled: true,
                            scopes: full_scopes,
                            roots: None,
                            agent_task_inbox_mode: Default::default(),
                            ..Default::default()
                        },
                    )
                    .await
                    .is_err(),
                "corrupted pending-revocations.json must block re-enabling a disabled token"
            );

            corrupt_ctrl.shutdown().await;
            drop(corrupt_ctrl);
            let _ = std::fs::remove_dir_all(&profile.home);
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn rotation_double_lock_survives_restart_and_runtime_ledger_corruption_blocks_reenable() {
        use std::os::windows::fs::OpenOptionsExt;

        use crate::core::agent_tasks::AgentTaskStatus;
        use crate::core::agent_tokens::{
            AgentTaskInboxMode, AgentTokenDraft, AgentTokenScopes, AgentTokenUpdate,
        };
        use serde_json::json;

        let full_scopes = AgentTokenScopes {
            search: true,
            read: true,
            write: true,
            exec: false,
            agent_tasks: true,
        };

        let make_handoff = |ctrl: &ServiceController, token_id: &str, title: &str| {
            let req = serde_json::from_value(json!({
                "worker_kind": "test",
                "worker_id": "local",
                "target_token_id": token_id,
                "title": title,
                "summary": "payload"
            }))
            .unwrap();
            let id = ctrl.agent_tasks.handoff_to_muse(req).unwrap()["task_id"]
                .as_str()
                .unwrap()
                .to_owned();
            ctrl.agent_tasks
                .decide_approval(&id, true, "desktop", None)
                .unwrap();
            id
        };

        // --- Part 1: Simultaneous lock on task_y meta.json + pending-revocations.json during rotation ---
        // Verify BOTH normal shutdown+restart AND crash (no shutdown) + restart,
        // and BOTH lock-at-startup and lock-after-load timings.
        for (lock_at_startup, clean_shutdown) in
            [(true, true), (true, false), (false, true), (false, false)]
        {
            let mut profile = profile();
            profile.onboarding_qa = true;
            let work_dir = profile.home.join("files/work");
            std::fs::create_dir_all(&work_dir).unwrap();

            let ctrl = ServiceController::open_inner(profile.clone(), Some(0));
            ctrl.save_file_access(AccessPolicy {
                mode: ScopeMode::Folders,
                roots: [("work".into(), work_dir.clone())].into(),
                search: GrantScope::Folders,
                read: GrantScope::Folders,
                write: GrantScope::Folders,
                ..Default::default()
            })
            .await
            .unwrap();
            ctrl.agent_tasks.set_enabled(true);
            ctrl.agent_tasks
                .set_inbox_mode(AgentTaskInboxMode::StrictApproval);

            let tok_a = ctrl
                .create_agent_token(AgentTokenDraft {
                    note: "TokenA".into(),
                    scopes: full_scopes,
                    ..Default::default()
                })
                .await
                .unwrap();
            let tok_b = ctrl
                .create_agent_token(AgentTokenDraft {
                    note: "TokenB".into(),
                    scopes: full_scopes,
                    ..Default::default()
                })
                .await
                .unwrap();

            let task_x = make_handoff(&ctrl, &tok_a.token.id, "A old X");
            let task_y = make_handoff(&ctrl, &tok_b.token.id, "B old Y");

            // Seed pending-revocations.json with (task_x, tok_a).
            let meta_x = profile
                .home
                .join("agent-tasks")
                .join("tasks")
                .join(&task_x)
                .join("meta.json");
            let lock_x = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&meta_x)
                .unwrap();
            ctrl.rotate_agent_token(&tok_a.token.id).await.unwrap();
            drop(lock_x);
            ctrl.shutdown().await;
            drop(ctrl);

            let ledger_path = profile
                .home
                .join("agent-tasks")
                .join("pending-revocations.json");
            let ledger_before = std::fs::read(&ledger_path).unwrap();

            let meta_y = profile
                .home
                .join("agent-tasks")
                .join("tasks")
                .join(&task_y)
                .join("meta.json");

            let (ctrl2, lock_ledger) = if lock_at_startup {
                let lock_l = std::fs::OpenOptions::new()
                    .read(true)
                    .share_mode(0)
                    .open(&ledger_path)
                    .unwrap();
                let c = ServiceController::open_inner(profile.clone(), Some(0));
                c.agent_tasks.set_enabled(true);
                (c, lock_l)
            } else {
                // Keep meta_x locked across startup so X stays in ledger, then release meta_x and lock ledger.
                let lock_x2 = std::fs::OpenOptions::new()
                    .read(true)
                    .share_mode(0)
                    .open(&meta_x)
                    .unwrap();
                let c = ServiceController::open_inner(profile.clone(), Some(0));
                c.agent_tasks.set_enabled(true);
                drop(lock_x2);
                let lock_l = std::fs::OpenOptions::new()
                    .read(true)
                    .share_mode(0)
                    .open(&ledger_path)
                    .unwrap();
                (c, lock_l)
            };

            let lock_y = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&meta_y)
                .unwrap();
            ctrl2.rotate_agent_token(&tok_b.token.id).await.unwrap();
            let task_b_new = make_handoff(&ctrl2, &tok_b.token.id, "B new after rotation");
            drop(lock_y);
            drop(lock_ledger);

            // Ledger file on disk was never overwritten while locked.
            assert_eq!(std::fs::read(&ledger_path).unwrap(), ledger_before);

            // Restart directly without calling reconcile manually.
            if clean_shutdown {
                ctrl2.shutdown().await;
            }
            drop(ctrl2);

            let restarted = ServiceController::open_inner(profile.clone(), Some(0));
            restarted.agent_tasks.set_enabled(true);
            assert_eq!(
                restarted
                    .agent_tasks
                    .get_task_detail(&task_x)
                    .unwrap()
                    .status,
                AgentTaskStatus::Cancelled
            );
            assert_eq!(
                restarted
                    .agent_tasks
                    .get_task_detail(&task_y)
                    .unwrap()
                    .status,
                AgentTaskStatus::Cancelled
            );
            assert_eq!(
                restarted
                    .agent_tasks
                    .get_task_detail(&task_b_new)
                    .unwrap()
                    .status,
                AgentTaskStatus::AwaitingMuseAck
            );
            assert_eq!(restarted.agent_tasks.reconcile_revoked_tokens().unwrap(), 0);
            let y_revoke_events = restarted
                .agent_tasks
                .get_task_detail(&task_y)
                .unwrap()
                .events
                .into_iter()
                .filter(|e| e.kind == "revoked_by_token")
                .count();
            assert_eq!(y_revoke_events, 1);

            restarted.shutdown().await;
            drop(restarted);
            let _ = std::fs::remove_dir_all(&profile.home);
        }

        // --- Part 2: Runtime corruption of pending-revocations.json after clean startup ---
        // Test all 4 revocation modes, both with pending memory entry and without.
        let modes: [(&str, bool, AgentTokenScopes); 4] = [
            ("disable", false, full_scopes),
            (
                "close_agent_tasks",
                true,
                AgentTokenScopes {
                    agent_tasks: false,
                    ..full_scopes
                },
            ),
            (
                "revoke_read",
                true,
                AgentTokenScopes {
                    read: false,
                    ..full_scopes
                },
            ),
            (
                "revoke_write",
                true,
                AgentTokenScopes {
                    write: false,
                    ..full_scopes
                },
            ),
        ];

        for with_pending_entry in [true, false] {
            for (label, next_enabled, next_scopes) in modes {
                let mut profile = profile();
                profile.onboarding_qa = true;
                let work_dir = profile.home.join("files/work");
                std::fs::create_dir_all(&work_dir).unwrap();

                let ctrl = ServiceController::open_inner(profile.clone(), Some(0));
                ctrl.save_file_access(AccessPolicy {
                    mode: ScopeMode::Folders,
                    roots: [("work".into(), work_dir.clone())].into(),
                    search: GrantScope::Folders,
                    read: GrantScope::Folders,
                    write: GrantScope::Folders,
                    ..Default::default()
                })
                .await
                .unwrap();
                ctrl.agent_tasks.set_enabled(true);
                ctrl.agent_tasks
                    .set_inbox_mode(AgentTaskInboxMode::StrictApproval);

                let tok = ctrl
                    .create_agent_token(AgentTokenDraft {
                        note: format!("CorruptRuntime-{label}"),
                        scopes: full_scopes,
                        ..Default::default()
                    })
                    .await
                    .unwrap();
                let task_id = make_handoff(&ctrl, &tok.token.id, "Runtime corrupt test");
                let meta_path = profile
                    .home
                    .join("agent-tasks")
                    .join("tasks")
                    .join(&task_id)
                    .join("meta.json");

                if with_pending_entry {
                    let lock = std::fs::OpenOptions::new()
                        .read(true)
                        .share_mode(0)
                        .open(&meta_path)
                        .unwrap();
                    assert!(
                        ctrl.update_agent_token(
                            &tok.token.id,
                            AgentTokenUpdate {
                                note: format!("CorruptRuntime-{label}"),
                                enabled: next_enabled,
                                scopes: next_scopes,
                                roots: None,
                                agent_task_inbox_mode: Default::default(),
                                ..Default::default()
                            },
                        )
                        .await
                        .is_err()
                    );
                    drop(lock);
                } else {
                    ctrl.update_agent_token(
                        &tok.token.id,
                        AgentTokenUpdate {
                            note: format!("CorruptRuntime-{label}"),
                            enabled: next_enabled,
                            scopes: next_scopes,
                            roots: None,
                            agent_task_inbox_mode: Default::default(),
                            ..Default::default()
                        },
                    )
                    .await
                    .unwrap();
                }

                // Corrupt pending-revocations.json IN THE SAME RUNNING PROCESS after clean startup.
                let ledger_path = profile
                    .home
                    .join("agent-tasks")
                    .join("pending-revocations.json");
                let corrupt_bytes = b"{corrupt-runtime-ledger";
                std::fs::write(&ledger_path, corrupt_bytes).unwrap();

                // Attempting to re-enable MUST fail closed and leave the corrupted file untouched.
                assert!(
                    ctrl.update_agent_token(
                        &tok.token.id,
                        AgentTokenUpdate {
                            note: format!("CorruptRuntime-{label}"),
                            enabled: true,
                            scopes: full_scopes,
                            roots: None,
                            agent_task_inbox_mode: Default::default(),
                            ..Default::default()
                        },
                    )
                    .await
                    .is_err(),
                    "runtime ledger corruption must block re-enabling ({label}, with_pending={with_pending_entry})"
                );
                assert_eq!(std::fs::read(&ledger_path).unwrap(), corrupt_bytes);

                // Repairing the ledger allows re-enable to succeed cleanly.
                std::fs::write(&ledger_path, br#"{"version":1,"entries":[]}"#).unwrap();
                ctrl.update_agent_token(
                    &tok.token.id,
                    AgentTokenUpdate {
                        note: format!("CorruptRuntime-{label}"),
                        enabled: true,
                        scopes: full_scopes,
                        roots: None,
                        agent_task_inbox_mode: Default::default(),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
                assert_eq!(
                    ctrl.agent_tasks.get_task_detail(&task_id).unwrap().status,
                    AgentTaskStatus::Cancelled
                );

                ctrl.shutdown().await;
                drop(ctrl);
                let _ = std::fs::remove_dir_all(&profile.home);
            }
        }
    }

    #[tokio::test]
    async fn emergency_token_disable_stops_active_managed_cli_and_agy_soft_deny_fails_claimed_task()
    {
        use crate::core::agent_tasks::{
            AgentTaskStatus, AgentTaskSubmitRequest, WorkerIdentity, WorkspaceMode,
        };
        use crate::core::agent_tokens::{
            AgentTaskInboxMode, AgentTokenDraft, AgentTokenScopes, AgentTokenUpdate,
        };

        let mut profile = profile();
        profile.onboarding_qa = true;
        let work_dir = profile.home.join("files/work");
        std::fs::create_dir_all(&work_dir).unwrap();

        let ctrl = ServiceController::open_inner(profile.clone(), Some(0));
        ctrl.save_file_access(AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [("work".into(), work_dir.clone())].into(),
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..Default::default()
        })
        .await
        .unwrap();
        ctrl.agent_tasks.set_enabled(true);
        ctrl.agent_tasks
            .set_inbox_mode(AgentTaskInboxMode::NotifyDirect);

        let full_scopes = AgentTokenScopes {
            search: true,
            read: true,
            write: true,
            exec: false,
            agent_tasks: true,
        };
        let tok = ctrl
            .create_agent_token(AgentTokenDraft {
                note: "EmergencyCliTest".into(),
                scopes: full_scopes,
                ..Default::default()
            })
            .await
            .unwrap();
        let auth_header = format!("Bearer {}", tok.secret);
        let principal = ctrl
            .access
            .authenticate_agent(Some(&auth_header))
            .expect("valid token");

        // --- Part 1: Emergency disabling the token terminates active managed CLI process tree ---
        let slow_script = {
            #[cfg(windows)]
            {
                let p = profile.home.join("slow-agy.cmd");
                std::fs::write(&p, "@echo off\r\nping -n 15 127.0.0.1 >nul\r\n").unwrap();
                p
            }
            #[cfg(not(windows))]
            {
                use std::os::unix::fs::PermissionsExt;
                let p = profile.home.join("slow-agy.sh");
                std::fs::write(&p, "#!/bin/sh\nsleep 15\n").unwrap();
                let mut perms = std::fs::metadata(&p).unwrap().permissions();
                perms.set_mode(0o755);
                std::fs::set_permissions(&p, perms).unwrap();
                p
            }
        };
        let mut custom = std::collections::BTreeMap::new();
        custom.insert(
            LocalCliTool::Antigravity,
            slow_script.to_string_lossy().into_owned(),
        );
        ctrl.cli_runner.set_custom_paths(custom);

        let created = ctrl
            .agent_tasks
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "Emergency kill test".into(),
                    goal: "Verify token disable kills active CLI".into(),
                    root: "work".into(),
                    cwd: String::new(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["Do not touch unrelated files".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::Inplace),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(120),
                    max_revisions: Some(1),
                    idempotency_key: "idem-emergency-cli-1".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let task_id = created.1.task_id;
        ctrl.cli_runner
            .start_run_with_timeout(
                task_id.clone(),
                LocalCliTool::Antigravity,
                work_dir.clone(),
                "claim".into(),
                CliPermissionMode::WorkspaceAuto,
                Duration::from_secs(120),
            )
            .expect("should launch slow agy");
        assert_eq!(ctrl.cli_runner.active_count(), 1);

        // Emergency disable the token -> task becomes Cancelled -> reconcile stops active CLI run!
        ctrl.update_agent_token(
            &tok.token.id,
            AgentTokenUpdate {
                note: "EmergencyCliTest".into(),
                enabled: false,
                scopes: full_scopes,
                roots: None,
                agent_task_inbox_mode: Default::default(),
                agent_task_role: Default::default(),
                require_task_approval: false,
            },
        )
        .await
        .unwrap();
        assert_eq!(
            ctrl.agent_tasks.get_task_detail(&task_id).unwrap().status,
            AgentTaskStatus::Cancelled
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while ctrl.cli_runner.active_count() > 0 && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(
            ctrl.cli_runner.active_count(),
            0,
            "disabling token must terminate active managed CLI process tree"
        );

        // --- Part 2: Claimed task where agy exits 0 with soft-deny stderr must be marked failed ---
        ctrl.update_agent_token(
            &tok.token.id,
            AgentTokenUpdate {
                note: "EmergencyCliTest".into(),
                enabled: true,
                scopes: full_scopes,
                roots: None,
                agent_task_inbox_mode: Default::default(),
                agent_task_role: Default::default(),
                require_task_approval: false,
            },
        )
        .await
        .unwrap();
        let principal2 = ctrl
            .access
            .authenticate_agent(Some(&auth_header))
            .expect("re-enabled token");

        let soft_deny_script = {
            #[cfg(windows)]
            {
                let p = profile.home.join("soft-deny-agy.cmd");
                std::fs::write(
                    &p,
                    "@echo off\r\necho jetski: no output produced - a tool required the \"command\" permission that headless mode cannot prompt for, so it was auto-denied. 1>&2\r\nexit /b 0\r\n",
                )
                .unwrap();
                p
            }
            #[cfg(not(windows))]
            {
                use std::os::unix::fs::PermissionsExt;
                let p = profile.home.join("soft-deny-agy.sh");
                std::fs::write(
                    &p,
                    "#!/bin/sh\necho 'jetski: no output produced - a tool required the \"command\" permission that headless mode cannot prompt for, so it was auto-denied.' >&2\nexit 0\n",
                )
                .unwrap();
                let mut perms = std::fs::metadata(&p).unwrap().permissions();
                perms.set_mode(0o755);
                std::fs::set_permissions(&p, perms).unwrap();
                p
            }
        };
        let mut custom2 = std::collections::BTreeMap::new();
        custom2.insert(
            LocalCliTool::Antigravity,
            soft_deny_script.to_string_lossy().into_owned(),
        );
        ctrl.cli_runner.set_custom_paths(custom2);

        let created2 = ctrl
            .agent_tasks
            .submit_task(
                &principal2,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "Soft deny detection test".into(),
                    goal: "Verify claimed soft-deny exit 0 is marked failed".into(),
                    root: "work".into(),
                    cwd: String::new(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["Do not touch unrelated files".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::Inplace),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(120),
                    max_revisions: Some(1),
                    idempotency_key: "idem-soft-deny-1".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let task_id2 = created2.1.task_id;
        let tasks_for_claim = ctrl.agent_tasks.clone();
        let claim_task_id2 = task_id2.clone();
        ctrl.cli_runner
            .set_before_spawn_hook_for_test(Arc::new(move || {
                let run_id = tasks_for_claim.executions(&claim_task_id2)[0]
                    .run_id
                    .clone();
                tasks_for_claim
                    .claim_with_run(
                        &claim_task_id2,
                        WorkerIdentity {
                            worker_kind: "antigravity".into(),
                            worker_id: "agy-test-1".into(),
                            worker_name: Some("Antigravity".into()),
                            worker_session_id: None,
                            external_ref: None,
                            identity_verified: false,
                            identity_source: "self_reported".into(),
                        },
                        None,
                        Some(&run_id),
                    )
                    .unwrap();
            }));
        ctrl.cli_runner
            .set_verifying_timeout_for_test(Duration::from_millis(200));
        let res2 = ctrl
            .cli_runner
            .reserve_manual(&task_id2, LocalCliTool::Antigravity, 0)
            .unwrap();
        ctrl.cli_runner
            .start_selected(
                Default::default(),
                Arc::downgrade(&ctrl.agent_tasks),
                res2,
                || Ok(()),
                work_dir.clone(),
                "continue".into(),
                CliPermissionMode::WorkspaceAuto,
                Duration::from_secs(60),
            )
            .expect("should launch soft-deny script");

        let deadline2 = std::time::Instant::now() + Duration::from_secs(5);
        while ctrl.cli_runner.active_count() > 0 && std::time::Instant::now() < deadline2 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let snap = ctrl.cli_runner.snapshot(
            true,
            Some(LocalCliTool::Antigravity),
            CliPermissionMode::WorkspaceAuto,
        );
        let run = snap
            .runs
            .iter()
            .find(|r| r.task_id == task_id2)
            .expect("soft-deny run view");
        assert_eq!(run.state, "failed");
        assert_eq!(run.exit_code, Some(0));
        assert!(
            run.error
                .as_deref()
                .unwrap_or("")
                .contains("permissions.allow"),
            "expected soft-deny command remediation, got: {:?}",
            run.error
        );

        ctrl.shutdown().await;
        drop(ctrl);
        let _ = std::fs::remove_dir_all(&profile.home);
    }

    async fn p2_controller() -> (
        Arc<ServiceController>,
        crate::core::agent_tokens::AgentPrincipal,
    ) {
        use crate::core::agent_tokens::{AgentTaskInboxMode, AgentTokenDraft, AgentTokenScopes};
        use LocalCliTool::*;
        let mut profile = profile();
        profile.onboarding_qa = true;
        let root = profile.home.join("files/work");
        std::fs::create_dir_all(&root).unwrap();
        let ctrl = ServiceController::open_inner(profile.clone(), Some(0));
        ctrl.save_file_access(AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [("work".into(), root)].into(),
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..Default::default()
        })
        .await
        .unwrap();
        ctrl.agent_tasks.set_enabled(true);
        ctrl.agent_tasks
            .set_inbox_mode(AgentTaskInboxMode::NotifyDirect);
        ctrl.agent_tasks.set_mcp_status(true, Some(18796), None);
        let token = ctrl
            .create_agent_token(AgentTokenDraft {
                note: "Dispatch test".into(),
                scopes: AgentTokenScopes {
                    search: true,
                    read: true,
                    write: true,
                    exec: false,
                    agent_tasks: true,
                },
                ..Default::default()
            })
            .await
            .unwrap();
        let principal = ctrl
            .access
            .authenticate_agent(Some(&format!("Bearer {}", token.secret)))
            .unwrap();
        let script = profile.home.join(if cfg!(windows) {
            "runner.cmd"
        } else {
            "runner.sh"
        });
        #[cfg(windows)]
        std::fs::write(&script, "@echo off\r\nping -n 25 127.0.0.1 >nul\r\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(&script, "#!/bin/sh\nsleep 25\n").unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let paths = [Claude, Codex, Antigravity]
            .map(|tool| (tool, script.display().to_string()))
            .into();
        ctrl.cli_runner.set_custom_paths(paths);
        ctrl.update_desktop(|next| {
            next.agent_tasks_enabled = true;
            next.agent_task_auto_run_tool = None;
            next.agent_task_auto_run_enabled = false;
            Ok(true)
        })
        .unwrap();
        (ctrl, principal)
    }

    fn p2_queue(
        ctrl: &ServiceController,
        p: &crate::core::agent_tokens::AgentPrincipal,
        target: Option<LocalCliTool>,
        managed: bool,
    ) -> String {
        let request = serde_json::from_value(serde_json::json!({
            "title":"Queue test","goal":"Inspect files","root":"work",
            "target_worker":target,"acceptance_criteria":["ok"],"out_of_scope":["no network"],
            "workspace_mode":if managed {"managed_worktree"} else {"inplace"},
            "require_plan_review":false,"idempotency_key":token::generate()
        }))
        .unwrap();
        ctrl.agent_tasks
            .submit_task(p, request, "127.0.0.1")
            .unwrap()
            .1
            .task_id
    }

    async fn p2_wait(ctrl: &ServiceController, ready: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            assert!(ctrl.cli_runner.active_and_reserved_count() <= MAX_CONCURRENT_AUTO_RUNS);
            if ready() {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "dispatch timeout: {:?}",
                ctrl.cli_runner.active_task_ids()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn p2_finish(ctrl: &ServiceController) {
        ctrl.exiting.store(true, Ordering::Release);
        ctrl.cli_runner.stop_all();
        p2_wait(ctrl, || ctrl.cli_runner.active_and_reserved_count() == 0).await;
        let _ = std::fs::remove_dir_all(&ctrl.profile.home);
    }

    #[tokio::test]
    async fn handoff_stale_candidate_and_comment_never_launch_an_extra_cli() {
        use LocalCliTool::*;
        let (ctrl, p) = p2_controller().await;
        let id = p2_queue(&ctrl, &p, None, false);
        let stale = ctrl
            .agent_tasks
            .list_queued_auto_dispatch_candidates()
            .pop()
            .unwrap();
        ctrl.agent_tasks
            .claim_task(
                &id,
                crate::core::agent_tasks::WorkerIdentity {
                    worker_kind: "cursor".into(),
                    worker_id: "external".into(),
                    worker_name: None,
                    worker_session_id: None,
                    external_ref: None,
                    identity_verified: false,
                    identity_source: "self_reported".into(),
                },
                None,
            )
            .unwrap();
        let released = ctrl
            .agent_tasks
            .release_claim(&id, "external", "handoff", None)
            .unwrap();
        ctrl.set_agent_task_allowed_auto_tools(vec![Codex, Claude])
            .unwrap();
        ctrl.set_agent_task_cli_settings(true, Some(Claude), CliPermissionMode::WorkspaceAuto)
            .await
            .unwrap();
        let slot = ctrl
            .cli_runner
            .reserve_auto_dispatch(
                &id,
                Claude,
                stale.routing_generation,
                stale.last_change_seq,
                MAX_CONCURRENT_AUTO_RUNS,
            )
            .unwrap();
        assert!(
            ctrl.launch_auto_cli_for_candidate(&stale, Claude, slot)
                .is_err()
        );
        assert!(ctrl.agent_tasks.executions(&id).is_empty());

        ctrl.override_agent_task_worker(&id, Some(TargetWorker::Codex), released.last_change_seq)
            .unwrap();
        p2_wait(&ctrl, || !ctrl.agent_tasks.executions(&id).is_empty()).await;
        assert!(ctrl.stop_agent_task_cli_run(&id));
        p2_wait(&ctrl, || ctrl.cli_runner.active_and_reserved_count() == 0).await;
        assert!(ctrl.agent_tasks.is_task_still_queued(&id));
        let updated = ctrl.post_agent_task_message(&id, "more context").unwrap();
        ctrl.schedule_auto_cli_dispatch();
        assert_eq!(ctrl.agent_tasks.executions(&id).len(), 1);
        assert_eq!(ctrl.agent_tasks.executions(&id)[0].tool, Codex);
        ctrl.override_agent_task_worker(&id, None, updated.last_change_seq)
            .unwrap();
        p2_wait(&ctrl, || ctrl.agent_tasks.executions(&id).len() == 2).await;
        assert_eq!(ctrl.agent_tasks.executions(&id)[1].tool, Claude);
        for tool in [Codex, Antigravity] {
            let prompt = ServiceController::build_cli_pickup_prompt_parts(
                tool, &id, "test", "work", true, false,
            );
            assert!(prompt.contains("previous_attempt") && prompt.contains("existing git changes"));
        }
        p2_finish(&ctrl).await;
    }

    #[tokio::test]
    async fn p2_cooldown_skips_head_and_wakes_without_new_events() {
        use LocalCliTool::*;
        let (ctrl, p) = p2_controller().await;
        // FIFO queue order: put the cooled Antigravity task at the head [0], followed by Claude and Codex.
        let agy = p2_queue(&ctrl, &p, Some(Antigravity), false);
        let claude = p2_queue(&ctrl, &p, Some(Claude), false);
        let codex = p2_queue(&ctrl, &p, Some(Codex), false);
        assert_eq!(
            ctrl.agent_tasks.list_queued_auto_dispatch_candidates()[0].task_id,
            agy
        );
        ctrl.set_agent_task_allowed_auto_tools(vec![Claude, Codex, Antigravity])
            .unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        ctrl.cli_runner.set_test_cooldown(Antigravity, until);
        ctrl.set_agent_task_cli_settings(true, None, CliPermissionMode::WorkspaceAuto)
            .await
            .unwrap();
        p2_wait(&ctrl, || ctrl.cli_runner.active_count() == 2).await;
        let active = ctrl.cli_runner.active_task_ids();
        assert!(active.contains(&claude) && active.contains(&codex));
        assert!(ctrl.agent_tasks.executions(&agy).is_empty());
        assert!(ctrl.stop_agent_task_cli_run(&claude));
        assert!(ctrl.stop_agent_task_cli_run(&codex));
        p2_wait(&ctrl, || ctrl.cli_runner.active_and_reserved_count() == 0).await;
        assert!(Instant::now() < until);
        assert_eq!(
            ctrl.cooldown_wake.lock().unwrap().as_ref().unwrap().0,
            until
        );
        p2_wait(&ctrl, || !ctrl.agent_tasks.executions(&agy).is_empty()).await;
        assert!(Instant::now() >= until);
        assert_eq!(ctrl.agent_tasks.executions(&agy)[0].tool, Antigravity);
        assert_eq!(ctrl.cli_runner.active_task_ids(), [agy]);
        p2_finish(&ctrl).await;
    }

    #[tokio::test]
    async fn v075_space_target_respects_global_dispatch_allow_list() {
        use crate::core::cli_runner::TargetWorker;
        let (ctrl, p) = p2_controller().await;
        let policy = |target| {
            Some(SpacePolicy {
                default_worker: Some(target),
                ..Default::default()
            })
        };
        ctrl.set_task_space_policy("default", policy(TargetWorker::Claude))
            .unwrap();
        let blocked = p2_queue(&ctrl, &p, None, false);
        ctrl.set_task_space_policy("default", policy(TargetWorker::Codex))
            .unwrap();
        let allowed = p2_queue(&ctrl, &p, None, false);
        ctrl.set_task_space_policy("default", None).unwrap();
        let fallback = p2_queue(&ctrl, &p, None, false);
        ctrl.set_agent_task_allowed_auto_tools(vec![LocalCliTool::Codex])
            .unwrap();
        ctrl.schedule_auto_cli_dispatch();
        assert_eq!(ctrl.cli_runner.active_and_reserved_count(), 0);
        ctrl.set_agent_task_cli_settings(
            true,
            Some(LocalCliTool::Codex),
            CliPermissionMode::WorkspaceAuto,
        )
        .await
        .unwrap();
        p2_wait(&ctrl, || {
            !ctrl.agent_tasks.executions(&allowed).is_empty()
                && !ctrl.agent_tasks.executions(&fallback).is_empty()
        })
        .await;
        for id in [&allowed, &fallback] {
            assert_eq!(ctrl.agent_tasks.executions(id)[0].tool, LocalCliTool::Codex);
        }
        assert!(ctrl.agent_tasks.is_task_still_queued(&blocked));
        assert!(ctrl.agent_tasks.executions(&blocked).is_empty());
        assert_eq!(
            ctrl.agent_tasks
                .get_task_detail(&blocked)
                .unwrap()
                .effective_target_worker,
            Some(TargetWorker::Claude)
        );
        p2_finish(&ctrl).await;
    }

    #[tokio::test]
    async fn v075_real_zero_exit_verifies_delivery_timeout_and_cancel() {
        use crate::core::agent_tasks::{ResultSubmitInput, WorkerIdentity};
        let (ctrl, p) = p2_controller().await;
        let runner = &ctrl.cli_runner;
        let tool = LocalCliTool::Codex;
        let cwd = ctrl.profile.home.join("files/work");
        let script = ctrl.profile.home.join(if cfg!(windows) {
            "deliver.cmd"
        } else {
            "deliver.sh"
        });
        #[cfg(windows)]
        std::fs::write(&script, "@echo off\r\nexit /b 0\r\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        runner.set_custom_paths([(tool, script.display().to_string())].into());
        for (scenario, expected) in [
            ("deliver", "completed"),
            ("early", "completed"),
            ("timeout", "exited"),
            ("cancel", "stopped"),
        ] {
            let id = p2_queue(&ctrl, &p, None, false);
            let tasks = ctrl.agent_tasks.clone();
            let claim_id = id.clone();
            let result = || ResultSubmitInput {
                summary: "done".into(),
                ..Default::default()
            };
            runner.set_verifying_timeout_for_test(if scenario == "timeout" {
                Duration::from_millis(250)
            } else {
                Duration::from_secs(3)
            });
            runner.set_before_spawn_hook_for_test(Arc::new(move || {
                let run_id = tasks.executions(&claim_id)[0].run_id.clone();
                let worker = WorkerIdentity {
                    worker_kind: "codex".into(),
                    worker_id: "delivery".into(),
                    worker_name: None,
                    worker_session_id: None,
                    external_ref: None,
                    identity_verified: false,
                    identity_source: "self_reported".into(),
                };
                tasks
                    .claim_with_run(&claim_id, worker, None, Some(&run_id))
                    .unwrap();
                if scenario == "early" {
                    tasks
                        .submit_result(&claim_id, "delivery", result())
                        .unwrap();
                }
            }));
            let reservation = runner.reserve_manual(&id, tool, 0).unwrap();
            runner
                .start_selected(
                    Default::default(),
                    Arc::downgrade(&ctrl.agent_tasks),
                    reservation,
                    || Ok(()),
                    cwd.clone(),
                    "deliver".into(),
                    CliPermissionMode::WorkspaceAuto,
                    Duration::from_secs(10),
                )
                .unwrap();
            let view = || {
                runner
                    .snapshot(false, None, CliPermissionMode::WorkspaceAuto)
                    .runs
                    .into_iter()
                    .find(|v| v.task_id == id)
                    .unwrap()
            };
            let desktop = || ctrl.desktop_task(ctrl.agent_tasks.get_task_detail(&id).unwrap());
            if scenario != "early" {
                p2_wait(&ctrl, || view().state == "verifying").await;
                assert_eq!(runner.active_count(), 1);
                assert!(!desktop().cli_interrupted);
                if scenario == "deliver" {
                    ctrl.agent_tasks
                        .submit_result(&id, "delivery", result())
                        .unwrap();
                }
                if scenario == "cancel" {
                    assert!(ctrl.stop_agent_task_cli_run(&id));
                }
            }
            p2_wait(&ctrl, || runner.active_and_reserved_count() == 0).await;
            let finished = view();
            assert_eq!(finished.state, expected, "{scenario}: {finished:?}");
            assert_eq!(finished.exit_code, Some(0));
            let task = desktop();
            assert!(task.cli_executions[0].claimed);
            assert_eq!(task.cli_executions[0].outcome, expected);
            assert_eq!(
                task.cli_interrupted,
                matches!(expected, "exited" | "stopped")
            );
        }
        p2_finish(&ctrl).await;
    }

    #[tokio::test]
    async fn v075_zero_exit_verifying_cancel_requeue_and_soft_deny_race() {
        use crate::core::agent_tasks::{ResultSubmitInput, WorkerIdentity};
        let (ctrl, p) = p2_controller().await;
        let runner = &ctrl.cli_runner;
        let tool = LocalCliTool::Codex;
        let cwd = ctrl.profile.home.join("files/work");
        let script = ctrl.profile.home.join(if cfg!(windows) {
            "soft-deny-race.cmd"
        } else {
            "soft-deny-race.sh"
        });
        #[cfg(windows)]
        std::fs::write(
            &script,
            "@echo off\r\necho permission denied\r\nexit /b 0\r\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(&script, "#!/bin/sh\necho permission denied\nexit 0\n").unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        runner.set_custom_paths([(tool, script.display().to_string())].into());
        runner.set_verifying_timeout_for_test(Duration::from_secs(3));
        for (scenario, expected) in [
            ("task_cancelled", "exited"),
            ("task_requeued", "exited"),
            ("deliver_beats_soft_deny", "completed"),
        ] {
            let id = p2_queue(&ctrl, &p, None, false);
            let tasks = ctrl.agent_tasks.clone();
            let claim_id = id.clone();
            runner.set_before_spawn_hook_for_test(Arc::new(move || {
                let run_id = tasks.executions(&claim_id)[0].run_id.clone();
                let worker = WorkerIdentity {
                    worker_kind: "codex".into(),
                    worker_id: "race-worker".into(),
                    worker_name: None,
                    worker_session_id: None,
                    external_ref: None,
                    identity_verified: false,
                    identity_source: "self_reported".into(),
                };
                tasks
                    .claim_with_run(&claim_id, worker, None, Some(&run_id))
                    .unwrap();
            }));
            let reservation = runner.reserve_manual(&id, tool, 0).unwrap();
            runner
                .start_selected(
                    Default::default(),
                    Arc::downgrade(&ctrl.agent_tasks),
                    reservation,
                    || Ok(()),
                    cwd.clone(),
                    "race".into(),
                    CliPermissionMode::WorkspaceAuto,
                    Duration::from_secs(10),
                )
                .unwrap();
            let view = || {
                runner
                    .snapshot(false, None, CliPermissionMode::WorkspaceAuto)
                    .runs
                    .into_iter()
                    .find(|v| v.task_id == id)
                    .unwrap()
            };
            p2_wait(&ctrl, || view().state == "verifying").await;
            match scenario {
                "task_cancelled" => {
                    ctrl.agent_tasks
                        .cancel_task(None, "desktop:local", &id, Some("stop"))
                        .unwrap();
                }
                "task_requeued" => {
                    ctrl.agent_tasks
                        .reply_task(
                            None,
                            "desktop:local",
                            &id,
                            serde_json::from_value(serde_json::json!({
                                "action": "requeue",
                                "message": "requeue"
                            }))
                            .unwrap(),
                        )
                        .unwrap();
                }
                _ => {
                    ctrl.agent_tasks
                        .submit_result(
                            &id,
                            "race-worker",
                            ResultSubmitInput {
                                summary: "delivered in verifying".into(),
                                ..Default::default()
                            },
                        )
                        .unwrap();
                }
            }
            p2_wait(&ctrl, || runner.active_and_reserved_count() == 0).await;
            let finished = view();
            assert_eq!(finished.state, expected, "{scenario}: {finished:?}");
            assert_eq!(ctrl.agent_tasks.executions(&id)[0].outcome, expected);
        }
        p2_finish(&ctrl).await;
    }

    #[tokio::test]
    async fn p3_agy_stderr_soft_deny_and_run_scoped_handshake() {
        use crate::core::agent_tasks::{PlanSubmitInput, ResultSubmitInput, WorkerIdentity};
        let (ctrl, p) = p2_controller().await;
        let runner = &ctrl.cli_runner;
        let tool = LocalCliTool::Antigravity;
        let cwd = ctrl.profile.home.join("files/work");
        let script = ctrl.profile.home.join(if cfg!(windows) {
            "agy-soft-deny.cmd"
        } else {
            "agy-soft-deny.sh"
        });
        #[cfg(windows)]
        std::fs::write(
            &script,
            "@echo off\r\necho headless mode cannot prompt for mcp(muselink/submit_result) so it was auto-denied 1>&2\r\nexit /b 0\r\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(
                &script,
                "#!/bin/sh\necho \"headless mode cannot prompt for mcp(muselink/submit_result) so it was auto-denied\" >&2\nexit 0\n",
            )
            .unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        runner.set_custom_paths([(tool, script.display().to_string())].into());
        runner.set_verifying_timeout_for_test(Duration::from_millis(300));
        let worker_for = |id: &str| WorkerIdentity {
            worker_kind: "antigravity".into(),
            worker_id: id.into(),
            worker_name: None,
            worker_session_id: None,
            external_ref: None,
            identity_verified: false,
            identity_source: "self_reported".into(),
        };

        // 1. Unsubmitted Antigravity stderr soft-deny MUST fail on timeout with slot freed.
        let id_fail = p2_queue(&ctrl, &p, None, false);
        let tasks = ctrl.agent_tasks.clone();
        let claim_fail = id_fail.clone();
        runner.set_before_spawn_hook_for_test(Arc::new(move || {
            let run_id = tasks.executions(&claim_fail)[0].run_id.clone();
            tasks
                .claim_with_run(&claim_fail, worker_for("agy-fail"), None, Some(&run_id))
                .unwrap();
        }));
        let res = runner.reserve_manual(&id_fail, tool, 0).unwrap();
        runner
            .start_selected(
                Default::default(),
                Arc::downgrade(&ctrl.agent_tasks),
                res,
                || Ok(()),
                cwd.clone(),
                "agy-fail".into(),
                CliPermissionMode::WorkspaceAuto,
                Duration::from_secs(10),
            )
            .unwrap();
        p2_wait(&ctrl, || runner.active_and_reserved_count() == 0).await;
        let failed_view = runner
            .snapshot(false, None, CliPermissionMode::WorkspaceAuto)
            .runs
            .into_iter()
            .find(|v| v.task_id == id_fail)
            .unwrap();
        assert_eq!(failed_view.state, "failed", "{failed_view:?}");
        assert!(failed_view.error.is_some());

        // 2. Plan submitted & approved immediately back to Running BEFORE verifying reads -> still completed!
        let id_plan = p2_queue(&ctrl, &p, None, true);
        let tasks = ctrl.agent_tasks.clone();
        let claim_plan = id_plan.clone();
        runner.set_before_spawn_hook_for_test(Arc::new(move || {
            let run_id = tasks.executions(&claim_plan)[0].run_id.clone();
            tasks
                .claim_with_run(&claim_plan, worker_for("agy-plan"), None, Some(&run_id))
                .unwrap();
            tasks
                .submit_plan(
                    &claim_plan,
                    "agy-plan",
                    PlanSubmitInput {
                        summary: "plan ok".into(),
                        files_to_touch: vec!["a.txt".into()],
                        risks: vec![],
                    },
                )
                .unwrap();
            tasks
                .reply_task(
                    None,
                    "desktop:local",
                    &claim_plan,
                    serde_json::from_value(serde_json::json!({
                        "action": "approve_plan",
                        "message": "go"
                    }))
                    .unwrap(),
                )
                .unwrap();
        }));
        let res = runner.reserve_manual(&id_plan, tool, 0).unwrap();
        runner
            .start_selected(
                Default::default(),
                Arc::downgrade(&ctrl.agent_tasks),
                res,
                || Ok(()),
                cwd.clone(),
                "agy-plan".into(),
                CliPermissionMode::WorkspaceAuto,
                Duration::from_secs(10),
            )
            .unwrap();
        p2_wait(&ctrl, || runner.active_and_reserved_count() == 0).await;
        let plan_view = runner
            .snapshot(false, None, CliPermissionMode::WorkspaceAuto)
            .runs
            .into_iter()
            .find(|v| v.task_id == id_plan)
            .unwrap();
        assert_eq!(plan_view.state, "completed", "{plan_view:?}");

        // 3. Cross-round credit theft prevention: run1 exits without submitting; run2 submits; run1 state MUST stay NotDelivered.
        let id_x = p2_queue(&ctrl, &p, None, false);
        let run1 = crate::core::cli_model::Execution::new(tool, Default::default(), &cwd, &[], &[]);
        let run1_id = run1.run_id.clone();
        ctrl.agent_tasks
            .record_execution(&id_x, run1, None)
            .unwrap();
        ctrl.agent_tasks
            .claim_with_run(&id_x, worker_for("w1"), None, Some(&run1_id))
            .unwrap();
        ctrl.agent_tasks
            .reply_task(
                None,
                "desktop:local",
                &id_x,
                serde_json::from_value(serde_json::json!({
                    "action": "requeue",
                    "message": "next worker"
                }))
                .unwrap(),
            )
            .unwrap();
        let run2 = crate::core::cli_model::Execution::new(tool, Default::default(), &cwd, &[], &[]);
        let run2_id = run2.run_id.clone();
        assert_eq!(
            ctrl.agent_tasks.get_task_detail(&id_x).unwrap().status,
            crate::core::agent_tasks::AgentTaskStatus::Queued,
            "task must be Queued right after requeue"
        );
        assert!(
            !ctrl
                .agent_tasks
                .is_task_still_queued_for_run(&id_x, &run1_id),
            "old run must never diagnose as unclaimed queued right after requeue while task is Queued"
        );
        ctrl.agent_tasks
            .record_execution(&id_x, run2, None)
            .unwrap();
        ctrl.agent_tasks
            .claim_with_run(&id_x, worker_for("w2"), None, Some(&run2_id))
            .unwrap();
        ctrl.agent_tasks
            .submit_result(
                &id_x,
                "w2",
                ResultSubmitInput {
                    summary: "done by w2".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            ctrl.agent_tasks.zero_exit_delivery_state(&id_x, &run1_id),
            crate::core::agent_tasks::runtime::ZeroExitDeliveryState::NotDelivered
        );
        assert!(
            !ctrl
                .agent_tasks
                .is_task_still_queued_for_run(&id_x, &run1_id),
            "old run must never diagnose as unclaimed queued after requeue"
        );
        assert_eq!(
            ctrl.agent_tasks.zero_exit_delivery_state(&id_x, &run2_id),
            crate::core::agent_tasks::runtime::ZeroExitDeliveryState::Delivered
        );

        // 4. P2-02: Real in-window delivery AFTER entering `verifying` with Antigravity stderr soft-deny -> completed.
        let id_win = p2_queue(&ctrl, &p, None, false);
        let tasks = ctrl.agent_tasks.clone();
        let claim_win = id_win.clone();
        runner.set_verifying_timeout_for_test(Duration::from_secs(3));
        runner.set_before_spawn_hook_for_test(Arc::new(move || {
            let run_id = tasks.executions(&claim_win)[0].run_id.clone();
            tasks
                .claim_with_run(&claim_win, worker_for("agy-win"), None, Some(&run_id))
                .unwrap();
        }));
        let res = runner.reserve_manual(&id_win, tool, 0).unwrap();
        runner
            .start_selected(
                Default::default(),
                Arc::downgrade(&ctrl.agent_tasks),
                res,
                || Ok(()),
                cwd.clone(),
                "agy-win".into(),
                CliPermissionMode::WorkspaceAuto,
                Duration::from_secs(10),
            )
            .unwrap();
        let win_view = || {
            runner
                .snapshot(false, None, CliPermissionMode::WorkspaceAuto)
                .runs
                .into_iter()
                .find(|v| v.task_id == id_win)
                .unwrap()
        };
        p2_wait(&ctrl, || win_view().state == "verifying").await;
        ctrl.agent_tasks
            .submit_result(
                &id_win,
                "agy-win",
                ResultSubmitInput {
                    summary: "delivered during verifying".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        p2_wait(&ctrl, || runner.active_and_reserved_count() == 0).await;
        let done_view = win_view();
        assert_eq!(done_view.state, "completed", "{done_view:?}");
        assert!(done_view.error.is_none(), "{done_view:?}");
        assert_eq!(ctrl.agent_tasks.executions(&id_win)[0].outcome, "completed");

        // 5. P1-06: Delivered run that is later cancelled or requeued resolves NotDelivered.
        ctrl.agent_tasks
            .cancel_task(None, "desktop:local", &id_x, Some("cancel after delivery"))
            .unwrap();
        assert_eq!(
            ctrl.agent_tasks.zero_exit_delivery_state(&id_x, &run2_id),
            crate::core::agent_tasks::runtime::ZeroExitDeliveryState::NotDelivered
        );
        p2_finish(&ctrl).await;
    }

    #[tokio::test]
    async fn p2_target_only_dispatch_never_falls_back() {
        use LocalCliTool::*;
        let (ctrl, p) = p2_controller().await;
        let generic = p2_queue(&ctrl, &p, None, false);
        let claude = p2_queue(&ctrl, &p, Some(Claude), false);
        let codex = p2_queue(&ctrl, &p, Some(Codex), false);
        ctrl.set_agent_task_allowed_auto_tools(vec![Codex, Codex])
            .unwrap();
        ctrl.set_agent_task_cli_settings(true, None, CliPermissionMode::WorkspaceAuto)
            .await
            .unwrap();
        assert_eq!(ctrl.desktop_state().agent_task_auto_run_tool, None);
        p2_wait(&ctrl, || !ctrl.agent_tasks.executions(&codex).is_empty()).await;
        assert_eq!(ctrl.agent_tasks.executions(&codex)[0].tool, Codex);
        assert_eq!(ctrl.cli_runner.active_task_ids(), [codex]);
        for id in [generic, claude] {
            assert!(ctrl.agent_tasks.is_task_still_queued(&id));
            assert!(ctrl.agent_tasks.executions(&id).is_empty());
        }
        p2_finish(&ctrl).await;
    }

    #[tokio::test]
    async fn p2_inflight_prepare_rechecks_route_cancel_revoke_and_settings() {
        use LocalCliTool::*;
        for action in [
            "override",
            "cancel",
            "revoke",
            "disable",
            "disallow",
            "automation",
        ] {
            let (ctrl, p) = p2_controller().await;
            let id = p2_queue(&ctrl, &p, Some(Codex), true);
            ctrl.set_agent_task_allowed_auto_tools(vec![Codex]).unwrap();
            let (entered, started) = std::sync::mpsc::channel();
            let (resume, paused) = std::sync::mpsc::channel();
            let paused = std::sync::Mutex::new(paused);
            assert!(
                ctrl.agent_tasks
                    .before_cli_prepare
                    .set(Box::new(move || {
                        entered.send(()).unwrap();
                        paused
                            .lock()
                            .unwrap()
                            .recv_timeout(Duration::from_secs(10))
                            .unwrap();
                    }))
                    .is_ok()
            );
            ctrl.update_desktop(|next| {
                next.agent_task_auto_run_enabled = true;
                Ok(true)
            })
            .unwrap();
            let dispatch = ctrl.clone();
            let thread = std::thread::spawn(move || dispatch.schedule_auto_cli_dispatch());
            started.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(ctrl.cli_runner.active_and_reserved_count(), 1);
            assert_eq!(ctrl.cli_runner.active_count(), 0);
            ctrl.schedule_auto_cli_dispatch();
            assert_eq!(ctrl.cli_runner.active_and_reserved_count(), 1);
            match action {
                "override" => {
                    let seq = ctrl
                        .agent_tasks
                        .get_task_detail(&id)
                        .unwrap()
                        .last_change_seq;
                    ctrl.override_agent_task_worker(&id, Some(TargetWorker::Claude), seq)
                        .unwrap();
                }
                "cancel" => {
                    ctrl.agent_tasks
                        .cancel_task(None, "desktop", &id, None)
                        .unwrap();
                }
                "revoke" => {
                    ctrl.revoke_agent_token(&p.token_id).await.unwrap();
                }
                "disable" => ctrl.agent_tasks.set_enabled(false),
                "disallow" => ctrl.set_agent_task_allowed_auto_tools(vec![]).unwrap(),
                _ => ctrl
                    .set_agent_task_cli_settings(false, None, CliPermissionMode::WorkspaceAuto)
                    .await
                    .unwrap(),
            }
            resume.send(()).unwrap();
            thread.join().unwrap();
            p2_wait(&ctrl, || ctrl.cli_runner.active_and_reserved_count() == 0).await;
            assert!(ctrl.agent_tasks.executions(&id).is_empty(), "{action}");
            assert!(
                ctrl.cli_runner
                    .snapshot(false, None, CliPermissionMode::WorkspaceAuto)
                    .runs
                    .is_empty(),
                "{action}"
            );
            p2_finish(&ctrl).await;
        }
    }

    #[tokio::test]
    async fn p2_manual_override_and_target_precedence_do_not_grant_auto_access() {
        use LocalCliTool::*;
        let (ctrl, p) = p2_controller().await;
        ctrl.set_agent_task_allowed_auto_tools(vec![Claude])
            .unwrap();
        ctrl.set_agent_task_cli_settings(false, Some(Claude), CliPermissionMode::WorkspaceAuto)
            .await
            .unwrap();
        let first = p2_queue(&ctrl, &p, Some(Codex), false);
        assert_eq!(
            ctrl.run_agent_task_with_cli(None, None, &first, None, None)
                .unwrap()
                .tool,
            Codex
        );
        let id = p2_queue(&ctrl, &p, Some(Claude), false);
        let original = ctrl.agent_tasks.get_task_detail(&id).unwrap();
        assert_eq!(
            ctrl.run_agent_task_with_cli(None, None, &id, Some(Codex), None)
                .unwrap()
                .tool,
            Codex
        );
        let task = ctrl.agent_tasks.get_task_detail(&id).unwrap();
        assert_eq!(task.spec_hash, original.spec_hash);
        assert_eq!(task.routing_override, Some(TargetWorker::Codex));
        assert_eq!(task.routing_generation, 1);
        assert!(
            ctrl.override_agent_task_worker(&id, None, task.last_change_seq)
                .is_err()
        );
        assert_eq!(
            ctrl.desktop_state().effective_allowed_auto_tools(),
            [Claude].into()
        );
        p2_finish(&ctrl).await;
    }

    #[tokio::test]
    async fn managed_cli_launches_directly_inside_prepared_worktree_cwd() {
        use crate::core::agent_tasks::{AgentTaskSubmitRequest, WorkspaceMode};
        use crate::core::agent_tokens::{AgentTaskInboxMode, AgentTokenDraft, AgentTokenScopes};

        let mut profile = profile();
        profile.onboarding_qa = true;
        let work_dir = profile.home.join("files/work");
        std::fs::create_dir_all(&work_dir).unwrap();

        // Initialize a real Git repo in work_dir so ManagedWorktree creates an isolated copy.
        let run_git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&work_dir)
                .args(args)
                .output()
                .expect("git must be installed");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run_git(&["init"]);
        run_git(&["config", "user.email", "test@muselink.local"]);
        run_git(&["config", "user.name", "MuseLink Test"]);
        std::fs::write(work_dir.join("README.md"), "# Demo\n").unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-m", "initial commit"]);

        let ctrl = ServiceController::open_inner(profile.clone(), Some(0));
        ctrl.save_file_access(AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [("work".into(), work_dir.clone())].into(),
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..Default::default()
        })
        .await
        .unwrap();
        ctrl.set_agent_tasks_enabled(true).await.unwrap();
        ctrl.agent_tasks
            .set_inbox_mode(AgentTaskInboxMode::NotifyDirect);

        let tok = ctrl
            .create_agent_token(AgentTokenDraft {
                note: "WorktreeCwdTest".into(),
                scopes: AgentTokenScopes {
                    search: true,
                    read: true,
                    write: true,
                    exec: false,
                    agent_tasks: true,
                },
                ..Default::default()
            })
            .await
            .unwrap();
        let auth_header = format!("Bearer {}", tok.secret);
        let principal = ctrl
            .access
            .authenticate_agent(Some(&auth_header))
            .expect("valid token");

        let recorded_cwd_file = profile.home.join("recorded-cli-cwd.txt");
        let mock_cli = {
            #[cfg(windows)]
            {
                let p = profile.home.join("record-cwd-claude.cmd");
                std::fs::write(
                    &p,
                    format!(
                        "@echo off\r\ncd > \"{}\"\r\nexit /b 0\r\n",
                        recorded_cwd_file.display()
                    ),
                )
                .unwrap();
                p
            }
            #[cfg(not(windows))]
            {
                use std::os::unix::fs::PermissionsExt;
                let p = profile.home.join("record-cwd-claude.sh");
                std::fs::write(
                    &p,
                    format!(
                        "#!/bin/sh\npwd > \"{}\"\nexit 0\n",
                        recorded_cwd_file.display()
                    ),
                )
                .unwrap();
                let mut perms = std::fs::metadata(&p).unwrap().permissions();
                perms.set_mode(0o755);
                std::fs::set_permissions(&p, perms).unwrap();
                p
            }
        };
        let mut custom = std::collections::BTreeMap::new();
        custom.insert(
            LocalCliTool::Claude,
            mock_cli.to_string_lossy().into_owned(),
        );
        ctrl.cli_runner.set_custom_paths(custom);

        let created = ctrl
            .agent_tasks
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "Launch inside worktree test".into(),
                    goal: "Ensure managed CLI spawns with cwd = isolated worktree".into(),
                    root: "work".into(),
                    cwd: String::new(),
                    acceptance_criteria: vec!["cwd is worktree".into()],
                    out_of_scope: vec!["do not write to primary repo".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::ManagedWorktree),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(120),
                    max_revisions: Some(1),
                    idempotency_key: "idem-worktree-cwd-1".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let task_id = created.1.task_id;

        ctrl.set_cli_models(
            [
                (LocalCliTool::Claude, "saved-name".into()),
                (LocalCliTool::Codex, "other-default".into()),
            ]
            .into(),
            [(LocalCliTool::Codex, "high".into())].into(),
        )
        .unwrap();
        ctrl.run_agent_task_with_cli(
            Some("test-model"),
            Some("medium"),
            &task_id,
            Some(LocalCliTool::Claude),
            None,
        )
        .expect("should launch mock claude inside worktree");

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while ctrl.cli_runner.active_count() > 0 && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(ctrl.cli_runner.active_count(), 0);

        let history = ctrl.agent_tasks.executions(&task_id);
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].requested.as_deref(), Some("test-model"));
        assert_eq!(history[0].requested_effort.as_deref(), Some("medium"));
        assert_eq!(history[0].source, "once");
        assert!(!history[0].claimed);
        assert_eq!(
            ctrl.profile.load_desktop().unwrap().agent_task_cli_models[&LocalCliTool::Claude],
            "saved-name"
        );
        assert_eq!(
            ctrl.profile.load_desktop().unwrap().agent_task_cli_efforts[&LocalCliTool::Codex],
            "high"
        );
        assert!(
            ctrl.set_cli_models(
                [
                    (LocalCliTool::Claude, "changed".into()),
                    (LocalCliTool::Codex, "--bad".into())
                ]
                .into(),
                Default::default(),
            )
            .is_err()
        );
        assert_eq!(
            ctrl.desktop_state().agent_task_cli_models[&LocalCliTool::Claude],
            "saved-name"
        );
        ctrl.set_cli_models(
            [(LocalCliTool::Claude, String::new())].into(),
            Default::default(),
        )
        .unwrap();
        let saved = ctrl.profile.load_desktop().unwrap().agent_task_cli_models;
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[&LocalCliTool::Codex], "other-default");
        ctrl.set_cli_models(
            [(LocalCliTool::Codex, String::new())].into(),
            [(LocalCliTool::Codex, String::new())].into(),
        )
        .unwrap();
        assert!(
            ctrl.profile
                .load_desktop()
                .unwrap()
                .agent_task_cli_models
                .is_empty()
        );
        assert!(
            ctrl.profile
                .load_desktop()
                .unwrap()
                .agent_task_cli_efforts
                .is_empty()
        );
        let recorded_raw = std::fs::read_to_string(&recorded_cwd_file)
            .expect("mock CLI should record its actual cwd");
        let recorded_path = std::fs::canonicalize(recorded_raw.trim()).unwrap();
        let source_canonical = std::fs::canonicalize(&work_dir).unwrap();
        let detail = ctrl.agent_tasks.get_task_detail(&task_id).unwrap();
        let expected_worktree = std::fs::canonicalize(&detail.effective_cwd).unwrap();

        assert_ne!(
            recorded_path, source_canonical,
            "managed CLI must NOT launch inside primary repository"
        );
        assert_eq!(
            recorded_path, expected_worktree,
            "managed CLI must launch directly inside the pre-prepared isolated worktree"
        );

        ctrl.shutdown().await;
        drop(ctrl);
        let _ = std::fs::remove_dir_all(&profile.home);
    }

    #[tokio::test]
    async fn save_file_access_logs_scope_changes_with_warn_for_full_disk() {
        let mut profile = profile();
        profile.onboarding_qa = true;
        let work_dir = profile.home.join("files/work");
        std::fs::create_dir_all(&work_dir).unwrap();

        let ctrl = ServiceController::open_inner(profile.clone(), Some(0));
        ctrl.save_file_access(AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [("work".into(), work_dir.clone())].into(),
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            ..Default::default()
        })
        .await
        .unwrap();

        ctrl.save_file_access_edit(
            AccessPolicy {
                mode: ScopeMode::Full,
                roots: [("work".into(), work_dir.clone())].into(),
                search: GrantScope::AllLocal,
                read: GrantScope::AllLocal,
                write: GrantScope::AllLocal,
                ..Default::default()
            },
            Some(FileAccessEdit {
                expected_mode: Some(ScopeMode::Folders),
                enable_all_operations: true,
            }),
        )
        .await
        .unwrap();

        let entries = ctrl.logs.recent(None, 50).entries;
        assert!(
            entries.iter().any(|e| {
                e.text.contains("\"level\":\"info\"")
                    && e.text.contains("mode=folders (prev=none), folders=1")
            }),
            "expected info runtime log for folder scope save"
        );
        assert!(
            entries.iter().any(|e| {
                e.text.contains("\"level\":\"warn\"")
                    && e.text.contains("mode=full (prev=folders), disks=all")
            }),
            "expected warn runtime log for full-disk escalation"
        );

        ctrl.shutdown().await;
        drop(ctrl);
        let _ = std::fs::remove_dir_all(&profile.home);
    }

    #[tokio::test]
    async fn p4_settings_toggle_and_legacy_target_only_never_expand_authorization() {
        use LocalCliTool::*;
        let (ctrl, p) = p2_controller().await;
        // Simulate legacy config: auto_run_enabled=true, auto_run_tool=Some(Claude),
        // agent_task_allowed_auto_tools=None.
        ctrl.update_desktop(|next| {
            next.agent_task_auto_run_enabled = true;
            next.agent_task_auto_run_tool = Some(Claude);
            next.agent_task_allowed_auto_tools = None;
            Ok(true)
        })
        .unwrap();

        // P1-03: switching to "targeted tasks only" (auto_run_tool=None) must materialize
        // legacy allow-list [Claude] and actually clear auto_run_tool to None.
        ctrl.set_agent_task_cli_settings(true, None, CliPermissionMode::WorkspaceAuto)
            .await
            .unwrap();
        let snap = ctrl.desktop_state();
        assert_eq!(snap.agent_task_auto_run_tool, None);
        assert_eq!(
            snap.agent_task_allowed_auto_tools,
            Some([Claude].into_iter().collect())
        );

        let generic = p2_queue(&ctrl, &p, None, false);
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(ctrl.agent_tasks.is_task_still_queued(&generic));

        // P0-02: clearing allow-list and turning off, then toggling on without re-checking
        // any tool must be rejected and never auto-grant any tool.
        ctrl.set_agent_task_cli_settings(false, None, CliPermissionMode::WorkspaceAuto)
            .await
            .unwrap();
        ctrl.set_agent_task_allowed_auto_tools(vec![]).unwrap();
        assert!(
            ctrl.set_agent_task_cli_settings(true, None, CliPermissionMode::WorkspaceAuto)
                .await
                .is_err()
        );
        let after = ctrl.desktop_state();
        assert!(!after.agent_task_auto_run_enabled);
        assert!(after.effective_allowed_auto_tools().is_empty());
        assert!(ctrl.agent_tasks.is_task_still_queued(&generic));
        p2_finish(&ctrl).await;
    }

    #[tokio::test]
    async fn p4_custom_cli_path_never_leaks_via_agent_runtime_logs() {
        let (ctrl, _p) = p2_controller().await;
        // Inject both a simulated legacy Service log with a non-prefix Unix path and a new save.
        ctrl.logs.runtime_event(
            RuntimeLogCategory::Service,
            "info",
            "Saved custom Codex CLI path: /mnt/tools/codex (codex 1.0)",
        );
        ctrl.logs.runtime_event(
            RuntimeLogCategory::Internal,
            "info",
            "Saved custom Claude Code CLI path: /srv/private/claude (claude 2.0)",
        );

        let audit = ctrl.api.audit();
        for token_id in ["tok_a", "tok_b"] {
            for kind in [
                crate::core::audit::AgentLogKind::Runtime,
                crate::core::audit::AgentLogKind::All,
            ] {
                let payload = crate::core::audit::query_agent_logs(
                    audit,
                    Some(&ctrl.logs),
                    token_id,
                    kind,
                    50,
                    false,
                );
                let serialized = payload.to_string();
                assert!(
                    !serialized.contains("/mnt/tools/codex")
                        && !serialized.contains("/srv/private/claude"),
                    "custom CLI paths must never leak via agent logs ({token_id}/{kind:?}): {serialized}"
                );
            }
        }
        p2_finish(&ctrl).await;
    }

    #[tokio::test]
    async fn p4_stale_manual_launch_rejected_and_override_errors_localized() {
        use LocalCliTool::*;
        let (ctrl, p) = p2_controller().await;
        crate::profile::set_current_language(Language::Chinese);
        let id = p2_queue(&ctrl, &p, Some(Claude), false);
        let before = ctrl.agent_tasks.get_task_detail(&id).unwrap();

        // P2-03: stale override error localized in zh-CN.
        let err_zh = ctrl
            .override_agent_task_worker(&id, Some(TargetWorker::Codex), before.last_change_seq + 99)
            .unwrap_err();
        assert!(
            err_zh.contains("刷新后重试"),
            "expected localized zh-CN conflict error, got: {err_zh}"
        );

        // P1-06: manual launch with stale expected_change_seq rejected without overriding worker.
        let launch_err = ctrl
            .run_agent_task_with_cli(
                None,
                None,
                &id,
                Some(Codex),
                Some(before.last_change_seq + 99),
            )
            .unwrap_err();
        assert!(launch_err.contains("刷新后重试"), "got: {launch_err}");
        let after = ctrl.agent_tasks.get_task_detail(&id).unwrap();
        assert_eq!(after.effective_target_worker, Some(TargetWorker::Claude));
        assert_eq!(after.routing_generation, 0);
        p2_finish(&ctrl).await;
    }

    #[tokio::test]
    async fn p4_capacity_full_arrival_wakes_after_reservation_drop() {
        use LocalCliTool::*;
        let (ctrl, p) = p2_controller().await;
        ctrl.set_agent_task_allowed_auto_tools(vec![Codex]).unwrap();
        ctrl.set_agent_task_cli_settings(true, None, CliPermissionMode::WorkspaceAuto)
            .await
            .unwrap();

        // Hold both auto-dispatch slots via reservations (simulating 2 concurrent prepares).
        let r1 = ctrl
            .cli_runner
            .reserve_auto_dispatch("hold_1", Codex, 0, 1, MAX_CONCURRENT_AUTO_RUNS)
            .unwrap();
        let r2 = ctrl
            .cli_runner
            .reserve_auto_dispatch("hold_2", Codex, 0, 1, MAX_CONCURRENT_AUTO_RUNS)
            .unwrap();

        // Queue a 3rd task while slots are full -> schedule marks pending_slot_wakeup.
        let late = p2_queue(&ctrl, &p, Some(Codex), false);
        ctrl.schedule_auto_cli_dispatch();
        assert!(ctrl.cli_runner.has_pending_slot_wakeup());
        assert!(ctrl.agent_tasks.executions(&late).is_empty());

        // Drop both reservations (simulating both prepares failing) -> must auto-wake and launch `late`.
        drop(r1);
        drop(r2);
        p2_wait(&ctrl, || !ctrl.agent_tasks.executions(&late).is_empty()).await;
        assert_eq!(ctrl.agent_tasks.executions(&late)[0].tool, Codex);
        p2_finish(&ctrl).await;
    }

    #[tokio::test]
    async fn issue71_external_mcp_target_never_auto_dispatched_and_restores_on_override_clear() {
        use LocalCliTool::*;
        let (ctrl, p) = p2_controller().await;
        ctrl.set_agent_task_allowed_auto_tools(vec![Claude, Codex])
            .unwrap();
        ctrl.set_agent_task_cli_settings(true, Some(Codex), CliPermissionMode::WorkspaceAuto)
            .await
            .unwrap();

        let req: crate::core::agent_tasks::AgentTaskSubmitRequest = serde_json::from_value(json!({
            "title": "Cursor only",
            "goal": "Stay queued for Cursor MCP client",
            "root": "work",
            "cwd": "",
            "acceptance_criteria": ["ok"],
            "out_of_scope": ["no network"],
            "require_plan_review": false,
            "workspace_mode": "inplace",
            "idempotency_key": "issue71-svc-cursor",
            "target_agent": "cursor"
        }))
        .unwrap();
        let (_, created) = ctrl.agent_tasks.submit_task(&p, req, "127.0.0.1").unwrap();
        let id = created.task_id;
        ctrl.schedule_auto_cli_dispatch();
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(ctrl.agent_tasks.is_task_still_queued(&id));
        assert!(ctrl.agent_tasks.executions(&id).is_empty());

        // Direct launch without explicit override must fail with guidance rather than falling back to Codex.
        let err = ctrl
            .run_agent_task_with_cli(None, None, &id, None, None)
            .unwrap_err();
        assert!(err.contains("Cursor"), "unexpected error: {err}");
        assert!(ctrl.agent_tasks.executions(&id).is_empty());

        // Disable auto-dispatch before testing manual override & restore round-trip.
        ctrl.set_agent_task_cli_settings(false, Some(Codex), CliPermissionMode::WorkspaceAuto)
            .await
            .unwrap();
        // Override to Codex and then clear override -> restores original Cursor assignment.
        let snap1 = ctrl.agent_tasks.get_task_detail(&id).unwrap();
        let overridden = ctrl
            .override_agent_task_worker(&id, Some(TargetWorker::Codex), snap1.last_change_seq)
            .unwrap();
        assert_eq!(
            overridden.effective_target_worker,
            Some(TargetWorker::Codex)
        );
        let restored = ctrl
            .override_agent_task_worker(&id, None, overridden.last_change_seq)
            .unwrap();
        assert_eq!(restored.effective_target_worker, Some(TargetWorker::Cursor));
        assert_eq!(restored.target_worker, Some(TargetWorker::Cursor));
        p2_finish(&ctrl).await;
    }

    #[test]
    fn p4_untracked_worktree_delete_error_is_localized_with_escape_guidance() {
        crate::profile::set_current_language(Language::Chinese);
        let err = crate::core::agent_tasks::TaskError::Conflict(
            "worktree_patch_unsupported:untracked".into(),
        );
        let localized = ServiceController::localize_task_delete_error(&err);
        assert!(
            localized.contains("未跟踪") && localized.contains("同时清理隔离代码副本"),
            "expected localized Chinese escape guidance, got: {localized}"
        );
        let transient = crate::core::agent_tasks::TaskError::Conflict(
            "worktree_patch_transient:git timed out".into(),
        );
        let localized_transient = ServiceController::localize_task_delete_error(&transient);
        assert!(
            localized_transient.contains("超时")
                && localized_transient.contains("同时清理隔离代码副本")
                && !localized_transient.contains("丢弃"),
            "transient patch error must not suggest discarding worktree: {localized_transient}"
        );
        let unmerged = crate::core::agent_tasks::TaskError::Conflict(
            "worktree_patch_unsupported:unmerged_index".into(),
        );
        let localized_unmerged = ServiceController::localize_task_delete_error(&unmerged);
        assert!(
            localized_unmerged.contains("冲突") && !localized_unmerged.contains("未跟踪"),
            "unmerged_index must map to conflict guidance, got: {localized_unmerged}"
        );
        let detached = crate::core::agent_tasks::TaskError::Conflict(
            "worktree_patch_unsupported:detached_or_switched_head".into(),
        );
        let localized_detached = ServiceController::localize_task_delete_error(&detached);
        assert!(
            localized_detached.contains("分离 HEAD")
                && localized_detached.contains("同时清理隔离代码副本"),
            "detached_or_switched_head must map to detached HEAD guidance, got: {localized_detached}"
        );
        let not_awaiting =
            crate::core::agent_tasks::TaskError::Conflict("task is not awaiting approval".into());
        let localized_not_awaiting = ServiceController::localize_task_delete_error(&not_awaiting);
        assert!(
            localized_not_awaiting.contains("已完成确认"),
            "expected localized Chinese approval-conflict guidance, got: {localized_not_awaiting}"
        );
    }

    #[tokio::test]
    async fn p4_round2_stop_run_cancelling_reservation_wakes_waiting_auto_dispatch() {
        use LocalCliTool::*;
        let (ctrl, p) = p2_controller().await;
        ctrl.set_agent_task_allowed_auto_tools(vec![Codex]).unwrap();
        ctrl.set_agent_task_cli_settings(true, None, CliPermissionMode::WorkspaceAuto)
            .await
            .unwrap();

        let _r1 = ctrl
            .cli_runner
            .reserve_auto_dispatch("hold_stop_1", Codex, 0, 1, MAX_CONCURRENT_AUTO_RUNS)
            .unwrap();
        let _r2 = ctrl
            .cli_runner
            .reserve_auto_dispatch("hold_stop_2", Codex, 0, 1, MAX_CONCURRENT_AUTO_RUNS)
            .unwrap();

        let late = p2_queue(&ctrl, &p, Some(Codex), false);
        ctrl.schedule_auto_cli_dispatch();
        assert!(ctrl.cli_runner.has_pending_slot_wakeup());
        assert!(ctrl.agent_tasks.executions(&late).is_empty());

        // B6: Cancelling a reservation via stop_run (while _r1 is still alive!) must still wake `late`.
        assert!(ctrl.cli_runner.stop_run("hold_stop_1"));
        p2_wait(&ctrl, || !ctrl.agent_tasks.executions(&late).is_empty()).await;
        assert_eq!(ctrl.agent_tasks.executions(&late)[0].tool, Codex);
        p2_finish(&ctrl).await;
    }
}
