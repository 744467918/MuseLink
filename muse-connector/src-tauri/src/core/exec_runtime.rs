//! 受控命令执行运行时：异步作业、短等待直返、桌面通用审批队列、项目级会话授权与资源回收。

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::access::{ERR_NOT_AUTHORIZED, ERR_PROTECTED, Operation};
use super::access_runtime::AccessRuntime;
use super::agent_tokens::AgentPrincipal;
use super::audit::{Audit, AuditEntry, now_iso};
use super::config::{
    DEFAULT_EXEC_CONCURRENCY_LIMIT, MAX_EXEC_CONCURRENCY_LIMIT, MIN_EXEC_CONCURRENCY_LIMIT,
};
use super::exec_policy::{
    DEFAULT_WAIT_MS, ExecMode, ExecRequest, MAX_WAIT_MS, RiskTier, ValidatedExec,
    evaluate_in_workspace, validate_request,
};
use super::sandbox::{self, SandboxBackend};
use super::scheduled_grants::ScheduledGrantRuntime;
use super::token;

const MAX_PENDING_APPROVALS: usize = 24;
const MAX_PENDING_APPROVALS_PER_TOKEN: usize = 8;
const MAX_RETAINED_JOBS: usize = 64;
const MAX_RECENT_EXECS: usize = 30;
const JOB_RETENTION: Duration = Duration::from_secs(15 * 60);
pub(crate) const APPROVAL_TTL_LOCAL_SECS: u64 = 180;
pub(crate) const APPROVAL_TTL_REMOTE_SECS: u64 = 180;
pub(crate) const MIN_TIMED_GRANT_SECS: u64 = 60;
pub(crate) const MAX_TIMED_GRANT_FULL_SECS: u64 = 3 * 24 * 60 * 60;
pub(crate) const MAX_TIMED_GRANT_SANDBOX_SECS: u64 = 7 * 24 * 60 * 60;
pub(crate) const TIMED_GRANT_LONG_SANDBOX_THRESHOLD_SECS: u64 = 24 * 60 * 60;
const TIMED_GRANT_EXPIRY_POLL_SLICE: Duration = Duration::from_secs(30);
const SESSION_TTL: Duration = Duration::from_secs(4 * 60 * 60);
const EXPIRED_SESSION_RETENTION: Duration = Duration::from_secs(30 * 60);
const MAX_RECENT_EXPIRED_SESSIONS: usize = 16;
pub(crate) const MAX_STREAM_BYTES: usize = 128 * 1024;
pub(crate) const MAX_STATUS_WAIT_MS: u64 = 25_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecJobStatus {
    AwaitingApproval,
    Running,
    Completed,
    Failed,
    TimedOut,
    Cancelled,
    Denied,
    Expired,
}

impl ExecJobStatus {
    pub(crate) fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed
                | Self::Failed
                | Self::TimedOut
                | Self::Cancelled
                | Self::Denied
                | Self::Expired
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    AllowOnce,
    AllowSession,
    Deny,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimedGrantTier {
    /// 档位 2：仅自动放行沙箱内 Session 级命令（Always 与 unsandboxed 仍需人工确认）。
    Sandbox,
    /// 档位 3：限时内自动放行该令牌的全部高风险及 unsandboxed 命令（仅存内存，随时可一键收回）。
    Full,
}

pub(crate) enum TimedRevokeTarget<'a> {
    Selected(&'a [String]),
    All,
}

const ALL_LANGUAGES: [crate::profile::Language; 4] = [
    crate::profile::Language::Chinese,
    crate::profile::Language::English,
    crate::profile::Language::Japanese,
    crate::profile::Language::Korean,
];

fn full_single_token_error_in(lang: crate::profile::Language) -> &'static str {
    lang.text(
        "完全放行仅支持逐个 Muse 令牌单独开启",
        "Full auto-approve can only be enabled for one Muse token at a time",
        "完全自動承認は Muse トークンごとに 1 つずつ有効にする必要があります",
        "전체 자동 승인은 Muse 토큰마다 하나씩만 활성화할 수 있습니다",
    )
}

fn full_other_token_active_error_in(lang: crate::profile::Language) -> &'static str {
    lang.text(
        "已有其他 Muse 开启了完全放行，请先撤销后再开启",
        "Another Muse already has an active Full grant. Revoke it first.",
        "別の Muse で完全自動承認が有効です。先に取り消してください",
        "다른 Muse에 전체 허용이 이미 활성화되어 있습니다. 먼저 회수하세요",
    )
}

pub(crate) fn full_single_token_error() -> String {
    full_single_token_error_in(crate::profile::current_language()).to_owned()
}

pub(crate) fn full_other_token_active_error() -> String {
    full_other_token_active_error_in(crate::profile::current_language()).to_owned()
}

pub(crate) fn is_full_single_token_error(msg: &str) -> bool {
    ALL_LANGUAGES
        .iter()
        .any(|&lang| full_single_token_error_in(lang) == msg)
}

pub(crate) fn is_full_other_token_active_error(msg: &str) -> bool {
    ALL_LANGUAGES
        .iter()
        .any(|&lang| full_other_token_active_error_in(lang) == msg)
}

#[cfg(test)]
pub(crate) fn full_grant_error_variants_for_test() -> ([&'static str; 4], [&'static str; 4]) {
    (
        ALL_LANGUAGES.map(full_single_token_error_in),
        ALL_LANGUAGES.map(full_other_token_active_error_in),
    )
}

