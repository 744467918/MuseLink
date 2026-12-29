//! Desktop-only, opt-in notifications for unclaimed, committed queue entries.
use super::access::{is_network_path, reject_reparse_ancestors};
use super::audit::{AuditEntry, now_iso};
use crate::profile::msg;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};

pub const MAX_ENQUEUE_HOOK_RULES: usize = 16;
pub const MAX_ENQUEUE_HOOK_LABEL_CHARS: usize = 48;
pub const MAX_ENQUEUE_HOOK_ARGS: usize = 32;
pub const MAX_ENQUEUE_HOOK_ARG_BYTES: usize = 512;
pub const DEFAULT_ENQUEUE_HOOK_COOLDOWN_SEC: u64 = 30;
pub const MIN_ENQUEUE_HOOK_COOLDOWN_SEC: u64 = 10;
pub const MAX_ENQUEUE_HOOK_COOLDOWN_SEC: u64 = 3600;
pub const MAX_CONCURRENT_ENQUEUE_HOOKS: usize = 2;
pub const MAX_ENQUEUE_HOOK_RECENT_RUNS: usize = 20;
pub const ENQUEUE_HOOK_WEBHOOK_TIMEOUT_SECS: u64 = 5;
pub const ENQUEUE_HOOK_COMMAND_TIMEOUT_SECS: u64 = 10;
pub const ENQUEUE_HOOK_COMMAND_CLAIM_GRACE_SECS: u64 = 60;
pub const ENQUEUE_HOOK_COMMAND_MAX_RUNTIME_SECS: u64 = 1800;
pub const ENQUEUE_HOOK_COMMAND_FINISH_GRACE_SECS: u64 = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HookTaskLifecycle {
    /// Still queued and unclaimed for this queued_seq (covered by the startup / claim grace window).
    Queued,
    /// Claimed and actively worked on for this queued_seq; follow task timeout up to the hard cap.
    Active { timeout_sec: u64 },
    /// Submitted for review, completed, or escalated; allow a brief graceful exit window.
    GracefulFinish,
    /// Task was released/requeued or superseded to a newer queued_seq; lock graceful finish and never revive.
    Superseded,
    /// Cancelled, denied, expired, timed out, failed, archived, or deleted; terminate immediately.
    StopNow,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct EnqueueHooksConfig {
    pub enabled: bool,
    pub rules: Vec<EnqueueHookRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EnqueueHookRule {
    #[serde(default)]
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub space_ids: Vec<String>,
    #[serde(default)]
    pub target_workers: Vec<String>,
    #[serde(default = "default_cooldown_sec")]
    pub cooldown_sec: u64,
    pub action: EnqueueHookAction,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum EnqueueHookAction {
    LoopbackWebhook {
        url: String,
    },
    LocalCommand {
        program: String,
        #[serde(default)]
        args: Vec<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnqueueHookPayload {
    pub event: &'static str,
    pub schema_version: u32,
    pub task_id: String,
    pub space_id: String,
    pub root: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_worker: Option<String>,
    pub workspace_mode: String,
    pub queued_seq: u64,
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnqueueHookRunView {
    pub rule_id: String,
    pub rule_label: String,
    pub task_id: String,
    pub event: String,
    pub status: String,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub triggered_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnqueueHooksSnapshot {
    pub config: EnqueueHooksConfig,
    pub recent_runs: Vec<EnqueueHookRunView>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QueuedHookCandidate {
    pub task_id: String,
    pub space_id: String,
    pub root: String,
    pub target_worker: Option<String>,
    pub workspace_mode: String,
    pub queued_seq: u64,
}

impl QueuedHookCandidate {
    pub fn payload(&self) -> EnqueueHookPayload {
        EnqueueHookPayload {
            event: "task_queued",
            schema_version: 1,
            task_id: self.task_id.clone(),
            space_id: self.space_id.clone(),
            root: self.root.clone(),
            target_worker: self.target_worker.clone(),
            workspace_mode: self.workspace_mode.clone(),
            queued_seq: self.queued_seq,
            timestamp: now_iso(),
        }
    }
}

impl EnqueueHookPayload {
    pub fn sample() -> Self {
        Self {
            event: "hook_test",
            schema_version: 1,
            task_id: "tsk_test".into(),
            space_id: "default".into(),
            root: "test".into(),
            target_worker: None,
            workspace_mode: "inplace".into(),
            queued_seq: 0,
            timestamp: now_iso(),
        }
    }
}

fn default_cooldown_sec() -> u64 {
    DEFAULT_ENQUEUE_HOOK_COOLDOWN_SEC
}

pub(crate) fn unavailable() -> String {
    msg(
        "入队通知未启用或暂不可用。",
        "Queue notifications are disabled or unavailable.",
        "キュー通知は無効か、現在利用できません。",
        "대기열 알림이 꺼져 있거나 지금은 사용할 수 없습니다.",
    )
}

fn invalid_rule() -> String {
    msg(
        "请检查入队通知的规则数量、名称、筛选条件和冷却时间。",
        "Check the number, names, filters and cooldowns of the queue notification rules.",
        "キュー通知のルール数、名前、条件と待機時間を確認してください。",
        "대기열 알림 규칙 수, 이름, 필터 및 대기 시간을 확인하세요.",
    )
}

fn loopback(raw: &str) -> Option<reqwest::Url> {
    // Check the wire spelling too. URL parsers normalize abbreviated and numeric IPs,
    // strip empty credentials and fold backslashes into path separators.
    if raw.contains(['@', '\\', '#']) || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let authority = raw.strip_prefix("http://")?.split(['/', '?']).next()?;
    let (host, port) = authority.rsplit_once(':')?;
    if !matches!(host, "127.0.0.1" | "[::1]") || !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port = port.parse::<u16>().ok()?;
    let url = reqwest::Url::parse(raw).ok()?;
    // An explicitly written :80 is folded into the default port by Url.
    (port != 0
        && url.port_or_known_default() == Some(port)
        && url.host_str() == Some(host)
        && url.scheme() == "http"
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

#[cfg(windows)]
fn local_volume(path: &Path) -> bool {
    use std::path::Prefix;
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return false;
    };
    let root = [letter as u16, 58, 92, 0];
    // SAFETY: root is a NUL-terminated drive root. Exclude mapped drives
    // even if their paths look like ordinary DOS paths.
    matches!(
        unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) },
        2 | 3 | 5 | 6
    )
}

#[cfg(target_os = "linux")]
fn local_volume(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(name) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: name is NUL terminated and statfs initializes info on success.
    if unsafe { libc::statfs(name.as_ptr(), info.as_mut_ptr()) } != 0 {
        return false;
    }
    // Fail closed for FUSE (including sshfs), NFS, CIFS, SMB, 9p, AFS and Ceph.
    !matches!(
        unsafe { info.assume_init() }.f_type as u32,
        0x65735546
            | 0x6969
            | 0xff534d42
            | 0xfe534d42
            | 0x517b
            | 0x01021997
            | 0x5346414f
            | 0x00c36400
    )
}

fn program_valid(program: &str) -> bool {
    let path = Path::new(program);
    if !path.is_absolute()
        || program.trim() != program
        || program.chars().any(char::is_control)
        || program.starts_with("//")
        || program.starts_with(r"\\")
        || path.components().any(|p| matches!(p, Component::ParentDir))
        || path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("bat") || ext.eq_ignore_ascii_case("cmd"))
        || is_network_path(path)
    {
        return false;
    }
    // A shell pointed at stdin could interpret the notification itself as a script.
    let stem = path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(
        stem.as_str(),
        "cmd"
            | "powershell"
            | "pwsh"
            | "sh"
            | "dash"
            | "bash"
            | "zsh"
            | "fish"
            | "ksh"
            | "csh"
            | "tcsh"
    ) {
        return false;
    }
    #[cfg(windows)]
    {
        let ambiguous = path.components().any(|component| {
            let Component::Normal(segment) = component else {
                return false;
            };
            let segment = segment.to_string_lossy();
            segment.contains(':') || segment.ends_with([' ', '.'])
        });
        // No implicit .exe lookup, NT streams or DOS trailing-dot aliases.
        if ambiguous
            || !local_volume(path)
            || !path.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("com")
            })
        {
            return false;
        }
    }
    if reject_reparse_ancestors(path).is_err() || !path.is_file() {
        return false;
    }
    #[cfg(target_os = "linux")]
    if !local_volume(path) {
        return false;
    }
    std::fs::canonicalize(path).is_ok_and(|p| !is_network_path(&p))
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

pub(crate) fn validate_config(
    mut config: EnqueueHooksConfig,
) -> Result<EnqueueHooksConfig, String> {
    if config.rules.len() > MAX_ENQUEUE_HOOK_RULES {
        return Err(invalid_rule());
    }
    let mut ids = HashSet::new();
    for rule in &mut config.rules {
        rule.label = rule.label.trim().to_owned();
        if rule.id.is_empty() {
            rule.id = format!("ehk_{}", super::token::generate());
        }
        if !rule.id.strip_prefix("ehk_").is_some_and(identifier)
            || !ids.insert(rule.id.clone())
            || rule.label.is_empty()
            || rule.label.chars().count() > MAX_ENQUEUE_HOOK_LABEL_CHARS
            || rule.label.chars().any(char::is_control)
            || !(MIN_ENQUEUE_HOOK_COOLDOWN_SEC..=MAX_ENQUEUE_HOOK_COOLDOWN_SEC)
                .contains(&rule.cooldown_sec)
        {
            return Err(invalid_rule());
        }
        for field in &mut rule.space_ids {
            *field = field.trim().to_owned();
        }
        for field in &mut rule.target_workers {
            *field = field.trim().to_ascii_lowercase();
        }
        for filters in [&mut rule.space_ids, &mut rule.target_workers] {
            // An invalid nonempty filter must never silently become "all".
            if !filters.iter().all(|s| identifier(s)) {
                return Err(invalid_rule());
            }
            filters.sort_unstable();
            filters.dedup();
        }
        match &rule.action {
            EnqueueHookAction::LoopbackWebhook { url } if loopback(url).is_none() => {
                return Err(msg(
                    "请使用带端口的 HTTP 回环地址。",
                    "Use an HTTP loopback address with an explicit port.",
                    "ポートを指定した HTTP ループバックアドレスを使用してください。",
                    "포트가 지정된 HTTP 루프백 주소를 사용하세요.",
                ));
            }
            EnqueueHookAction::LocalCommand { program, args }
                if args.len() > MAX_ENQUEUE_HOOK_ARGS
                    || args
                        .iter()
                        .any(|a| a.len() > MAX_ENQUEUE_HOOK_ARG_BYTES || a.contains('\0'))
                    || !program_valid(program) =>
            {
                return Err(msg(
                    "请选择本机程序并检查固定参数。",
                    "Select a local program and check the fixed arguments.",
                    "ローカルのプログラムを選択し、固定引数を確認してください。",
                    "로컬 프로그램을 선택하고 고정 인수를 확인하세요.",
                ));
            }
            _ => {}
        }
    }
    Ok(config)
}

impl EnqueueHooksConfig {
    pub fn protected_paths(&self) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        let mut seen = HashSet::new();
        for rule in &self.rules {
            if let EnqueueHookAction::LocalCommand { program, .. } = &rule.action {
                super::cli_runner::push_protected_cli_path(program, &mut paths, &mut seen);
            }
        }
        paths
    }
}

impl EnqueueHookRule {
    pub(crate) fn matches(&self, c: &QueuedHookCandidate) -> bool {
        self.enabled
            && identifier(&c.task_id)
            && identifier(&c.space_id)
            && !c.root.is_empty()
            && c.root.len() <= 64
            && !c.root.contains(['/', '\\', ':'])
            && !c.root.chars().any(char::is_control)
            && !c.root.contains("mfa_")
            && (self.space_ids.is_empty() || self.space_ids.contains(&c.space_id))
            && (self.target_workers.is_empty()
                || c.target_worker
                    .as_ref()
                    .is_some_and(|w| self.target_workers.contains(w)))
    }
}

pub(crate) struct EnqueueHooksRuntime {
    webhook_slots: Arc<Semaphore>,
    command_slots: Arc<Semaphore>,
    state: Mutex<RunState>,
}

struct RunState {
    cancel: watch::Sender<bool>,
    seen: HashMap<(String, String), (u64, Instant)>,
    command_busy_notified: HashSet<(String, String, u64)>,
    recent: VecDeque<EnqueueHookRunView>,
    #[cfg(test)]
    claim_grace: Duration,
    #[cfg(test)]
    finish_grace: Duration,
}

pub(crate) struct HookRun {
    rule: EnqueueHookRule,
    payload: EnqueueHookPayload,
    cancel: watch::Receiver<bool>,
    claim_grace: Duration,
    finish_grace: Duration,
    // Keep this until the run has been recorded, including cancellation cleanup.
    permit: Option<OwnedSemaphorePermit>,
}

impl Default for EnqueueHooksRuntime {
    fn default() -> Self {
        Self {
            webhook_slots: Arc::new(Semaphore::new(MAX_CONCURRENT_ENQUEUE_HOOKS)),
            command_slots: Arc::new(Semaphore::new(MAX_CONCURRENT_ENQUEUE_HOOKS)),
            state: Mutex::new(RunState {
                cancel: watch::channel(false).0,
                seen: HashMap::new(),
                command_busy_notified: HashSet::new(),
                recent: VecDeque::new(),
                #[cfg(test)]
                claim_grace: Duration::from_secs(ENQUEUE_HOOK_COMMAND_CLAIM_GRACE_SECS),
                #[cfg(test)]
                finish_grace: Duration::from_secs(ENQUEUE_HOOK_COMMAND_FINISH_GRACE_SECS),
            }),
        }
    }
}

impl EnqueueHooksRuntime {
    #[cfg(test)]
    pub fn set_test_timings(&self, claim_grace: Duration, finish_grace: Duration) {
        let mut st = self.state.lock().unwrap();
        st.claim_grace = claim_grace;
        st.finish_grace = finish_grace;
    }

    pub fn snapshot(&self, config: EnqueueHooksConfig) -> EnqueueHooksSnapshot {
        EnqueueHooksSnapshot {
            config,
            recent_runs: self.state.lock().unwrap().recent.iter().cloned().collect(),
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.state.lock().unwrap().cancel.subscribe()
    }

    pub fn cancel(&self) {
        let mut st = self.state.lock().unwrap();
        st.cancel.send_replace(true);
        st.cancel = watch::channel(false).0;
        st.command_busy_notified.clear();
    }

    pub fn clear_command_busy(&self) {
        self.state.lock().unwrap().command_busy_notified.clear();
    }

    pub async fn drain(&self) {
        // Invalidation precedes this barrier. No state lock is held while waiting.
        let _webhooks = self
            .webhook_slots
            .acquire_many(MAX_CONCURRENT_ENQUEUE_HOOKS as u32)
            .await;
        let _commands = self
            .command_slots
            .acquire_many(MAX_CONCURRENT_ENQUEUE_HOOKS as u32)
            .await;
    }

    pub fn reserve(
        &self,
        rule: &EnqueueHookRule,
        payload: EnqueueHookPayload,
        cancel: &watch::Receiver<bool>,
    ) -> Option<HookRun> {
        let mut st = self.state.lock().unwrap();
        if *cancel.borrow() {
            return None;
        }
        let is_command = matches!(rule.action, EnqueueHookAction::LocalCommand { .. });
        let is_task_event = payload.event == "task_queued";
        if is_task_event {
            let key = (rule.id.clone(), payload.task_id.clone());
            if st.seen.get(&key).is_some_and(|(seq, at)| {
                *seq >= payload.queued_seq || at.elapsed() < Duration::from_secs(rule.cooldown_sec)
            }) {
                return None;
            }
            if is_command
                && st.command_busy_notified.contains(&(
                    rule.id.clone(),
                    payload.task_id.clone(),
                    payload.queued_seq,
                ))
            {
                return None;
            }
        }
        let slots = if is_command {
            &self.command_slots
        } else {
            &self.webhook_slots
        };
        let permit = slots.clone().try_acquire_owned().ok();
        if is_task_event {
            let key = (rule.id.clone(), payload.task_id.clone());
            if !is_command || permit.is_some() {
                st.seen.insert(key, (payload.queued_seq, Instant::now()));
                if is_command {
                    st.command_busy_notified.remove(&(
                        rule.id.clone(),
                        payload.task_id.clone(),
                        payload.queued_seq,
                    ));
                }
            } else {
                // Command pool is saturated: record one skipped_busy without permanently burning
                // `seen`, so releasing a command permit can automatically wake this queued task.
                if st.command_busy_notified.len() > 256 {
                    st.command_busy_notified.clear();
                }
                st.command_busy_notified.insert((
                    rule.id.clone(),
                    payload.task_id.clone(),
                    payload.queued_seq,
                ));
            }
        }
        #[cfg(test)]
        let (claim_grace, finish_grace) = (st.claim_grace, st.finish_grace);
        #[cfg(not(test))]
        let (claim_grace, finish_grace) = (
            Duration::from_secs(ENQUEUE_HOOK_COMMAND_CLAIM_GRACE_SECS),
            Duration::from_secs(ENQUEUE_HOOK_COMMAND_FINISH_GRACE_SECS),
        );
        Some(HookRun {
            rule: rule.clone(),
            payload,
            cancel: cancel.clone(),
            claim_grace,
            finish_grace,
            permit,
        })
    }

    pub fn remember(&self, run: &EnqueueHookRunView) {
        let mut st = self.state.lock().unwrap();
        st.recent.push_front(run.clone());
        st.recent.truncate(MAX_ENQUEUE_HOOK_RECENT_RUNS);
    }
}

impl EnqueueHookRunView {
    pub fn audit(&self) -> AuditEntry {
        AuditEntry {
            ts: now_iso(),
            client: "desktop".into(),
            method: "HOOK".into(),
            endpoint: Some("enqueue_hook".into()),
            authed: true,
            root: None,
            path: Some(format!(
                "{} {} {} {}",
                self.rule_id, self.task_id, self.event, self.status
            )),
            code: match self.status.as_str() {
                "ok" => 200,
                "skipped_busy" => 429,
                "timed_out" => 504,
                "cancelled" => 499,
                _ => 500,
            },
            bytes: None,
            search_backend: None,
            search_ms: None,
            token_id: None,
            token_name: None,
            actor: Some("desktop:local".into()),
            error: (self.status != "ok").then(|| self.status.clone()),
        }
    }
}

pub(crate) struct HookTaskMonitor {
    pub events: watch::Receiver<u64>,
    pub query: Box<dyn Fn() -> HookTaskLifecycle + Send + Sync>,
}

impl HookRun {
    pub fn busy(&self) -> bool {
        self.permit.is_none()
    }

    pub fn is_command(&self) -> bool {
        matches!(self.rule.action, EnqueueHookAction::LocalCommand { .. })
    }

    pub async fn execute(
        &mut self,
        still_queued: impl Fn() -> bool,
        task_monitor: Option<HookTaskMonitor>,
    ) -> EnqueueHookRunView {
        let started = Instant::now();
        let triggered_at = now_iso();
        let status = if self.busy() {
            "skipped_busy"
        } else if *self.cancel.borrow() {
            "cancelled"
        } else {
            match &self.rule.action {
                EnqueueHookAction::LoopbackWebhook { url } => {
                    let stop = self.cancel.clone();
                    let url = url.clone();
                    let payload = self.payload.clone();
                    let work = async {
                        if !still_queued() || *stop.borrow() {
                            return "cancelled";
                        }
                        webhook(&url, &payload).await
                    };
                    tokio::select! {
                        biased;
                        _ = self.cancel.changed() => "cancelled",
                        _ = tokio::time::sleep(Duration::from_secs(ENQUEUE_HOOK_WEBHOOK_TIMEOUT_SECS)) => "timed_out",
                        result = work => result,
                    }
                }
                EnqueueHookAction::LocalCommand { program, args } => {
                    let test_deadline = task_monitor
                        .is_none()
                        .then(|| started + Duration::from_secs(ENQUEUE_HOOK_COMMAND_TIMEOUT_SECS));
                    let path = program.clone();
                    let valid = if let Some(deadline) = test_deadline {
                        let sleep =
                            tokio::time::sleep_until(tokio::time::Instant::from_std(deadline));
                        tokio::select! {
                            biased;
                            _ = self.cancel.changed() => ValidationOutcome::Cancelled,
                            _ = sleep => ValidationOutcome::TimedOut,
                            res = tauri::async_runtime::spawn_blocking(move || program_valid(&path)) => {
                                if res.unwrap_or(false) {
                                    ValidationOutcome::Valid
                                } else {
                                    ValidationOutcome::Invalid
                                }
                            }
                        }
                    } else {
                        tokio::select! {
                            biased;
                            _ = self.cancel.changed() => ValidationOutcome::Cancelled,
                            res = tauri::async_runtime::spawn_blocking(move || program_valid(&path)) => {
                                if res.unwrap_or(false) {
                                    ValidationOutcome::Valid
                                } else {
                                    ValidationOutcome::Invalid
                                }
                            }
                        }
                    };
                    match valid {
                        ValidationOutcome::Cancelled => "cancelled",
                        ValidationOutcome::TimedOut => "timed_out",
                        ValidationOutcome::Invalid => "failed",
                        ValidationOutcome::Valid => {
                            if !still_queued() || *self.cancel.borrow() {
                                "cancelled"
                            } else if test_deadline.is_some_and(|d| Instant::now() >= d) {
                                "timed_out"
                            } else {
                                command(
                                    program,
                                    args,
                                    &self.payload,
                                    &mut self.cancel,
                                    task_monitor,
                                    CommandBudget {
                                        test_deadline,
                                        claim_grace: self.claim_grace,
                                        finish_grace: self.finish_grace,
                                    },
                                )
                                .await
                            }
                        }
                    }
                }
            }
        };
        EnqueueHookRunView {
            rule_id: self.rule.id.clone(),
            rule_label: self.rule.label.clone(),
            task_id: self.payload.task_id.clone(),
            event: self.payload.event.into(),
            status: status.into(),
            duration_ms: started.elapsed().as_millis() as u64,
            detail: None,
            triggered_at,
        }
    }
}

enum ValidationOutcome {
    Valid,
    Invalid,
    Cancelled,
    TimedOut,
}

struct CommandBudget {
    test_deadline: Option<Instant>,
    claim_grace: Duration,
    finish_grace: Duration,
}

async fn webhook(raw: &str, payload: &EnqueueHookPayload) -> &'static str {
    let Some(url) = loopback(raw) else {
        return "failed";
    };
    let _ = rustls::crypto::ring::default_provider().install_default();
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(ENQUEUE_HOOK_WEBHOOK_TIMEOUT_SECS))
        .build()
    else {
        return "failed";
    };
    match client.post(url).json(payload).send().await {
        Ok(response) if response.status().is_success() => "ok",
        Err(err) if err.is_timeout() => "timed_out",
        _ => "failed",
    }
}

// A cancelled future drops the tree guard even while stdin is blocked.
#[cfg(unix)]
struct ProcessGroup(libc::pid_t);

#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        // SAFETY: process_group(0) made the child the leader of a new group.
        if self.0 > 1 {
            unsafe {
                libc::killpg(self.0, libc::SIGKILL);
            }
        }
    }
}

#[cfg(windows)]
fn contain_and_resume(child: &tokio::process::Child) -> std::io::Result<super::job::ChildJob> {
    use windows_sys::Win32::Foundation::HANDLE;
    // Tokio exposes the process handle but not the primary thread handle.
    // Resume only after kill-on-close containment is in force.
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtResumeProcess(process: HANDLE) -> i32;
    }
    let job = super::job::ChildJob::attach_tokio(child)?;
    let handle = child
        .raw_handle()
        .ok_or_else(|| std::io::Error::other("missing child handle"))?;
    // SAFETY: live handle owned by the suspended child, valid for this call.
    if unsafe { NtResumeProcess(handle as HANDLE) } < 0 {
        return Err(std::io::Error::other("resume failed"));
    }
    Ok(job)
}

