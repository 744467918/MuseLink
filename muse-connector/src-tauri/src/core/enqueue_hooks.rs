//! Desktop-only, opt-in notifications for unclaimed, committed queue entries.
use super::access::{is_network_path, reject_reparse_ancestors};
use super::audit::{AuditEntry, now_iso};
use crate::profile::{msg, msgf};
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
    Active {
        timeout_sec: u64,
        claimed_at: Instant,
    },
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
    #[serde(default)]
    pub queued_seq: u64,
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

pub(crate) fn referenced_paths(program: &str, args: &[String]) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    let push_candidate = |cand: &str, out: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>| {
        let trimmed = cand.trim().trim_matches('"').trim_matches('\'').trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            return;
        }
        let p = PathBuf::from(trimmed);
        if p.is_absolute() {
            if seen.insert(p.clone()) {
                out.push(p);
            }
            return;
        }
        if trimmed.contains('/') || trimmed.contains('\\') {
            if let Some(parent) = Path::new(program.trim()).parent() {
                let joined = parent.join(trimmed);
                if seen.insert(joined.clone()) {
                    out.push(joined);
                }
            }
            if let Ok(cwd) = std::env::current_dir() {
                let joined = cwd.join(trimmed);
                if seen.insert(joined.clone()) {
                    out.push(joined);
                }
            }
        }
    };
    push_candidate(program, &mut paths, &mut seen);
    for arg in args {
        push_candidate(arg, &mut paths, &mut seen);
        if let Some((_, val)) = arg.split_once('=') {
            push_candidate(val, &mut paths, &mut seen);
        }
    }
    paths
}