impl TimedGrantTier {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Sandbox => "sandbox",
            Self::Full => "full",
        }
    }

    pub(crate) fn max_duration_secs(self) -> u64 {
        match self {
            Self::Sandbox => MAX_TIMED_GRANT_SANDBOX_SECS,
            Self::Full => MAX_TIMED_GRANT_FULL_SECS,
        }
    }

    pub(crate) fn valid_duration(self, seconds: u64) -> bool {
        (MIN_TIMED_GRANT_SECS..=self.max_duration_secs()).contains(&seconds)
    }

    pub(crate) fn requires_configured_pin(self, duration_sec: u64) -> bool {
        self == Self::Full && duration_sec > 24 * 60 * 60
    }

    pub(crate) fn requires_remote_pin(self, duration_sec: u64) -> bool {
        matches!(self, Self::Full)
            || (matches!(self, Self::Sandbox)
                && duration_sec > TIMED_GRANT_LONG_SANDBOX_THRESHOLD_SECS)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApprovalActor {
    LocalDesktop,
    RemoteWeb {
        device_id: String,
        label: String,
    },
    TimedGrant {
        tier: TimedGrantTier,
        grant_id: String,
    },
}

impl ApprovalActor {
    pub(crate) fn audit_label(&self) -> String {
        match self {
            Self::LocalDesktop => "desktop:local".to_owned(),
            Self::RemoteWeb { device_id, label } => {
                let clean_label: String =
                    label.chars().filter(|c| !c.is_control()).take(32).collect();
                if clean_label.trim().is_empty() {
                    format!("remote_web:{device_id}")
                } else {
                    format!("remote_web:{} ({device_id})", clean_label.trim())
                }
            }
            Self::TimedGrant { tier, grant_id } => {
                format!("timed_grant:{}:{grant_id}", tier.as_str())
            }
        }
    }

    pub(crate) fn client_tag(&self) -> &'static str {
        match self {
            Self::LocalDesktop => "desktop",
            Self::RemoteWeb { .. } => "remote_web",
            Self::TimedGrant { .. } => "timed_grant",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ExecApprovalHint {
    pub id: String,
    pub tier: RiskTier,
    pub risk_tags: Vec<&'static str>,
    pub expires_in_sec: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ExecJobView {
    pub job_id: String,
    pub status: ExecJobStatus,
    pub sandboxed: bool,
    pub tier: RiskTier,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox_hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poll_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_action: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval: Option<ExecApprovalHint>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ApprovalView {
    pub id: String,
    pub job_id: String,
    pub kind: &'static str,
    pub token_id: String,
    pub muse_name: Option<String>,
    pub previous_muse_name: Option<String>,
    pub token_note: String,
    pub token_hint: String,
    pub tier: RiskTier,
    pub allow_session: bool,
    pub root: String,
    pub cwd: String,
    pub workspace_path: String,
    pub mode: ExecMode,
    pub command: String,
    pub sandboxed: bool,
    pub risk_tags: Vec<&'static str>,
    pub reason: Option<String>,
    pub created_at: String,
    pub expires_at_ms: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionGrantView {
    pub token_id: String,
    pub token_label: String,
    pub workspace_path: String,
    pub expires_at_ms: u64,
    pub expired: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct RunningJobView {
    pub job_id: String,
    pub command: String,
    pub workspace_path: String,
    pub started_at_ms: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct TimedGrantView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule_rule_id: Option<String>,
    pub grant_id: String,
    pub token_id: String,
    pub token_label: String,
    pub tier: TimedGrantTier,
    pub duration_sec: u64,
    pub created_at: String,
    pub expires_at_ms: u64,
    pub granted_by: String,
    pub running_jobs: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub running_job_items: Vec<RunningJobView>,
    pub active_sessions: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct RevokeTimedOutcome {
    pub revoked_grants: usize,
    pub skipped_grants: usize,
    pub aborted_jobs: usize,
    pub cleared_sessions: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct RecentExecView {
    pub job_id: String,
    pub token_id: String,
    pub token_label: String,
    pub command: String,
    pub workspace_path: String,
    pub sandboxed: bool,
    pub tier: RiskTier,
    pub status: ExecJobStatus,
    pub exit_code: Option<i32>,
    pub approval_source: String,
    pub actor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expired_at: Option<String>,
    pub updated_at: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalEvent {
    Requested,
    RemoteFallback,
    Drained,
    Updated,
}

#[derive(Debug)]
pub(crate) enum ExecSubmitError {
    Disabled,
    Invalid(&'static str),
    Forbidden(&'static str),
    Busy,
    TooManyPendingApprovals,
}

struct PendingApproval {
    locally_notified: bool,
    view: ApprovalView,
    token_id: String,
    token_label: String,
    workspace_key: PathBuf,
    expires_at: Instant,
    validated: ValidatedExec,
    workspace_dir: PathBuf,
}

struct JobRecord {
    token_id: String,
    token_label: String,
    workspace_key: PathBuf,
    workspace_display: String,
    id: String,
    status: ExecJobStatus,
    sandboxed: bool,
    tier: RiskTier,
    root: String,
    cwd_rel: String,
    command: String,
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
    truncated: bool,
    duration_ms: Option<u64>,
    error: Option<String>,
    approval_id: Option<String>,
    risk_tags: Vec<&'static str>,
    approval_expires: Option<(Instant, u64)>,
    started_at_ms: u64,
    updated_at: Instant,
    cancel_flag: Arc<AtomicBool>,
    done_signal: Arc<(Mutex<bool>, Condvar)>,
    state_tx: tokio::sync::watch::Sender<u64>,
}

impl JobRecord {
    fn approval_deadline(&self) -> Option<Instant> {
        let (mono, wall) = self.approval_expires?;
        let now = Instant::now();
        Some(now + remaining(mono, wall, now, now_epoch_ms()))
    }

    fn view(&self) -> ExecJobView {
        let approval = if self.status == ExecJobStatus::AwaitingApproval {
            self.approval_id.as_ref().map(|id| ExecApprovalHint {
                id: id.clone(),
                tier: self.tier,
                risk_tags: self.risk_tags.clone(),
                expires_in_sec: self
                    .approval_deadline()
                    .map(|exp| {
                        exp.saturating_duration_since(Instant::now())
                            .as_millis()
                            .div_ceil(1000) as u64
                    })
                    .unwrap_or(0),
            })
        } else {
            None
        };
        let retry_after_ms = match self.status {
            ExecJobStatus::AwaitingApproval => Some(2_000),
            ExecJobStatus::Running => Some(1_500),
            _ => None,
        };
        let (poll_url, next_action) = match self.status {
            ExecJobStatus::AwaitingApproval | ExecJobStatus::Running => (
                Some(format!("/agent/v1/exec/{}?wait_ms=20000", self.id)),
                Some("poll_until_terminal"),
            ),
            _ => (None, None),
        };
        let sandbox_hint = detect_sandbox_subprocess_hint(
            self.sandboxed,
            self.status,
            self.exit_code,
            &self.stdout,
            &self.stderr,
        );
        ExecJobView {
            job_id: self.id.clone(),
            status: self.status,
            sandboxed: self.sandboxed,
            tier: self.tier,
            exit_code: self.exit_code,
            stdout: self.stdout.clone(),
            stderr: self.stderr.clone(),
            truncated: self.truncated,
            duration_ms: self.duration_ms,
            error: self.error.clone(),
            sandbox_hint,
            retry_after_ms,
            poll_url,
            next_action,
            approval,
        }
    }
}

struct SessionEntry {
    token_id: String,
    token_label: String,
    root: String,
    cwd: String,
    display_path: String,
    expires_at: Instant,
    expires_at_ms: u64,
}

struct TimedGrantEntry {
    schedule_rule_id: Option<String>,
    executed_job_count: u64,
    scheduled_start_ms: i64,
    grant_id: String,
    token_id: String,
    token_label: String,
    scope_fingerprint: String,
    tier: TimedGrantTier,
    duration_sec: u64,
    created_at: String,
    expires_at: Instant,
    expires_at_ms: u64,
    granted_by: String,
}

// Use the earlier of monotonic and wall-clock deadlines: monotonic defends
// against clock rollback, wall clock covers hosts whose monotonic clock pauses
// during sleep/hibernation.
fn remaining(deadline: Instant, wall_deadline: u64, now: Instant, wall_ms: u64) -> Duration {
    let mono = deadline.saturating_duration_since(now);
    if wall_deadline == 0 {
        mono
    } else {
        mono.min(Duration::from_millis(wall_deadline.saturating_sub(wall_ms)))
    }
}

fn visible_expiry_at(deadline: Instant, wall_deadline: u64, now: Instant, wall_ms: u64) -> u64 {
    let left_ms = remaining(deadline, wall_deadline, now, wall_ms)
        .as_millis()
        .min(u64::MAX as u128) as u64;
    wall_ms.saturating_add(left_ms)
}

impl TimedGrantEntry {
    fn is_expired(&self, now: Instant, wall_ms: u64) -> bool {
        remaining(self.expires_at, self.expires_at_ms, now, wall_ms).is_zero()
    }
}

struct ExpiredTimedGrantAudit {
    schedule_rule_id: Option<String>,
    executed_job_count: u64,
    scheduled_start_ms: i64,
    grant_id: String,
    token_id: String,
    token_label: String,
    tier: TimedGrantTier,
    duration_sec: u64,
    created_at: String,
    expired_at: String,
}

struct ExpiredApprovalAudit {
    approval_id: String,
    job_id: String,
    root: String,
    cwd_rel: String,
    token_id: String,
    token_label: String,
    created_at: String,
    expired_at: String,
}

struct PruneOutcome {
    drained: bool,
    changed: bool,
    expired_approvals: Vec<ExpiredApprovalAudit>,
    expired_timed_grants: Vec<ExpiredTimedGrantAudit>,
}

#[derive(Default)]
struct State {
    jobs: HashMap<String, JobRecord>,
    approvals: HashMap<String, PendingApproval>,
    sessions: HashMap<(String, PathBuf), SessionEntry>,
    recent_expired_sessions: VecDeque<(Instant, SessionGrantView)>,
    timed_grants: HashMap<String, TimedGrantEntry>,
    recent_execs: VecDeque<RecentExecView>,
}

impl State {
    fn running_count(&self) -> usize {
        self.jobs
            .values()
            .filter(|j| j.status == ExecJobStatus::Running)
            .count()
    }

    fn push_recent(&mut self, item: RecentExecView) {
        if let Some(existing) = self
            .recent_execs
            .iter_mut()
            .find(|r| r.job_id == item.job_id)
        {
            *existing = item;
            return;
        }
        self.recent_execs.push_front(item);
        while self.recent_execs.len() > MAX_RECENT_EXECS {
            self.recent_execs.pop_back();
        }
    }

    /// 返回清理后的状态变更与需要落盘的过期审批审计记录。
    fn prune_locked(&mut self, now: Instant) -> PruneOutcome {
        self.prune_at(now, now_epoch_ms())
    }

    fn prune_at(&mut self, now: Instant, wall_ms: u64) -> PruneOutcome {
        let mut drained = false;
        let mut changed = false;
        let mut expired_approvals = Vec::new();
        let had_approvals = !self.approvals.is_empty();
        let expired_ids: Vec<String> = self
            .approvals
            .iter()
            .filter(|(_, a)| remaining(a.expires_at, a.view.expires_at_ms, now, wall_ms).is_zero())
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired_ids {
            if let Some(pending) = self.approvals.remove(&id)
                && let Some(job) = self.jobs.get_mut(&pending.view.job_id)
                && job.status == ExecJobStatus::AwaitingApproval
            {
                changed = true;
                let expired_at = now_iso();
                job.status = ExecJobStatus::Expired;
                job.error = Some("approval timed out".into());
                job.updated_at = now;
                signal_done(&job.done_signal);
                bump_state(&job.state_tx);
                self.push_recent(RecentExecView {
                    job_id: pending.view.job_id.clone(),
                    token_id: pending.token_id.clone(),
                    token_label: pending.token_label.clone(),
                    command: pending.view.command.clone(),
                    workspace_path: pending.view.workspace_path.clone(),
                    sandboxed: pending.view.sandboxed,
                    tier: pending.view.tier,
                    status: ExecJobStatus::Expired,
                    exit_code: None,
                    approval_source: "expired".into(),
                    actor: Some("expired".into()),
                    created_at: Some(pending.view.created_at.clone()),
                    expired_at: Some(expired_at.clone()),
                    updated_at: expired_at.clone(),
                });
                expired_approvals.push(ExpiredApprovalAudit {
                    approval_id: id,
                    job_id: pending.view.job_id,
                    root: pending.view.root,
                    cwd_rel: pending.view.cwd,
                    token_id: pending.token_id,
                    token_label: pending.token_label,
                    created_at: pending.view.created_at,
                    expired_at,
                });
            }
        }
        if had_approvals && self.approvals.is_empty() {
            drained = true;
        }
        let expired_session_keys: Vec<(String, PathBuf)> = self
            .sessions
            .iter()
            .filter(|(_, entry)| {
                remaining(entry.expires_at, entry.expires_at_ms, now, wall_ms).is_zero()
            })
            .map(|(k, _)| k.clone())
            .collect();
        for key in expired_session_keys {
            if let Some(entry) = self.sessions.remove(&key) {
                changed = true;
                self.recent_expired_sessions.retain(|(_, s)| {
                    !(s.token_id == entry.token_id && s.workspace_path == entry.display_path)
                });
                let displayed_expiry = if entry.expires_at_ms > 0 {
                    entry.expires_at_ms.min(wall_ms)
                } else {
                    wall_ms
                };
                self.recent_expired_sessions.push_front((
                    now,
                    SessionGrantView {
                        token_id: entry.token_id,
                        token_label: entry.token_label,
                        workspace_path: entry.display_path,
                        expires_at_ms: displayed_expiry,
                        expired: true,
                    },
                ));
                while self.recent_expired_sessions.len() > MAX_RECENT_EXPIRED_SESSIONS {
                    self.recent_expired_sessions.pop_back();
                }
            }
        }
        let expired_retained_before = self.recent_expired_sessions.len();
        self.recent_expired_sessions.retain(|(recorded_at, _)| {
            now.duration_since(*recorded_at) <= EXPIRED_SESSION_RETENTION
        });
        if self.recent_expired_sessions.len() != expired_retained_before {
            changed = true;
        }
        let expired_grant_keys: Vec<String> = self
            .timed_grants
            .iter()
            .filter(|(_, entry)| entry.is_expired(now, wall_ms))
            .map(|(k, _)| k.clone())
            .collect();
        let mut expired_timed_grants = Vec::new();
        for key in expired_grant_keys {
            if let Some(entry) = self.timed_grants.remove(&key) {
                changed = true;
                expired_timed_grants.push(ExpiredTimedGrantAudit {
                    schedule_rule_id: entry.schedule_rule_id,
                    executed_job_count: entry.executed_job_count,
                    scheduled_start_ms: entry.scheduled_start_ms,
                    grant_id: entry.grant_id,
                    token_id: entry.token_id,
                    token_label: entry.token_label,
                    tier: entry.tier,
                    duration_sec: entry.duration_sec,
                    created_at: entry.created_at,
                    expired_at: now_iso(),
                });
            }
        }

        let expired_jobs: Vec<String> = self
            .jobs
            .iter()
            .filter(|(_, j)| {
                j.status.is_terminal() && now.duration_since(j.updated_at) > JOB_RETENTION
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired_jobs {
            self.jobs.remove(&id);
        }
        while self.jobs.len() > MAX_RETAINED_JOBS {
            let oldest = self
                .jobs
                .iter()
                .filter(|(_, j)| j.status.is_terminal())
                .min_by_key(|(_, j)| j.updated_at)
                .map(|(id, _)| id.clone());
            match oldest {
                Some(id) => {
                    self.jobs.remove(&id);
                }
                None => break,
            }
        }
        PruneOutcome {
            drained,
            changed,
            expired_approvals,
            expired_timed_grants,
        }
    }
}

fn signal_done(signal: &Arc<(Mutex<bool>, Condvar)>) {
    let (lock, cv) = &**signal;
    if let Ok(mut done) = lock.lock() {
        *done = true;
        cv.notify_all();
    }
}

fn bump_state(tx: &tokio::sync::watch::Sender<u64>) {
    tx.send_modify(|seq| *seq = seq.wrapping_add(1));
}

pub(crate) const ERR_GRANT_CHANGED: &str = "grant_changed";

#[derive(Default)]
pub(crate) struct ExecViews {
    pub pending_approvals: Vec<ApprovalView>,
    pub sessions: Vec<SessionGrantView>,
    pub timed_grants: Vec<TimedGrantView>,
    pub recent_execs: Vec<RecentExecView>,
    pub server_now_ms: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GrantExpectation {
    run_id: String,
    targets: HashMap<String, ExpectedGrant>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpectedGrant {
    grant_version: String,
    grant_id: Option<String>,
}

struct CapabilityState {
    preferred_enabled: bool,
    probe: sandbox::SandboxProbe,
    /// Monotonic ticket for in-flight or applied probes.
    probe_ticket: u64,
    /// Ticket corresponding to the currently applied `probe`.
    applied_ticket: u64,
    /// True while an automatic failure-triggered recheck is in flight.
    recheck_in_flight: bool,
}

pub(crate) struct ExecRuntime {
    schedules: OnceLock<Weak<ScheduledGrantRuntime>>,
    // Serialize desktop PIN changes with the mandatory check for extended
    // remote Full grants. Never take this gate from inside the job state lock.
    pub(crate) remote_pin_gate: Mutex<()>,
    pub(crate) run_id: String,
    access: Arc<AccessRuntime>,
    home: PathBuf,
    temp_root: PathBuf,
    /// Keeps preference, cached probe, and probe tickets under a single lock so
    /// workers read `(enabled, probe, applied_ticket)` atomically and `apply_probe`
    /// drops the lock before running `abort_all` or notifier callbacks.
    capability: RwLock<CapabilityState>,
    approval_ttl_secs: AtomicU64,
    exec_concurrency_limit: AtomicUsize,
    exec_memory_limit_mb: RwLock<Option<u64>>,
    state: Mutex<State>,
    audit: OnceLock<AuditHandle>,
    notifier: OnceLock<Arc<dyn Fn(ApprovalEvent) + Send + Sync>>,
    events_tx: tokio::sync::watch::Sender<u64>,
    expiry_watcher: Mutex<Option<tokio::task::AbortHandle>>,
}

impl Drop for ExecRuntime {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.expiry_watcher.lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
    }
}

#[derive(Clone)]
struct AuditHandle {
    audit: Arc<dyn AuditSink>,
}

pub(crate) trait AuditSink: Send + Sync {
    fn record_exec(&self, entry: AuditEntry);
    fn redact(&self, text: &str) -> String;
}

impl AuditSink for Audit {
    fn record_exec(&self, entry: AuditEntry) {
        self.record(&entry);
    }
    fn redact(&self, text: &str) -> String {
        self.redact_text(text)
    }
}

fn authorized_workspace_for(
    access: &AccessRuntime,
    principal: &AgentPrincipal,
    root: &str,
    cwd: &str,
) -> Result<(PathBuf, bool), ExecSubmitError> {
    if !principal.allows_exec() {
        return Err(ExecSubmitError::Forbidden(ERR_NOT_AUTHORIZED));
    }
    if access.is_network_root_alias(root) {
        return Err(ExecSubmitError::Forbidden(
            "command execution is not supported on network folders",
        ));
    }
    // 1) 校验工作目录归属已授权范围（至少具备 Read 权限且不能位于 protected 凭证目录内）
    let resolved = access
        .resolve_agent_file_for(principal, Operation::Read, root, cwd)
        .map_err(|err| match err {
            ERR_NOT_AUTHORIZED
            | ERR_PROTECTED
            | super::access::ERR_REPARSE
            | super::path_guard::ERR_UNKNOWN_ROOT => ExecSubmitError::Forbidden(err),
            _ => ExecSubmitError::Invalid(err),
        })?;
    if super::access::is_network_path(&resolved.root)
        || super::access::is_network_path(&resolved.path)
    {
        return Err(ExecSubmitError::Forbidden(
            "command execution is not supported on network folders",
        ));
    }
    if !resolved.path.is_dir() {
        return Err(ExecSubmitError::Invalid("cwd is not an existing directory"));
    }
    // 严禁将整块盘符根目录作为执行工作区（避免写受限沙箱扩到整块磁盘）
    if super::access::is_drive_root(&resolved.path) {
        return Err(ExecSubmitError::Forbidden(
            "cannot execute directly on a drive root; specify an existing subfolder in cwd (for example from GET /agent/v1/locations/desktop or GET /agent/v1/list) and retry",
        ));
    }

    // 检查目标工作目录是否落在敏感写保护目录内（仍可触发 Tier 3 单次确认）
    let sensitive_workspace = access.is_write_protected_path(&resolved.path);
    // 若非敏感目录，还必须拥有该目录的写权限或显式授权（防止只读授权被执行绕过）
    if let Err(error) = access.resolve_agent_file_for(principal, Operation::Write, root, cwd)
        && !(sensitive_workspace && error == ERR_PROTECTED)
    {
        return Err(ExecSubmitError::Forbidden(ERR_NOT_AUTHORIZED));
    }

    Ok((resolved.path, sensitive_workspace))
}

impl ExecRuntime {
    pub(crate) fn new(home: &Path, initial_enabled: bool, access: Arc<AccessRuntime>) -> Arc<Self> {
        let (events_tx, _) = tokio::sync::watch::channel(0u64);
        let probe = sandbox::probe_sandbox();
        // 保留用户已保存的开启偏好：沙箱不可用时 effective_enabled 严格返回 false（fail-closed），
        // 待重新检测或重启沙箱可用后按原设置平滑恢复，不中断用户体验。
        Arc::new(Self {
            schedules: OnceLock::new(),
            run_id: token::generate(),
            remote_pin_gate: Mutex::new(()),
            access,
            home: home.to_path_buf(),
            temp_root: home.join("exec-tmp"),
            capability: RwLock::new(CapabilityState {
                preferred_enabled: initial_enabled,
                probe,
                probe_ticket: 0,
                applied_ticket: 0,
                recheck_in_flight: false,
            }),
            approval_ttl_secs: AtomicU64::new(APPROVAL_TTL_LOCAL_SECS),
            exec_concurrency_limit: AtomicUsize::new(DEFAULT_EXEC_CONCURRENCY_LIMIT),
            exec_memory_limit_mb: RwLock::new(None),
            state: Mutex::new(State::default()),
            audit: OnceLock::new(),
            notifier: OnceLock::new(),
            events_tx,
            expiry_watcher: Mutex::new(None),
        })
    }

    pub(crate) fn attach_schedules(&self, rt: Weak<ScheduledGrantRuntime>) {
        let _ = self.schedules.set(rt);
    }

    pub(crate) fn scheduled_grants(&self) -> Option<Arc<ScheduledGrantRuntime>> {
        self.schedules.get().and_then(Weak::upgrade)
    }

    pub(crate) fn schedule_scope(&self, id: &str) -> Option<String> {
        self.access.exec_scope_fingerprint(id)
    }

    pub(crate) fn schedule_label(&self, id: &str) -> String {
        self.access
            .principal_by_id(id)
            .map(|p| p.display_label())
            .unwrap_or_default()
    }

    pub(crate) fn schedule_audit(&self, summary: &str, warning: bool) {
        self.audit_exec(
            "system",
            "/internal/scheduled-grants",
            "",
            "",
            summary,
            if warning { 409 } else { 200 },
            None,
            None,
            Some(if warning { "warning" } else { "scheduler" }),
        );
    }

    fn window_finished(&self, entry: &TimedGrantEntry) {
        if let Some(id) = &entry.schedule_rule_id
            && let Some(rt) = self.scheduled_grants()
        {
            rt.on_window_finished(
                id.clone(),
                entry.executed_job_count,
                entry.scheduled_start_ms,
            );
        }
    }

    pub(crate) fn prune_scheduled(&self, instant: Instant, wall: i64) {
        let outcome = {
            let mut state = self.state.lock().unwrap();
            if !state
                .timed_grants
                .values()
                .any(|g| g.schedule_rule_id.is_some())
            {
                return;
            }
            state.prune_at(instant, wall.max(0) as u64)
        };
        self.finish_prune(outcome);
    }

    pub(crate) fn revoke_scheduled(self: &Arc<Self>, rule: Option<&str>, abort: bool) {
        let ids = self
            .state
            .lock()
            .unwrap()
            .timed_grants
            .values()
            .filter(|g| {
                g.schedule_rule_id
                    .as_deref()
                    .is_some_and(|id| rule.is_none_or(|target| target == id))
            })
            .map(|g| g.grant_id.clone())
            .collect::<Vec<_>>();
        if !ids.is_empty() {
            self.revoke_timed_grants(
                TimedRevokeTarget::Selected(&ids),
                abort,
                false,
                ApprovalActor::LocalDesktop,
            );
        }
    }

    pub(crate) fn activate_scheduled_grant(
        self: &Arc<Self>,
        rule_id: &str,
        token_id: &str,
        tier: TimedGrantTier,
        duration_sec: u64,
        expected: &str,
        start_ms: i64,
    ) -> Result<(), &'static str> {
        let rt = self.scheduled_grants().ok_or("offline")?;
        let guard = self.access.legacy_requests.read().unwrap();
        if self.schedule_scope(token_id).as_deref() != Some(expected) {
            return Err("scope_changed");
        }
        let token_label = self.schedule_label(token_id);
        let grant_id = format!("tmg_{}", &token::generate()[..16]);
        let mut state = self.state.lock().unwrap();
        let now = Instant::now();
        let wall = now_epoch_ms();
        let end = start_ms as u64 + duration_sec * 1000;
        let outcome = state.prune_at(now, wall);
        let result = if !self.is_enabled() || !rt.allows(start_ms) {
            Err("offline")
        } else if wall < start_ms as u64 || wall >= end || wall - start_ms as u64 > 60000 {
            Err("late")
        } else if state.timed_grants.contains_key(token_id)
            || (tier == TimedGrantTier::Full
                && state
                    .timed_grants
                    .values()
                    .any(|g| g.tier == TimedGrantTier::Full))
        {
            Err("active_grant_conflict")
        } else {
            state.timed_grants.insert(
                token_id.to_owned(),
                TimedGrantEntry {
                    grant_id,
                    token_id: token_id.to_owned(),
                    token_label,
                    scope_fingerprint: expected.to_owned(),
                    tier,
                    duration_sec,
                    created_at: now_iso(),
                    expires_at: now + Duration::from_millis(end - wall),
                    expires_at_ms: end,
                    granted_by: format!("scheduled:{rule_id}"),
                    schedule_rule_id: Some(rule_id.to_owned()),
                    executed_job_count: 0,
                    scheduled_start_ms: start_ms,
                },
            );
            Ok(())
        };
        drop(state);
        drop(guard);
        self.finish_prune(outcome);
        if result.is_ok() {
            self.schedule_expiry();
            self.notify(ApprovalEvent::Updated);
        }
        result
    }

    fn clear_expiry_watcher(&self) {
        if let Ok(mut guard) = self.expiry_watcher.lock()
            && {
                let state = self.state.lock().unwrap();
                state.timed_grants.is_empty()
                    && state.approvals.is_empty()
                    && state.sessions.is_empty()
            }
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
    }

    fn schedule_expiry(self: &Arc<Self>) {
        let mut guard = self.expiry_watcher.lock().unwrap();
        let weak: Weak<ExecRuntime> = Arc::downgrade(self);
        let task = tauri::async_runtime::spawn(async move {
            loop {
                let Some(runtime) = weak.upgrade() else {
                    return;
                };
                let (next_sleep, outcome) = {
                    let mut state = runtime.state.lock().unwrap();
                    let now = Instant::now();
                    let wall_ms = now_epoch_ms();
                    let outcome = state.prune_at(now, wall_ms);
                    let next = state
                        .timed_grants
                        .values()
                        .map(|g| (g.expires_at, g.expires_at_ms))
                        .chain(
                            state
                                .approvals
                                .values()
                                .map(|a| (a.expires_at, a.view.expires_at_ms)),
                        )
                        .chain(
                            state
                                .sessions
                                .values()
                                .map(|s| (s.expires_at, s.expires_at_ms)),
                        )
                        .map(|(deadline, wall)| remaining(deadline, wall, now, wall_ms))
                        .min();
                    (next, outcome)
                };
                runtime.finish_prune(outcome);
                let Some(wait) = next_sleep else {
                    return;
                };
                let slice = wait
                    .min(TIMED_GRANT_EXPIRY_POLL_SLICE)
                    .max(Duration::from_millis(250));
                drop(runtime);
                tokio::time::sleep(slice).await;
            }
        });
        if let Some(old) = guard.replace(task.inner().abort_handle()) {
            old.abort();
        }
    }

    pub(crate) fn set_remote_approval_ttl(&self, remote_enabled: bool) {
        self.approval_ttl_secs.store(
            if remote_enabled {
                APPROVAL_TTL_REMOTE_SECS
            } else {
                APPROVAL_TTL_LOCAL_SECS
            },
            Ordering::Release,
        );
    }

    pub(crate) fn approval_ttl(&self) -> Duration {
        Duration::from_secs(self.approval_ttl_secs.load(Ordering::Acquire))
    }

    pub(crate) fn set_exec_concurrency_limit(&self, limit: usize) {
        self.exec_concurrency_limit.store(
            limit.clamp(MIN_EXEC_CONCURRENCY_LIMIT, MAX_EXEC_CONCURRENCY_LIMIT),
            Ordering::Release,
        );
    }

    pub(crate) fn exec_concurrency_limit(&self) -> usize {
        self.exec_concurrency_limit.load(Ordering::Acquire)
    }

    pub(crate) fn set_exec_memory_limit_mb(&self, limit_mb: Option<u64>) {
        *self.exec_memory_limit_mb.write().unwrap() = limit_mb;
    }

    pub(crate) fn exec_memory_limit_mb(&self) -> Option<u64> {
        *self.exec_memory_limit_mb.read().unwrap()
    }

    pub(crate) fn event_sequence(&self) -> u64 {
        *self.events_tx.borrow()
    }

    pub(crate) fn subscribe_events(&self) -> tokio::sync::watch::Receiver<u64> {
        self.events_tx.subscribe()
    }

    pub(crate) fn bump_external_event(&self) {
        bump_state(&self.events_tx);
    }

    pub(crate) fn capability(&self) -> (SandboxBackend, bool, bool) {
        let state = self.capability.read().unwrap();
        let backend = state.probe.backend;
        let enabled = Self::effective_enabled(state.preferred_enabled, backend);
        (backend, enabled, enabled && self.has_workspace())
    }

    fn has_workspace(&self) -> bool {
        if !self.access.agent_ready() {
            return false;
        }
        let read = self.access.agent_roots(Operation::Read).unwrap_or_default();
        self.access
            .agent_roots(Operation::Write)
            .unwrap_or_default()
            .iter()
            .any(|(alias, path)| {
                !super::access::is_network_path(path) && read.get(alias) == Some(path)
            })
    }

    pub(crate) fn available_for(&self, principal: &AgentPrincipal) -> bool {
        self.is_enabled() && self.access.principal_can_exec(principal)
    }

    pub(crate) fn attach_audit(&self, sink: Arc<dyn AuditSink>) {
        let _ = self.audit.set(AuditHandle { audit: sink });
    }

    pub(crate) fn attach_notifier(&self, notifier: Arc<dyn Fn(ApprovalEvent) + Send + Sync>) {
        let _ = self.notifier.set(notifier);
    }

    fn notify(&self, event: ApprovalEvent) {
        bump_state(&self.events_tx);
        if let Some(notifier) = self.notifier.get() {
            notifier(event);
        }
    }

    fn redact(&self, text: &str) -> String {
        self.audit
            .get()
            .map(|h| h.audit.redact(text))
            .unwrap_or_else(|| text.to_owned())
    }

    #[allow(clippy::too_many_arguments)]
    fn audit_exec(
        &self,
        client: &str,
        endpoint: &str,
        root: &str,
        cwd_rel: &str,
        summary: &str,
        code: u16,
        token_id: Option<&str>,
        token_name: Option<&str>,
        actor: Option<&str>,
    ) {
        if let Some(handle) = self.audit.get() {
            let path = if cwd_rel.is_empty() {
                summary.to_owned()
            } else {
                format!("{cwd_rel} :: {summary}")
            };
            handle.audit.record_exec(AuditEntry {
                ts: now_iso(),
                client: client.to_owned(),
                method: "POST".into(),
                endpoint: Some(endpoint.to_owned()),
                authed: true,
                root: Some(root.to_owned()),
                path: Some(path),
                code,
                bytes: None,
                search_backend: None,
                search_ms: None,
                token_id: token_id.map(str::to_owned),
                token_name: token_name.map(str::to_owned),
                actor: actor.map(str::to_owned),
                error: if code >= 400 {
                    match code {
                        408 => Some("approval_expired".into()),
                        403 => Some("denied".into()),
                        _ => None,
                    }
                } else {
                    None
                },
            });
        }
    }

    fn effective_enabled(preferred: bool, backend: SandboxBackend) -> bool {
        preferred && sandbox::platform_exec_supported() && backend != SandboxBackend::Unsupported
    }

    pub(crate) fn is_enabled(&self) -> bool {
        let state = self.capability.read().unwrap();
        Self::effective_enabled(state.preferred_enabled, state.probe.backend)
    }

    pub(crate) fn cached_probe(&self) -> Option<sandbox::SandboxProbe> {
        let state = self.capability.read().unwrap();
        (state.probe.backend != SandboxBackend::Unsupported).then(|| state.probe.clone())
    }

    fn worker_capability(&self) -> Option<(sandbox::SandboxProbe, u64)> {
        let state = self.capability.read().unwrap();
        (Self::effective_enabled(state.preferred_enabled, state.probe.backend))
            .then(|| (state.probe.clone(), state.applied_ticket))
    }

    pub(crate) fn begin_probe(&self) -> u64 {
        let mut state = self.capability.write().unwrap();
        state.probe_ticket = state.probe_ticket.wrapping_add(1);
        state.recheck_in_flight = false;
        state.probe_ticket
    }

    /// 用新的沙箱探测结果刷新缓存；探测失败时立即停用并中止运行中任务，
    /// 保留用户既有开关偏好以便沙箱恢复后按原设置平滑恢复。
    pub(crate) fn apply_probe(&self, revision: u64, probe: sandbox::SandboxProbe) -> Option<bool> {
        let backend = probe.backend;
        let previous = {
            let mut state = self.capability.write().unwrap();
            if state.probe_ticket != revision {
                return None;
            }
            let prev = state.probe.backend;
            state.probe = probe;
            state.applied_ticket = revision;
            state.recheck_in_flight = false;
            prev
        };
        if backend != previous {
            if let Some(rt) = self.scheduled_grants() {
                rt.exec_changed();
            }
            if backend == SandboxBackend::Unsupported {
                self.abort_all("sandbox unavailable");
            } else {
                self.notify(ApprovalEvent::Updated);
            }
        }
        Some(backend != SandboxBackend::Unsupported)
    }

    /// Coalesce sandbox launch failures for a given applied probe revision and schedule
    /// a single bounded-timeout background probe without livelocking when retries arrive
    /// while that probe is still running.
    fn trigger_backend_recheck(self: &Arc<Self>, observed_revision: u64) {
        let ticket = {
            let mut state = self.capability.write().unwrap();
            if state.applied_ticket != observed_revision
                || state.recheck_in_flight
                || state.probe_ticket != state.applied_ticket
            {
                return;
            }
            state.probe_ticket = state.probe_ticket.wrapping_add(1);
            state.recheck_in_flight = true;
            state.probe_ticket
        };
        let weak = Arc::downgrade(self);
        #[cfg(test)]
        let test_override = sandbox::TEST_BACKEND.get();
        #[cfg(not(test))]
        let test_override: Option<SandboxBackend> = None;
        tauri::async_runtime::spawn(async move {
            let probe = tokio::time::timeout(
                Duration::from_secs(10),
                tauri::async_runtime::spawn_blocking(move || {
                    sandbox::probe_sandbox_with_override(test_override)
                }),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_else(|| {
                sandbox::probe_sandbox_with_override(Some(SandboxBackend::Unsupported))
            });
            if let Some(runtime) = weak.upgrade() {
                let _ = runtime.apply_probe(ticket, probe);
            }
        });
    }

    pub(crate) fn set_enabled(&self, enabled: bool) {
        self.capability.write().unwrap().preferred_enabled = enabled;
        if let Some(rt) = self.scheduled_grants() {
            rt.exec_changed();
        }
        if enabled {
            self.bump_external_event();
        } else {
            self.abort_all("command execution disabled");
        }
    }

    fn record_expired_audits(&self, expired: Vec<ExpiredApprovalAudit>) {
        for item in expired {
            self.audit_exec(
                "system",
                "/internal/approval-expired",
                &item.root,
                &item.cwd_rel,
                &format!(
                    "approval_expired:{} (job={}, created_at={}, expired_at={})",
                    item.approval_id, item.job_id, item.created_at, item.expired_at
                ),
                408,
                Some(&item.token_id),
                Some(&item.token_label),
                Some("expired"),
            );
        }
    }

    fn record_expired_timed_grant_audits(&self, expired: Vec<ExpiredTimedGrantAudit>) {
        for item in expired {
            if let Some(id) = item.schedule_rule_id
                && let Some(rt) = self.scheduled_grants()
            {
                rt.on_window_finished(id, item.executed_job_count, item.scheduled_start_ms);
            }
            self.audit_exec(
                "system",
                "/internal/timed-grant-expired",
                "",
                "",
                &format!(
                    "timed_grant_expired ({}, {}s, grant={}, created_at={}, expired_at={})",
                    item.tier.as_str(),
                    item.duration_sec,
                    item.grant_id,
                    item.created_at,
                    item.expired_at
                ),
                200,
                Some(&item.token_id),
                Some(&item.token_label),
                Some("expired"),
            );
        }
    }

    fn finish_prune(&self, outcome: PruneOutcome) {
        self.record_expired_audits(outcome.expired_approvals);
        self.record_expired_timed_grant_audits(outcome.expired_timed_grants);
        if outcome.drained {
            self.notify(ApprovalEvent::Drained);
        } else if outcome.changed {
            self.notify(ApprovalEvent::Updated);
        }
    }

    pub(crate) fn request_local_fallback(&self) {
        let now = Instant::now();
        let wall_ms = now_epoch_ms();
        let needed = self.state.lock().unwrap().approvals.values().any(|a| {
            !a.locally_notified
                && !remaining(a.expires_at, a.view.expires_at_ms, now, wall_ms).is_zero()
        });
        if needed && let Some(notifier) = self.notifier.get() {
            notifier(ApprovalEvent::RemoteFallback);
        }
    }

    // Claim on the UI thread, after rechecking connectivity. The flag lives
    // exactly as long as its request and a single popup covers the whole queue.
    pub(crate) fn claim_local_prompt(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        let now = Instant::now();
        let wall_ms = now_epoch_ms();
        let mut needed = false;
        for approval in state.approvals.values_mut() {
            if !approval.locally_notified
                && !remaining(
                    approval.expires_at,
                    approval.view.expires_at_ms,
                    now,
                    wall_ms,
                )
                .is_zero()
            {
                approval.locally_notified = true;
                needed = true;
            }
        }
        needed
    }

    pub(crate) fn views(&self) -> ExecViews {
        let mut state = self.state.lock().unwrap();
        let now = Instant::now();
        let wall_ms = now_epoch_ms();
        let outcome = state.prune_at(now, wall_ms);
        let views = ExecViews {
            pending_approvals: self.pending_approvals_locked(&state, now, wall_ms),
            sessions: self.active_sessions_locked(&state, now, wall_ms),
            timed_grants: self.active_timed_grants_locked(&state, now, wall_ms),
            recent_execs: state.recent_execs.iter().cloned().collect(),
            server_now_ms: wall_ms.min(i64::MAX as u64) as i64,
        };
        drop(state);
        self.finish_prune(outcome);
        views
    }

    pub(crate) fn pending_approvals(&self) -> Vec<ApprovalView> {
        let mut state = self.state.lock().unwrap();
        let now = Instant::now();
        let wall_ms = now_epoch_ms();
        let outcome = state.prune_at(now, wall_ms);
        let list = self.pending_approvals_locked(&state, now, wall_ms);
        drop(state);
        self.finish_prune(outcome);
        list
    }

    fn pending_approvals_locked(
        &self,
        state: &State,
        now: Instant,
        wall_ms: u64,
    ) -> Vec<ApprovalView> {
        let mut list: Vec<ApprovalView> = state
            .approvals
            .values()
            .map(|a| {
                let mut v = a.view.clone();
                v.expires_at_ms = visible_expiry_at(a.expires_at, v.expires_at_ms, now, wall_ms);
                v
            })
            .collect();
        list.sort_by_key(|item| item.expires_at_ms);
        list
    }

    fn active_sessions_locked(
        &self,
        state: &State,
        now: Instant,
        wall_ms: u64,
    ) -> Vec<SessionGrantView> {
        let mut list: Vec<SessionGrantView> = state
            .sessions
            .values()
            .map(|s| SessionGrantView {
                token_id: s.token_id.clone(),
                token_label: self
                    .access
                    .principal_by_id(&s.token_id)
                    .map(|p| p.display_label())
                    .unwrap_or_else(|| s.token_label.clone()),
                workspace_path: s.display_path.clone(),
                expires_at_ms: visible_expiry_at(s.expires_at, s.expires_at_ms, now, wall_ms),
                expired: false,
            })
            .collect();
        let mut expired_list: Vec<SessionGrantView> = state
            .recent_expired_sessions
            .iter()
            .map(|(_, s)| {
                let mut view = s.clone();
                if let Some(p) = self.access.principal_by_id(&view.token_id) {
                    view.token_label = p.display_label();
                }
                view
            })
            .collect();
        list.sort_by(|a, b| {
            a.token_label
                .cmp(&b.token_label)
                .then_with(|| a.workspace_path.cmp(&b.workspace_path))
        });
        expired_list.sort_by_key(|item| std::cmp::Reverse(item.expires_at_ms));
        list.extend(expired_list);
        list
    }

    pub(crate) fn active_timed_grants(&self) -> Vec<TimedGrantView> {
        let mut state = self.state.lock().unwrap();
        let now = Instant::now();
        let wall_ms = now_epoch_ms();
        let outcome = state.prune_at(now, wall_ms);
        let list = self.active_timed_grants_locked(&state, now, wall_ms);
        drop(state);
        self.finish_prune(outcome);
        list
    }

    fn active_timed_grants_locked(
        &self,
        state: &State,
        now: Instant,
        wall_ms: u64,
    ) -> Vec<TimedGrantView> {
        let mut running_counts: HashMap<String, usize> = HashMap::new();
        let mut running_previews: HashMap<String, (Instant, String)> = HashMap::new();
        let mut running_items_map: HashMap<String, Vec<RunningJobView>> = HashMap::new();
        for job in state
            .jobs
            .values()
            .filter(|j| j.status == ExecJobStatus::Running)
        {
            *running_counts.entry(job.token_id.clone()).or_insert(0) += 1;
            let redacted_cmd = self.redact(&job.command);
            let replace = running_previews
                .get(&job.token_id)
                .is_none_or(|(ts, _)| job.updated_at >= *ts);
            if replace {
                let preview = truncate_command_preview(&redacted_cmd, 72);
                running_previews.insert(job.token_id.clone(), (job.updated_at, preview));
            }
            running_items_map
                .entry(job.token_id.clone())
                .or_default()
                .push(RunningJobView {
                    job_id: job.id.clone(),
                    command: redacted_cmd,
                    workspace_path: job.workspace_display.clone(),
                    started_at_ms: job.started_at_ms,
                });
        }
        for items in running_items_map.values_mut() {
            items.sort_by_key(|item| item.started_at_ms);
        }
        let mut session_counts: HashMap<String, usize> = HashMap::new();
        for session in state.sessions.values() {
            *session_counts.entry(session.token_id.clone()).or_insert(0) += 1;
        }
        let mut list: Vec<TimedGrantView> = state
            .timed_grants
            .values()
            .map(|g| TimedGrantView {
                schedule_rule_id: g.schedule_rule_id.clone(),
                grant_id: g.grant_id.clone(),
                token_id: g.token_id.clone(),
                token_label: self
                    .access
                    .principal_by_id(&g.token_id)
                    .map(|p| p.display_label())
                    .unwrap_or_else(|| g.token_label.clone()),
                tier: g.tier,
                duration_sec: g.duration_sec,
                created_at: g.created_at.clone(),
                expires_at_ms: visible_expiry_at(g.expires_at, g.expires_at_ms, now, wall_ms),
                granted_by: g.granted_by.clone(),
                running_jobs: running_counts.get(&g.token_id).copied().unwrap_or(0),
                running_preview: running_previews
                    .get(&g.token_id)
                    .map(|(_, cmd)| cmd.clone()),
                running_job_items: running_items_map
                    .get(&g.token_id)
                    .cloned()
                    .unwrap_or_default(),
                active_sessions: session_counts.get(&g.token_id).copied().unwrap_or(0),
            })
            .collect();
        list.sort_by_key(|item| item.expires_at_ms);
        list
    }

    pub(crate) fn grant_timed_auto_approve_batch(
        self: &Arc<Self>,
        token_ids: &[String],
        tier: TimedGrantTier,
        duration_sec: u64,
        actor: ApprovalActor,
        intent: &GrantExpectation,
    ) -> Result<Vec<TimedGrantView>, String> {
        if !self.is_enabled() {
            return Err(crate::profile::msg(
                "请先开启本机命令执行能力",
                "Enable local command execution first",
                "先にローカルコマンドの実行を有効にしてください",
                "먼저 로컬 명령 실행을 활성화하세요",
            ));
        }
        if !tier.valid_duration(duration_sec) {
            return Err(match tier {
                TimedGrantTier::Sandbox => crate::profile::msg(
                    "沙箱内限时免审批时长须在 1 分钟至 7 天之间",
                    "Sandbox timed auto-approve duration must be between 1 minute and 7 days",
                    "サンドボックス内の期限付き自動承認は 1 分〜7 日の範囲で指定してください",
                    "샌드박스 시간 제한 자동 승인 기간은 1분에서 7일 사이여야 합니다",
                ),
                TimedGrantTier::Full => crate::profile::msg(
                    "完全放行时长须在 1 分钟至 72 小时（3 天）之间",
                    "Full auto-approve duration must be between 1 minute and 72 hours (3 days)",
                    "完全自動承認の期間は 1 分〜72 時間（3 日間）の範囲で指定してください",
                    "전체 자동 승인 기간은 1분에서 72시간(3일) 사이여야 합니다",
                ),
            });
        }
        let mut unique_ids = Vec::new();
        let mut seen = HashSet::new();
        for raw in token_ids {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
                unique_ids.push(trimmed.to_owned());
            }
        }
        if unique_ids.is_empty() {
            return Err(crate::profile::msg(
                "请至少选择一个已启用的 Muse 专用令牌",
                "Select at least one enabled Muse token",
                "有効な Muse トークンを少なくとも 1 つ選択してください",
                "활성화된 Muse 토큰을 하나 이상 선택하세요",
            ));
        }
        if tier == TimedGrantTier::Full && unique_ids.len() > 1 {
            return Err(full_single_token_error());
        }
        // Keep token rotations, updates, and permission changes outside the check/commit window.
        let access_guard = self.access.legacy_requests.read().unwrap();
        if intent.run_id != self.run_id || intent.targets.len() != unique_ids.len() {
            return Err(ERR_GRANT_CHANGED.into());
        }
        let mut principals = Vec::with_capacity(unique_ids.len());
        for token_id in &unique_ids {
            let principal = intent
                .targets
                .get(token_id)
                .and_then(|target| {
                    self.access
                        .principal_for_grant(token_id, &target.grant_version)
                })
                .ok_or_else(|| ERR_GRANT_CHANGED.to_owned())?;
            let scope_fingerprint = self
                .access
                .exec_scope_fingerprint(token_id)
                .ok_or_else(|| ERR_GRANT_CHANGED.to_owned())?;
            principals.push((principal, scope_fingerprint));
        }

        let delta = Duration::from_secs(duration_sec);
        let granted_by = actor.audit_label();

        let (views, replacements, outcome) = {
            let mut state = self.state.lock().unwrap();
            let now = Instant::now();
            let outcome = state.prune_locked(now);
            if !self.is_enabled()
                || principals.iter().any(|(p, _)| {
                    intent.targets.get(&p.token_id).is_none_or(|target| {
                        target.grant_id.as_ref()
                            != state.timed_grants.get(&p.token_id).map(|g| &g.grant_id)
                    })
                })
            {
                drop(state);
                drop(access_guard);
                self.finish_prune(outcome);
                return Err(ERR_GRANT_CHANGED.into());
            }
            // Check after pruning and under the insertion lock. Concurrent
            // single-token requests must not create two active Full grants.
            if tier == TimedGrantTier::Full
                && state
                    .timed_grants
                    .values()
                    .any(|g| g.tier == TimedGrantTier::Full && g.token_id != unique_ids[0])
            {
                drop(state);
                drop(access_guard);
                self.finish_prune(outcome);
                return Err(full_other_token_active_error());
            }
            let created_at = now_iso();
            let expires_at = now + delta;
            let expires_at_ms = epoch_ms_after(delta);
            let mut views = Vec::with_capacity(principals.len());
            let mut replacements = Vec::with_capacity(principals.len());
            for (principal, scope_fingerprint) in &principals {
                let grant_id = format!("tmg_{}", &token::generate()[..16]);
                let token_label = principal.display_label();
                let running_jobs = state
                    .jobs
                    .values()
                    .filter(|j| {
                        j.token_id == principal.token_id && j.status == ExecJobStatus::Running
                    })
                    .count();
                let running_preview = state
                    .jobs
                    .values()
                    .filter(|j| {
                        j.token_id == principal.token_id && j.status == ExecJobStatus::Running
                    })
                    .max_by_key(|j| j.updated_at)
                    .map(|j| truncate_command_preview(&self.redact(&j.command), 72));
                let mut running_job_items: Vec<RunningJobView> = state
                    .jobs
                    .values()
                    .filter(|j| {
                        j.token_id == principal.token_id && j.status == ExecJobStatus::Running
                    })
                    .map(|j| RunningJobView {
                        job_id: j.id.clone(),
                        command: self.redact(&j.command),
                        workspace_path: j.workspace_display.clone(),
                        started_at_ms: j.started_at_ms,
                    })
                    .collect();
                running_job_items.sort_by_key(|item| item.started_at_ms);
                let active_sessions = state
                    .sessions
                    .values()
                    .filter(|s| s.token_id == principal.token_id)
                    .count();
                let old_grant_id = state.timed_grants.insert(
                    principal.token_id.clone(),
                    TimedGrantEntry {
                        schedule_rule_id: None,
                        executed_job_count: 0,
                        scheduled_start_ms: 0,
                        grant_id: grant_id.clone(),
                        token_id: principal.token_id.clone(),
                        token_label: token_label.clone(),
                        scope_fingerprint: scope_fingerprint.clone(),
                        tier,
                        duration_sec,
                        created_at: created_at.clone(),
                        expires_at,
                        expires_at_ms,
                        granted_by: granted_by.clone(),
                    },
                );
                replacements.push(old_grant_id);
                views.push(TimedGrantView {
                    schedule_rule_id: None,
                    grant_id,
                    token_id: principal.token_id.clone(),
                    token_label,
                    tier,
                    duration_sec,
                    created_at: created_at.clone(),
                    expires_at_ms,
                    granted_by: granted_by.clone(),
                    running_jobs,
                    running_preview,
                    running_job_items,
                    active_sessions,
                });
            }
            (views, replacements, outcome)
        };
        drop(access_guard);

        self.record_expired_audits(outcome.expired_approvals);
        self.record_expired_timed_grant_audits(outcome.expired_timed_grants);
        for (view, replaced) in views.iter().zip(replacements) {
            let summary = match replaced.map(|old| {
                self.window_finished(&old);
                old.grant_id
            }) {
                Some(old_id) => format!(
                    "timed_grant_enabled ({}, {}s, grant={}, replaced_grant={old_id})",
                    tier.as_str(),
                    duration_sec,
                    view.grant_id
                ),
                None => format!(
                    "timed_grant_enabled ({}, {}s, grant={})",
                    tier.as_str(),
                    duration_sec,
                    view.grant_id
                ),
            };
            self.audit_exec(
                actor.client_tag(),
                "/internal/timed-grant",
                "",
                "",
                &summary,
                200,
                Some(&view.token_id),
                Some(&view.token_label),
                Some(&granted_by),
            );
        }
        self.schedule_expiry();
        self.notify(ApprovalEvent::Updated);
        Ok(views)
    }

    #[cfg(test)]
    pub(crate) fn expire_timed_for_test(&self, token_id: &str) {
        self.state
            .lock()
            .unwrap()
            .timed_grants
            .get_mut(token_id)
            .unwrap()
            .expires_at = Instant::now();
    }

    pub(crate) fn revoke_timed_grants(
        self: &Arc<Self>,
        target: TimedRevokeTarget<'_>,
        abort_running: bool,
        clear_sessions: bool,
        actor: ApprovalActor,
    ) -> RevokeTimedOutcome {
        let mut state = self.state.lock().unwrap();
        let now = Instant::now();
        let outcome = state.prune_locked(now);

        // Resolve instances under the same lock as removal and job/session cleanup.
        // Each renewal issues a fresh grant_id, even when the tier stays the same.
        let mut requested = match target {
            TimedRevokeTarget::Selected(ids) => {
                ids.iter().map(String::as_str).collect::<HashSet<_>>()
            }
            TimedRevokeTarget::All => HashSet::new(),
        };
        let target_tokens: HashSet<String> = state
            .timed_grants
            .values()
            .filter(|g| {
                matches!(target, TimedRevokeTarget::All) || requested.remove(g.grant_id.as_str())
            })
            .map(|g| g.token_id.clone())
            .collect();

        let mut removed = Vec::new();
        for tid in &target_tokens {
            if let Some(entry) = state.timed_grants.remove(tid) {
                removed.push(entry);
            }
        }

        let mut aborted_jobs = 0usize;
        let mut per_token_aborted: HashMap<String, usize> = HashMap::new();
        if abort_running && !target_tokens.is_empty() {
            for job in state.jobs.values_mut() {
                if job.status == ExecJobStatus::Running && target_tokens.contains(&job.token_id) {
                    aborted_jobs += 1;
                    *per_token_aborted.entry(job.token_id.clone()).or_insert(0) += 1;
                    job.cancel_flag.store(true, Ordering::Release);
                    job.status = ExecJobStatus::Cancelled;
                    job.error = Some("timed auto-approve revoked".into());
                    job.updated_at = now;
                    signal_done(&job.done_signal);
                    bump_state(&job.state_tx);
                }
            }
        }

        let mut cleared_sessions = 0usize;
        let mut per_token_sessions: HashMap<String, usize> = HashMap::new();
        if clear_sessions && !target_tokens.is_empty() {
            let before_keys: Vec<(String, PathBuf)> = state
                .sessions
                .iter()
                .filter(|(_, s)| target_tokens.contains(&s.token_id))
                .map(|(k, _)| k.clone())
                .collect();
            for key in before_keys {
                if let Some(entry) = state.sessions.remove(&key) {
                    cleared_sessions += 1;
                    *per_token_sessions.entry(entry.token_id).or_insert(0) += 1;
                }
            }
            state
                .recent_expired_sessions
                .retain(|(_, s)| !target_tokens.contains(&s.token_id));
        }

        let has_remaining_grants = !state.timed_grants.is_empty();
        drop(state);

        self.record_expired_audits(outcome.expired_approvals);
        self.record_expired_timed_grant_audits(outcome.expired_timed_grants);
        let actor_label = actor.audit_label();
        for entry in &removed {
            self.window_finished(entry);
            let token_aborted = per_token_aborted.get(&entry.token_id).copied().unwrap_or(0);
            let token_sessions = per_token_sessions
                .get(&entry.token_id)
                .copied()
                .unwrap_or(0);
            self.audit_exec(
                actor.client_tag(),
                "/internal/timed-grant",
                "",
                "",
                &format!(
                    "timed_grant_revoked ({}, grant={}, aborted_running={}, cleared_sessions={})",
                    entry.tier.as_str(),
                    entry.grant_id,
                    token_aborted,
                    token_sessions
                ),
                200,
                Some(&entry.token_id),
                Some(&entry.token_label),
                Some(&actor_label),
            );
        }

        if has_remaining_grants {
            self.schedule_expiry();
        } else {
            self.clear_expiry_watcher();
        }
        if !removed.is_empty() || aborted_jobs > 0 || cleared_sessions > 0 || outcome.changed {
            self.notify(ApprovalEvent::Updated);
        }
        RevokeTimedOutcome {
            revoked_grants: removed.len(),
            skipped_grants: requested.len(),
            aborted_jobs,
            cleared_sessions,
        }
    }

    pub(crate) fn abort_running_job(&self, job_id: &str, actor: ApprovalActor) -> bool {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap();
        let outcome = state.prune_locked(now);
        let aborted = if let Some(job) = state.jobs.get_mut(job_id) {
            if job.status == ExecJobStatus::Running {
                job.cancel_flag.store(true, Ordering::Release);
                job.status = ExecJobStatus::Cancelled;
                job.error = Some("aborted by user".into());
                job.updated_at = now;
                signal_done(&job.done_signal);
                bump_state(&job.state_tx);
                Some((
                    job.token_id.clone(),
                    job.token_label.clone(),
                    job.root.clone(),
                    job.cwd_rel.clone(),
                    truncate_command_preview(&self.redact(&job.command), 72),
                ))
            } else {
                None
            }
        } else {
            None
        };
        drop(state);
        self.record_expired_audits(outcome.expired_approvals);
        self.record_expired_timed_grant_audits(outcome.expired_timed_grants);
        if let Some((token_id, token_label, root, cwd_rel, preview)) = aborted {
            let actor_label = actor.audit_label();
            self.audit_exec(
                actor.client_tag(),
                "/internal/exec-abort",
                &root,
                &cwd_rel,
                &format!("job_aborted (job={}, cmd={})", job_id, preview),
                200,
                Some(&token_id),
                Some(&token_label),
                Some(&actor_label),
            );
            self.notify(ApprovalEvent::Updated);
            true
        } else {
            if outcome.changed {
                self.notify(ApprovalEvent::Updated);
            }
            false
        }
    }

    pub(crate) fn abort_running_jobs_for_token(
        &self,
        token_id: &str,
        actor: ApprovalActor,
    ) -> usize {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap();
        let outcome = state.prune_locked(now);
        let mut aborted_list = Vec::new();
        for job in state.jobs.values_mut() {
            if job.status == ExecJobStatus::Running && job.token_id == token_id {
                job.cancel_flag.store(true, Ordering::Release);
                job.status = ExecJobStatus::Cancelled;
                job.error = Some("aborted by user".into());
                job.updated_at = now;
                signal_done(&job.done_signal);
                bump_state(&job.state_tx);
                aborted_list.push((
                    job.id.clone(),
                    job.token_label.clone(),
                    job.root.clone(),
                    job.cwd_rel.clone(),
                ));
            }
        }
        drop(state);
        self.record_expired_audits(outcome.expired_approvals);
        self.record_expired_timed_grant_audits(outcome.expired_timed_grants);
        let count = aborted_list.len();
        if count > 0 {
            let actor_label = actor.audit_label();
            let token_label = aborted_list[0].1.clone();
            self.audit_exec(
                actor.client_tag(),
                "/internal/exec-abort",
                "",
                "",
                &format!("token_jobs_aborted (count={})", count),
                200,
                Some(token_id),
                Some(&token_label),
                Some(&actor_label),
            );
            self.notify(ApprovalEvent::Updated);
        } else if outcome.changed {
            self.notify(ApprovalEvent::Updated);
        }
        count
    }

    pub(crate) fn revoke_sessions(&self) {
        let mut state = self.state.lock().unwrap();
        state.sessions.clear();
        state.recent_expired_sessions.clear();
        drop(state);
        self.notify(ApprovalEvent::Updated);
    }

    pub(crate) fn revoke_session(&self, token_id: &str, workspace_path: &str) -> bool {
        let mut state = self.state.lock().unwrap();
        let before = state.sessions.len();
        let expired_before = state.recent_expired_sessions.len();
        state.sessions.retain(|_, entry| {
            !(entry.token_id == token_id && entry.display_path == workspace_path)
        });
        state.recent_expired_sessions.retain(|(_, entry)| {
            !(entry.token_id == token_id && entry.workspace_path == workspace_path)
        });
        let removed =
            state.sessions.len() != before || state.recent_expired_sessions.len() != expired_before;
        drop(state);
        if removed {
            self.notify(ApprovalEvent::Updated);
        }
        removed
    }

    pub(crate) fn reconcile_access(&self) {
        let valid = |token_id: &str, root: &str, cwd: &str, key: &Path| {
            let Some(principal) = self.access.principal_by_id(token_id) else {
                return false;
            };
            authorized_workspace_for(&self.access, &principal, root, cwd)
                .is_ok_and(|(path, _)| normalize_workspace_key(&path) == key)
        };
        // Access writers hold legacy_requests exclusively. Snapshot identities
        // before filesystem validation and only revoke the observed instances.
        let (sessions, grants, jobs) = {
            let state = self.state.lock().unwrap();
            let sessions = state
                .sessions
                .iter()
                .map(|(key, v)| (key.clone(), v.root.clone(), v.cwd.clone(), v.expires_at))
                .collect::<Vec<_>>();
            let grants = state
                .timed_grants
                .values()
                .map(|g| {
                    (
                        g.token_id.clone(),
                        g.grant_id.clone(),
                        g.scope_fingerprint.clone(),
                    )
                })
                .collect::<Vec<_>>();
            let jobs = state
                .jobs
                .values()
                .filter(|j| !j.status.is_terminal())
                .map(|j| {
                    (
                        j.id.clone(),
                        j.token_id.clone(),
                        j.root.clone(),
                        j.cwd_rel.clone(),
                        j.workspace_key.clone(),
                    )
                })
                .collect::<Vec<_>>();
            (sessions, grants, jobs)
        };
        let invalid_sessions = sessions
            .into_iter()
            .filter(|((tid, key), root, cwd, _)| !valid(tid, root, cwd, key))
            .collect::<Vec<_>>();
        let invalid_grants = grants
            .into_iter()
            .filter(|(tid, _, fp)| self.access.exec_scope_fingerprint(tid).as_ref() != Some(fp))
            .collect::<Vec<_>>();
        let invalid_jobs = jobs
            .into_iter()
            .filter(|(_, tid, root, cwd, key)| !valid(tid, root, cwd, key))
            .map(|j| j.0)
            .collect::<HashSet<_>>();
        let mut state = self.state.lock().unwrap();
        let had_approvals = !state.approvals.is_empty();
        let count = state.sessions.len();
        for (key, _, _, expiry) in invalid_sessions {
            if state
                .sessions
                .get(&key)
                .is_some_and(|s| s.expires_at == expiry)
            {
                state.sessions.remove(&key);
            }
        }
        let sessions_changed = count != state.sessions.len();
        let mut revoked_grants = Vec::new();
        for (tid, id, _) in invalid_grants {
            if state
                .timed_grants
                .get(&tid)
                .is_some_and(|g| g.grant_id == id)
                && let Some(entry) = state.timed_grants.remove(&tid)
            {
                revoked_grants.push(entry);
            }
        }
        let grants_changed = !revoked_grants.is_empty();
        let has_remaining_grants = !state.timed_grants.is_empty();
        let mut revoked = Vec::new();
        for job in state
            .jobs
            .values_mut()
            .filter(|job| !job.status.is_terminal())
        {
            if !invalid_jobs.contains(&job.id) {
                continue;
            }
            job.cancel_flag.store(true, Ordering::Release);
            job.status = if job.status == ExecJobStatus::AwaitingApproval {
                ExecJobStatus::Denied
            } else {
                ExecJobStatus::Cancelled
            };
            job.error = Some("file access changed".into());
            job.updated_at = Instant::now();
            job.approval_expires = None;
            revoked.push((
                job.approval_id.take(),
                job.root.clone(),
                job.cwd_rel.clone(),
                job.id.clone(),
                job.token_id.clone(),
                job.token_label.clone(),
            ));
            signal_done(&job.done_signal);
            bump_state(&job.state_tx);
        }
        for (id, _, _, _, _, _) in &revoked {
            if let Some(id) = id {
                state.approvals.remove(id);
            }
        }
        let drained = had_approvals && state.approvals.is_empty();
        drop(state);
        if !has_remaining_grants {
            self.clear_expiry_watcher();
        }
        if sessions_changed || grants_changed || !revoked.is_empty() {
            self.notify(if drained {
                ApprovalEvent::Drained
            } else {
                ApprovalEvent::Updated
            });
        }
        let local_actor = ApprovalActor::LocalDesktop.audit_label();
        for entry in revoked_grants {
            self.window_finished(&entry);
            self.audit_exec(
                "system",
                "/internal/timed-grant",
                "",
                "",
                &format!(
                    "timed_grant_revoked ({}, grant={}, reason=access_changed)",
                    entry.tier.as_str(),
                    entry.grant_id
                ),
                200,
                Some(&entry.token_id),
                Some(&entry.token_label),
                Some(&local_actor),
            );
        }
        for (_, root, cwd, id, token_id, token_label) in revoked {
            self.audit_exec(
                "desktop",
                "/agent/v1/exec",
                &root,
                &cwd,
                &format!("{id}: file access changed"),
                403,
                Some(&token_id),
                Some(&token_label),
                Some(&local_actor),
            );
        }
    }

    pub(crate) fn abort_token(&self, token_id: &str, reason: &str) {
        let mut state = self.state.lock().unwrap();
        let had_approvals = !state.approvals.is_empty();
        let sessions_before = state.sessions.len();
        let expired_sessions_before = state.recent_expired_sessions.len();
        state.sessions.retain(|(tid, _), _| tid != token_id);
        state
            .recent_expired_sessions
            .retain(|(_, s)| s.token_id != token_id);
        let sessions_changed = state.sessions.len() != sessions_before
            || state.recent_expired_sessions.len() != expired_sessions_before;
        let removed = state.timed_grants.remove(token_id);
        let grants_changed = removed.is_some();
        state.approvals.retain(|_, a| a.token_id != token_id);
        let now = Instant::now();
        let mut aborted_any = false;
        for job in state.jobs.values_mut() {
            if job.token_id == token_id && !job.status.is_terminal() {
                aborted_any = true;
                job.cancel_flag.store(true, Ordering::Release);
                job.status = if job.status == ExecJobStatus::AwaitingApproval {
                    ExecJobStatus::Denied
                } else {
                    ExecJobStatus::Cancelled
                };
                job.error = Some(reason.to_owned());
                job.updated_at = now;
                job.approval_id = None;
                job.approval_expires = None;
                signal_done(&job.done_signal);
                bump_state(&job.state_tx);
            }
        }
        let drained = had_approvals && state.approvals.is_empty();
        let has_remaining_grants = !state.timed_grants.is_empty();
        drop(state);
        if let Some(entry) = removed {
            self.window_finished(&entry);
        }
        if !has_remaining_grants {
            self.clear_expiry_watcher();
        }
        if drained {
            self.notify(ApprovalEvent::Drained);
        } else if sessions_changed || grants_changed || aborted_any {
            self.notify(ApprovalEvent::Updated);
        }
    }

    pub(crate) fn abort_all(&self, reason: &str) {
        let mut state = self.state.lock().unwrap();
        let had_approvals = !state.approvals.is_empty();
        state.approvals.clear();
        state.sessions.clear();
        state.recent_expired_sessions.clear();
        let removed = std::mem::take(&mut state.timed_grants);
        let now = Instant::now();
        for job in state.jobs.values_mut() {
            if !job.status.is_terminal() {
                job.cancel_flag.store(true, Ordering::Release);
                job.status = if job.status == ExecJobStatus::AwaitingApproval {
                    ExecJobStatus::Denied
                } else {
                    ExecJobStatus::Cancelled
                };
                job.error = Some(reason.to_owned());
                job.updated_at = now;
                signal_done(&job.done_signal);
                bump_state(&job.state_tx);
            }
        }
        drop(state);
        for entry in removed.values() {
            self.window_finished(entry);
        }
        self.clear_expiry_watcher();
        if had_approvals {
            self.notify(ApprovalEvent::Drained);
        } else {
            self.notify(ApprovalEvent::Updated);
        }
        let _ = std::fs::remove_dir_all(&self.temp_root);
    }

    pub(crate) fn submit(
        self: &Arc<Self>,
        principal: &AgentPrincipal,
        request: ExecRequest,
        guard: std::sync::RwLockReadGuard<'_, ()>,
        client: &str,
    ) -> Result<(u16, ExecJobView), ExecSubmitError> {
        if !self.is_enabled() {
            return Err(ExecSubmitError::Disabled);
        }
        if !principal.allows_exec() {
            return Err(ExecSubmitError::Forbidden(ERR_NOT_AUTHORIZED));
        }
        if !self.access.principal_can_exec(principal) {
            return Err(ExecSubmitError::Disabled);
        }
        let validated = validate_request(request).map_err(ExecSubmitError::Invalid)?;
        if !validated.mode.is_supported_on_current_os() {
            return Err(ExecSubmitError::Invalid(
                "shell mode is not supported on this platform",
            ));
        }

        let (workspace_dir, sensitive_workspace) =
            authorized_workspace_for(&self.access, principal, &validated.root, &validated.cwd_rel)?;
        let verdict =
            evaluate_in_workspace(&validated, &workspace_dir, sensitive_workspace, |path| {
                self.access.is_protected_path(path) || self.access.is_write_protected_path(path)
            });
        let workspace_key = normalize_workspace_key(&workspace_dir);
        let session_key = (principal.token_id.clone(), workspace_key.clone());
        let token_label = principal.display_label();
        let workspace_display = display_clean_path(&workspace_dir);

        let job_id = format!("job_{}", &token::generate()[..20]);
        let done_signal = Arc::new((Mutex::new(false), Condvar::new()));
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let (state_tx, _) = tokio::sync::watch::channel(0u64);

        enum AutoDecision {
            NeedsApproval,
            Auto(&'static str, Option<String>),
        }

        let mut state = self.state.lock().unwrap();
        // Prune before entering the admission critical section; if dropping the
        // lock to audit expired entries let another entry expire, re-prune once
        // so pending caps and grants reflect current state.
        for _ in 0..2 {
            let outcome = state.prune_locked(Instant::now());
            if outcome.drained
                || outcome.changed
                || !outcome.expired_approvals.is_empty()
                || !outcome.expired_timed_grants.is_empty()
            {
                drop(state);
                self.finish_prune(outcome);
                state = self.state.lock().unwrap();
            } else {
                break;
            }
        }
        // Single critical section from checking admission and authorization to
        // registering the job so concurrent revocations see every admitted job.
        if !self.is_enabled() {
            return Err(ExecSubmitError::Disabled);
        }
        let now = Instant::now();
        let wall_ms = now_epoch_ms();
        let auto_decision = {
            if state.running_count() >= self.exec_concurrency_limit() {
                return Err(ExecSubmitError::Busy);
            }
            match verdict.tier {
                RiskTier::Auto => AutoDecision::Auto("auto", None),
                RiskTier::Session => {
                    if state.sessions.get(&session_key).is_some_and(|s| {
                        !remaining(s.expires_at, s.expires_at_ms, now, wall_ms).is_zero()
                    }) {
                        AutoDecision::Auto("session", None)
                    } else if let Some(grant) = state
                        .timed_grants
                        .get(&principal.token_id)
                        .filter(|g| !g.is_expired(now, wall_ms))
                    {
                        match grant.tier {
                            TimedGrantTier::Sandbox
                                if !validated.unsandboxed && !sensitive_workspace =>
                            {
                                let actor = ApprovalActor::TimedGrant {
                                    tier: grant.tier,
                                    grant_id: grant.grant_id.clone(),
                                }
                                .audit_label();
                                AutoDecision::Auto("timed_sandbox", Some(actor))
                            }
                            TimedGrantTier::Full => {
                                let actor = ApprovalActor::TimedGrant {
                                    tier: grant.tier,
                                    grant_id: grant.grant_id.clone(),
                                }
                                .audit_label();
                                AutoDecision::Auto("timed_full", Some(actor))
                            }
                            _ => AutoDecision::NeedsApproval,
                        }
                    } else {
                        AutoDecision::NeedsApproval
                    }
                }
                RiskTier::Always => {
                    if let Some(grant) = state
                        .timed_grants
                        .get(&principal.token_id)
                        .filter(|g| !g.is_expired(now, wall_ms) && g.tier == TimedGrantTier::Full)
                    {
                        let actor = ApprovalActor::TimedGrant {
                            tier: grant.tier,
                            grant_id: grant.grant_id.clone(),
                        }
                        .audit_label();
                        AutoDecision::Auto("timed_full", Some(actor))
                    } else {
                        AutoDecision::NeedsApproval
                    }
                }
            }
        };

        let (approval_source, auto_actor) = match auto_decision {
            AutoDecision::NeedsApproval => {
                if let Some(existing_view) = state.approvals.values().find_map(|pending| {
                    if pending.token_id == principal.token_id
                        && pending.workspace_key == workspace_key
                        && pending.expires_at > now
                        && pending.validated.root == validated.root
                        && pending.validated.cwd_rel == validated.cwd_rel
                        && pending.validated.mode == validated.mode
                        && pending.validated.program == validated.program
                        && pending.validated.args == validated.args
                        && pending.validated.command == validated.command
                        && pending.validated.unsandboxed == validated.unsandboxed
                        && pending.validated.timeout_sec == validated.timeout_sec
                    {
                        state
                            .jobs
                            .get(&pending.view.job_id)
                            .filter(|job| {
                                job.status == ExecJobStatus::AwaitingApproval
                                    && job.approval_deadline().is_some_and(|exp| exp > now)
                            })
                            .map(JobRecord::view)
                    } else {
                        None
                    }
                }) {
                    let audit_root = validated.root.clone();
                    let audit_cwd = validated.cwd_rel.clone();
                    drop(state);
                    self.audit_exec(
                        client,
                        "/agent/v1/exec",
                        &audit_root,
                        &audit_cwd,
                        &format!(
                            "awaiting_approval_dedup ({}): {}",
                            existing_view.job_id, verdict.display_command
                        ),
                        202,
                        Some(&principal.token_id),
                        Some(&token_label),
                        None,
                    );
                    return Ok((202, existing_view));
                }
                let approval_id = format!("apr_{}", &token::generate()[..20]);
                let ttl = self.approval_ttl();
                let expires_at = now + ttl;
                let expires_at_ms = epoch_ms_after(ttl);
                let view = ApprovalView {
                    id: approval_id.clone(),
                    job_id: job_id.clone(),
                    kind: "exec",
                    token_id: principal.token_id.clone(),
                    muse_name: principal.muse_name.clone(),
                    previous_muse_name: principal.previous_muse_name.clone(),
                    token_note: principal.note.clone(),
                    token_hint: principal.token_hint.clone(),
                    tier: verdict.tier,
                    allow_session: verdict.allow_session,
                    root: validated.root.clone(),
                    cwd: validated.cwd_rel.clone(),
                    workspace_path: workspace_display.clone(),
                    mode: validated.mode,
                    command: verdict.display_command.clone(),
                    sandboxed: !validated.unsandboxed,
                    risk_tags: verdict.risk_tags.clone(),
                    reason: validated.reason.clone(),
                    created_at: now_iso(),
                    expires_at_ms,
                };
                let record = JobRecord {
                    token_id: principal.token_id.clone(),
                    token_label: token_label.clone(),
                    workspace_key: workspace_key.clone(),
                    workspace_display: workspace_display.clone(),
                    id: job_id.clone(),
                    status: ExecJobStatus::AwaitingApproval,
                    sandboxed: !validated.unsandboxed,
                    tier: verdict.tier,
                    root: validated.root.clone(),
                    cwd_rel: validated.cwd_rel.clone(),
                    command: verdict.display_command.clone(),
                    exit_code: None,
                    stdout: String::new(),
                    stderr: String::new(),
                    truncated: false,
                    duration_ms: None,
                    error: None,
                    approval_id: Some(approval_id.clone()),
                    risk_tags: verdict.risk_tags.clone(),
                    approval_expires: Some((expires_at, expires_at_ms)),
                    started_at_ms: 0,
                    updated_at: now,
                    cancel_flag,
                    done_signal,
                    state_tx,
                };
                let job_view = record.view();
                let audit_root = validated.root.clone();
                let audit_cwd = validated.cwd_rel.clone();
                {
                    let per_token_pending = state
                        .approvals
                        .values()
                        .filter(|p| p.token_id == principal.token_id)
                        .count();
                    if state.approvals.len() >= MAX_PENDING_APPROVALS
                        || per_token_pending >= MAX_PENDING_APPROVALS_PER_TOKEN
                    {
                        return Err(ExecSubmitError::TooManyPendingApprovals);
                    }
                    state.jobs.insert(job_id.clone(), record);
                    state.approvals.insert(
                        approval_id,
                        PendingApproval {
                            locally_notified: false,
                            view,
                            token_id: principal.token_id.clone(),
                            token_label: token_label.clone(),
                            workspace_key,
                            expires_at,
                            validated,
                            workspace_dir,
                        },
                    );
                }
                drop(state);
                self.audit_exec(
                    client,
                    "/agent/v1/exec",
                    &audit_root,
                    &audit_cwd,
                    &format!(
                        "awaiting_approval ({}): {}",
                        job_view.job_id, verdict.display_command
                    ),
                    202,
                    Some(&principal.token_id),
                    Some(&token_label),
                    None,
                );
                self.schedule_expiry();
                self.notify(ApprovalEvent::Requested);
                return Ok((202, job_view));
            }
            AutoDecision::Auto(source, actor) => (source, actor),
        };

        // 自动放行（Tier 1、命中本会话已允许项目，或命中限时免审批窗口）
        let display_command = verdict.display_command.clone();
        let record = JobRecord {
            token_id: principal.token_id.clone(),
            token_label: token_label.clone(),
            workspace_key: workspace_key.clone(),
            workspace_display: workspace_display.clone(),
            id: job_id.clone(),
            status: ExecJobStatus::Running,
            sandboxed: !validated.unsandboxed,
            tier: verdict.tier,
            root: validated.root.clone(),
            cwd_rel: validated.cwd_rel.clone(),
            command: display_command.clone(),
            exit_code: None,
            stdout: String::new(),
            stderr: String::new(),
            truncated: false,
            duration_ms: None,
            error: None,
            approval_id: None,
            risk_tags: verdict.risk_tags.clone(),
            approval_expires: None,
            started_at_ms: epoch_ms_after(Duration::ZERO),
            updated_at: now,
            cancel_flag: cancel_flag.clone(),
            done_signal: done_signal.clone(),
            state_tx,
        };
        let fallback_tier = record.tier;
        let fallback_sandboxed = record.sandboxed;
        state.jobs.insert(job_id.clone(), record);
        let ts = now_iso();
        state.push_recent(RecentExecView {
            job_id: job_id.clone(),
            token_id: principal.token_id.clone(),
            token_label: token_label.clone(),
            command: display_command.clone(),
            workspace_path: workspace_display.clone(),
            sandboxed: !validated.unsandboxed,
            tier: verdict.tier,
            status: ExecJobStatus::Running,
            exit_code: None,
            approval_source: approval_source.to_owned(),
            actor: auto_actor.clone(),
            created_at: Some(ts.clone()),
            expired_at: None,
            updated_at: ts,
        });
        if auto_actor.is_some()
            && let Some(grant) = state.timed_grants.get_mut(&principal.token_id)
        {
            grant.executed_job_count = grant.executed_job_count.saturating_add(1);
        }
        let has_timed_grant = !state.timed_grants.is_empty();
        drop(state);
        self.spawn_worker(
            job_id.clone(),
            principal.token_id.clone(),
            token_label,
            validated,
            workspace_dir,
            workspace_display,
            display_command,
            verdict.tier,
            cancel_flag,
            done_signal.clone(),
            client.to_owned(),
            approval_source,
            auto_actor,
        );
        if has_timed_grant {
            self.notify(ApprovalEvent::Updated);
        } else {
            self.bump_external_event();
        }

        drop(guard);

        let view = self
            .get_job_for(&principal.token_id, &job_id)
            .unwrap_or_else(|| {
                // Job finished and was evicted by MAX_RETAINED_JOBS before submit resumed;
                // recover its terminal status from recent_execs so callers do not poll a 404.
                let state = self.state.lock().unwrap();
                let recent = state.recent_execs.iter().find(|r| r.job_id == job_id);
                let status = recent
                    .map(|r| r.status)
                    .filter(|s| s.is_terminal())
                    .unwrap_or(ExecJobStatus::Completed);
                ExecJobView {
                    job_id: job_id.clone(),
                    status,
                    sandboxed: fallback_sandboxed,
                    tier: fallback_tier,
                    exit_code: recent.and_then(|r| r.exit_code),
                    stdout: String::new(),
                    stderr: String::new(),
                    truncated: true,
                    duration_ms: None,
                    error: (status != ExecJobStatus::Completed)
                        .then(|| "job finished and was evicted from retention buffer".into()),
                    sandbox_hint: None,
                    retry_after_ms: None,
                    poll_url: None,
                    next_action: None,
                    approval: None,
                }
            });
        let status_code = if view.status.is_terminal() { 200 } else { 202 };
        Ok((status_code, view))
    }

    /// Waits up to the request's effective `wait_ms` for a job to finish,
    /// holding no caller-side permit while it waits. `agent_exec_submit`
    /// calls this after its `file_jobs` blocking section returns, so a
    /// waiting submit no longer queues `/read`, `/write`, and `/list`
    /// behind the short-wait that used to run inside `submit`.
    pub(crate) fn wait_for_job(&self, token_id: &str, job_id: &str, wait_ms: Option<u64>) {
        let wait_ms = wait_ms.unwrap_or(DEFAULT_WAIT_MS).min(MAX_WAIT_MS);
        if wait_ms == 0 {
            return;
        }
        let signal = {
            let state = self.state.lock().unwrap();
            state
                .jobs
                .get(job_id)
                .filter(|job| job.token_id == token_id)
                .map(|job| job.done_signal.clone())
        };
        if let Some(signal) = signal {
            let (lock, cv) = &*signal;
            if let Ok(guard) = lock.lock() {
                let _ = cv.wait_timeout_while(guard, Duration::from_millis(wait_ms), |done| !*done);
            }
        }
    }

    pub(crate) fn approval_risk(&self, approval_id: &str) -> Option<(RiskTier, bool)> {
        let mut state = self.state.lock().unwrap();
        let outcome = state.prune_locked(Instant::now());
        let res = state
            .approvals
            .get(approval_id)
            .map(|p| (p.view.tier, p.view.sandboxed));
        drop(state);
        self.finish_prune(outcome);
        res
    }

    pub(crate) fn resolve_approval(
        self: &Arc<Self>,
        approval_id: &str,
        decision: ApprovalDecision,
    ) -> Result<bool, String> {
        self.resolve_approval_by(approval_id, decision, ApprovalActor::LocalDesktop)
    }

    pub(crate) fn resolve_approval_by(
        self: &Arc<Self>,
        approval_id: &str,
        decision: ApprovalDecision,
        actor: ApprovalActor,
    ) -> Result<bool, String> {
        let _guard = self.access.legacy_requests.read().unwrap();
        self.reconcile_access();
        let actor_label = actor.audit_label();
        let actor_client = actor.client_tag();
        let (pending, remaining_approvals, expired_audits, expired_grants) = {
            let mut state = self.state.lock().unwrap();
            let now = Instant::now();
            let outcome = state.prune_locked(now);
            if !state.approvals.contains_key(approval_id) {
                drop(state);
                self.finish_prune(outcome);
                return Ok(false);
            }
            if matches!(
                decision,
                ApprovalDecision::AllowOnce | ApprovalDecision::AllowSession
            ) && state.running_count() >= self.exec_concurrency_limit()
            {
                drop(state);
                self.finish_prune(outcome);
                return Err(crate::profile::msg(
                    "当前运行中的命令数量已达上限，请稍后重试",
                    "The number of running commands is at the limit; try again later",
                    "実行中のコマンド数が上限に達しています。後でもう一度試してください",
                    "실행 중인 명령 수가 제한에 도달했습니다. 나중에 다시 시도하세요",
                ));
            }
            let Some(pending) = state.approvals.remove(approval_id) else {
                drop(state);
                self.finish_prune(outcome);
                return Ok(false);
            };
            let remaining = state.approvals.len();
            match decision {
                ApprovalDecision::Deny => {
                    if let Some(job) = state.jobs.get_mut(&pending.view.job_id) {
                        job.status = ExecJobStatus::Denied;
                        job.error = Some("denied by user".into());
                        job.updated_at = now;
                        signal_done(&job.done_signal);
                        bump_state(&job.state_tx);
                    }
                    state.push_recent(RecentExecView {
                        job_id: pending.view.job_id.clone(),
                        token_id: pending.token_id.clone(),
                        token_label: pending.token_label.clone(),
                        command: pending.view.command.clone(),
                        workspace_path: pending.view.workspace_path.clone(),
                        sandboxed: pending.view.sandboxed,
                        tier: pending.view.tier,
                        status: ExecJobStatus::Denied,
                        exit_code: None,
                        approval_source: "denied".into(),
                        actor: Some(actor_label.clone()),
                        created_at: Some(pending.view.created_at.clone()),
                        expired_at: None,
                        updated_at: now_iso(),
                    });
                    (
                        Some((pending, None)),
                        remaining,
                        outcome.expired_approvals,
                        outcome.expired_timed_grants,
                    )
                }
                ApprovalDecision::AllowOnce | ApprovalDecision::AllowSession => {
                    if decision == ApprovalDecision::AllowSession && pending.view.allow_session {
                        state.recent_expired_sessions.retain(|(_, s)| {
                            !(s.token_id == pending.token_id
                                && s.workspace_path == pending.view.workspace_path)
                        });
                        state.sessions.insert(
                            (pending.token_id.clone(), pending.workspace_key.clone()),
                            SessionEntry {
                                token_id: pending.token_id.clone(),
                                token_label: pending.token_label.clone(),
                                root: pending.view.root.clone(),
                                cwd: pending.view.cwd.clone(),
                                display_path: pending.view.workspace_path.clone(),
                                expires_at: now + SESSION_TTL,
                                expires_at_ms: epoch_ms_after(SESSION_TTL),
                            },
                        );
                    }
                    let worker_ctx = state.jobs.get_mut(&pending.view.job_id).map(|job| {
                        job.status = ExecJobStatus::Running;
                        job.approval_id = None;
                        job.approval_expires = None;
                        job.started_at_ms = epoch_ms_after(Duration::ZERO);
                        job.updated_at = now;
                        bump_state(&job.state_tx);
                        (job.cancel_flag.clone(), job.done_signal.clone())
                    });
                    let how = if decision == ApprovalDecision::AllowSession
                        && pending.view.allow_session
                    {
                        "approved_session"
                    } else {
                        "approved_once"
                    };
                    state.push_recent(RecentExecView {
                        job_id: pending.view.job_id.clone(),
                        token_id: pending.token_id.clone(),
                        token_label: pending.token_label.clone(),
                        command: pending.view.command.clone(),
                        workspace_path: pending.view.workspace_path.clone(),
                        sandboxed: pending.view.sandboxed,
                        tier: pending.view.tier,
                        status: ExecJobStatus::Running,
                        exit_code: None,
                        approval_source: how.into(),
                        actor: Some(actor_label.clone()),
                        created_at: Some(pending.view.created_at.clone()),
                        expired_at: None,
                        updated_at: now_iso(),
                    });
                    (
                        Some((pending, worker_ctx)),
                        remaining,
                        outcome.expired_approvals,
                        outcome.expired_timed_grants,
                    )
                }
            }
        };
        self.record_expired_audits(expired_audits);
        self.record_expired_timed_grant_audits(expired_grants);

        if let Some((pending, worker_ctx)) = pending {
            if decision == ApprovalDecision::AllowSession && pending.view.allow_session {
                self.schedule_expiry();
            }
            if let Some((cancel_flag, done_signal)) = worker_ctx {
                let how =
                    if decision == ApprovalDecision::AllowSession && pending.view.allow_session {
                        "approved_session"
                    } else {
                        "approved_once"
                    };
                self.spawn_worker(
                    pending.view.job_id.clone(),
                    pending.token_id,
                    pending.token_label,
                    pending.validated,
                    pending.workspace_dir,
                    pending.view.workspace_path,
                    pending.view.command,
                    pending.view.tier,
                    cancel_flag,
                    done_signal,
                    actor_client.into(),
                    how,
                    Some(actor_label),
                );
            } else {
                self.audit_exec(
                    actor_client,
                    "/agent/v1/exec",
                    &pending.view.root,
                    &pending.view.cwd,
                    &format!("denied: {}", pending.view.command),
                    403,
                    Some(&pending.token_id),
                    Some(&pending.token_label),
                    Some(&actor_label),
                );
            }
        }

        if remaining_approvals == 0 {
            self.notify(ApprovalEvent::Drained);
        } else {
            self.notify(ApprovalEvent::Updated);
        }
        Ok(true)
    }

    pub(crate) fn get_job_for(&self, token_id: &str, job_id: &str) -> Option<ExecJobView> {
        self.get_job_with_expiry_for(token_id, job_id)
            .map(|(view, _)| view)
    }

    pub(crate) fn get_job_with_expiry_for(
        &self,
        token_id: &str,
        job_id: &str,
    ) -> Option<(ExecJobView, Option<Instant>)> {
        let mut state = self.state.lock().unwrap();
        let outcome = state.prune_locked(Instant::now());
        let result = state
            .jobs
            .get(job_id)
            .filter(|job| job.token_id == token_id)
            .map(|job| (job.view(), job.approval_deadline()));
        drop(state);
        self.finish_prune(outcome);
        result
    }

    pub(crate) fn subscribe_job_for(
        &self,
        token_id: &str,
        job_id: &str,
    ) -> Option<(
        ExecJobView,
        tokio::sync::watch::Receiver<u64>,
        Option<Instant>,
    )> {
        let mut state = self.state.lock().unwrap();
        let outcome = state.prune_locked(Instant::now());
        let result = state
            .jobs
            .get(job_id)
            .filter(|job| job.token_id == token_id)
            .map(|job| {
                let mut rx = job.state_tx.subscribe();
                let _ = rx.borrow_and_update();
                (job.view(), rx, job.approval_deadline())
            });
        drop(state);
        self.finish_prune(outcome);
        result
    }

    pub(crate) fn cancel_job_for(&self, token_id: &str, job_id: &str) -> Option<ExecJobView> {
        let mut guard = self.state.lock().unwrap();
        let now = Instant::now();
        let mut outcome = guard.prune_locked(now);
        let state = &mut *guard;
        let Some(job) = state
            .jobs
            .get_mut(job_id)
            .filter(|job| job.token_id == token_id)
        else {
            drop(guard);
            self.finish_prune(outcome);
            return None;
        };
        if job.status == ExecJobStatus::AwaitingApproval {
            if let Some(apr_id) = job.approval_id.take() {
                state.approvals.remove(&apr_id);
                if state.approvals.is_empty() {
                    outcome.drained = true;
                }
            }
            job.status = ExecJobStatus::Cancelled;
            job.error = Some("cancelled".into());
            job.updated_at = now;
            signal_done(&job.done_signal);
            bump_state(&job.state_tx);
        } else if job.status == ExecJobStatus::Running {
            job.cancel_flag.store(true, Ordering::Release);
            job.status = ExecJobStatus::Cancelled;
            job.error = Some("cancelled".into());
            job.updated_at = now;
            signal_done(&job.done_signal);
            bump_state(&job.state_tx);
        }
        let view = job.view();
        drop(guard);
        self.finish_prune(outcome);
        Some(view)
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_worker(
        self: &Arc<Self>,
        job_id: String,
        token_id: String,
        token_label: String,
        validated: ValidatedExec,
        workspace_dir: PathBuf,
        workspace_display: String,
        display_command: String,
        tier: RiskTier,
        cancel_flag: Arc<AtomicBool>,
        done_signal: Arc<(Mutex<bool>, Condvar)>,
        client: String,
        approval_source: &'static str,
        actor: Option<String>,
    ) {
        let runtime = Arc::clone(self);
        std::thread::spawn(move || {
            let started = Instant::now();
            let job_temp = runtime.temp_root.join(&job_id);
            let memory_limit_mb = runtime.exec_memory_limit_mb();
            let mut backend_failed_revision: Option<u64> = None;
            let outcome = if !cancel_flag.load(Ordering::Acquire)
                && let Some((probe, revision)) = runtime.worker_capability()
            {
                let mut backend_failed = false;
                let res = run_process(
                    &probe,
                    &runtime.access,
                    &runtime.home,
                    &token_id,
                    &validated,
                    &workspace_dir,
                    &job_temp,
                    memory_limit_mb,
                    &cancel_flag,
                    Duration::from_secs(validated.timeout_sec),
                    &mut backend_failed,
                );
                if backend_failed {
                    backend_failed_revision = Some(revision);
                }
                res
            } else {
                Err("command execution disabled or sandbox unavailable".into())
            };
            let _ = std::fs::remove_dir_all(&job_temp);
            let elapsed_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;

            let (
                final_status,
                exit_code,
                stdout,
                stderr,
                truncated,
                error,
                audit_code,
                display_cmd,
            ) = match outcome {
                Ok(res) => {
                    let status = if res.cancelled {
                        ExecJobStatus::Cancelled
                    } else if res.timed_out {
                        ExecJobStatus::TimedOut
                    } else {
                        ExecJobStatus::Completed
                    };
                    let err = if res.timed_out {
                        Some("command timed out and was terminated".into())
                    } else if res.cancelled {
                        Some("cancelled".into())
                    } else {
                        None
                    };
                    (
                        status,
                        res.exit_code,
                        runtime.redact(&res.stdout),
                        runtime.redact(&res.stderr),
                        res.truncated,
                        err,
                        if status == ExecJobStatus::Completed {
                            200
                        } else {
                            408
                        },
                        res.display_cmd,
                    )
                }
                Err(msg) => (
                    ExecJobStatus::Failed,
                    None,
                    String::new(),
                    String::new(),
                    false,
                    Some(runtime.redact(&msg)),
                    500,
                    validated.program.clone(),
                ),
            };

            let (root, cwd_rel, effective_status) = {
                let mut state = runtime.state.lock().unwrap();
                let (root, cwd_rel, effective_status) =
                    if let Some(job) = state.jobs.get_mut(&job_id) {
                        if job.status != ExecJobStatus::Cancelled {
                            job.status = final_status;
                        }
                        let effective = job.status;
                        job.exit_code = exit_code;
                        job.stdout = stdout;
                        job.stderr = stderr;
                        job.truncated = truncated;
                        job.duration_ms = Some(elapsed_ms);
                        if job.error.is_none() {
                            job.error = error;
                        }
                        job.updated_at = Instant::now();
                        signal_done(&job.done_signal);
                        bump_state(&job.state_tx);
                        (job.root.clone(), job.cwd_rel.clone(), effective)
                    } else {
                        signal_done(&done_signal);
                        (
                            validated.root.clone(),
                            validated.cwd_rel.clone(),
                            final_status,
                        )
                    };
                let prev_created = state
                    .recent_execs
                    .iter()
                    .find(|r| r.job_id == job_id)
                    .and_then(|r| r.created_at.clone());
                state.push_recent(RecentExecView {
                    job_id: job_id.clone(),
                    token_id: token_id.clone(),
                    token_label: token_label.clone(),
                    command: display_command,
                    workspace_path: workspace_display.clone(),
                    sandboxed: !validated.unsandboxed,
                    tier,
                    status: effective_status,
                    exit_code,
                    approval_source: approval_source.to_owned(),
                    actor: actor.clone(),
                    created_at: prev_created,
                    expired_at: None,
                    updated_at: now_iso(),
                });
                (root, cwd_rel, effective_status)
            };

            runtime.audit_exec(
                &client,
                "/agent/v1/exec",
                &root,
                &cwd_rel,
                &format!(
                    "[{approval_source}] {display_cmd} -> {:?} (code={:?}, {}ms)",
                    effective_status, exit_code, elapsed_ms
                ),
                audit_code,
                Some(&token_id),
                Some(&token_label),
                actor.as_deref(),
            );
            let has_timed_grant = {
                let state = runtime.state.lock().unwrap();
                !state.timed_grants.is_empty()
            };
            if has_timed_grant {
                runtime.notify(ApprovalEvent::Updated);
            } else {
                runtime.bump_external_event();
            }
            // Schedule bounded background sandbox recheck AFTER releasing the job slot.
            if let Some(revision) = backend_failed_revision {
                runtime.trigger_backend_recheck(revision);
            }
        });
    }
}

struct ProcessOutcome {
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
    truncated: bool,
    timed_out: bool,
    cancelled: bool,
    display_cmd: String,
}

fn run_process(
    probe: &sandbox::SandboxProbe,
    access: &AccessRuntime,
    muse_home: &Path,
    token_id: &str,
    req: &ValidatedExec,
    workspace_dir: &Path,
    job_temp: &Path,
    memory_limit_mb: Option<u64>,
    cancel: &AtomicBool,
    timeout: Duration,
    backend_failed: &mut bool,
) -> Result<ProcessOutcome, String> {
    use super::config::BridgeConfig;
    use super::sandbox::{
        DEFAULT_EXEC_MAX_PROCESSES, ExecCommand, ExecSpec, JobLimits, default_exec_memory_bytes,
        spawn_exec,
    };

    let command = match req.mode {
        ExecMode::Direct => ExecCommand::Direct {
            program: req.program.clone(),
            args: req.args.clone(),
        },
        ExecMode::Powershell | ExecMode::Cmd | ExecMode::Sh | ExecMode::Bash | ExecMode::Zsh => {
            ExecCommand::Shell {
                mode: req.mode,
                script: req.command.clone().unwrap_or_default(),
            }
        }
    };
    let fallback_display = match req.mode {
        ExecMode::Direct => format!("{} {}", req.program, req.args.join(" ")),
        ExecMode::Powershell => format!("powershell: {}", req.command.as_deref().unwrap_or("")),
        ExecMode::Cmd => format!("cmd: {}", req.command.as_deref().unwrap_or("")),
        ExecMode::Sh => format!("sh: {}", req.command.as_deref().unwrap_or("")),
        ExecMode::Bash => format!("bash: {}", req.command.as_deref().unwrap_or("")),
        ExecMode::Zsh => format!("zsh: {}", req.command.as_deref().unwrap_or("")),
    };

    if cancel.load(Ordering::Acquire) {
        return Ok(ProcessOutcome {
            exit_code: None,
            stdout: String::new(),
            stderr: String::new(),
            truncated: false,
            timed_out: false,
            cancelled: true,
            display_cmd: fallback_display,
        });
    }

    // Policy commits take the write side. Hold the read side through native process launch.
    let launch = access.legacy_requests.read().unwrap();
    if cancel.load(Ordering::Acquire) {
        return Ok(ProcessOutcome {
            exit_code: None,
            stdout: String::new(),
            stderr: String::new(),
            truncated: false,
            timed_out: false,
            cancelled: true,
            display_cmd: fallback_display,
        });
    }
    let Some(principal) = access.principal_by_id(token_id) else {
        return Err("file access changed".into());
    };
    if !authorized_workspace_for(access, &principal, &req.root, &req.cwd_rel)
        .is_ok_and(|(path, _)| path == workspace_dir)
    {
        return Err("file access changed".into());
    }
    let write_workspace = !super::exec_policy::is_read_only_direct(req);
    // 显式批准的 `unsandboxed` 任务不施加人为内存提交/进程数上限，仅保留 Windows JobObject 的
    // `KILL_ON_JOB_CLOSE` / Unix 进程组以在取消、超时或退出时干净回收整棵子进程树。
    let limits = if req.unsandboxed {
        JobLimits::default()
    } else {
        JobLimits {
            memory_bytes: BridgeConfig::resolve_exec_memory_limit_bytes(
                memory_limit_mb,
                default_exec_memory_bytes(),
            ),
            max_processes: Some(DEFAULT_EXEC_MAX_PROCESSES),
        }
    };
    let (mut proc, display_cmd) = match spawn_exec(
        probe,
        &ExecSpec {
            command,
            cwd: workspace_dir.to_path_buf(),
            temp_dir: job_temp.to_path_buf(),
            sandboxed: !req.unsandboxed,
            write_workspace,
            limits,
            muse_home: Some(muse_home.to_path_buf()),
        },
        Some(cancel),
    ) {
        Ok(spawned) => spawned,
        Err(e) if e.kind() == std::io::ErrorKind::Interrupted || cancel.load(Ordering::Acquire) => {
            return Ok(ProcessOutcome {
                exit_code: None,
                stdout: String::new(),
                stderr: String::new(),
                truncated: false,
                timed_out: false,
                cancelled: true,
                display_cmd: fallback_display,
            });
        }
        Err(e) => {
            *backend_failed = !req.unsandboxed && sandbox::needs_recheck(&e);
            return Err(format!("failed to launch sandboxed command: {e}"));
        }
    };

    drop(launch);
    let (mut stdout_file, mut stderr_file) = proc
        .take_pipes()
        .ok_or_else(|| "failed to capture command output pipes".to_string())?;
    let out_reader = std::thread::spawn(move || read_bounded(&mut stdout_file, MAX_STREAM_BYTES));
    let err_reader = std::thread::spawn(move || read_bounded(&mut stderr_file, MAX_STREAM_BYTES));

    let deadline = Instant::now() + timeout;
    let mut exit_code = None;
    let mut timed_out = false;
    let mut cancelled = false;
    loop {
        if cancel.load(Ordering::Acquire) {
            cancelled = true;
            proc.terminate();
            break;
        }
        if Instant::now() >= deadline {
            timed_out = true;
            proc.terminate();
            break;
        }
        match proc.wait_timeout(50) {
            Ok(Some(code)) => {
                exit_code = Some(code);
                break;
            }
            Ok(None) => {}
            Err(_) => {
                proc.terminate();
                break;
            }
        }
    }

    // 主进程已退出或超时/取消：立即清理子进程树（Windows Job Object / Unix 进程组），
    // 防止被后台孙进程继承的 stdout/stderr 管道写端保持打开导致读线程永久阻塞在 running。
    proc.terminate();
    drop(proc);

    let (stdout_bytes, out_trunc) = out_reader.join().unwrap_or_default();
    let (stderr_bytes, err_trunc) = err_reader.join().unwrap_or_default();

    Ok(ProcessOutcome {
        exit_code,
        stdout: decode_process_output(&stdout_bytes),
        stderr: decode_process_output(&stderr_bytes),
        truncated: out_trunc || err_trunc,
        timed_out,
        cancelled,
        display_cmd,
    })
}

/// 将子进程管道原始字节解码为字符串：
/// 优先按 UTF-8 解码；在 Windows 上若非合法 UTF-8（常见于中文/日文/韩文 Windows 下的
/// `powershell.exe` / `cmd.exe` 默认以系统 OEM/ANSI 代码页输出），自动回退按系统代码页转换。
/// 识别沙箱任务因拉起外部子进程/驱动被拦截导致的典型权限拒绝失败，
/// 仅附带诊断提示，不放宽沙箱隔离边界，也不干扰普通单进程命令的返回。
fn detect_sandbox_subprocess_hint(
    sandboxed: bool,
    status: ExecJobStatus,
    exit_code: Option<i32>,
    stdout: &str,
    stderr: &str,
) -> Option<String> {
    if !sandboxed || status != ExecJobStatus::Completed || !exit_code.is_some_and(|code| code != 0)
    {
        return None;
    }
    let combined = format!("{stderr}\n{stdout}");
    let lower = combined.to_ascii_lowercase();
    // Match localized Windows/OS stderr access-denied phrases via Unicode escapes
    // so the CJK localization guard keeps strict zero-exemption coverage.
    let has_access_denied = [
        "winerror 5",
        "access is denied",
        "access denied",
        "permission denied",
        "eacces",
        "eperm",
        "operation not permitted",
        "0x80070005",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
        || combined.contains("\u{62D2}\u{7EDD}\u{8BBF}\u{95EE}")
        || combined.contains("\u{30A2}\u{30AF}\u{30BB}\u{30B9}\u{304C}\u{62D2}\u{5426}")
        || combined.contains("\u{C561}\u{C138}\u{C2A4}\u{AC00}\u{0020}\u{AC70}\u{BD80}");
    if !has_access_denied {
        return None;
    }
    let has_subprocess_signal = [
        "cannot launch",
        "spawn",
        "createprocess",
        "subprocess",
        "child_process",
        "execve",
        "playwright",
        "puppeteer",
        "chromium",
        "electron",
        "driver",
        "node.exe",
        "pipe",
    ]
    .iter()
    .any(|kw| lower.contains(kw));
    if !has_subprocess_signal {
        return None;
    }
    Some(crate::profile::msg(
        "子进程或外部驱动启动可能被写受限沙箱拦截。多进程运行时（如 Playwright、Puppeteer、Electron 等）不适合在沙箱内运行；如确需执行，请改传 \"unsandboxed\": true 在人工确认后以非沙箱模式运行。",
        "Subprocess or external driver launch may have been blocked by the write-restricted sandbox. Multi-process runtimes (such as Playwright, Puppeteer, or Electron) require running outside the sandbox; retry with \"unsandboxed\": true after approval if needed.",
        "子プロセスまたは外部ドライバーの起動が書き込み制限付きサンドボックスにより拒否された可能性があります。Playwright・Puppeteer・Electron などのマルチプロセスツールはサンドボックス外での実行が必要です。必要な場合は \"unsandboxed\": true を指定し、承認後に再実行してください。",
        "하위 프로세스 또는 외부 드라이버 실행이 쓰기 제한 샌드박스에 의해 차단되었을 수 있습니다. Playwright, Puppeteer, Electron 같은 멀티 프로세스 런타임은 샌드박스 밖에서 실행해야 하므로, 필요한 경우 \"unsandboxed\": true로 승인 후 다시 실행하세요.",
    ))
}

fn decode_process_output(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_owned();
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::{
            CP_ACP, CP_OEMCP, MB_ERR_INVALID_CHARS, MultiByteToWideChar,
        };
        fn decode_with_codepage(bytes: &[u8], codepage: u32, flags: u32) -> Option<String> {
            let len = i32::try_from(bytes.len()).ok()?;
            // SAFETY: 只读传入有效字节切片，先查所需 UTF-16 长度再写入对应容量缓冲区。
            let wide_len = unsafe {
                MultiByteToWideChar(
                    codepage,
                    flags,
                    bytes.as_ptr(),
                    len,
                    std::ptr::null_mut(),
                    0,
                )
            };
            if wide_len <= 0 {
                return None;
            }
            let mut wide = vec![0u16; wide_len as usize];
            let written = unsafe {
                MultiByteToWideChar(
                    codepage,
                    flags,
                    bytes.as_ptr(),
                    len,
                    wide.as_mut_ptr(),
                    wide_len,
                )
            };
            if written <= 0 {
                return None;
            }
            wide.truncate(written as usize);
            Some(String::from_utf16_lossy(&wide))
        }

        if let Some(s) = decode_with_codepage(bytes, CP_OEMCP, MB_ERR_INVALID_CHARS) {
            return s;
        }
        if let Some(s) = decode_with_codepage(bytes, CP_ACP, MB_ERR_INVALID_CHARS) {
            return s;
        }
        if let Some(s) = decode_with_codepage(bytes, CP_OEMCP, 0) {
            return s;
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn read_bounded(reader: &mut impl Read, max_bytes: usize) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut truncated = false;
    let mut buf = [0u8; 4096];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if out.len() < max_bytes {
                    let keep = n.min(max_bytes - out.len());
                    out.extend_from_slice(&buf[..keep]);
                    if keep < n {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }
    (out, truncated)
}

fn normalize_workspace_key(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(display_clean_path(path).to_ascii_lowercase())
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(display_clean_path(path))
    }
}

fn display_clean_path(path: &Path) -> String {
    let s = path.to_string_lossy();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_owned()
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

fn truncate_command_preview(cmd: &str, max_chars: usize) -> String {
    let compact: String = cmd.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = compact.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn epoch_ms_after(delta: Duration) -> u64 {
    SystemTime::now()
        .checked_add(delta)
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::audit::Audit;
    use crate::profile::{ProfileKind, RuntimeProfile};

    #[test]
    fn duration_boundaries_honor_min_and_tier_limits() {
        for tier in [TimedGrantTier::Sandbox, TimedGrantTier::Full] {
            for invalid in [0, 59, 8 * 86400, u64::MAX] {
                assert!(!tier.valid_duration(invalid));
            }
            for valid in [
                60,
                900,
                1800,
                3600,
                5400,
                4 * 3600,
                24 * 3600,
                24 * 3600 + 1,
                36 * 3600,
                48 * 3600,
                72 * 3600,
            ] {
                assert!(tier.valid_duration(valid));
            }
            for secs in [72 * 3600 + 1, 4 * 86400, 7 * 86400] {
                assert_eq!(tier.valid_duration(secs), tier == TimedGrantTier::Sandbox);
            }
        }
    }

    #[test]
    fn v075_full_requires_pin_and_rejects_multiple_tokens_at_72h() {
        for duration in [0, 60, 86400, 2 * 86400, 3 * 86400, u64::MAX] {
            assert!(TimedGrantTier::Full.requires_remote_pin(duration));
        }
        let home = std::env::temp_dir().join(format!("muse-full-{}", token::generate()));
        std::fs::create_dir_all(&home).unwrap();
        let (access, err) = AccessRuntime::open(&RuntimeProfile {
            kind: ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        });
        assert!(err.is_none());
        let exec = ExecRuntime::new(&home, true, access);
        let intent = GrantExpectation {
            run_id: exec.run_id.clone(),
            targets: Default::default(),
        };
        let err = exec
            .grant_timed_auto_approve_batch(
                &["one".into(), "two".into()],
                TimedGrantTier::Full,
                72 * 3600,
                ApprovalActor::LocalDesktop,
                &intent,
            )
            .unwrap_err();
        assert_eq!(err, full_single_token_error());
        assert!(exec.active_timed_grants().is_empty());
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn v075_concurrent_full_grants_exclude_other_tokens_but_allow_renewal() {
        use crate::core::access::{AccessPolicy, GrantScope, ScopeMode};
        use crate::core::agent_tokens::{AgentTokenDraft, AgentTokenScopes};
        let home = std::env::temp_dir().join(format!("muse-exclusive-{}", token::generate()));
        let root = home.join("work");
        std::fs::create_dir_all(&root).unwrap();
        let (access, err) = AccessRuntime::open(&RuntimeProfile {
            kind: ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        });
        assert!(err.is_none());
        access
            .save_and_reconcile(
                AccessPolicy {
                    mode: ScopeMode::Folders,
                    roots: [("work".into(), root)].into(),
                    read: GrantScope::Folders,
                    write: GrantScope::Folders,
                    search: GrantScope::Folders,
                    ..Default::default()
                },
                true,
                || {},
            )
            .unwrap();
        let ids = ["A", "B"].map(|label| {
            access
                .create_agent_token(
                    AgentTokenDraft {
                        note: label.into(),
                        scopes: AgentTokenScopes {
                            read: true,
                            write: true,
                            search: true,
                            exec: true,
                            agent_tasks: false,
                        },
                        ..Default::default()
                    },
                    true,
                    |_| {},
                )
                .unwrap()
                .token
                .id
        });
        let exec = ExecRuntime::new(&home, true, access.clone());
        let grant = |id: &String, tier: TimedGrantTier, grant_id: Option<String>| {
            let token = access
                .agent_token_views(true)
                .into_iter()
                .find(|v| v.id == *id)
                .unwrap();
            let expected = GrantExpectation {
                run_id: exec.run_id.clone(),
                targets: [(
                    id.clone(),
                    ExpectedGrant {
                        grant_version: token.grant_version,
                        grant_id,
                    },
                )]
                .into(),
            };
            exec.grant_timed_auto_approve_batch(
                std::slice::from_ref(id),
                tier,
                72 * 3600,
                ApprovalActor::LocalDesktop,
                &expected,
            )
        };
        let start = std::sync::Barrier::new(2);
        let outcomes = std::thread::scope(|s| {
            let handles = ids.each_ref().map(|id| {
                s.spawn(|| {
                    start.wait();
                    grant(id, TimedGrantTier::Full, None)
                })
            });
            handles.map(|h| h.join().unwrap())
        });
        let winner = usize::from(outcomes[0].is_err());
        let other = 1 - winner;
        let first = &outcomes[winner].as_ref().unwrap()[0];
        assert_eq!(
            outcomes[other].as_ref().unwrap_err(),
            &full_other_token_active_error()
        );
        assert_eq!(exec.active_timed_grants().len(), 1);
        let renewal = grant(
            &ids[winner],
            TimedGrantTier::Full,
            Some(first.grant_id.clone()),
        )
        .unwrap();
        assert_ne!(first.grant_id, renewal[0].grant_id);
        let sandbox = grant(&ids[other], TimedGrantTier::Sandbox, None).unwrap();
        assert_eq!(exec.active_timed_grants().len(), 2);
        let promote = || {
            grant(
                &ids[other],
                TimedGrantTier::Full,
                Some(sandbox[0].grant_id.clone()),
            )
        };
        assert_eq!(promote().unwrap_err(), full_other_token_active_error());
        exec.expire_timed_for_test(&ids[winner]);
        assert_eq!(promote().unwrap()[0].tier, TimedGrantTier::Full);
        assert_eq!(exec.active_timed_grants().len(), 1);
        drop(exec);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn expired_approval_sets_actor_and_audits_and_expired_session_is_marked() {
        let home = std::env::temp_dir().join(format!("muse-exec-exp-{}", token::generate()));
        std::fs::create_dir_all(&home).unwrap();
        let profile = RuntimeProfile {
            kind: ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        };
        let (access, err) = AccessRuntime::open(&profile);
        assert!(err.is_none());
        let exec = ExecRuntime::new(&home, true, access);
        let audit = Arc::new(Audit::runtime(home.join("audit.jsonl")));
        exec.attach_audit(audit);

        let now = Instant::now();
        let past = now - Duration::from_secs(5);
        let (state_tx, _) = tokio::sync::watch::channel(0u64);
        {
            let mut st = exec.state.lock().unwrap();
            st.jobs.insert(
                "job_exp".into(),
                JobRecord {
                    token_id: "tok_1".into(),
                    token_label: "Muse-A".into(),
                    workspace_key: PathBuf::from("c:/proj"),
                    workspace_display: "c:/proj".into(),
                    id: "job_exp".into(),
                    status: ExecJobStatus::AwaitingApproval,
                    sandboxed: true,
                    tier: RiskTier::Session,
                    root: "work".into(),
                    cwd_rel: "proj".into(),
                    command: "echo test".into(),
                    exit_code: None,
                    stdout: String::new(),
                    stderr: String::new(),
                    truncated: false,
                    duration_ms: None,
                    error: None,
                    approval_id: Some("apr_exp".into()),
                    risk_tags: vec!["shell_cmd"],
                    approval_expires: Some((past, 1)),
                    started_at_ms: 0,
                    updated_at: past,
                    cancel_flag: Arc::new(AtomicBool::new(false)),
                    done_signal: Arc::new((Mutex::new(false), Condvar::new())),
                    state_tx,
                },
            );
            st.approvals.insert(
                "apr_exp".into(),
                PendingApproval {
                    locally_notified: false,
                    view: ApprovalView {
                        id: "apr_exp".into(),
                        job_id: "job_exp".into(),
                        kind: "exec",
                        token_id: "tok_1".into(),
                        muse_name: Some("Muse-A".into()),
                        previous_muse_name: None,
                        token_note: String::new(),
                        token_hint: "mfa_...1".into(),
                        tier: RiskTier::Session,
                        allow_session: true,
                        root: "work".into(),
                        cwd: "proj".into(),
                        workspace_path: "C:\\proj".into(),
                        mode: ExecMode::Cmd,
                        command: "echo hi".into(),
                        sandboxed: true,
                        risk_tags: vec!["shell_cmd"],
                        reason: None,
                        created_at: "2026-12-03T06:00:00Z".into(),
                        expires_at_ms: 1,
                    },
                    token_id: "tok_1".into(),
                    token_label: "Muse-A".into(),
                    workspace_key: PathBuf::from("c:/proj"),
                    expires_at: past,
                    validated: validate_request(ExecRequest {
                        root: "work".into(),
                        cwd: Some("proj".into()),
                        mode: ExecMode::Cmd,
                        command: Some("echo hi".into()),
                        program: None,
                        args: Vec::new(),
                        timeout_sec: None,
                        wait_ms: None,
                        wait_for_approval: false,
                        unsandboxed: false,
                        reason: None,
                    })
                    .unwrap(),
                    workspace_dir: PathBuf::from("C:\\proj"),
                },
            );
            st.sessions.insert(
                ("tok_1".into(), PathBuf::from("c:/proj")),
                SessionEntry {
                    token_id: "tok_1".into(),
                    token_label: "Muse-A".into(),
                    root: "work".into(),
                    cwd: "proj".into(),
                    display_path: "C:\\proj".into(),
                    expires_at: past,
                    expires_at_ms: 1,
                },
            );
        }

        assert!(
            !exec.claim_local_prompt(),
            "expired requests cannot wake the desktop"
        );
        // Trigger prune via views()
        let views = exec.views();
        assert!(views.pending_approvals.is_empty());
        let recent = views.recent_execs;
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].status, ExecJobStatus::Expired);
        assert_eq!(recent[0].actor.as_deref(), Some("expired"));
        assert_eq!(
            recent[0].created_at.as_deref(),
            Some("2026-12-03T06:00:00Z")
        );
        assert!(recent[0].expired_at.is_some());

        let audit_raw = std::fs::read_to_string(home.join("audit.jsonl")).unwrap();
        assert!(audit_raw.contains("approval_expired:apr_exp"));
        assert!(audit_raw.contains("created_at=2026-12-03T06:00:00Z"));
        assert!(audit_raw.contains("expired_at="));
        assert!(audit_raw.contains("\"actor\":\"expired\""));

        // Expired session is retained in view with expired=true, removed from active map
        let sessions = exec.views().sessions;
        assert_eq!(sessions.len(), 1);
        assert!(sessions[0].expired);
        assert!(exec.state.lock().unwrap().sessions.is_empty());

        // Revoking sessions clears expired ones too
        exec.revoke_sessions();
        assert!(exec.views().sessions.is_empty());

        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn deadlines_follow_first_clock_including_sleep_and_rollback() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(10);
        assert_eq!(
            remaining(deadline, 20_000, now, 10_000),
            Duration::from_secs(10)
        );
        // Wall-clock rollback must never extend remaining duration past monotonic deadline.
        assert_eq!(
            remaining(deadline, 20_000, now, 1_000),
            Duration::from_secs(10)
        );
        // Monotonic reaching deadline expires even if wall clock rolled back.
        assert!(remaining(deadline, 20_000, deadline, 0).is_zero());
        // Wall-clock advancing past wall deadline expires even if Instant paused during sleep.
        assert!(remaining(deadline, 20_000, now, 20_000).is_zero());
        assert!(remaining(deadline, 20_000, now, 90_000).is_zero());
        // visible_expiry_at stays anchored to current wall_ms + remaining.
        assert_eq!(visible_expiry_at(deadline, 20_000, now, 1_000), 11_000);
    }

    #[test]
    fn sandbox_probe_revision_rejects_stale_results_and_needs_recheck_filters_errors() {
        use std::io::{Error, ErrorKind};
        assert!(!sandbox::needs_recheck(&Error::from(ErrorKind::NotFound)));
        assert!(!sandbox::needs_recheck(&sandbox::backend_error(
            Error::from(ErrorKind::Interrupted)
        )));
        assert!(sandbox::needs_recheck(&sandbox::backend_error(
            Error::from(ErrorKind::NotFound)
        )));

        let home = std::env::temp_dir().join(format!("muse-probe-rev-{}", token::generate()));
        std::fs::create_dir_all(&home).unwrap();
        let (access, _) = AccessRuntime::open(&RuntimeProfile {
            kind: ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        });
        let exec = ExecRuntime::new(&home, true, access);
        let first = exec.begin_probe();
        let second = exec.begin_probe();
        let mut unsupported = sandbox::probe_sandbox();
        unsupported.backend = SandboxBackend::Unsupported;
        assert_eq!(exec.apply_probe(second, unsupported), Some(false));
        assert!(!exec.is_enabled());
        let ok_probe = sandbox::probe_sandbox();
        // Stale first revision must be ignored.
        assert_eq!(exec.apply_probe(first, ok_probe.clone()), None);
        assert!(!exec.is_enabled());
        // Fresh revision recovers according to saved preference.
        let third = exec.begin_probe();
        assert_eq!(exec.apply_probe(third, ok_probe), Some(true));
        assert!(exec.is_enabled());
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn trigger_backend_recheck_coalesces_without_invalidating_inflight_probe() {
        let home = std::env::temp_dir().join(format!("muse-recheck-coal-{}", token::generate()));
        std::fs::create_dir_all(&home).unwrap();
        let (access, _) = AccessRuntime::open(&RuntimeProfile {
            kind: ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        });
        let exec = ExecRuntime::new(&home, true, access);
        let (_, observed) = exec.worker_capability().expect("sandbox enabled initially");

        // Simulate an automatic recheck starting for `observed`.
        let ticket1 = {
            let mut state = exec.capability.write().unwrap();
            assert_eq!(state.applied_ticket, observed);
            assert!(!state.recheck_in_flight);
            state.probe_ticket = state.probe_ticket.wrapping_add(1);
            state.recheck_in_flight = true;
            state.probe_ticket
        };
        // A second worker arriving while the first recheck is in flight still observes
        // the old `applied_ticket` and must NOT bump `probe_ticket` or invalidate `ticket1`.
        let (_, observed_during_flight) = exec.worker_capability().unwrap();
        assert_eq!(observed_during_flight, observed);
        exec.trigger_backend_recheck(observed_during_flight);
        assert_eq!(exec.capability.read().unwrap().probe_ticket, ticket1);

        // When the first recheck completes with `Unsupported`, it MUST apply cleanly.
        let mut unsupported = sandbox::probe_sandbox();
        unsupported.backend = SandboxBackend::Unsupported;
        assert_eq!(exec.apply_probe(ticket1, unsupported), Some(false));
        assert!(!exec.is_enabled());
        assert!(!exec.capability.read().unwrap().recheck_in_flight);
        let _ = std::fs::remove_dir_all(home);
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[test]
    fn reconcile_access_revokes_active_timed_grant_when_roots_expand() {
        let home = std::env::temp_dir().join(format!("muse-grant-widen-{}", token::generate()));
        let dir_a = home.join("a");
        let dir_b = home.join("b");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let profile = RuntimeProfile {
            kind: ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        };
        let (access, err) = AccessRuntime::open(&profile);
        assert!(err.is_none());
        let mut policy = crate::core::access::AccessPolicy {
            mode: crate::core::access::ScopeMode::Folders,
            search: crate::core::access::GrantScope::Folders,
            read: crate::core::access::GrantScope::Folders,
            write: crate::core::access::GrantScope::Folders,
            ..Default::default()
        };
        policy.roots.insert("a".into(), dir_a.clone());
        access
            .save_and_reconcile(policy.clone(), true, || {})
            .unwrap();
        let created = access
            .create_agent_token(
                crate::core::agent_tokens::AgentTokenDraft {
                    note: "Alpha".into(),
                    scopes: crate::core::agent_tokens::AgentTokenScopes {
                        read: true,
                        write: true,
                        search: true,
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
        let exec = ExecRuntime::new(&home, true, access.clone());
        let token_view = access
            .agent_token_views(true)
            .into_iter()
            .find(|t| t.id == created.token.id)
            .unwrap();
        let expectation = GrantExpectation {
            run_id: exec.run_id.clone(),
            targets: [(
                created.token.id.clone(),
                ExpectedGrant {
                    grant_version: token_view.grant_version,
                    grant_id: None,
                },
            )]
            .into_iter()
            .collect(),
        };
        exec.grant_timed_auto_approve_batch(
            &[created.token.id.clone()],
            TimedGrantTier::Sandbox,
            900,
            ApprovalActor::LocalDesktop,
            &expectation,
        )
        .unwrap();
        assert_eq!(exec.active_timed_grants().len(), 1);

        // Expanding authorized folders must revoke the existing timed grant instead of
        // silently granting auto-exec in the newly added directory.
        policy.roots.insert("b".into(), dir_b);
        access
            .save_and_reconcile(policy, true, || exec.reconcile_access())
            .unwrap();
        assert!(
            exec.active_timed_grants().is_empty(),
            "widening authorized roots must revoke active timed grants"
        );
        let _ = std::fs::remove_dir_all(home);
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[test]
    fn resolve_approval_at_concurrency_limit_preserves_pending_approval_for_retry() {
        let home = std::env::temp_dir().join(format!("muse-exec-busy-{}", token::generate()));
        let work = home.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let profile = RuntimeProfile {
            kind: ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        };
        let (access, err) = AccessRuntime::open(&profile);
        assert!(err.is_none());
        let mut policy = crate::core::access::AccessPolicy {
            mode: crate::core::access::ScopeMode::Folders,
            search: crate::core::access::GrantScope::Folders,
            read: crate::core::access::GrantScope::Folders,
            write: crate::core::access::GrantScope::Folders,
            ..Default::default()
        };
        policy.roots.insert("work".into(), work);
        access.save_and_reconcile(policy, true, || {}).unwrap();
        let created = access
            .create_agent_token(
                crate::core::agent_tokens::AgentTokenDraft {
                    note: "Busy".into(),
                    scopes: crate::core::agent_tokens::AgentTokenScopes {
                        read: true,
                        write: true,
                        search: true,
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
        let exec = ExecRuntime::new(&home, true, access.clone());
        exec.set_exec_concurrency_limit(1);

        let principal = access.principal_by_id(&created.token.id).unwrap();
        let submit_one = |cmd: &str| {
            let guard = access.legacy_requests.read().unwrap();
            exec.submit(
                &principal,
                ExecRequest {
                    root: "work".into(),
                    cwd: None,
                    mode: if cfg!(windows) {
                        ExecMode::Cmd
                    } else {
                        ExecMode::Sh
                    },
                    command: Some(cmd.into()),
                    program: None,
                    args: Vec::new(),
                    timeout_sec: None,
                    wait_ms: Some(0),
                    wait_for_approval: false,
                    unsandboxed: false,
                    reason: None,
                },
                guard,
                "127.0.0.1",
            )
            .unwrap()
        };
        let (code, view) = submit_one("echo retry-ok");
        assert_eq!(code, 202);
        let approval_id = view.approval.clone().unwrap().id;
        let (_, blocker) = submit_one("echo running-slot");

        // Mark the second job as Running so the concurrency limit (1) is full.
        {
            let mut state = exec.state.lock().unwrap();
            state
                .approvals
                .remove(&blocker.approval.clone().unwrap().id);
            state.jobs.get_mut(&blocker.job_id).unwrap().status = ExecJobStatus::Running;
        }

        // Approving while at concurrency limit must return an error WITHOUT destroying
        // the pending approval so the user can retry once the slot frees up.
        assert!(
            exec.resolve_approval_by(
                &approval_id,
                ApprovalDecision::AllowOnce,
                ApprovalActor::LocalDesktop,
            )
            .is_err()
        );
        assert_eq!(exec.pending_approvals().len(), 1);
        assert_eq!(
            exec.get_job_for(&principal.token_id, &view.job_id)
                .unwrap()
                .status,
            ExecJobStatus::AwaitingApproval
        );

        // Free the slot and verify the preserved approval can now be denied cleanly.
        exec.state.lock().unwrap().jobs.remove(&blocker.job_id);
        assert_eq!(
            exec.resolve_approval_by(
                &approval_id,
                ApprovalDecision::Deny,
                ApprovalActor::LocalDesktop,
            )
            .unwrap(),
            true
        );
        assert!(exec.pending_approvals().is_empty());
        let _ = std::fs::remove_dir_all(home);
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[test]
    fn pending_approval_queue_enforces_per_token_and_global_limits() {
        let home = std::env::temp_dir().join(format!(
            "muse-exec-approval-cap-{}",
            crate::core::token::generate()
        ));
        let work = home.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let profile = RuntimeProfile {
            kind: ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        };
        let (access, err) = AccessRuntime::open(&profile);
        assert!(err.is_none());
        let mut policy = crate::core::access::AccessPolicy {
            mode: crate::core::access::ScopeMode::Folders,
            search: crate::core::access::GrantScope::Folders,
            read: crate::core::access::GrantScope::Folders,
            write: crate::core::access::GrantScope::Folders,
            ..Default::default()
        };
        policy.roots.insert("work".into(), work);
        access.save_and_reconcile(policy, true, || {}).unwrap();

        let exec = ExecRuntime::new(&home, true, access.clone());
        let make_principal = |id: &str| AgentPrincipal {
            token_id: id.into(),
            muse_name: Some(id.into()),
            previous_muse_name: None,
            note: String::new(),
            token_hint: "test".into(),
            agent_task_inbox_mode: Default::default(),
            roots: None,
            scopes: crate::core::agent_tokens::AgentTokenScopes {
                read: true,
                write: true,
                search: true,
                exec: true,
                agent_tasks: false,
            },
            ..Default::default()
        };
        let shell_mode = if cfg!(windows) {
            ExecMode::Cmd
        } else {
            ExecMode::Sh
        };
        let submit_approval = |principal: &AgentPrincipal, idx: usize| {
            let guard = access.legacy_requests.read().unwrap();
            exec.submit(
                principal,
                ExecRequest {
                    root: "work".into(),
                    cwd: None,
                    mode: shell_mode,
                    command: Some(format!("echo approval-{idx}")),
                    program: None,
                    args: Vec::new(),
                    timeout_sec: None,
                    wait_ms: Some(0),
                    wait_for_approval: false,
                    unsandboxed: false,
                    reason: None,
                },
                guard,
                "127.0.0.1",
            )
        };

        // 1. Single token is capped at MAX_PENDING_APPROVALS_PER_TOKEN (8)
        let tok_a = make_principal("tok_a");
        for i in 0..MAX_PENDING_APPROVALS_PER_TOKEN {
            let (code, view) = submit_approval(&tok_a, i).expect("within per-token cap");
            assert_eq!(code, 202);
            assert_eq!(view.status, ExecJobStatus::AwaitingApproval);
        }
        assert!(matches!(
            submit_approval(&tok_a, 999),
            Err(ExecSubmitError::TooManyPendingApprovals)
        ));
        assert_eq!(
            exec.pending_approvals().len(),
            MAX_PENDING_APPROVALS_PER_TOKEN
        );

        // 2. Other tokens can still submit up to the global cap (24), then hit TooManyPendingApprovals
        let tok_b = make_principal("tok_b");
        let tok_c = make_principal("tok_c");
        let tok_d = make_principal("tok_d");
        for i in 0..MAX_PENDING_APPROVALS_PER_TOKEN {
            submit_approval(&tok_b, i).expect("tok_b within cap");
            submit_approval(&tok_c, i).expect("tok_c within cap");
        }
        assert_eq!(exec.pending_approvals().len(), MAX_PENDING_APPROVALS);
        assert!(matches!(
            submit_approval(&tok_d, 0),
            Err(ExecSubmitError::TooManyPendingApprovals)
        ));

        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn decode_process_output_handles_utf8_and_platform_codepage() {
        assert_eq!(decode_process_output(b""), "");
        assert_eq!(
            decode_process_output("拒绝访问 / ok".as_bytes()),
            "拒绝访问 / ok"
        );

        #[cfg(windows)]
        {
            use windows_sys::Win32::Globalization::{CP_OEMCP, WideCharToMultiByte};

            let encode_oem_lossless = |sample: &str| -> Option<Vec<u8>> {
                let wide: Vec<u16> = sample.encode_utf16().collect();
                let mut used_default: i32 = 0;
                let needed = unsafe {
                    WideCharToMultiByte(
                        CP_OEMCP,
                        0,
                        wide.as_ptr(),
                        wide.len() as i32,
                        std::ptr::null_mut(),
                        0,
                        std::ptr::null(),
                        &mut used_default,
                    )
                };
                if needed <= 0 || used_default != 0 {
                    return None;
                }
                let mut buf = vec![0u8; needed as usize];
                used_default = 0;
                let written = unsafe {
                    WideCharToMultiByte(
                        CP_OEMCP,
                        0,
                        wide.as_ptr(),
                        wide.len() as i32,
                        buf.as_mut_ptr(),
                        needed,
                        std::ptr::null(),
                        &mut used_default,
                    )
                };
                if written <= 0 || used_default != 0 {
                    return None;
                }
                buf.truncate(written as usize);
                Some(buf)
            };

            let (sample, oem_bytes) = ["拒绝访问: path", "café: path"]
                .into_iter()
                .find_map(|s| encode_oem_lossless(s).map(|b| (s, b)))
                .expect("OEM codepage should encode at least one non-ASCII sample");
            assert!(
                std::str::from_utf8(&oem_bytes).is_err(),
                "sample OEM bytes should not be valid UTF-8"
            );
            assert_eq!(decode_process_output(&oem_bytes), sample);
        }
    }

    #[test]
    fn detect_sandbox_subprocess_hint_flags_multi_process_access_denied_only() {
        let playwright_err = "Cannot launch Node.js executable at D:\\Software\\cloakbrowser\\.venv\\Lib\\site-packages\\playwright\\driver\\node.exe: [WinError 5] 拒绝访问。";
        assert!(
            detect_sandbox_subprocess_hint(
                true,
                ExecJobStatus::Completed,
                Some(1),
                "",
                playwright_err,
            )
            .is_some()
        );
        // English POSIX/Windows spawn denial also triggers.
        assert!(
            detect_sandbox_subprocess_hint(
                true,
                ExecJobStatus::Completed,
                Some(1),
                "",
                "Error: spawn EACCES permission denied launching driver",
            )
            .is_some()
        );
        // Unsandboxed jobs never emit the sandbox hint.
        assert!(
            detect_sandbox_subprocess_hint(
                false,
                ExecJobStatus::Completed,
                Some(1),
                "",
                playwright_err,
            )
            .is_none()
        );
        // Zero exit code never emits the hint.
        assert!(
            detect_sandbox_subprocess_hint(
                true,
                ExecJobStatus::Completed,
                Some(0),
                "",
                playwright_err,
            )
            .is_none()
        );
        // Ordinary single-process command failures without subprocess/access-denied signals stay untouched.
        assert!(
            detect_sandbox_subprocess_hint(
                true,
                ExecJobStatus::Completed,
                Some(1),
                "",
                "fatal: not a git repository (or any of the parent directories): .git",
            )
            .is_none()
        );
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[test]
    fn awaiting_approval_dedup_reuses_identical_pending_per_token_only() {
        let home = std::env::temp_dir().join(format!(
            "muse-exec-dedup-{}",
            crate::core::token::generate()
        ));
        let work = home.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let profile = RuntimeProfile {
            kind: ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        };
        let (access, err) = AccessRuntime::open(&profile);
        assert!(err.is_none());
        let mut policy = crate::core::access::AccessPolicy {
            mode: crate::core::access::ScopeMode::Folders,
            search: crate::core::access::GrantScope::Folders,
            read: crate::core::access::GrantScope::Folders,
            write: crate::core::access::GrantScope::Folders,
            ..Default::default()
        };
        policy.roots.insert("work".into(), work);
        access.save_and_reconcile(policy, true, || {}).unwrap();

        let exec = ExecRuntime::new(&home, true, access.clone());
        let create_principal = |note: &str| {
            let created = access
                .create_agent_token(
                    crate::core::agent_tokens::AgentTokenDraft {
                        note: note.into(),
                        scopes: crate::core::agent_tokens::AgentTokenScopes {
                            read: true,
                            write: true,
                            search: true,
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
            access.principal_by_id(&created.token.id).unwrap()
        };
        let shell_mode = if cfg!(windows) {
            ExecMode::Cmd
        } else {
            ExecMode::Sh
        };
        let tok_a = create_principal("tok_a");
        let tok_b = create_principal("tok_b");
        let req = |cmd: &str, timeout: Option<u64>| ExecRequest {
            root: "work".into(),
            cwd: None,
            mode: shell_mode,
            command: Some(cmd.into()),
            timeout_sec: timeout,
            ..Default::default()
        };

        let (code1, view1) = exec
            .submit(
                &tok_a,
                req("echo dedup-test", None),
                access.legacy_requests.read().unwrap(),
                "test",
            )
            .unwrap();
        assert_eq!(code1, 202);
        assert_eq!(view1.status, ExecJobStatus::AwaitingApproval);
        assert_eq!(
            view1.poll_url.as_deref(),
            Some(format!("/agent/v1/exec/{}?wait_ms=20000", view1.job_id).as_str())
        );
        assert_eq!(view1.next_action, Some("poll_until_terminal"));
        let apr1 = view1.approval.as_ref().unwrap().id.clone();

        // Identical resubmission by the same token reuses the pending job & approval without creating a second prompt.
        let (code2, view2) = exec
            .submit(
                &tok_a,
                req("echo dedup-test", None),
                access.legacy_requests.read().unwrap(),
                "test",
            )
            .unwrap();
        assert_eq!(code2, 202);
        assert_eq!(view2.job_id, view1.job_id);
        assert_eq!(view2.approval.as_ref().unwrap().id, apr1);
        assert_eq!(exec.pending_approvals().len(), 1);

        // Different timeout or command does not deduplicate.
        let (_, view_diff) = exec
            .submit(
                &tok_a,
                req("echo dedup-test", Some(120)),
                access.legacy_requests.read().unwrap(),
                "test",
            )
            .unwrap();
        assert_ne!(view_diff.job_id, view1.job_id);
        assert_eq!(exec.pending_approvals().len(), 2);

        // Another token submitting the exact same command gets its own isolated approval.
        let (_, view_b) = exec
            .submit(
                &tok_b,
                req("echo dedup-test", None),
                access.legacy_requests.read().unwrap(),
                "test",
            )
            .unwrap();
        assert_ne!(view_b.job_id, view1.job_id);
        assert_eq!(exec.pending_approvals().len(), 3);

        // Once denied (terminal), poll_url/next_action are omitted and resubmitting creates a fresh job.
        assert!(
            exec.resolve_approval_by(&apr1, ApprovalDecision::Deny, ApprovalActor::LocalDesktop)
                .unwrap()
        );
        let denied = exec.get_job_for(&tok_a.token_id, &view1.job_id).unwrap();
        assert_eq!(denied.status, ExecJobStatus::Denied);
        assert!(denied.poll_url.is_none());
        assert!(denied.next_action.is_none());

        let (_, view_after_deny) = exec
            .submit(
                &tok_a,
                req("echo dedup-test", None),
                access.legacy_requests.read().unwrap(),
                "test",
            )
            .unwrap();
        assert_ne!(view_after_deny.job_id, view1.job_id);

        let _ = std::fs::remove_dir_all(home);
    }
}