const SAFE_HOOK_ENV_VARS: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TERM",
    "NO_COLOR",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NO_PROXY",
    "no_proxy",
    #[cfg(windows)]
    "SystemRoot",
    #[cfg(windows)]
    "SystemDrive",
    #[cfg(windows)]
    "WINDIR",
    #[cfg(windows)]
    "COMSPEC",
    #[cfg(windows)]
    "PATHEXT",
    #[cfg(windows)]
    "USERPROFILE",
    #[cfg(windows)]
    "USERNAME",
    #[cfg(windows)]
    "USERDOMAIN",
    #[cfg(windows)]
    "HOMEDRIVE",
    #[cfg(windows)]
    "HOMEPATH",
    #[cfg(windows)]
    "APPDATA",
    #[cfg(windows)]
    "LOCALAPPDATA",
    #[cfg(windows)]
    "PROGRAMDATA",
    #[cfg(windows)]
    "PROGRAMFILES",
    #[cfg(windows)]
    "PROGRAMFILES(X86)",
    #[cfg(windows)]
    "PROGRAMW6432",
    #[cfg(windows)]
    "COMMONPROGRAMFILES",
    #[cfg(windows)]
    "TEMP",
    #[cfg(windows)]
    "TMP",
    #[cfg(windows)]
    "NUMBER_OF_PROCESSORS",
    #[cfg(windows)]
    "PROCESSOR_ARCHITECTURE",
    #[cfg(unix)]
    "TZ",
    #[cfg(unix)]
    "TMPDIR",
    #[cfg(unix)]
    "XDG_CONFIG_HOME",
    #[cfg(unix)]
    "XDG_DATA_HOME",
    #[cfg(unix)]
    "XDG_CACHE_HOME",
    #[cfg(unix)]
    "XDG_STATE_HOME",
    #[cfg(unix)]
    "XDG_RUNTIME_DIR",
];