impl EnqueueHooksConfig {
    pub fn protected_paths(&self) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        let mut seen = HashSet::new();
        for rule in &self.rules {
            if let EnqueueHookAction::LocalCommand { program, args } = &rule.action {
                for p in referenced_paths(program, args) {
                    if let Some(s) = p.to_str() {
                        super::cli_runner::push_protected_cli_path(s, &mut paths, &mut seen);
                    }
                }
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
    waiting_commands: HashSet<(String, String, u64)>,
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
                waiting_commands: HashSet::new(),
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
        st.waiting_commands.clear();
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
                && st.waiting_commands.contains(&(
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
            } else {
                // Exactly one waiter and one busy audit per rule and queue generation.
                st.waiting_commands.insert((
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

    // Keep the original rule and cancellation channel. A released permit wakes
    // only a real waiter, even when the previous owner was a test or drain().
    pub async fn wait_for_command(&self, run: &mut HookRun, mut monitor: HookTaskMonitor) -> bool {
        debug_assert!(run.is_command() && run.busy() && run.payload.event == "task_queued");
        let permit = self.command_slots.clone().acquire_owned();
        tokio::pin!(permit);
        let acquired = loop {
            if *run.cancel.borrow() || (monitor.query)() != HookTaskLifecycle::Queued {
                break None;
            }
            tokio::select! {
                biased;
                _ = run.cancel.changed() => return false,
                result = &mut permit => break result.ok(),
                event = monitor.events.changed() => {
                    if event.is_err() {
                        break None;
                    }
                }
            }
        };
        // A claim and the permit may have become ready in the same poll.
        let acquired = acquired.filter(|_| (monitor.query)() == HookTaskLifecycle::Queued);
        let mut st = self.state.lock().unwrap();
        let key = (run.rule.id.clone(), run.payload.task_id.clone());
        let seq = run.payload.queued_seq;
        // cancel() invalidates and clears old keys under this same mutex.
        // Never remove a new configuration's identically named waiter.
        if *run.cancel.borrow()
            || !st
                .waiting_commands
                .remove(&(key.0.clone(), key.1.clone(), seq))
        {
            return false;
        }
        let Some(permit) = acquired else { return false };
        if st.seen.get(&key).is_some_and(|(last, _)| *last >= seq) {
            return false;
        }
        st.seen.insert(key, (seq, Instant::now()));
        run.permit = Some(permit);
        true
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
                "{} {} {} {} queued_seq={}",
                self.rule_id, self.task_id, self.event, self.status, self.queued_seq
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

    pub fn local_command_paths(&self) -> Vec<PathBuf> {
        match &self.rule.action {
            EnqueueHookAction::LocalCommand { program, args } => referenced_paths(program, args),
            _ => Vec::new(),
        }
    }

    pub fn blocked_in_writable_root(&self) -> EnqueueHookRunView {
        EnqueueHookRunView {
            rule_id: self.rule.id.clone(),
            rule_label: self.rule.label.clone(),
            queued_seq: self.payload.queued_seq,
            task_id: self.payload.task_id.clone(),
            event: self.payload.event.into(),
            status: "failed".into(),
            duration_ms: 0,
            detail: Some(msg(
                "入队通知程序位于已授权可写目录内，已拒绝执行",
                "Enqueue hook program is inside an authorized writable folder; execution blocked",
                "キュー通知プログラムが書き込み許可フォルダー内にあるため実行を拒否しました",
                "대기열 알림 프로그램이 쓰기 허용 폴더 안에 있어 실행을 차단했습니다",
            )),
            triggered_at: now_iso(),
        }
    }

    pub async fn execute(
        &mut self,
        still_queued: impl Fn() -> bool,
        task_monitor: Option<HookTaskMonitor>,
    ) -> EnqueueHookRunView {
        let started = Instant::now();
        let triggered_at = now_iso();
        let (status, detail) = if self.busy() {
            ("skipped_busy", None)
        } else if *self.cancel.borrow() {
            ("cancelled", None)
        } else {
            match &self.rule.action {
                EnqueueHookAction::LoopbackWebhook { url } => {
                    let stop = self.cancel.clone();
                    let url = url.clone();
                    let payload = self.payload.clone();
                    let work = async {
                        if !still_queued() || *stop.borrow() {
                            return ("cancelled", None);
                        }
                        webhook(&url, &payload).await
                    };
                    tokio::select! {
                        biased;
                        _ = self.cancel.changed() => ("cancelled", None),
                        _ = tokio::time::sleep(Duration::from_secs(ENQUEUE_HOOK_WEBHOOK_TIMEOUT_SECS)) => {
                            ("timed_out", Some(webhook_timeout_detail()))
                        }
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
                        ValidationOutcome::Cancelled => ("cancelled", None),
                        ValidationOutcome::TimedOut => (
                            "timed_out",
                            Some(msg(
                                "校验程序路径超时",
                                "Program validation timed out",
                                "プログラム検証がタイムアウトしました",
                                "프로그램 검증 시간이 초과되었습니다",
                            )),
                        ),
                        ValidationOutcome::Invalid => (
                            "failed",
                            Some(msg(
                                "程序路径不存在或不符合安全要求",
                                "Program path missing or blocked by safety policy",
                                "プログラムが存在しないか安全要件を満たしていません",
                                "프로그램 경로가 없거나 보안 정책에 의해 차단되었습니다",
                            )),
                        ),
                        ValidationOutcome::Valid => {
                            if !still_queued() || *self.cancel.borrow() {
                                ("cancelled", None)
                            } else if test_deadline.is_some_and(|d| Instant::now() >= d) {
                                (
                                    "timed_out",
                                    Some(msg(
                                        "校验程序路径超时",
                                        "Program validation timed out",
                                        "プログラム検証がタイムアウトしました",
                                        "프로그램 검증 시간이 초과되었습니다",
                                    )),
                                )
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
            queued_seq: self.payload.queued_seq,
            task_id: self.payload.task_id.clone(),
            event: self.payload.event.into(),
            status: status.into(),
            duration_ms: started.elapsed().as_millis() as u64,
            detail,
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

fn webhook_timeout_detail() -> String {
    msg(
        "等待回环响应超时",
        "Loopback request timed out",
        "ループバック応答がタイムアウトしました",
        "루프백 응답 시간이 초과되었습니다",
    )
}

async fn webhook(raw: &str, payload: &EnqueueHookPayload) -> (&'static str, Option<String>) {
    let Some(url) = loopback(raw) else {
        return (
            "failed",
            Some(msg(
                "回环地址无效",
                "Invalid loopback URL",
                "無効なループバック URL",
                "유효하지 않은 루프백 URL",
            )),
        );
    };
    let _ = rustls::crypto::ring::default_provider().install_default();
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(ENQUEUE_HOOK_WEBHOOK_TIMEOUT_SECS))
        .build()
    else {
        return (
            "failed",
            Some(msg(
                "回环客户端初始化失败",
                "Failed to initialize loopback HTTP client",
                "ループバック HTTP クライアントの初期化に失敗しました",
                "루프백 HTTP 클라이언트 초기화에 실패했습니다",
            )),
        );
    };
    match client.post(url).json(payload).send().await {
        Ok(response) if response.status().is_success() => ("ok", None),
        Ok(response) => {
            let code = response.status().as_u16().to_string();
            (
                "failed",
                Some(msgf(
                    "HTTP 状态码 {}",
                    "HTTP status {}",
                    "HTTP ステータス {}",
                    "HTTP 상태 코드 {}",
                    &[&code],
                )),
            )
        }
        Err(err) if err.is_timeout() => ("timed_out", Some(webhook_timeout_detail())),
        Err(err) if err.is_connect() => (
            "failed",
            Some(msg(
                "回环端口未监听或拒绝连接",
                "Loopback port not listening or connection refused",
                "ループバックポートが未待受または接続拒否",
                "루프백 포트가 열려 있지 않거나 연결이 거부되었습니다",
            )),
        ),
        Err(_) => (
            "failed",
            Some(msg(
                "回环请求发送失败",
                "Loopback request failed",
                "ループバック送信に失敗しました",
                "루프백 요청 전송에 실패했습니다",
            )),
        ),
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

// Validate raw authority syntax before URL parsing can collapse dot segments.
// Only forward the parsed, canonical endpoint, never the original environment value.
pub(crate) fn safe_proxy_url(raw: &str) -> Option<String> {
    let text = raw.trim();
    let (_, rest) = text.split_once("://")?;
    let authority = rest.strip_suffix('/').unwrap_or(rest);
    if authority.is_empty()
        || authority.contains(['/', '\\', '@', '?', '#', '%'])
        || text.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let url = reqwest::Url::parse(text).ok()?;
    (matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && matches!(url.path(), "" | "/"))
    .then(|| url.to_string())
}

fn configure_hook_env(
    cmd: &mut tokio::process::Command,
    get: impl Fn(&str) -> Option<std::ffi::OsString>,
) {
    cmd.env_clear();
    for key in SAFE_HOOK_ENV_VARS {
        if let Some(val) = get(key) {
            cmd.env(key, val);
        }
    }
    for key in SAFE_HOOK_PROXY_ENV_VARS {
        if let Some(val) = get(key)
            && let Some(text) = val.to_str()
            && let Some(endpoint) = safe_proxy_url(text)
        {
            cmd.env(key, endpoint);
        }
    }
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

struct CommandDeadlines {
    claim: Instant,
    hard: Instant,
    finish: Option<Instant>,
    finish_grace: Duration,
    claimed: bool,
    retired: bool,
}

impl CommandDeadlines {
    fn new(start: Instant, budget: CommandBudget) -> Self {
        Self {
            claim: start + budget.claim_grace,
            hard: start + Duration::from_secs(ENQUEUE_HOOK_COMMAND_MAX_RUNTIME_SECS),
            finish: None,
            finish_grace: budget.finish_grace,
            claimed: false,
            retired: false,
        }
    }

    fn next(&self) -> Instant {
        self.finish
            .unwrap_or(if self.claimed { self.hard } else { self.claim })
            .min(self.hard)
    }

    // Reconcile the committed state before adjudicating a timer tie. An on-time
    // claim remains valid even when its notification was delayed/coalesced.
    fn update(&mut self, state: HookTaskLifecycle, now: Instant) -> Result<Instant, &'static str> {
        use HookTaskLifecycle::*;
        if state == StopNow {
            return Err("cancelled");
        }
        if now >= self.hard || self.finish.is_some_and(|d| now >= d) {
            return Err("timed_out");
        }
        match state {
            Queued if !self.claimed => {}
            Superseded | Queued => {
                self.retired = true;
                self.finish.get_or_insert(now + self.finish_grace);
            }
            Active {
                claimed_at,
                timeout_sec,
            } if !self.retired => {
                if claimed_at >= self.claim {
                    return Err("timed_out");
                }
                if !self.claimed {
                    self.claimed = true;
                    let secs = timeout_sec
                        .saturating_add(60)
                        .min(ENQUEUE_HOOK_COMMAND_MAX_RUNTIME_SECS);
                    self.hard = claimed_at + Duration::from_secs(secs);
                }
                self.finish = None;
            }
            GracefulFinish => {
                self.finish.get_or_insert(now + self.finish_grace);
            }
            _ => {}
        }
        let next = self.next();
        if now >= next {
            Err("timed_out")
        } else {
            Ok(next)
        }
    }

    fn timeout_detail(&self) -> String {
        if !self.claimed {
            msg(
                "超过认领宽限期仍未认领任务",
                "Task was not claimed within grace window",
                "猶予時間内にタスクが取得されませんでした",
                "유예 시간 내에 작업을 수령하지 않았습니다",
            )
        } else if self.finish.is_some() {
            msg(
                "任务结束后未在宽限期内退出",
                "Process did not exit within finish grace window",
                "完了猶予時間内にプロセスが終了しませんでした",
                "완료 유예 시간 내에 프로세스가 종료되지 않았습니다",
            )
        } else {
            msg(
                "已达最大保活运行时长",
                "Reached maximum runtime limit",
                "最大稼働時間に達しました",
                "최대 실행 시간에 도달했습니다",
            )
        }
    }
}

async fn command(
    program: &str,
    args: &[String],
    payload: &EnqueueHookPayload,
    cancel: &mut watch::Receiver<bool>,
    task_monitor: Option<HookTaskMonitor>,
    budget: CommandBudget,
) -> (&'static str, Option<String>) {
    let Ok(bytes) = serde_json::to_vec(payload) else {
        return (
            "failed",
            Some(msg(
                "序列化通知负载失败",
                "Failed to serialize hook payload",
                "通知ペイロードのシリアライズに失敗しました",
                "알림 페이로드 직렬화에 실패했습니다",
            )),
        );
    };
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    configure_hook_env(&mut cmd, |key| std::env::var_os(key));
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
    }
    #[cfg(unix)]
    cmd.process_group(0);
    if *cancel.borrow() {
        return ("cancelled", None);
    }
    if budget.test_deadline.is_some_and(|d| Instant::now() >= d) {
        return (
            "timed_out",
            Some(msg(
                "手动测试在 10 秒内未退出",
                "Manual test did not exit within 10s",
                "手動テストが 10 秒以内に終了しませんでした",
                "수동 테스트가 10초 이내에 종료되지 않았습니다",
            )),
        );
    }
    let mut child = {
        #[cfg(unix)]
        let spawned = {
            let mut attempt = 0u8;
            loop {
                match cmd.spawn() {
                    Ok(child) => break Ok(child),
                    Err(err) if err.raw_os_error() == Some(libc::ETXTBSY) && attempt < 5 => {
                        attempt += 1;
                        if *cancel.borrow() {
                            return ("cancelled", None);
                        }
                        if budget.test_deadline.is_some_and(|d| Instant::now() >= d) {
                            return (
                                "timed_out",
                                Some(msg(
                                    "手动测试在 10 秒内未退出",
                                    "Manual test did not exit within 10s",
                                    "手動テストが 10 秒以内に終了しませんでした",
                                    "수동 테스트가 10초 이내에 종료되지 않았습니다",
                                )),
                            );
                        }
                        tokio::time::sleep(Duration::from_millis(25 * u64::from(attempt))).await;
                    }
                    Err(err) => break Err(err),
                }
            }
        };
        #[cfg(not(unix))]
        let spawned = cmd.spawn();
        let Ok(child) = spawned else {
            return (
                "failed",
                Some(msg(
                    "无法启动本机程序",
                    "Failed to start local program",
                    "ローカルプログラムを起動できませんでした",
                    "로컬 프로그램을 시작할 수 없습니다",
                )),
            );
        };
        child
    };
    #[cfg(windows)]
    let Ok(_tree) = contain_and_resume(&child) else {
        return (
            "failed",
            Some(msg(
                "无法创建受控进程组",
                "Failed to attach process containment",
                "プロセス制御の初期化に失敗しました",
                "프로세스 격리 초기화에 실패했습니다",
            )),
        );
    };
    #[cfg(unix)]
    let _tree = ProcessGroup(child.id().unwrap_or_default() as libc::pid_t);

    let wait_child = async {
        let Some(mut input) = child.stdin.take() else {
            return (
                "failed",
                Some(msg(
                    "无法打开进程标准输入",
                    "Failed to open process stdin",
                    "プロセスの標準入力を開けませんでした",
                    "프로세스 표준 입력을 열 수 없습니다",
                )),
            );
        };
        if let Err(err) = input.write_all(&bytes).await
            && !is_pipe_closed(&err)
        {
            return (
                "failed",
                Some(msg(
                    "写入标准输入失败",
                    "Failed to write JSON to stdin",
                    "標準入力への書き込みに失敗しました",
                    "표준 입력 쓰기에 실패했습니다",
                )),
            );
        }
        drop(input);
        match child.wait().await {
            Ok(s) if s.success() => ("ok", None),
            Ok(s) => {
                if let Some(code) = s.code() {
                    let c = code.to_string();
                    (
                        "failed",
                        Some(msgf(
                            "进程退出码 {}",
                            "Process exited with code {}",
                            "終了コード {}",
                            "종료 코드 {}",
                            &[&c],
                        )),
                    )
                } else {
                    (
                        "failed",
                        Some(msg(
                            "进程被信号终止",
                            "Process terminated by signal",
                            "シグナルにより終了しました",
                            "시그널로 인해 종료되었습니다",
                        )),
                    )
                }
            }
            Err(_) => (
                "failed",
                Some(msg(
                    "等待进程退出失败",
                    "Failed while waiting for process",
                    "プロセス終了待機に失敗しました",
                    "프로세스 종료 대기에 실패했습니다",
                )),
            ),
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
            _ = cancel.changed() => ("cancelled", None),
            _ = sleep_until => (
                "timed_out",
                Some(msg(
                    "手动测试在 10 秒内未退出",
                    "Manual test did not exit within 10s",
                    "手動テストが 10 秒以内に終了しませんでした",
                    "수동 테스트가 10초 이내에 종료되지 않았습니다",
                )),
            ),
            status = &mut wait_child => status,
        };
    };

    let mut deadlines = CommandDeadlines::new(Instant::now(), budget);
    let mut events_open = true;
    loop {
        if *cancel.borrow() {
            return ("cancelled", None);
        }
        let next = match deadlines.update(query(), Instant::now()) {
            Ok(next) => next,
            Err(status) => {
                let detail = (status == "timed_out").then(|| deadlines.timeout_detail());
                return (status, detail);
            }
        };
        tokio::select! {
            biased;
            _ = cancel.changed() => return ("cancelled", None),
            _ = tokio::time::sleep_until(tokio::time::Instant::from_std(next)) => {}
            status = &mut wait_child => return status,
            changed = events.changed(), if events_open => {
                events_open = changed.is_ok();
            }
        }
    }
}

#[cfg(test)]
mod phase4b_deadlines {
    use super::*;
    use HookTaskLifecycle::*;

    fn deadlines(now: Instant) -> CommandDeadlines {
        CommandDeadlines::new(
            now,
            CommandBudget {
                test_deadline: None,
                claim_grace: Duration::from_secs(60),
                finish_grace: Duration::from_secs(15),
            },
        )
    }

    #[test]
    fn committed_claim_wins_delay_but_not_late_claim_or_repeated_events() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let active = |s| Active {
            claimed_at: at(s),
            timeout_sec: 300,
        };
        let mut timer = deadlines(start);
        assert_eq!(timer.update(Queued, at(59)), Ok(at(60)));
        assert_eq!(timer.update(active(59), at(61)), Ok(at(419)));
        assert_eq!(timer.update(active(59), at(418)), Ok(at(419)));
        assert_eq!(timer.update(active(59), at(419)), Err("timed_out"));
        for s in [60, 61] {
            assert_eq!(deadlines(start).update(active(s), at(62)), Err("timed_out"));
        }
        assert_eq!(deadlines(start).update(Queued, at(60)), Err("timed_out"));
        let long = Active {
            claimed_at: at(10),
            timeout_sec: u64::MAX,
        };
        assert_eq!(deadlines(start).update(long, at(12)), Ok(at(1810)));
    }

    #[test]
    fn coalesced_requeue_gets_one_grace_even_on_claim_deadline() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut timer = deadlines(start);
        assert_eq!(timer.update(Superseded, at(60)), Ok(at(75)));
        assert_eq!(timer.update(Superseded, at(65)), Ok(at(75)));
        let active = Active {
            claimed_at: at(61),
            timeout_sec: 300,
        };
        assert_eq!(timer.update(active, at(74)), Ok(at(75)));
        assert_eq!(timer.update(active, at(75)), Err("timed_out"));
        assert_eq!(timer.update(StopNow, at(75)), Err("cancelled"));
        let mut timer = deadlines(start);
        assert_eq!(timer.update(GracefulFinish, at(59)), Ok(at(74)));
        assert_eq!(timer.update(GracefulFinish, at(74)), Err("timed_out"));
    }

    #[test]
    fn command_environment_and_pipe_errors() {
        let mut cmd = tokio::process::Command::new("fixture");
        cmd.env("MUSE_TEST_SECRET", "dummy");
        configure_hook_env(&mut cmd, |key| {
            Some(
                match key {
                    "HTTP_PROXY" | "http_proxy" => "http://proxy.invalid/private/../",
                    "HTTPS_PROXY" | "https_proxy" => "HTTPS://PROXY.INVALID:8443",
                    "PATH" => "test-path",
                    _ => return None,
                }
                .into(),
            )
        });
        let vars = cmd
            .as_std()
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().to_ascii_lowercase(),
                    v.unwrap().to_string_lossy().into_owned(),
                )
            })
            .collect::<HashMap<_, _>>();
        assert_eq!(vars.len(), 2);
        assert_eq!(vars["https_proxy"], "https://proxy.invalid:8443/");
        assert_eq!(vars["path"], "test-path");
        assert!(is_pipe_closed(&std::io::ErrorKind::BrokenPipe.into()));
        assert!(!is_pipe_closed(
            &std::io::ErrorKind::PermissionDenied.into()
        ));
        for code in [232, 233] {
            assert_eq!(
                is_pipe_closed(&std::io::Error::from_raw_os_error(code)),
                cfg!(windows)
            );
        }
        let unclaim = deadlines(Instant::now());
        assert!(!unclaim.timeout_detail().is_empty());
    }

    #[tokio::test]
    async fn webhook_invalid_url_and_closed_port_populate_sanitized_detail() {
        let (status, detail) = webhook(
            "http://example.com:8080/hook",
            &EnqueueHookPayload::sample(),
        )
        .await;
        assert_eq!(status, "failed");
        assert!(detail.is_some());

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let (status2, detail2) = webhook(
            &format!("http://127.0.0.1:{port}/hook"),
            &EnqueueHookPayload::sample(),
        )
        .await;
        assert_eq!(status2, "failed");
        assert!(detail2.is_some());
    }
}