const SAFE_HOOK_PROXY_ENV_VARS: &[&str] =
    &["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"];

pub(crate) fn is_safe_proxy_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return false;
    }
    let Ok(url) = reqwest::Url::parse(trimmed) else {
        return false;
    };
    matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && matches!(url.path(), "" | "/")
}

fn is_pipe_closed(err: &std::io::Error) -> bool {
    if err.kind() == std::io::ErrorKind::BrokenPipe {
        return true;
    }
    #[cfg(windows)]
    if matches!(err.raw_os_error(), Some(232 | 233)) {
        return true;
    }
    false
}

async fn command(
    program: &str,
    args: &[String],
    payload: &EnqueueHookPayload,
    cancel: &mut watch::Receiver<bool>,
    task_monitor: Option<HookTaskMonitor>,
    budget: CommandBudget,
) -> &'static str {
    let Ok(bytes) = serde_json::to_vec(payload) else {
        return "failed";
    };
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_clear()
        .kill_on_drop(true);
    for key in SAFE_HOOK_ENV_VARS {
        if let Some(val) = std::env::var_os(key) {
            cmd.env(key, val);
        }
    }
    for key in SAFE_HOOK_PROXY_ENV_VARS {
        if let Some(val) = std::env::var_os(key)
            && let Some(text) = val.to_str()
            && is_safe_proxy_url(text)
        {
            cmd.env(key, text.trim());
        }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
    }
    #[cfg(unix)]
    cmd.process_group(0);
    let Ok(mut child) = cmd.spawn() else {
        return "failed";
    };
    #[cfg(windows)]
    let Ok(_tree) = contain_and_resume(&child) else {
        return "failed";
    };
    #[cfg(unix)]
    let _tree = ProcessGroup(child.id().unwrap_or_default() as libc::pid_t);

    let wait_child = async {
        let Some(mut input) = child.stdin.take() else {
            return "failed";
        };
        if let Err(err) = input.write_all(&bytes).await
            && !is_pipe_closed(&err)
        {
            return "failed";
        }
        drop(input);
        if child.wait().await.is_ok_and(|s| s.success()) {
            "ok"
        } else {
            "failed"
        }
    };
    tokio::pin!(wait_child);

    let Some(HookTaskMonitor { mut events, query }) = task_monitor else {
        let deadline = budget.test_deadline.unwrap_or_else(|| {
            Instant::now() + Duration::from_secs(ENQUEUE_HOOK_COMMAND_TIMEOUT_SECS)
        });
        let sleep_until = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline));
        return tokio::select! {
            biased;
            _ = cancel.changed() => "cancelled",
            _ = sleep_until => "timed_out",
            status = &mut wait_child => status,
        };
    };

    let started = Instant::now();
    let max_runtime = Duration::from_secs(ENQUEUE_HOOK_COMMAND_MAX_RUNTIME_SECS);
    let mut hard_deadline = started + max_runtime;
    let claim_deadline = started + budget.claim_grace;
    let mut claimed_at: Option<Instant> = None;
    let mut retired = false;
    let mut grace_finish_deadline: Option<Instant> = None;
    let mut events_open = true;

    let evaluate = |claimed_at: &mut Option<Instant>,
                    retired: &mut bool,
                    hard_deadline: &mut Instant,
                    grace_finish_deadline: &mut Option<Instant>|
     -> Option<&'static str> {
        match query() {
            HookTaskLifecycle::StopNow => Some("cancelled"),
            HookTaskLifecycle::Superseded => {
                *retired = true;
                grace_finish_deadline.get_or_insert_with(|| Instant::now() + budget.finish_grace);
                None
            }
            HookTaskLifecycle::Queued => {
                if claimed_at.is_some() {
                    *retired = true;
                    grace_finish_deadline
                        .get_or_insert_with(|| Instant::now() + budget.finish_grace);
                }
                None
            }
            HookTaskLifecycle::Active { timeout_sec } => {
                if *retired {
                    return None;
                }
                let anchor = *claimed_at.get_or_insert_with(Instant::now);
                *grace_finish_deadline = None;
                let bounded_secs = timeout_sec.saturating_add(60).clamp(
                    ENQUEUE_HOOK_COMMAND_CLAIM_GRACE_SECS,
                    ENQUEUE_HOOK_COMMAND_MAX_RUNTIME_SECS,
                );
                *hard_deadline = anchor + Duration::from_secs(bounded_secs);
                None
            }
            HookTaskLifecycle::GracefulFinish => {
                grace_finish_deadline.get_or_insert_with(|| Instant::now() + budget.finish_grace);
                None
            }
        }
    };

    if let Some(early) = evaluate(
        &mut claimed_at,
        &mut retired,
        &mut hard_deadline,
        &mut grace_finish_deadline,
    ) {
        return early;
    }

    loop {
        if *cancel.borrow() {
            return "cancelled";
        }
        let next_deadline = if let Some(grace) = grace_finish_deadline {
            grace.min(hard_deadline)
        } else if claimed_at.is_none() {
            claim_deadline.min(hard_deadline)
        } else {
            hard_deadline
        };
        if Instant::now() >= next_deadline {
            if let Some(early) = evaluate(
                &mut claimed_at,
                &mut retired,
                &mut hard_deadline,
                &mut grace_finish_deadline,
            ) {
                return early;
            }
            let now = Instant::now();
            if now >= hard_deadline
                || grace_finish_deadline.is_some_and(|grace| now >= grace)
                || (claimed_at.is_none() && now >= claim_deadline)
            {
                return "timed_out";
            }
            continue;
        }
        let sleep_until = tokio::time::sleep_until(tokio::time::Instant::from_std(next_deadline));
        tokio::select! {
            biased;
            _ = cancel.changed() => return "cancelled",
            status = &mut wait_child => return status,
            _ = sleep_until => {
                if let Some(early) = evaluate(
                    &mut claimed_at,
                    &mut retired,
                    &mut hard_deadline,
                    &mut grace_finish_deadline,
                ) {
                    return early;
                }
                let now = Instant::now();
                if now >= hard_deadline
                    || grace_finish_deadline.is_some_and(|grace| now >= grace)
                    || (claimed_at.is_none() && now >= claim_deadline)
                {
                    return "timed_out";
                }
            }
            changed = async {
                if events_open {
                    events.changed().await.is_ok()
                } else {
                    std::future::pending::<bool>().await
                }
            } => {
                if !changed {
                    events_open = false;
                } else if let Some(early) = evaluate(
                    &mut claimed_at,
                    &mut retired,
                    &mut hard_deadline,
                    &mut grace_finish_deadline,
                ) {
                    return early;
                }
            }
        }
    }
}
