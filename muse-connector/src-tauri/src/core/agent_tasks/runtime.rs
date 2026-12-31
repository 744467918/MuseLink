//! Agent 任务总线运行时：状态机、CAS 认领锁、Plan-First 门控、澄清挂起、3 轮返工熔断、
//! Git Worktree 生命周期、空间管理与令牌紧急停用原子联动。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
#[path = "collaboration.rs"]
mod collaboration;
#[path = "handoff.rs"]
mod handoff;
#[path = "inspection.rs"]
mod inspection;
use super::model::{
    ContextPointer, DEFAULT_MAX_HANDOFFS, DEFAULT_MAX_INBOX_HANDOFFS, FailedAttempt,
    HandoffFileEntry, MessageSenderRole, MuseHandoffNoticeView, MuseResult, MuseResultNoticeView,
    MuseResultOutcome, PreviousAttempt, SideEffectRecord, TaskDirection, TaskDiskUsage,
    TaskEndpoint, TaskMessage, TaskMessageKind, UpstreamTaskContext, clean_context_pointers,
    clean_failed_attempts, clean_side_effects, clean_unverified, merge_failed_attempts,
    merge_side_effects, parse_short_code_seq,
};
pub use inspection::TaskQuery;
use std::time::{Duration, Instant};

use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::watch;

/// 远程审批台列出 Muse 交回结果的时间窗口（小时）。
const RECENT_MUSE_RESULT_HOURS: i64 = 24;
/// 状态提示中 Muse 结果摘要的最大字节数（完整内容通过任务详情读取）。
const MUSE_RESULT_NOTICE_BYTES: usize = 600;
/// `/approval/api/state` 最多返回的待 Muse 签收反向交接条目数（保留最新条目）。
const MAX_AWAITING_MUSE_HANDOFFS: usize = 32;
/// `/approval/api/state` 最多返回的近期 Muse 结果条目数（保留最新条目）。
const MAX_RECENT_MUSE_RESULTS: usize = 30;

use super::super::access::{ERR_NOT_AUTHORIZED, ERR_PROTECTED, Operation};
use super::super::access_runtime::AccessRuntime;
use super::super::agent_tokens::{AgentPrincipal, AgentTaskInboxMode, AgentTaskRole};
use super::super::audit::{AuditEntry, now_iso};
use super::super::cli_runner::{AutoStartError, TargetWorker, infer_mcp_client_target_worker};
use super::super::token;
use super::git_ops;
use super::model::{
    AcceptanceMode, AgentTaskReplyAction, AgentTaskReplyRequest, AgentTaskStatus,
    AgentTaskStatusView, AgentTaskSubmitRequest, AgentTasksSnapshot, AssistantAdvice,
    BatchAcceptItem, BatchAcceptOutcome, BatchAcceptSkipped, CLAIM_ANSWERED_CLARIFICATIONS_CAP,
    CLAIM_MESSAGES_CAP, CLAIM_PREVIOUS_RESULT_SUMMARY_MAX_BYTES, CLAIM_UPSTREAM_SUMMARY_MAX_BYTES,
    CLAIM_UPSTREAM_TOTAL_SUMMARY_MAX_BYTES, ChecklistItem, ChecklistStatus, ClarificationQuestion,
    ConnectedMcpClient, DEFAULT_APPROVAL_TTL_SECS, DEFAULT_MAX_ACTIVE_TASKS, DEFAULT_SPACE_ID,
    EffectivePolicy, GitBaseline, HandoffFilePreview, MAX_ACTIVE_SUBTASKS_PER_PARENT,
    MAX_ADVICE_EVALS, MAX_ADVICE_OPTIONS, MAX_ADVICE_SUMMARY_CHARS, MAX_ALLOWED_HANDOFFS,
    MAX_ALLOWED_REVISIONS, MAX_ASSISTANT_ADVICES, MAX_AUTO_CONTINUES, MAX_CONTEXT_REF_HASH_BYTES,
    MAX_PLAN_FILES, MAX_QUESTION_OPTIONS, MAX_SPACE_GUARDRAIL_CHARS, MAX_SPACE_GUARDRAILS,
    MAX_SUBTASK_DEPTH, MAX_SUMMARY_BYTES, MAX_TIMEOUT_SEC, MCP_SECTION_EVENTS_CAP, MIN_TIMEOUT_SEC,
    ManagedWorktreeState, PurgeArchivedOutcome, RevisionFeedback, SpaceGovernanceInput,
    SpacePolicy, TaskApprovalHint, TaskApprovalView, TaskDeleteOutcome, TaskDetailView, TaskEvent,
    TaskFileDiff, TaskPlan, TaskRecord, TaskRemoteReviewView, TaskResult, TaskSpace,
    TaskSpaceSummary, VerificationRun, WorkerIdentity, WorkspaceMode, is_decision_event,
    merge_effective_out_of_scope, sanitize_multiline, sanitize_single_line, truncate_utf8_bytes,
};
use super::store::{EventsUndo, IdempotencyEntry, PendingTaskRevocation, TaskStore};
use super::trash;

pub const MAX_TASK_WAIT_MS: u64 = 25_000;

#[derive(Debug, Clone, Copy)]
pub(crate) enum AgentTaskUnavailableReason {
    Disabled,
    Scope,
    WritableRoot,
    ReadableRoot,
}

// Immutable per-request projection. No access locks or path resolution under the task lock.
struct TaskVisibility<'a> {
    token: &'a str,
    assistant: bool,
    readable: BTreeSet<PathBuf>,
}

impl TaskVisibility<'_> {
    fn allows(&self, task: &TaskRecord) -> bool {
        task.visible_for(self.token)
            || (self.assistant
                && task.visible_to_muse()
                && task.direction == TaskDirection::MuseToAgent
                && self.readable.contains(&task.source_cwd))
    }

    fn filter_status(&self, view: &mut AgentTaskStatusView, st: &RuntimeState) {
        if !self.assistant {
            return;
        }
        let visible = |id: &String| st.tasks.get(id).is_some_and(|t| self.allows(t));
        let count = view.depends_on.len();
        view.depends_on.retain(visible);
        if view.depends_on.len() < count && view.status == AgentTaskStatus::BlockedByDependency {
            // The stored reason may name a dependency outside this assistant's scope.
            view.terminal_reason = Some("upstream dependency failed or unavailable".into());
        }
        view.inherited_from_task_id = view.inherited_from_task_id.take().filter(visible);
        view.approval_hint = None;
        view.worker = None;
        if let Some(previous) = &mut view.previous_attempt {
            previous.worker = None;
        }
    }
}

pub trait TaskAuditSink: Send + Sync {
    fn record_task_audit(&self, entry: AuditEntry);
}

#[derive(Debug, Clone)]
pub enum TaskError {
    Disabled,
    Forbidden(String),
    Invalid(String),
    NotFound,
    Conflict(String),
    Busy(String),
    Internal(String),
}

impl TaskError {
    pub fn message(&self) -> &str {
        match self {
            Self::Disabled => "agent tasks are disabled",
            Self::Forbidden(m)
            | Self::Invalid(m)
            | Self::Conflict(m)
            | Self::Busy(m)
            | Self::Internal(m) => m,
            Self::NotFound => "task not found",
        }
    }
}

impl std::fmt::Display for TaskError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

#[derive(Debug, Clone)]
pub struct PreparedCliWorkspace {
    pub effective_cwd: PathBuf,
    pub last_change_seq: u64,
    pub workspace_mode: WorkspaceMode,
}

struct WorktreeSetup {
    mode: WorkspaceMode,
    effective_cwd: PathBuf,
    managed_worktree: Option<ManagedWorktreeState>,
    baseline: GitBaseline,
    inheritance: Option<String>,
    fallback: Option<&'static str>,
}

#[derive(Debug, Clone)]
pub struct PlanSubmitInput {
    pub summary: String,
    pub files_to_touch: Vec<String>,
    pub risks: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ReleaseDetails {
    pub progress_summary: Option<String>,
    pub next_step: Option<String>,
    pub unverified: Vec<String>,
    pub pointers: Vec<ContextPointer>,
    pub failed_attempts: Vec<FailedAttempt>,
    pub side_effects: Vec<SideEffectRecord>,
}

#[derive(Debug, Clone, Default)]
pub struct ResultSubmitInput {
    pub summary: String,
    pub checklist: Vec<ChecklistItem>,
    pub verification_runs: Vec<VerificationRun>,
    pub failed_attempts: Vec<FailedAttempt>,
    pub unverified: Vec<String>,
    pub side_effects: Vec<SideEffectRecord>,
    pub external_ref: Option<Value>,
    pub self_reported_usage: Option<Value>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct McpTaskSummary {
    pub target_worker: Option<TargetWorker>,
    pub effective_target_worker: Option<TargetWorker>,
    pub routing_generation: u64,
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_code: Option<String>,
    pub space_id: String,
    pub title: String,
    pub goal: String,
    pub root: String,
    pub cwd: String,
    pub status: AgentTaskStatus,
    pub workspace_mode: WorkspaceMode,
    pub require_plan_review: bool,
    pub revision: u32,
    pub max_revisions: u32,
    #[serde(default)]
    pub handoff_count: u32,
    pub claimed_by: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct McpClaimPayload {
    pub effective_require_plan_review: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_attempt: Option<PreviousAttempt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_code: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_attempts: Vec<FailedAttempt>,
    #[serde(default, skip_serializing_if = "super::model::is_zero_u32")]
    pub failed_attempts_dropped: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub side_effects: Vec<SideEffectRecord>,
    #[serde(default, skip_serializing_if = "super::model::is_zero_u32")]
    pub side_effects_dropped: u32,
    #[serde(default, skip_serializing_if = "super::model::is_zero_u32")]
    pub irreversible_side_effects_dropped: u32,
    #[serde(default)]
    pub handoff_count: u32,
    #[serde(default = "super::model::default_max_handoffs")]
    pub max_handoffs: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub upstream_contexts: Vec<UpstreamTaskContext>,
    pub task_id: String,
    pub space_id: String,
    pub status: AgentTaskStatus,
    pub revision: u32,
    pub max_revisions: u32,
    pub effective_cwd: String,
    pub handoff_dir: String,
    pub workspace_mode: WorkspaceMode,
    pub worktree_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_context: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub space_guardrails: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub space_default_out_of_scope: Vec<String>,
    pub spec: super::model::TaskSpec,
    pub boundary_notice: String,
    pub latest_revision_feedback: Option<RevisionFeedback>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<super::model::TaskMessage>,
    #[serde(default, skip_serializing_if = "super::model::is_zero_usize")]
    pub messages_total: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub messages_truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<super::model::TaskPlan>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clarifications: Vec<super::model::ClarificationQuestion>,
    #[serde(default, skip_serializing_if = "super::model::is_zero_usize")]
    pub clarifications_total: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clarifications_truncated: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub existing_handoff_files: Vec<super::model::HandoffFileEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale_context_refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drift_notices: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_result_summary: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub previous_result_summary_truncated: bool,
}

#[derive(Default)]
struct PendingWrites {
    previous_cursor: u64,
    spaces: bool,
    index: bool,
    short_code_seq: bool,
    tasks: Vec<(TaskRecord, Vec<TaskEvent>, Option<GitBaseline>)>,
}

struct RuntimeState {
    // Monotonic commit instants for live claims only. Hooks never survive a restart.
    hook_claims: HashMap<String, Instant>,
    metadata_busy: bool,
    pending: PendingWrites,
    enabled: bool,
    default_workspace_mode: WorkspaceMode,
    inbox_mode: AgentTaskInboxMode,
    max_active_tasks: usize,
    max_inbox_handoffs: usize,
    mcp_running: bool,
    mcp_port: Option<u16>,
    mcp_token_hint: Option<String>,
    mcp_last_client: Option<String>,
    mcp_last_seen_at: Option<String>,
    mcp_last_auth_error_at: Option<String>,
    mcp_clients: HashMap<String, ConnectedMcpClient>,
    exposed_custom_mcp_workers: BTreeSet<String>,
    spaces: Vec<TaskSpace>,
    tasks: HashMap<String, TaskRecord>,
    baselines: HashMap<String, GitBaseline>,
    preparing: std::collections::HashSet<String>,
    deleting: std::collections::HashSet<String>,
    worktree_ops: std::collections::HashSet<String>,
    idempotency: HashMap<String, IdempotencyEntry>,
    change_seq: u64,
    short_code_seq: u64,
    // 最近一次成功落盘的已提交镜像，用于在写盘失败（如 meta.json 被占用）时原子回滚内存状态。
    committed_spaces: Vec<TaskSpace>,
    committed_tasks: HashMap<String, TaskRecord>,
    committed_baselines: HashMap<String, GitBaseline>,
    committed_idempotency: HashMap<String, IdempotencyEntry>,
    committed_short_code_seq: u64,
    expire_retry_after: Option<Instant>,
}

fn effective_policy_for_space(st: &RuntimeState, space_id: &str) -> EffectivePolicy {
    let policy = st
        .spaces
        .iter()
        .find(|s| s.space_id == space_id)
        .and_then(|s| s.policy.as_ref());
    EffectivePolicy::resolve(st.inbox_mode, st.default_workspace_mode, policy)
}

fn evaluate_auto_accept_gate(
    result: &TaskResult,
    existing_side_effects: &[SideEffectRecord],
    irreversible_side_effects_dropped: u32,
) -> Result<(), Vec<&'static str>> {
    let git = &result.git_evidence;
    let mut reasons = Vec::new();
    if !git.git_available {
        reasons.push("git_unavailable");
    }
    if git.evidence_complete != Some(true) {
        reasons.push("evidence_incomplete");
    }
    if git.has_uncommitted_changes {
        reasons.push("uncommitted_changes_pending_finalization");
    }
    if !git.preexisting_dirty_files.is_empty() {
        reasons.push("preexisting_dirty_baseline");
    }
    if !git.drift_warnings.is_empty() {
        reasons.push("drift_warnings_present");
    }
    if !git.sensitive_paths_touched.is_empty() {
        reasons.push("sensitive_paths_touched");
    }
    if !git.out_of_scope_paths_touched.is_empty() {
        reasons.push("out_of_scope_paths_touched");
    }
    if !result.unverified.is_empty() {
        reasons.push("unverified_items_present");
    }
    if result
        .checklist
        .iter()
        .any(|c| matches!(c.status, ChecklistStatus::Failed | ChecklistStatus::Blocked))
    {
        reasons.push("checklist_not_passed");
    }
    if result
        .side_effects
        .iter()
        .any(|s| s.reversible == Some(false))
        || existing_side_effects
            .iter()
            .any(|s| s.reversible == Some(false))
        || irreversible_side_effects_dropped > 0
    {
        reasons.push("irreversible_side_effects");
    }
    if reasons.is_empty() {
        Ok(())
    } else {
        Err(reasons)
    }
}

fn mark_run_delivered(record: &mut TaskRecord, worker_id: &str) {
    if let Some(run) = record.cli_executions.iter_mut().rev().find(|r| {
        r.claimed && r.handoff == record.handoff_count && r.worker_id.as_deref() == Some(worker_id)
    }) {
        run.delivered = true;
    }
}

impl RuntimeState {
    fn allows_auto_dispatch(&self, task: &TaskRecord) -> bool {
        task.auto_dispatch_eligible()
            && !effective_policy_for_space(self, &task.space_id).disable_auto_cli
    }

    // Resolve ownership before exposing any reservation state to a caller.
    fn check_visible(&self, id: &str, token: Option<&str>) -> Result<(), TaskError> {
        let task = self.tasks.get(id).ok_or(TaskError::NotFound)?;
        if token.is_some_and(|tid| !task.visible_for(tid)) {
            return Err(TaskError::NotFound);
        }
        Ok(())
    }

    pub(super) fn allocate_short_code(&mut self) -> Option<String> {
        let next = self.short_code_seq.checked_add(1)?;
        self.short_code_seq = next;
        self.pending.short_code_seq = true;
        Some(format!("#{next}"))
    }

    pub(super) fn is_space_archived(&self, space_id: &str) -> bool {
        self.spaces
            .iter()
            .any(|s| s.space_id == space_id && s.archived)
    }

    pub(super) fn is_effectively_archived(&self, task: &TaskRecord) -> bool {
        task.archived || self.is_space_archived(&task.space_id)
    }

    /// 合并任务自身 `out_of_scope`、创建时快照的祖先限制、当前祖先链路 `out_of_scope` 及所属空间 `default_out_of_scope`（只收不放）。
    pub(super) fn effective_out_of_scope_for(&self, task: &TaskRecord) -> Vec<String> {
        let mut inherited = task.inherited_out_of_scope.clone();
        let mut seen_parents = std::collections::HashSet::new();
        let mut cursor = task.spec.parent_task_id.as_deref();
        while let Some(pid) = cursor {
            if !seen_parents.insert(pid.to_owned()) {
                break;
            }
            let Some(parent) = self.tasks.get(pid) else {
                break;
            };
            inherited.extend(parent.spec.out_of_scope.iter().cloned());
            inherited.extend(parent.inherited_out_of_scope.iter().cloned());
            cursor = parent.spec.parent_task_id.as_deref();
        }
        if let Some(space) = self.spaces.iter().find(|s| s.space_id == task.space_id) {
            inherited.extend(space.default_out_of_scope.iter().cloned());
        }
        merge_effective_out_of_scope(&task.spec.out_of_scope, &inherited)
    }

    pub(super) fn active_muse_to_agent_count(&self) -> usize {
        self.tasks
            .values()
            .filter(|t| {
                t.direction != TaskDirection::AgentToMuse
                    && !self.is_effectively_archived(t)
                    && t.status.is_active()
            })
            .count()
    }

    pub(super) fn active_inbox_handoff_count(&self) -> usize {
        self.tasks
            .values()
            .filter(|t| {
                t.direction == TaskDirection::AgentToMuse
                    && !self.is_effectively_archived(t)
                    && t.status.is_active()
            })
            .count()
    }

    pub(super) fn ensure_active_capacity_for(
        &self,
        additional_m2a: usize,
        additional_a2m: usize,
    ) -> Result<(), TaskError> {
        if additional_m2a > 0
            && self
                .active_muse_to_agent_count()
                .saturating_add(additional_m2a)
                > self.max_active_tasks
        {
            return Err(TaskError::Busy(
                "too many active agent tasks; wait for completion or cancel an existing task"
                    .to_owned(),
            ));
        }
        if additional_a2m > 0
            && self
                .active_inbox_handoff_count()
                .saturating_add(additional_a2m)
                > self.max_inbox_handoffs
        {
            return Err(TaskError::Busy(
                "too many pending Muse handoffs; acknowledge or archive existing handoffs first"
                    .to_owned(),
            ));
        }
        Ok(())
    }
}

type ArchivedBytesCacheEntry = (Vec<(String, Option<PathBuf>)>, std::time::Instant, u64);

const ARCHIVED_BYTES_CACHE_TTL: Duration = Duration::from_secs(60);

struct PendingRevocationLedger {
    /// 是否已与磁盘 `pending-revocations.json` 完成至少一次成功加载同步。
    /// 为 `false` 时严禁使用内存快照覆盖磁盘文件，防止启动时暂不可读/损坏的既有记录被覆盖丢失。
    synced_from_disk: bool,
    last_load_error: Option<String>,
    /// 以 `(task_id, token_id)` 为键，避免同一启动漏载任务被多个待核验令牌互相覆盖。
    entries: HashMap<(String, String), PendingTaskRevocation>,
}

impl PendingRevocationLedger {
    fn sorted_entries(&self) -> Vec<PendingTaskRevocation> {
        let mut list: Vec<PendingTaskRevocation> = self.entries.values().cloned().collect();
        list.sort_by(|a, b| {
            a.task_id
                .cmp(&b.task_id)
                .then_with(|| a.token_id.cmp(&b.token_id))
        });
        list
    }
}

struct WorktreeUnmergedCacheEntry {
    change_seq: u64,
    merged: bool,
    cleaned: bool,
    has_unmerged: bool,
    checked_at: Instant,
}

const WORKTREE_UNMERGED_CACHE_TTL: Duration = Duration::from_secs(15);
const WORKTREE_UNMERGED_CACHE_MAX_ENTRIES: usize = 256;

pub struct AgentTaskRuntime {
    store: TaskStore,
    access: Arc<AccessRuntime>,
    state: Mutex<RuntimeState>,
    /// 持久化待补偿撤销账本（独立于 `state` 锁，严禁与 `state` 嵌套加锁）。
    pending_revocations: Mutex<PendingRevocationLedger>,
    archived_bytes_cache: Mutex<Option<ArchivedBytesCacheEntry>>,
    worktree_unmerged_cache: Mutex<HashMap<String, WorktreeUnmergedCacheEntry>>,
    handoff_writer: Mutex<()>,
    metadata_idle: Condvar,
    #[cfg(test)]
    pub(crate) before_cli_prepare: OnceLock<Box<dyn Fn() + Send + Sync>>,
    #[cfg(test)]
    pub(crate) before_delete_disk_usage: OnceLock<Box<dyn Fn() + Send + Sync>>,
    #[cfg(test)]
    before_worktree_cleanup: OnceLock<Box<dyn Fn() + Send + Sync>>,
    #[cfg(test)]
    before_requeue_commit: OnceLock<Box<dyn Fn() + Send + Sync>>,
    #[cfg(test)]
    before_execution_save: OnceLock<Box<dyn Fn() + Send + Sync>>,
    #[cfg(test)]
    after_claim_phase1_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    changed: Condvar,
    events_tx: watch::Sender<u64>,
    audit: OnceLock<Arc<dyn TaskAuditSink>>,
    on_approval_created: OnceLock<Arc<dyn Fn(&TaskApprovalView) + Send + Sync>>,
    on_change: OnceLock<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(test)]
    on_wait_entered: Mutex<Option<Arc<dyn Fn(&str) + Send + Sync>>>,
}

struct MetadataIoGuard<'a> {
    runtime: &'a AgentTaskRuntime,
    active: bool,
}

impl<'a> MetadataIoGuard<'a> {
    fn finish(mut self) -> MutexGuard<'a, RuntimeState> {
        let mut st = self.runtime.state.lock().unwrap();
        st.metadata_busy = false;
        self.active = false;
        self.runtime.metadata_idle.notify_all();
        st
    }
}

impl Drop for MetadataIoGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            let mut st = self
                .runtime
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            st.metadata_busy = false;
            self.active = false;
            self.runtime.metadata_idle.notify_all();
        }
    }
}

struct TaskDeleteGuard<'a> {
    runtime: &'a AgentTaskRuntime,
    task_id: String,
}

impl Drop for TaskDeleteGuard<'_> {
    fn drop(&mut self) {
        let mut st = self
            .runtime
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        st.deleting.remove(&self.task_id);
    }
}

struct TaskWorktreeOpGuard<'a> {
    runtime: &'a AgentTaskRuntime,
    task_id: String,
}

impl Drop for TaskWorktreeOpGuard<'_> {
    fn drop(&mut self) {
        let mut st = self
            .runtime
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        st.worktree_ops.remove(&self.task_id);
    }
}

#[derive(Debug, Clone)]
pub struct QueuedAutoDispatchCandidate {
    pub is_resume: bool,
    pub target_worker: Option<TargetWorker>,
    pub routing_generation: u64,
    pub task_id: String,
    pub queued_seq: u64,
    pub last_change_seq: u64,
    pub title: String,
    pub cwd: PathBuf,
    pub timeout_sec: u64,
    pub effective_require_plan_review: bool,
}

const ACTIVE_MCP_CLIENT_TTL_SECS: i64 = 30 * 60;
pub(crate) const MAX_EXPOSED_CUSTOM_MCP_WORKERS: usize = 16;

pub(crate) fn normalize_custom_mcp_slug(raw: &str) -> Option<String> {
    if is_ephemeral_probe_client(raw) || infer_mcp_client_target_worker(raw).is_some() {
        return None;
    }
    let mut slug = String::new();
    let mut separator = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-') {
            if separator {
                slug.push('-');
            }
            slug.push(ch.to_ascii_lowercase());
            separator = false;
        } else {
            separator = true;
        }
    }
    let slug = slug.trim_matches(['-', '_']);
    if !(2..=32).contains(&slug.len())
        || !slug.as_bytes()[0].is_ascii_lowercase()
        || super::super::cli_runner::parse_target_worker(slug).is_ok()
        || infer_mcp_client_target_worker(slug).is_some()
        || is_ephemeral_probe_client(slug)
    {
        return None;
    }
    Some(slug.to_owned())
}

fn custom_identity(client: &ConnectedMcpClient) -> Option<(&str, &str)> {
    if resolve_client_target_worker(client).is_some() {
        return None;
    }
    Some((
        client.custom_slug.as_deref()?,
        client.custom_last_seen_at.as_deref()?,
    ))
}

fn resolve_client_target_worker(client: &ConnectedMcpClient) -> Option<TargetWorker> {
    client.resolved_kind_worker.or_else(|| {
        client
            .capability_eligible
            .then_some(client.resolved_name_worker)
            .flatten()
    })
}

fn collect_connected_mcp_workers(
    clients: &HashMap<String, ConnectedMcpClient>,
) -> Vec<TargetWorker> {
    let mut set = std::collections::BTreeSet::new();
    for client in clients.values() {
        if let Some(target) = resolve_client_target_worker(client) {
            set.insert(target);
        }
    }
    set.into_iter().collect()
}

fn collect_active_mcp_workers(
    clients: &HashMap<String, ConnectedMcpClient>,
    tasks: &HashMap<String, TaskRecord>,
    now_sec: i64,
) -> Vec<TargetWorker> {
    if clients.is_empty() {
        return Vec::new();
    }
    let mut active_task_targets = std::collections::BTreeSet::new();
    for task in tasks.values() {
        if task.archived
            || !matches!(
                task.status,
                AgentTaskStatus::Claimed
                    | AgentTaskStatus::Planning
                    | AgentTaskStatus::AwaitingPlanReview
                    | AgentTaskStatus::Running
                    | AgentTaskStatus::NeedsInput
                    | AgentTaskStatus::AwaitingReview
            )
        {
            continue;
        }
        if task.worker.is_some()
            && let Some(target) = task.claimed_worker_target
        {
            active_task_targets.insert(target);
        }
    }
    let mut set = std::collections::BTreeSet::new();
    for client in clients.values() {
        let Some(target) = resolve_client_target_worker(client) else {
            continue;
        };
        let is_fresh = client
            .trusted_worker_seen_at
            .get(&target)
            .and_then(|ts| chrono::DateTime::parse_from_rfc3339(ts).ok())
            .is_some_and(|dt| now_sec.saturating_sub(dt.timestamp()) <= ACTIVE_MCP_CLIENT_TTL_SECS);
        if is_fresh || active_task_targets.contains(&target) {
            set.insert(target);
        }
    }
    set.into_iter().collect()
}

/// 托管 CLI 以退出码 0 结束时的任务交付状态，用于区分「已正常交付」「仍在等待 MCP 落盘」与「被取消/重排队/失败等非交付退出」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ZeroExitDeliveryState {
    ClaimedWaiting,
    Delivered,
    NotDelivered,
}

impl AgentTaskRuntime {
    pub(crate) fn new(
        bridge_home: &Path,
        initial_enabled: bool,
        default_workspace_mode: WorkspaceMode,
        inbox_mode: AgentTaskInboxMode,
        access: Arc<AccessRuntime>,
    ) -> Arc<Self> {
        let store = TaskStore::new(bridge_home);
        let (spaces, mut tasks, baselines, idempotency) = store.load_all();
        let mut change_seq = store
            .load_cursor()
            .max(tasks.values().map(|t| t.last_change_seq).max().unwrap_or(0));
        let short_code_seq = store.load_short_code_seq().max(
            tasks
                .values()
                .filter_map(|t| t.short_code.as_deref().and_then(parse_short_code_seq))
                .max()
                .unwrap_or(0),
        );
        // 启动恢复时校对事件日志序号，防止历史异常断电或部分写入后新事件与既有 events.jsonl 序号冲突。
        for task in tasks.values_mut() {
            let max_logged_seq = store
                .read_events(&task.task_id)
                .iter()
                .map(|e| e.seq)
                .max()
                .unwrap_or(0);
            if max_logged_seq > task.event_seq {
                task.event_seq = max_logged_seq;
            }
        }
        // Give legacy tasks distinct first-sync positions, even across limited pages.
        let mut legacy: Vec<_> = tasks
            .values_mut()
            .filter(|t| t.last_change_seq == 0)
            .collect();
        legacy.sort_by(|a, b| a.task_id.cmp(&b.task_id));
        change_seq = change_seq.max(legacy.len() as u64);
        for (i, task) in legacy.into_iter().enumerate() {
            task.last_change_seq = i as u64 + 1;
        }
        for task in tasks.values_mut() {
            if task.last_decision_seq == 0
                && task.last_change_seq > 0
                && (task.needs_attention() || task.status.is_terminal())
            {
                task.last_decision_seq = task.last_change_seq;
            }
            if task.status == AgentTaskStatus::Queued
                && task.queued_seq == 0
                && task.last_change_seq > 0
            {
                task.queued_seq = task.last_change_seq;
            }
        }
        let committed_spaces = spaces.clone();
        let committed_tasks = tasks.clone();
        let committed_baselines = baselines.clone();
        let committed_idempotency = idempotency.clone();
        let committed_short_code_seq = short_code_seq;
        let pending_revocations = match store.load_pending_revocations() {
            Ok(list) => PendingRevocationLedger {
                synced_from_disk: true,
                last_load_error: None,
                entries: list
                    .into_iter()
                    .map(|entry| ((entry.task_id.clone(), entry.token_id.clone()), entry))
                    .collect(),
            },
            Err(err) => PendingRevocationLedger {
                synced_from_disk: false,
                last_load_error: Some(err),
                entries: HashMap::new(),
            },
        };
        let (events_tx, _) = watch::channel(change_seq);
        let runtime = Arc::new(Self {
            store,
            access,
            pending_revocations: Mutex::new(pending_revocations),
            archived_bytes_cache: Mutex::new(None),
            worktree_unmerged_cache: Mutex::new(HashMap::new()),
            handoff_writer: Mutex::new(()),
            state: Mutex::new(RuntimeState {
                hook_claims: HashMap::new(),
                metadata_busy: false,
                pending: PendingWrites::default(),
                enabled: initial_enabled,
                default_workspace_mode,
                inbox_mode,
                max_active_tasks: DEFAULT_MAX_ACTIVE_TASKS,
                max_inbox_handoffs: DEFAULT_MAX_INBOX_HANDOFFS,
                mcp_running: false,
                mcp_port: None,
                mcp_token_hint: None,
                mcp_last_client: None,
                mcp_last_seen_at: None,
                mcp_last_auth_error_at: None,
                mcp_clients: HashMap::new(),
                exposed_custom_mcp_workers: BTreeSet::new(),
                spaces,
                tasks,
                baselines,
                preparing: Default::default(),
                deleting: Default::default(),
                worktree_ops: Default::default(),
                idempotency,
                change_seq,
                short_code_seq,
                committed_spaces,
                committed_tasks,
                committed_baselines,
                committed_idempotency,
                committed_short_code_seq,
                expire_retry_after: None,
            }),
            metadata_idle: Condvar::new(),
            #[cfg(test)]
            before_cli_prepare: OnceLock::new(),
            #[cfg(test)]
            before_delete_disk_usage: OnceLock::new(),
            #[cfg(test)]
            before_worktree_cleanup: OnceLock::new(),
            #[cfg(test)]
            before_requeue_commit: OnceLock::new(),
            #[cfg(test)]
            before_execution_save: OnceLock::new(),
            #[cfg(test)]
            after_claim_phase1_hook: Mutex::new(None),
            changed: Condvar::new(),
            events_tx,
            audit: OnceLock::new(),
            on_approval_created: OnceLock::new(),
            on_change: OnceLock::new(),
            #[cfg(test)]
            on_wait_entered: Mutex::new(None),
        });
        runtime.recover_dependencies();
        runtime
    }

    pub fn set_audit_sink(&self, sink: Arc<dyn TaskAuditSink>) {
        let _ = self.audit.set(sink);
    }

    pub fn set_approval_notifier(&self, cb: Arc<dyn Fn(&TaskApprovalView) + Send + Sync>) {
        let _ = self.on_approval_created.set(cb);
    }

    pub fn set_on_change(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        let _ = self.on_change.set(cb);
    }

    #[cfg(test)]
    pub(crate) fn set_test_wait_entered_hook(&self, cb: Option<Arc<dyn Fn(&str) + Send + Sync>>) {
        *self.on_wait_entered.lock().unwrap() = cb;
    }

    #[cfg(test)]
    pub(crate) fn access_for_test(&self) -> &Arc<AccessRuntime> {
        &self.access
    }

    #[cfg(test)]
    pub(crate) fn set_before_execution_save_hook_for_test(&self, cb: Box<dyn Fn() + Send + Sync>) {
        let _ = self.before_execution_save.set(cb);
    }

    #[cfg(test)]
    pub(crate) fn reserve_delete_for_test(&self, task_id: &str) {
        self.write_state().deleting.insert(task_id.to_owned());
    }

    #[cfg(test)]
    pub(crate) fn task_dir_for_test(&self, task_id: &str) -> PathBuf {
        self.store.task_dir(task_id)
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.events_tx.subscribe()
    }

    pub fn is_enabled(&self) -> bool {
        self.state.lock().unwrap().enabled
    }

    pub fn set_enabled(&self, enabled: bool) {
        let mut st = self.write_state();
        if st.enabled != enabled {
            st.enabled = enabled;
            let _ = self.finish(st);
        }
    }

    pub fn set_default_workspace_mode(&self, mode: WorkspaceMode) {
        let mut st = self.write_state();
        if st.default_workspace_mode != mode {
            st.default_workspace_mode = mode;
            let _ = self.finish(st);
        }
    }

    pub fn set_inbox_mode(&self, mode: AgentTaskInboxMode) {
        let mut st = self.write_state();
        if st.inbox_mode != mode {
            st.inbox_mode = mode;
            let _ = self.finish(st);
        }
    }

    pub fn set_mcp_status(&self, running: bool, port: Option<u16>, token_hint: Option<String>) {
        let mut st = self.write_state();
        st.mcp_running = running;
        st.mcp_port = port;
        st.mcp_token_hint = token_hint;
        let _ = self.finish(st);
    }

    pub fn record_mcp_activity(&self, client_name: Option<&str>) {
        self.record_mcp_client_activity(client_name, None, None);
    }

    pub fn record_mcp_client_activity(
        &self,
        client_name: Option<&str>,
        client_version: Option<&str>,
        worker_kind: Option<&str>,
    ) {
        self.record_mcp_client_activity_ex(client_name, client_version, worker_kind, false);
    }

    pub fn record_mcp_client_activity_ex(
        &self,
        client_name: Option<&str>,
        client_version: Option<&str>,
        worker_kind: Option<&str>,
        is_tool_call: bool,
    ) {
        self.record_mcp_client_activity_with_eligibility(
            client_name,
            client_version,
            worker_kind,
            is_tool_call,
            true,
        );
    }

    #[cfg(test)]
    pub(crate) fn backdate_queue_for_test(&self, id: &str, now: i64) {
        let mut st = self.state.lock().unwrap();
        let task = st.tasks.get_mut(id).unwrap();
        task.updated_at = chrono::DateTime::from_timestamp(now, 0)
            .unwrap()
            .to_rfc3339();
        assert!(!task.needs_attention_at(now + 179));
        assert!(task.queued_unclaimed_stale_at(now + 180));
        let mut fallback = task.clone();
        fallback.created_at = task.updated_at.clone();
        fallback.updated_at.clear();
        assert!(fallback.queued_unclaimed_stale_at(now + 180));
    }

    #[cfg(test)]
    pub(crate) fn backdate_mcp_client_for_test(&self, client_name: &str, ts: &str) {
        let mut st = self.state.lock().unwrap();
        if let Some(entry) = st.mcp_clients.values_mut().find(|c| c.name == client_name) {
            entry.last_seen_at = ts.to_owned();
            if let Some(seen) = &mut entry.custom_last_seen_at {
                *seen = ts.to_owned();
            }
            for seen in entry.trusted_worker_seen_at.values_mut() {
                *seen = ts.to_owned();
            }
        }
    }

    pub fn record_mcp_client_activity_with_eligibility(
        &self,
        client_name: Option<&str>,
        client_version: Option<&str>,
        worker_kind: Option<&str>,
        is_tool_call: bool,
        name_capability_eligible: bool,
    ) {
        const MAX_TRACKED_MCP_CLIENTS: usize = 16;
        let now = now_iso();
        // Infer TargetWorker on the RAW inputs BEFORE sanitize_single_line strips control chars or truncates.
        let name_trusted_worker = name_capability_eligible
            .then(|| client_name.and_then(infer_mcp_client_target_worker))
            .flatten();
        let kind_trusted_worker = worker_kind.and_then(infer_mcp_client_target_worker);
        // Loose User-Agent matches must never establish or refresh a custom identity.
        let custom_slug = client_name
            .filter(|_| name_capability_eligible && kind_trusted_worker.is_none())
            .and_then(normalize_custom_mcp_slug);
        let cleaned_name = client_name
            .map(|c| sanitize_single_line(c, 64))
            .filter(|c| !c.is_empty());
        if !is_tool_call
            && cleaned_name
                .as_deref()
                .is_some_and(is_ephemeral_probe_client)
        {
            return;
        }
        let cleaned_version = client_version
            .map(|v| sanitize_single_line(v, 32))
            .filter(|v| !v.is_empty());
        let cleaned_kind = worker_kind
            .map(|k| sanitize_single_line(k, 48))
            .filter(|k| !k.is_empty());
        let mut notify = false;
        {
            let mut st = self.state.lock().unwrap();
            let prev_seen = st.mcp_last_seen_at.is_some();
            let prev_err = st.mcp_last_auth_error_at.is_some();
            let client_changed = cleaned_name.is_some() && st.mcp_last_client != cleaned_name;
            if let Some(ref name) = cleaned_name {
                st.mcp_last_client = Some(name.clone());
                let key = name.to_ascii_lowercase();
                if let Some(entry) = st.mcp_clients.get_mut(&key) {
                    entry.last_seen_at = now.clone();
                    if let Some(slug) = custom_slug {
                        entry.custom_slug = Some(slug);
                        entry.custom_last_seen_at = Some(now.clone());
                    }
                    entry.request_count = entry.request_count.saturating_add(1);
                    if name_capability_eligible && !entry.capability_eligible {
                        entry.capability_eligible = true;
                        notify = true;
                    }
                    if let Some(tw) = name_trusted_worker {
                        entry.resolved_name_worker = Some(tw);
                        entry.trusted_worker_seen_at.insert(tw, now.clone());
                    }
                    if worker_kind.is_some() {
                        entry.resolved_kind_worker = kind_trusted_worker;
                        if let Some(tw) = kind_trusted_worker {
                            entry.trusted_worker_seen_at.insert(tw, now.clone());
                        }
                    }
                    if cleaned_version.is_some() && entry.version != cleaned_version {
                        entry.version = cleaned_version.clone();
                        notify = true;
                    }
                    if cleaned_kind.is_some() && entry.worker_kind != cleaned_kind {
                        entry.worker_kind = cleaned_kind.clone();
                        notify = true;
                    }
                    if entry.request_count <= 3 || entry.request_count % 5 == 0 {
                        notify = true;
                    }
                } else {
                    if st.mcp_clients.len() >= MAX_TRACKED_MCP_CLIENTS
                        && let Some(oldest_key) = st
                            .mcp_clients
                            .iter()
                            .min_by(|a, b| a.1.last_seen_at.cmp(&b.1.last_seen_at))
                            .map(|(k, _)| k.clone())
                    {
                        st.mcp_clients.remove(&oldest_key);
                    }
                    let mut trusted_worker_seen_at = std::collections::BTreeMap::new();
                    if let Some(tw) = name_trusted_worker {
                        trusted_worker_seen_at.insert(tw, now.clone());
                    }
                    if let Some(tw) = kind_trusted_worker {
                        trusted_worker_seen_at.insert(tw, now.clone());
                    }
                    st.mcp_clients.insert(
                        key.clone(),
                        ConnectedMcpClient {
                            client_id: key,
                            name: name.clone(),
                            version: cleaned_version,
                            worker_kind: cleaned_kind,
                            capability_eligible: name_capability_eligible,
                            custom_last_seen_at: custom_slug.as_ref().map(|_| now.clone()),
                            custom_slug,
                            resolved_name_worker: name_trusted_worker,
                            resolved_kind_worker: kind_trusted_worker,
                            trusted_worker_seen_at,
                            first_seen_at: now.clone(),
                            last_seen_at: now.clone(),
                            request_count: 1,
                        },
                    );
                    notify = true;
                }
            }
            st.mcp_last_seen_at = Some(now);
            st.mcp_last_auth_error_at = None;
            if !prev_seen || prev_err || client_changed {
                notify = true;
            }
        }
        if notify && let Some(cb) = self.on_change.get() {
            cb();
        }
    }

    pub fn remove_mcp_client(&self, client_name: &str) {
        let key = sanitize_single_line(client_name, 64).to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        let removed = {
            let mut st = self.state.lock().unwrap();
            let did_remove = st.mcp_clients.remove(&key).is_some();
            if did_remove && st.mcp_clients.is_empty() {
                st.mcp_last_seen_at = None;
                st.mcp_last_client = None;
            }
            did_remove
        };
        if removed && let Some(cb) = self.on_change.get() {
            cb();
        }
    }

    pub fn clear_mcp_clients(&self) {
        let changed = {
            let mut st = self.state.lock().unwrap();
            let had_any = !st.mcp_clients.is_empty()
                || st.mcp_last_seen_at.is_some()
                || st.mcp_last_client.is_some()
                || st.mcp_last_auth_error_at.is_some();
            st.mcp_clients.clear();
            st.mcp_last_seen_at = None;
            st.mcp_last_client = None;
            st.mcp_last_auth_error_at = None;
            had_any
        };
        if changed && let Some(cb) = self.on_change.get() {
            cb();
        }
    }

    pub fn record_mcp_auth_failure(&self) {
        let now = now_iso();
        {
            let mut st = self.state.lock().unwrap();
            st.mcp_last_auth_error_at = Some(now);
        }
        if let Some(cb) = self.on_change.get() {
            cb();
        }
    }

    pub(crate) fn available_for(&self, principal: &AgentPrincipal) -> bool {
        self.agent_tasks_availability(principal).is_ok()
    }

    fn local_read_roots(&self, principal: &AgentPrincipal) -> BTreeMap<String, PathBuf> {
        self.access
            .agent_roots_for(principal, Operation::Read)
            .unwrap_or_default()
            .into_iter()
            .filter(|(alias, path)| {
                !self.access.is_network_root_alias(alias)
                    && !super::super::access::is_network_path(path)
            })
            .collect()
    }

    pub(crate) fn agent_tasks_availability(
        &self,
        principal: &AgentPrincipal,
    ) -> Result<(), AgentTaskUnavailableReason> {
        use AgentTaskUnavailableReason::*;
        if !self.is_enabled() {
            return Err(Disabled);
        }
        if !principal.allows_agent_tasks() {
            return Err(Scope);
        }
        let read = self.local_read_roots(principal);
        if principal.agent_task_role == AgentTaskRole::AssistantOnly {
            return (!read.is_empty()).then_some(()).ok_or(ReadableRoot);
        }
        self.access
            .agent_roots_for(principal, Operation::Write)
            .unwrap_or_default()
            .iter()
            .any(|(alias, path)| read.get(alias) == Some(path))
            .then_some(())
            .ok_or(WritableRoot)
    }

    fn visibility_for<'a>(&self, token: &'a str) -> TaskVisibility<'a> {
        use super::super::access::{canonicalize_direct, is_network_path, within};
        let mut viewer = TaskVisibility {
            token,
            assistant: false,
            readable: BTreeSet::new(),
        };
        let Some(p) = self.access.principal_by_id(token).filter(|p| {
            p.allows_agent_tasks() && p.agent_task_role == AgentTaskRole::AssistantOnly
        }) else {
            return viewer;
        };
        viewer.assistant = true;
        let roots: Vec<_> = self
            .local_read_roots(&p)
            .into_values()
            .filter_map(|path| canonicalize_direct(&path))
            .collect();
        // Snapshot unique source paths, then verify direct canonical paths outside the mutex.
        let candidates: BTreeSet<_> = self
            .state
            .lock()
            .unwrap()
            .tasks
            .values()
            .filter(|t| {
                t.direction == TaskDirection::MuseToAgent
                    && t.token_id != token
                    && t.source_cwd.is_absolute()
                    && roots.iter().any(|root| within(&t.source_cwd, root))
            })
            .map(|t| t.source_cwd.clone())
            .collect();
        viewer.readable = candidates
            .into_iter()
            .filter(|cwd| {
                !is_network_path(cwd)
                    && canonicalize_direct(cwd).is_some_and(|path| {
                        !is_network_path(&path) && roots.iter().any(|root| within(&path, root))
                    })
            })
            .collect();
        viewer
    }

    pub fn snapshot(&self) -> AgentTasksSnapshot {
        let st = self.current_state();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let spaces: Vec<TaskSpaceSummary> = st
            .spaces
            .iter()
            .map(|space| {
                let mut total = 0usize;
                let mut active = 0usize;
                let mut archived_tasks = 0usize;
                let mut awaiting_approval = 0usize;
                let mut needs_attention = 0usize;
                for task in st.tasks.values().filter(|t| t.space_id == space.space_id) {
                    if task.archived {
                        archived_tasks += 1;
                        continue;
                    }
                    total += 1;
                    if task.status.is_active() {
                        active += 1;
                    }
                    if task.status == AgentTaskStatus::AwaitingApproval {
                        awaiting_approval += 1;
                    }
                    if task.needs_local_attention() || task.queued_unclaimed_stale_at(now_ms / 1000)
                    {
                        needs_attention += 1;
                    }
                }
                TaskSpaceSummary {
                    effective_policy: EffectivePolicy::resolve(
                        st.inbox_mode,
                        st.default_workspace_mode,
                        space.policy.as_ref(),
                    ),
                    space: space.clone(),
                    total_tasks: total,
                    active_tasks: active,
                    archived_tasks,
                    awaiting_approval,
                    needs_attention,
                }
            })
            .collect();

        let pending_approvals = Self::collect_pending_approvals(&st, now_ms);

        let archived_space_ids: std::collections::HashSet<&str> = st
            .spaces
            .iter()
            .filter(|s| s.archived)
            .map(|s| s.space_id.as_str())
            .collect();
        let archived_spaces_count = archived_space_ids.len();
        let mut archived_tasks_count = 0usize;
        let mut archived_dirs = Vec::new();
        for task in st.tasks.values() {
            if task.archived || archived_space_ids.contains(task.space_id.as_str()) {
                archived_tasks_count += 1;
                let wt_dir = task
                    .managed_worktree
                    .as_ref()
                    .filter(|w| !w.cleaned)
                    .map(|w| w.worktree_dir.as_path());
                archived_dirs.push((task.task_id.clone(), wt_dir.map(Path::to_owned)));
            }
        }

        let active_count = st
            .tasks
            .values()
            .filter(|t| {
                !t.archived
                    && !archived_space_ids.contains(t.space_id.as_str())
                    && t.status.is_active()
            })
            .count();
        let queued_count = st
            .tasks
            .values()
            .filter(|t| {
                !t.archived
                    && !archived_space_ids.contains(t.space_id.as_str())
                    && t.status == AgentTaskStatus::Queued
                    && !t.needs_local_attention()
            })
            .count();
        let in_progress_count = st
            .tasks
            .values()
            .filter(|t| {
                !t.archived
                    && !archived_space_ids.contains(t.space_id.as_str())
                    && t.status.is_active()
                    && !t.needs_local_attention()
                    && t.status != AgentTaskStatus::Queued
            })
            .count();
        let stale_count = st
            .tasks
            .values()
            .filter(|t| {
                !t.archived
                    && !archived_space_ids.contains(t.space_id.as_str())
                    && t.status.is_active()
                    && t.host_restarted_stale
            })
            .count();
        let needs_attention_count = spaces
            .iter()
            .filter(|s| !s.space.archived)
            .map(|s| s.needs_attention)
            .sum();
        let mcp_endpoint = st
            .mcp_port
            .filter(|_| st.mcp_running)
            .map(|p| format!("http://127.0.0.1:{p}/mcp"));

        let mut mcp_clients: Vec<ConnectedMcpClient> = st.mcp_clients.values().cloned().collect();
        mcp_clients.sort_by(|a, b| {
            b.last_seen_at
                .cmp(&a.last_seen_at)
                .then_with(|| a.name.cmp(&b.name))
        });
        let connected_mcp_workers = collect_connected_mcp_workers(&st.mcp_clients);
        let discovered_mcp_clients = mcp_clients
            .iter()
            .filter_map(|client| {
                let (slug, last_seen) = custom_identity(client)?;
                Some(super::model::DiscoveredMcpClientView {
                    slug: slug.to_owned(),
                    client_name: client.name.clone(),
                    version: client.version.clone(),
                    last_seen_at: last_seen.to_owned(),
                    request_count: client.request_count,
                    exposed_to_muse: st.exposed_custom_mcp_workers.contains(slug),
                })
            })
            .collect();

        let mut snapshot = AgentTasksSnapshot {
            enabled: st.enabled,
            mcp_running: st.mcp_running,
            mcp_port: st.mcp_port,
            mcp_endpoint,
            mcp_token_hint: st.mcp_token_hint.clone(),
            mcp_last_client: st.mcp_last_client.clone(),
            mcp_last_seen_at: st.mcp_last_seen_at.clone(),
            mcp_last_auth_error_at: st.mcp_last_auth_error_at.clone(),
            mcp_clients,
            discovered_mcp_clients,
            connected_mcp_workers,
            default_workspace_mode: st.default_workspace_mode,
            inbox_mode: st.inbox_mode,
            spaces,
            pending_approvals,
            active_count,
            in_progress_count,
            queued_count,
            needs_attention_count,
            stale_count,
            archived_spaces_count,
            archived_tasks_count,
            archived_bytes: 0,
            change_seq: st.change_seq,
        };
        drop(st);
        if !archived_dirs.is_empty() {
            archived_dirs.sort_by(|a, b| a.0.cmp(&b.0));
            let cached = {
                let guard = self.archived_bytes_cache.lock().unwrap();
                guard.as_ref().and_then(|(dirs, at, bytes)| {
                    if *dirs == archived_dirs && at.elapsed() < ARCHIVED_BYTES_CACHE_TTL {
                        Some(*bytes)
                    } else {
                        None
                    }
                })
            };
            snapshot.archived_bytes = if let Some(bytes) = cached {
                bytes
            } else {
                let mut total = 0u64;
                for (id, wt) in &archived_dirs {
                    let usage = self.store.compute_task_disk_usage(id, wt.as_deref());
                    total = total.saturating_add(usage.total_bytes);
                }
                *self.archived_bytes_cache.lock().unwrap() =
                    Some((archived_dirs, std::time::Instant::now(), total));
                total
            };
        } else {
            *self.archived_bytes_cache.lock().unwrap() = None;
        }
        snapshot
    }

    pub fn is_task_terminal(&self, task_id: &str) -> bool {
        let st = self.state.lock().unwrap();
        st.tasks.get(task_id).is_none_or(|t| t.status.is_terminal())
    }

    pub fn is_task_still_queued(&self, task_id: &str) -> bool {
        let st = self.state.lock().unwrap();
        st.tasks
            .get(task_id)
            .is_some_and(|t| !st.is_effectively_archived(t) && t.status == AgentTaskStatus::Queued)
    }

    /// 任务已被认领进入 Planning/Running，但尚未提交方案、未提问澄清、未提交结果（用于检测无头 CLI soft-deny 退出码 0 滞留）。
    pub fn is_task_claimed_without_submission(&self, task_id: &str) -> bool {
        let st = self.state.lock().unwrap();
        let Some(t) = st.tasks.get(task_id) else {
            return false;
        };
        !st.is_effectively_archived(t)
            && matches!(
                t.status,
                AgentTaskStatus::Claimed | AgentTaskStatus::Planning | AgentTaskStatus::Running
            )
    }

    pub(crate) fn is_task_claimed_without_submission_for_run(
        &self,
        task_id: &str,
        run_id: &str,
    ) -> bool {
        self.zero_exit_delivery_state(task_id, run_id) == ZeroExitDeliveryState::ClaimedWaiting
    }

    pub(crate) fn is_task_still_queued_for_run(&self, task_id: &str, run_id: &str) -> bool {
        let st = self.state.lock().unwrap();
        let Some(t) = st.tasks.get(task_id) else {
            return false;
        };
        !st.is_effectively_archived(t)
            && t.status == AgentTaskStatus::Queued
            && t.cli_executions
                .iter()
                .rev()
                .find(|r| r.run_id == run_id)
                .is_some_and(|r| !r.claimed && r.handoff == t.handoff_count)
    }

    pub(crate) fn zero_exit_delivery_state(
        &self,
        task_id: &str,
        run_id: &str,
    ) -> ZeroExitDeliveryState {
        let st = self.state.lock().unwrap();
        let Some(t) = st.tasks.get(task_id) else {
            return ZeroExitDeliveryState::NotDelivered;
        };
        if st.is_effectively_archived(t) {
            return ZeroExitDeliveryState::NotDelivered;
        }
        let Some(run) = t.cli_executions.iter().rev().find(|r| r.run_id == run_id) else {
            return ZeroExitDeliveryState::NotDelivered;
        };
        if t.status == AgentTaskStatus::Cancelled
            || t.handoff_count != run.handoff
            || (run.claimed
                && t.worker.as_ref().map(|w| w.worker_id.as_str()) != run.worker_id.as_deref())
        {
            return ZeroExitDeliveryState::NotDelivered;
        }
        if run.delivered {
            return ZeroExitDeliveryState::Delivered;
        }
        if !run.claimed {
            return ZeroExitDeliveryState::NotDelivered;
        }
        match t.status {
            AgentTaskStatus::Claimed | AgentTaskStatus::Planning | AgentTaskStatus::Running => {
                ZeroExitDeliveryState::ClaimedWaiting
            }
            AgentTaskStatus::AwaitingPlanReview
            | AgentTaskStatus::NeedsInput
            | AgentTaskStatus::AwaitingReview
            | AgentTaskStatus::Completed => ZeroExitDeliveryState::Delivered,
            _ => ZeroExitDeliveryState::NotDelivered,
        }
    }

    pub fn attention_counts(&self) -> (usize, usize) {
        let st = self.current_state();
        if !st.enabled {
            return (0, 0);
        }
        let mut queued = 0usize;
        let mut needs_attention = 0usize;
        for task in st.tasks.values() {
            if st.is_effectively_archived(task) {
                continue;
            }
            if task.status == AgentTaskStatus::Queued {
                queued += 1;
            }
            if task.needs_local_attention() {
                needs_attention += 1;
            }
        }
        (queued, needs_attention)
    }

    /// 一次性在单次状态锁下采样远程审批台所需的全部只读任务视图，保证
    /// `pending_task_approvals`、`awaiting_muse_handoffs` 与 `recent_muse_results` 彼此原子一致，
    /// 不会在同一响应帧中出现同一 `task_id` 同时位于待签收与近期结果列表的瞬态重叠。
    pub fn remote_approval_views(
        &self,
    ) -> (
        Vec<TaskApprovalView>,
        Vec<MuseHandoffNoticeView>,
        Vec<MuseResultNoticeView>,
    ) {
        let st = self.current_state();
        let now = chrono::Utc::now();
        let pending = Self::collect_pending_approvals(&st, now.timestamp_millis());
        let awaiting = Self::collect_awaiting_muse_handoffs(&st);
        let recent = Self::collect_recent_muse_results(&st, now);
        (pending, awaiting, recent)
    }

    pub fn remote_review_views(&self) -> Vec<TaskRemoteReviewView> {
        fn is_safe_remote_rel_path(raw: &str) -> bool {
            let s = raw.trim();
            if s.is_empty()
                || s.starts_with('/')
                || s.starts_with('\\')
                || s.starts_with('~')
                || s.contains('\0')
                || s.contains(':')
                || s.chars().any(|ch| ch.is_control())
            {
                return false;
            }
            !s.split(['/', '\\']).any(|seg| seg == "..")
        }

        fn sanitize_remote_review_items(paths: &[String]) -> Vec<String> {
            let mut safe = Vec::new();
            let mut omitted = 0usize;
            for raw in paths {
                let normalized = raw.trim().replace('\\', "/");
                if is_safe_remote_rel_path(&normalized) {
                    if safe.len() < 8 {
                        safe.push(normalized);
                    }
                } else if !normalized.is_empty() {
                    omitted += 1;
                }
            }
            if omitted > 0 {
                if safe.len() >= 8 {
                    safe.truncate(7);
                }
                safe.push(format!("[non-relative path omitted ×{omitted}]"));
            }
            safe
        }

        let st = self.current_state();
        if !st.enabled {
            return Vec::new();
        }
        let truncate = |s: &str, max_chars: usize| -> String {
            let trimmed = s.trim();
            if trimmed.chars().count() <= max_chars {
                trimmed.to_owned()
            } else {
                let mut out: String = trimmed.chars().take(max_chars).collect();
                out.push('…');
                out
            }
        };
        let mut list: Vec<TaskRemoteReviewView> = st
            .tasks
            .values()
            .filter(|t| {
                !st.is_effectively_archived(t)
                    && t.direction == TaskDirection::MuseToAgent
                    && matches!(
                        t.status,
                        AgentTaskStatus::AwaitingPlanReview | AgentTaskStatus::AwaitingReview
                    )
            })
            .filter_map(|t| {
                let worker_label = t.worker.as_ref().map(|w| w.worker_kind.clone());
                match t.status {
                    AgentTaskStatus::AwaitingPlanReview => {
                        let plan = t.plan.as_ref()?;
                        Some(TaskRemoteReviewView {
                            task_id: t.task_id.clone(),
                            review_seq: t.effective_review_seq(),
                            kind: "plan",
                            title: t.spec.title.clone(),
                            root: t.spec.root.clone(),
                            cwd: t.spec.cwd.clone(),
                            token_label: t.token_label.clone(),
                            worker_label,
                            summary: truncate(&plan.summary, 480),
                            items: sanitize_remote_review_items(&plan.files_to_touch),
                            warnings: plan.risks.iter().take(4).cloned().collect(),
                            changed_files_count: plan.files_to_touch.len(),
                            has_uncommitted_changes: false,
                            server_finalized_commit: false,
                            updated_at: t.updated_at.clone(),
                        })
                    }
                    AgentTaskStatus::AwaitingReview => {
                        let result = t.latest_result.as_ref()?;
                        let git = &result.git_evidence;
                        let mut warnings = Vec::new();
                        if !git.sensitive_paths_touched.is_empty() {
                            warnings.push(format!(
                                "sensitive_paths: {}",
                                git.sensitive_paths_touched.len()
                            ));
                        }
                        if !git.out_of_scope_paths_touched.is_empty() {
                            warnings.push(format!(
                                "out_of_scope: {}",
                                git.out_of_scope_paths_touched.len()
                            ));
                        }
                        if git.evidence_complete == Some(false) {
                            warnings.push("evidence_incomplete".to_owned());
                        }
                        Some(TaskRemoteReviewView {
                            task_id: t.task_id.clone(),
                            review_seq: t.effective_review_seq(),
                            kind: "result",
                            title: t.spec.title.clone(),
                            root: t.spec.root.clone(),
                            cwd: t.spec.cwd.clone(),
                            token_label: t.token_label.clone(),
                            worker_label,
                            summary: truncate(&result.summary, 480),
                            items: sanitize_remote_review_items(&git.task_changed_files),
                            warnings,
                            changed_files_count: git.task_changed_files.len(),
                            has_uncommitted_changes: git.has_uncommitted_changes,
                            server_finalized_commit: git.server_finalized_commit,
                            updated_at: t.updated_at.clone(),
                        })
                    }
                    _ => None,
                }
            })
            .collect();
        list.sort_by(|a, b| a.updated_at.cmp(&b.updated_at));
        list
    }

    pub fn pending_approvals(&self) -> Vec<TaskApprovalView> {
        let st = self.current_state();
        Self::collect_pending_approvals(&st, chrono::Utc::now().timestamp_millis())
    }

    fn collect_pending_approvals(st: &RuntimeState, now_ms: i64) -> Vec<TaskApprovalView> {
        if !st.enabled {
            return Vec::new();
        }
        let mut list: Vec<TaskApprovalView> = st
            .tasks
            .values()
            .filter(|t| {
                !st.is_effectively_archived(t) && t.status == AgentTaskStatus::AwaitingApproval
            })
            .map(|t| {
                approval_view_with_policy(
                    t,
                    now_ms,
                    effective_policy_for_space(st, &t.space_id).force_plan_review,
                )
            })
            .collect();
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        list
    }

    /// 已确认发送、仍在等待 Muse 签收且未归档（含所属空间未归档）的反向交接。
    /// 协作任务未启用时返回空；按创建时间升序返回，超出上限时丢弃最旧条目、保留最新条目，防止 `/approval/api/state` 载荷膨胀。
    pub fn awaiting_muse_handoffs(&self) -> Vec<MuseHandoffNoticeView> {
        let st = self.current_state();
        Self::collect_awaiting_muse_handoffs(&st)
    }

    fn collect_awaiting_muse_handoffs(st: &RuntimeState) -> Vec<MuseHandoffNoticeView> {
        if !st.enabled {
            return Vec::new();
        }
        let mut keyed: Vec<(
            Option<chrono::DateTime<chrono::Utc>>,
            u64,
            MuseHandoffNoticeView,
        )> = st
            .tasks
            .values()
            .filter(|t| {
                !st.is_effectively_archived(t)
                    && t.direction == TaskDirection::AgentToMuse
                    && t.status == AgentTaskStatus::AwaitingMuseAck
            })
            .map(|t| {
                let parsed = chrono::DateTime::parse_from_rfc3339(&t.created_at)
                    .ok()
                    .map(|dt| dt.with_timezone(&chrono::Utc));
                (
                    parsed,
                    t.last_change_seq,
                    MuseHandoffNoticeView {
                        task_id: t.task_id.clone(),
                        short_code: t.short_code.clone(),
                        title: t.spec.title.clone(),
                        token_id: t.token_id.clone(),
                        token_label: t.token_label.clone(),
                        to: t.effective_to(),
                        created_at: t.created_at.clone(),
                    },
                )
            })
            .collect();
        keyed.sort_by(|(a_dt, a_seq, a), (b_dt, b_seq, b)| {
            a_dt.cmp(b_dt)
                .then_with(|| a_seq.cmp(b_seq))
                .then_with(|| a.created_at.cmp(&b.created_at))
                .then_with(|| a.task_id.cmp(&b.task_id))
        });
        if keyed.len() > MAX_AWAITING_MUSE_HANDOFFS {
            let drop_count = keyed.len() - MAX_AWAITING_MUSE_HANDOFFS;
            keyed.drain(..drop_count);
        }
        keyed.into_iter().map(|(_, _, view)| view).collect()
    }

    /// 最近 24 小时内 Muse 交回结果且未归档（含所属空间未归档）的反向交接。
    /// 协作任务未启用时返回空；按交回时间升序返回，超出上限时丢弃最旧条目、保留最新条目，摘要截断为提示用的短文本。
    pub fn recent_muse_results(&self) -> Vec<MuseResultNoticeView> {
        let st = self.current_state();
        Self::collect_recent_muse_results(&st, chrono::Utc::now())
    }

    fn collect_recent_muse_results(
        st: &RuntimeState,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Vec<MuseResultNoticeView> {
        if !st.enabled {
            return Vec::new();
        }
        let since = now - chrono::Duration::hours(RECENT_MUSE_RESULT_HOURS);
        let mut keyed: Vec<(chrono::DateTime<chrono::Utc>, u64, MuseResultNoticeView)> = st
            .tasks
            .values()
            .filter(|t| {
                !st.is_effectively_archived(t)
                    && t.direction == TaskDirection::AgentToMuse
                    && t.status == AgentTaskStatus::MuseAcked
            })
            .filter_map(|t| {
                let result = t.muse_result.as_ref()?;
                let at = chrono::DateTime::parse_from_rfc3339(&result.submitted_at)
                    .ok()?
                    .with_timezone(&chrono::Utc);
                if at < since {
                    return None;
                }
                let (summary, summary_truncated) =
                    super::model::truncate_utf8_bytes(&result.summary, MUSE_RESULT_NOTICE_BYTES);
                Some((
                    at,
                    t.last_change_seq,
                    MuseResultNoticeView {
                        task_id: t.task_id.clone(),
                        short_code: t.short_code.clone(),
                        title: t.spec.title.clone(),
                        token_id: t.token_id.clone(),
                        token_label: t.token_label.clone(),
                        outcome: result.outcome,
                        summary,
                        summary_truncated,
                        submitted_at: result.submitted_at.clone(),
                    },
                ))
            })
            .collect();
        keyed.sort_by(|(a_dt, a_seq, a), (b_dt, b_seq, b)| {
            a_dt.cmp(b_dt)
                .then_with(|| a_seq.cmp(b_seq))
                .then_with(|| a.submitted_at.cmp(&b.submitted_at))
                .then_with(|| a.task_id.cmp(&b.task_id))
        });
        if keyed.len() > MAX_RECENT_MUSE_RESULTS {
            let drop_count = keyed.len() - MAX_RECENT_MUSE_RESULTS;
            keyed.drain(..drop_count);
        }
        keyed.into_iter().map(|(_, _, view)| view).collect()
    }

    pub(crate) fn cli_dispatch_enabled(&self) -> bool {
        let st = self.state.lock().unwrap();
        st.enabled && st.mcp_running
    }

    pub(crate) fn queued_hook_candidates(
        &self,
    ) -> Vec<crate::core::enqueue_hooks::QueuedHookCandidate> {
        use crate::core::enqueue_hooks::QueuedHookCandidate;
        // No expiry, metadata transaction or filesystem access on the notification path.
        let st = self.state.lock().unwrap();
        let mut items: Vec<_> = st
            .tasks
            .values()
            .filter(|t| {
                !st.is_effectively_archived(t)
                    && t.direction == TaskDirection::MuseToAgent
                    && t.status == AgentTaskStatus::Queued
                    && t.worker.is_none()
                    && st
                        .committed_tasks
                        .get(&t.task_id)
                        .is_some_and(|saved| saved.last_change_seq == t.last_change_seq)
            })
            .map(|t| QueuedHookCandidate {
                task_id: t.task_id.clone(),
                space_id: t.space_id.clone(),
                // A scoped token can address "alias/subfolder"; only the alias is public metadata.
                root: crate::core::agent_tokens::split_root_scope(&t.spec.root)
                    .0
                    .to_owned(),
                target_worker: t
                    .effective_target_worker()
                    .map(|worker| worker.id().to_owned()),
                workspace_mode: match t.workspace_mode {
                    WorkspaceMode::Inplace => "inplace",
                    WorkspaceMode::ManagedWorktree => "managed_worktree",
                    WorkspaceMode::ExternalWorktree => "external_worktree",
                }
                .to_owned(),
                queued_seq: t.effective_queued_seq(),
            })
            .collect();
        drop(st);
        items.sort_unstable_by_key(|c| c.queued_seq);
        items
    }

    pub(crate) fn hook_task_lifecycle(
        &self,
        task_id: &str,
        expected_queued_seq: u64,
    ) -> crate::core::enqueue_hooks::HookTaskLifecycle {
        use crate::core::enqueue_hooks::HookTaskLifecycle;
        let st = self.state.lock().unwrap();
        let Some(task) = st.tasks.get(task_id) else {
            return HookTaskLifecycle::StopNow;
        };
        if st.is_effectively_archived(task) {
            return HookTaskLifecycle::StopNow;
        }
        if matches!(
            task.status,
            AgentTaskStatus::WaitingDependencies
                | AgentTaskStatus::BlockedByDependency
                | AgentTaskStatus::AwaitingApproval
                | AgentTaskStatus::AwaitingMuseAck
                | AgentTaskStatus::MuseAcked
                | AgentTaskStatus::Failed
                | AgentTaskStatus::TimedOut
                | AgentTaskStatus::Cancelled
                | AgentTaskStatus::Denied
                | AgentTaskStatus::Expired
        ) {
            return HookTaskLifecycle::StopNow;
        }
        if task.effective_queued_seq() != expected_queued_seq {
            return HookTaskLifecycle::Superseded;
        }
        match task.status {
            AgentTaskStatus::Queued => HookTaskLifecycle::Queued,
            AgentTaskStatus::Claimed
            | AgentTaskStatus::Planning
            | AgentTaskStatus::AwaitingPlanReview
            | AgentTaskStatus::Running
            | AgentTaskStatus::NeedsInput => {
                let Some(&claimed_at) = st.hook_claims.get(task_id) else {
                    return HookTaskLifecycle::StopNow;
                };
                HookTaskLifecycle::Active {
                    timeout_sec: task.spec.timeout_sec,
                    claimed_at,
                }
            }
            AgentTaskStatus::AwaitingReview
            | AgentTaskStatus::Completed
            | AgentTaskStatus::EscalatedToUser => HookTaskLifecycle::GracefulFinish,
            _ => HookTaskLifecycle::StopNow,
        }
    }

    /// 轻量只读筛选等待自动派发本机 CLI 的排队任务：不执行任何 Git 子进程或磁盘体积统计。
    /// - 按任务创建与入队序号 **FIFO 升序** 调度，防止多任务并发派发时先入队任务被后入队任务无限插队饥饿；
    /// - 默认不原地重复自拉起已交棒（`previous_attempt.is_some()`）的任务以防死循环，但当用户在交棒后
    ///   显式执行了桌面改派（`routing_generation > last_requeued_routing_gen`）时允许自动拉起新工具接力一次。
    pub fn list_queued_auto_dispatch_candidates(&self) -> Vec<QueuedAutoDispatchCandidate> {
        let st = self.current_state();
        let mut items: Vec<((String, u64, String), QueuedAutoDispatchCandidate)> = st
            .tasks
            .values()
            .filter(|t| {
                st.mcp_visible(t)
                    && t.direction != TaskDirection::AgentToMuse
                    && t.status == AgentTaskStatus::Queued
                    && st.allows_auto_dispatch(t)
            })
            .map(|t| {
                let cwd = if !t.effective_cwd.as_os_str().is_empty() {
                    t.effective_cwd.clone()
                } else {
                    t.source_cwd.clone()
                };
                let plan_already_approved =
                    t.plan.as_ref().is_some_and(|p| p.approved == Some(true));
                let eff_plan = !plan_already_approved
                    && (t.spec.require_plan_review
                        || effective_policy_for_space(&st, &t.space_id).force_plan_review);
                let queued_seq = t.effective_queued_seq();
                (
                    (t.created_at.clone(), queued_seq, t.task_id.clone()),
                    QueuedAutoDispatchCandidate {
                        target_worker: t.effective_target_worker(),
                        routing_generation: t.routing_generation,
                        task_id: t.task_id.clone(),
                        queued_seq,
                        last_change_seq: t.last_change_seq,
                        title: t.spec.title.clone(),
                        cwd,
                        is_resume: t.previous_attempt.is_some() || t.auto_continue_pending,
                        timeout_sec: t.spec.timeout_sec,
                        effective_require_plan_review: eff_plan,
                    },
                )
            })
            .collect();
        items.sort_by(|a, b| a.0.cmp(&b.0));
        items.into_iter().map(|(_, item)| item).collect()
    }

    fn is_auto_continue_eligible(st: &RuntimeState, t: &TaskRecord) -> bool {
        st.mcp_visible(t)
            && t.direction != TaskDirection::AgentToMuse
            && t.managed_cli_session
            && !t.host_restarted_stale
            && matches!(
                t.status,
                AgentTaskStatus::Running | AgentTaskStatus::Planning
            )
            && !effective_policy_for_space(st, &t.space_id).disable_auto_cli
            && t.auto_continue_count < MAX_AUTO_CONTINUES
            && matches!(
                t.last_status_event_kind.as_deref(),
                Some(
                    "plan_approved"
                        | "plan_rejected"
                        | "clarification_answered"
                        | "revision_requested"
                        | "advice_forwarded"
                )
            )
    }

    /// 在启动本机托管 CLI 进程前/时绑定本次运行代际与工具名，避免外部 IDE 抢单或滞后崩溃误踢新执行者。
    pub fn begin_managed_cli_launch(&self, task_id: &str, tool_key: &str, run_seq: u64) -> bool {
        let st = self.write_state();
        let Some(record) = st.tasks.get(task_id) else {
            return false;
        };
        if !record.status.is_active() || st.is_effectively_archived(record) {
            return false;
        }
        let mut next = record.clone();
        next.managed_cli_session = true;
        next.managed_cli_tool = Some(tool_key.to_owned());
        next.managed_cli_run_seq = run_seq;
        next.managed_cli_awaiting_claim = record.status == AgentTaskStatus::Queued;
        let io_guard = self.begin_metadata_io(st);
        let saved = self.store.save_task_meta(&next);
        let mut st = io_guard.finish();
        if saved.is_ok() {
            st.committed_tasks.insert(task_id.to_owned(), next.clone());
            st.tasks.insert(task_id.to_owned(), next);
            true
        } else {
            false
        }
    }

    /// 清除托管 CLI 会话标记（停止运行、启动失败或未认领退出时调用）；若指定 `expected_run_seq` 则仅匹配代际才清除。
    pub fn clear_managed_cli_session(&self, task_id: &str, expected_run_seq: Option<u64>) {
        let st = self.write_state();
        let Some(record) = st.tasks.get(task_id) else {
            return;
        };
        if expected_run_seq.is_some_and(|seq| record.managed_cli_run_seq != seq) {
            return;
        }
        if !record.managed_cli_session
            && !record.managed_cli_awaiting_claim
            && !record.auto_continue_pending
            && record.managed_cli_run_seq == 0
        {
            return;
        }
        let mut next = record.clone();
        next.managed_cli_session = false;
        next.managed_cli_tool = None;
        next.managed_cli_run_seq = 0;
        next.managed_cli_awaiting_claim = false;
        next.auto_continue_pending = false;
        let io_guard = self.begin_metadata_io(st);
        let saved = self.store.save_task_meta(&next);
        let mut st = io_guard.finish();
        if saved.is_ok() {
            st.committed_tasks.insert(task_id.to_owned(), next.clone());
            st.tasks.insert(task_id.to_owned(), next);
        }
    }

    /// 标记该任务当前会话由本机受托管 CLI（Claude Code / Codex）发起，不触发变更回调。
    #[cfg(test)]
    pub fn mark_managed_cli_session(&self, task_id: &str) {
        let _ = self.begin_managed_cli_launch(task_id, "claude", 1);
    }

    /// 轻量只读筛选具备有界自动续跑资格的托管 CLI 任务 ID、持久化工具名与同代干净退出证据（不执行任何磁盘或 Git 探针）。
    pub fn list_managed_auto_continue_candidates(&self) -> Vec<(String, Option<String>, bool)> {
        let st = self.current_state();
        st.tasks
            .values()
            .filter(|t| Self::is_auto_continue_eligible(&st, t))
            .map(|t| {
                (
                    t.task_id.clone(),
                    t.managed_cli_tool.clone(),
                    t.has_persisted_clean_exit_for_current_generation(),
                )
            })
            .collect()
    }

    /// 当托管一次性 CLI 在暂停节点干净退出、且用户已通过方案审批/澄清答复/返工反馈放行后，
    /// 在单任务 3 轮硬上限内将其无损转为待续跑排队态（不计入异常换人次数，不干扰外部 IDE MCP 会话）。
    pub fn prepare_auto_continue_if_eligible(&self, task_id: &str) -> Result<bool, TaskError> {
        let mut st = self.current_state();
        let eligible = st
            .tasks
            .get(task_id)
            .is_some_and(|t| Self::is_auto_continue_eligible(&st, t));
        if !eligible {
            return Ok(false);
        }
        let record = st.tasks.get_mut(task_id).ok_or(TaskError::NotFound)?;
        record.status = AgentTaskStatus::Queued;
        record.worker = None;
        record.to = Some(TaskEndpoint::agent(None));
        record.auto_continue_count = record.auto_continue_count.saturating_add(1);
        record.auto_continue_pending = true;
        // 明确置 false：在 CliRunner 实际启动下一轮前，若有外部 IDE 提前认领，claim_task 将识别为外部接管并解除托管会话标记。
        record.managed_cli_awaiting_claim = false;
        record.updated_at = now_iso();
        let detail = format!(
            "round={}/{}",
            record.auto_continue_count, MAX_AUTO_CONTINUES
        );
        self.push_event(
            record,
            "auto_continue_queued",
            "system:auto_continue",
            Some(AgentTaskStatus::Queued),
            Some(detail),
        );
        self.finish(st)?;
        Ok(true)
    }

    pub fn list_space_tasks(&self, space_id: Option<&str>) -> Vec<TaskDetailView> {
        self.list_space_tasks_with_options(space_id, true, true)
    }

    /// 桌面通知跃迁追踪专用的纯内存任务视图：零 `git` 子进程、零目录遍历、零文件哈希、零 `events.jsonl` 读盘，
    /// 绝不阻塞 Tokio 事件推送循环。
    pub fn list_tasks_for_notifications(&self) -> Vec<TaskDetailView> {
        let records: Vec<_> = {
            let st = self.state.lock().unwrap();
            st.tasks.values().cloned().collect()
        };
        records
            .iter()
            .map(|t| self.detail_view_of_memory_only(t))
            .collect()
    }

    /// 桌面端任务列表查询：
    /// - `include_archived == false` 时跳过已归档任务与已归档空间内任务；
    /// - `include_disk_usage == false` 时跳过递归目录体积计算与串行 `sync_completed_unmerged_worktrees`，
    ///   并复用短 TTL 内存缓存查询 `worktree_has_unmerged`，保证高频列表刷新始终毫秒级返回。
    pub fn list_space_tasks_with_options(
        &self,
        space_id: Option<&str>,
        include_archived: bool,
        include_disk_usage: bool,
    ) -> Vec<TaskDetailView> {
        let checked_unmerged = if include_disk_usage {
            self.sync_completed_unmerged_worktrees(space_id)
        } else {
            std::collections::HashSet::new()
        };
        let st = self.current_state();
        let archived_spaces: std::collections::HashSet<String> = if include_archived {
            std::collections::HashSet::new()
        } else {
            st.spaces
                .iter()
                .filter(|s| s.archived)
                .map(|s| s.space_id.clone())
                .collect()
        };
        let records: Vec<_> = st
            .tasks
            .values()
            .filter(|t| {
                space_id.is_none_or(|sid| t.space_id == sid)
                    && (include_archived || (!t.archived && !archived_spaces.contains(&t.space_id)))
            })
            .cloned()
            .collect();
        drop(st);
        let mut list: Vec<_> = records
            .iter()
            .map(|t| {
                if include_disk_usage {
                    self.detail_view_of_with_sync_hint(t, checked_unmerged.contains(&t.task_id))
                } else {
                    self.detail_view_of_fast_list(t)
                }
            })
            .collect();
        list.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        list
    }

    fn invalidate_worktree_unmerged_cache(&self, task_id: &str) {
        self.worktree_unmerged_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(task_id);
    }

    fn record_worktree_unmerged_cache(&self, record: &TaskRecord, has_unmerged: bool) {
        let Some(wt) = record.managed_worktree.as_ref() else {
            return;
        };
        let mut cache = self
            .worktree_unmerged_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if !cache.contains_key(&record.task_id)
            && cache.len() >= WORKTREE_UNMERGED_CACHE_MAX_ENTRIES
            && let Some(oldest_key) = cache
                .iter()
                .min_by_key(|(_, entry)| entry.checked_at)
                .map(|(k, _)| k.clone())
        {
            cache.remove(&oldest_key);
        }
        cache.insert(
            record.task_id.clone(),
            WorktreeUnmergedCacheEntry {
                change_seq: record.last_change_seq,
                merged: wt.merged,
                cleaned: wt.cleaned,
                has_unmerged,
                checked_at: Instant::now(),
            },
        );
    }

    fn cached_worktree_has_unmerged(&self, record: &TaskRecord) -> bool {
        let Some(wt) = record.managed_worktree.as_ref() else {
            return false;
        };
        if wt.cleaned {
            return false;
        }
        {
            let cache = self
                .worktree_unmerged_cache
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(entry) = cache.get(&record.task_id)
                && entry.change_seq == record.last_change_seq
                && entry.merged == wt.merged
                && entry.cleaned == wt.cleaned
                && entry.checked_at.elapsed() < WORKTREE_UNMERGED_CACHE_TTL
            {
                return entry.has_unmerged;
            }
        }
        let has_unmerged = git_ops::worktree_has_unmerged_changes(wt);
        self.record_worktree_unmerged_cache(record, has_unmerged);
        has_unmerged
    }

    fn sync_completed_unmerged_worktrees(
        &self,
        space_id: Option<&str>,
    ) -> std::collections::HashSet<String> {
        let candidates: Vec<String> = {
            let st = self.state.lock().unwrap();
            st.tasks
                .values()
                .filter(|t| {
                    space_id.is_none_or(|sid| t.space_id == sid)
                        && !t.archived
                        && t.status == AgentTaskStatus::Completed
                        && t.managed_worktree
                            .as_ref()
                            .is_some_and(|wt| !wt.merged && !wt.cleaned)
                })
                .map(|t| t.task_id.clone())
                .collect()
        };
        let mut checked_still_unmerged = std::collections::HashSet::new();
        for task_id in candidates {
            if !self.sync_managed_worktree_merged(&task_id) {
                checked_still_unmerged.insert(task_id);
            }
        }
        checked_still_unmerged
    }

    /// 纯内存只读读取近期活跃（30 分钟内有活动或当前仍持有在途任务）的 MCP 客户端抽象工具类别，
    /// 避免数小时前已关闭的外部 IDE 继续在 `/capabilities` 中误导 Muse 定向派单（严禁等待元数据写锁或触发落盘）。
    pub fn connected_mcp_workers(&self) -> Vec<TargetWorker> {
        let st = self.state.lock().unwrap();
        collect_active_mcp_workers(&st.mcp_clients, &st.tasks, chrono::Utc::now().timestamp())
    }

    pub fn set_exposed_custom_mcp_workers(&self, slugs: BTreeSet<String>) {
        // Persisted settings are not a source of aliases. Accept canonical entries only.
        let valid = slugs
            .into_iter()
            .filter(|s| normalize_custom_mcp_slug(s).as_ref() == Some(s))
            .take(MAX_EXPOSED_CUSTOM_MCP_WORKERS)
            .collect();
        self.state.lock().unwrap().exposed_custom_mcp_workers = valid;
    }

    pub fn exposed_active_custom_mcp_workers(&self) -> Vec<String> {
        let now = chrono::Utc::now().timestamp();
        let st = self.state.lock().unwrap();
        st.mcp_clients
            .values()
            .filter_map(custom_identity)
            .filter(|(slug, seen)| {
                st.exposed_custom_mcp_workers.contains(*slug)
                    && chrono::DateTime::parse_from_rfc3339(seen).is_ok_and(|dt| {
                        (0..=ACTIVE_MCP_CLIENT_TTL_SECS).contains(&(now - dt.timestamp()))
                    })
            })
            .map(|(slug, _)| slug.to_owned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    pub fn override_task_worker(
        &self,
        task_id: &str,
        new_tool: Option<TargetWorker>,
        expected_change_seq: u64,
        actor: &str,
    ) -> Result<TaskDetailView, TaskError> {
        self.override_task_worker_if_idle(task_id, new_tool, expected_change_seq, actor, || true)
    }

    pub(crate) fn override_task_worker_if_idle(
        &self,
        task_id: &str,
        new_tool: Option<TargetWorker>,
        expected_change_seq: u64,
        actor: &str,
        idle: impl FnOnce() -> bool,
    ) -> Result<TaskDetailView, TaskError> {
        let mut st = self.write_state();
        if st.deleting.contains(task_id) {
            return Err(TaskError::Conflict("task is being deleted".into()));
        }
        let record = st.tasks.get(task_id).ok_or(TaskError::NotFound)?;
        if st.is_effectively_archived(record) || record.direction == TaskDirection::AgentToMuse {
            return Err(TaskError::Conflict(
                "cannot override an archived task or reverse handoff".into(),
            ));
        }
        if record.last_change_seq != expected_change_seq {
            return Err(TaskError::Conflict(
                "task changed; refresh and retry".into(),
            ));
        }
        if !matches!(
            record.status,
            AgentTaskStatus::AwaitingApproval | AgentTaskStatus::Queued
        ) || !idle()
        {
            return Err(TaskError::Conflict(
                "stop or requeue active task before overriding worker".into(),
            ));
        }
        let record = st.tasks.get_mut(task_id).unwrap();
        if record.previous_attempt.is_some() && record.last_requeued_routing_gen.is_none() {
            record.last_requeued_routing_gen = Some(record.routing_generation);
        }
        record.routing_override = new_tool;
        record.routing_override_by = Some(actor.to_owned());
        record.routing_generation = record.routing_generation.saturating_add(1);
        record.updated_at = now_iso();
        self.push_event(
            record,
            "worker_overridden",
            actor,
            Some(record.status),
            Some(new_tool.map_or("original", TargetWorker::id).to_owned()),
        );
        self.finish(st)?;
        self.get_task_detail(task_id).ok_or(TaskError::NotFound)
    }

    // Keep the task stable only through reservation promotion. Callers hold
    // the access read guard so revocation cannot slip between check and commit.
    pub(crate) fn cli_route_guard<'a>(
        &'a self,
        id: &str,
        generation: u64,
        target: Option<TargetWorker>,
        seq: u64,
        automatic: bool,
    ) -> Result<impl Drop + use<'a>, AutoStartError> {
        let st = self.write_state();
        if st.deleting.contains(id) {
            return Err(AutoStartError::RouteChanged);
        }
        let record = st.tasks.get(id).ok_or(AutoStartError::RouteChanged)?;
        if !st.enabled
            || !st.mcp_running
            || st.is_effectively_archived(record)
            || record.status != AgentTaskStatus::Queued
            || record.routing_generation != generation
            || record.effective_target_worker() != target
            || record.last_change_seq != seq
            || (automatic && !st.allows_auto_dispatch(record))
        {
            return Err(AutoStartError::RouteChanged);
        }
        if self
            .access
            .token_task_revocation_reason_for_task(&record.token_id, record.token_rotation_epoch)
            .is_some()
        {
            return Err(AutoStartError::Failed("task authorization revoked".into()));
        }
        Ok(st)
    }

    pub fn get_task_detail(&self, task_id: &str) -> Option<TaskDetailView> {
        let merged_now = self.sync_managed_worktree_merged(task_id);
        let st = self.current_state();
        let record = st.tasks.get(task_id)?.clone();
        drop(st);
        let checked_not_merged = !merged_now
            && record.status == AgentTaskStatus::Completed
            && record
                .managed_worktree
                .as_ref()
                .is_some_and(|wt| !wt.merged && !wt.cleaned);
        Some(self.detail_view_of_with_sync_hint(&record, checked_not_merged))
    }

    /// 若已验收任务的受管 Worktree 已被用户在外部手动合并（含手动解冲突后提交），自动将 `managed_worktree.merged` 同步为 `true`。
    fn sync_managed_worktree_merged(&self, task_id: &str) -> bool {
        let candidate = {
            let st = self.state.lock().unwrap();
            st.tasks.get(task_id).and_then(|record| {
                let wt = record.managed_worktree.as_ref()?;
                if wt.merged || wt.cleaned || record.status != AgentTaskStatus::Completed {
                    return None;
                }
                let head_commit = record
                    .latest_result
                    .as_ref()
                    .and_then(|res| res.git_evidence.head_commit.clone());
                Some((wt.clone(), head_commit, record.revision))
            })
        };
        let Some((wt, head_commit, expected_revision)) = candidate else {
            return false;
        };
        if !git_ops::is_worktree_branch_merged(&wt, head_commit.as_deref()) {
            return false;
        }
        let mut st = self.write_state();
        let mut updated = false;
        if !st.deleting.contains(task_id)
            && let Some(record) = st.tasks.get_mut(task_id)
            && record.status == AgentTaskStatus::Completed
            && record.revision == expected_revision
            && let Some(mwt) = record.managed_worktree.as_mut()
            && mwt.branch == wt.branch
            && mwt.worktree_dir == wt.worktree_dir
            && !mwt.merged
            && !mwt.cleaned
        {
            mwt.merged = true;
            record.updated_at = now_iso();
            let detail = format!("{} (detected external merge)", wt.branch);
            self.push_event(
                record,
                "worktree_merged",
                "system:git-sync",
                None,
                Some(detail),
            );
            updated = true;
        }
        if updated {
            return self.finish(st).is_ok();
        }
        false
    }

    // ---------- Space Management ----------

    pub fn create_space(
        &self,
        name: &str,
        description: Option<&str>,
    ) -> Result<TaskSpace, TaskError> {
        self.create_space_with_governance(name, description, None)
    }

    pub fn create_space_with_governance(
        &self,
        name: &str,
        description: Option<&str>,
        governance: Option<SpaceGovernanceInput>,
    ) -> Result<TaskSpace, TaskError> {
        let clean_name = sanitize_single_line(name, 64);
        if clean_name.is_empty() {
            return Err(TaskError::Invalid("space name is required".to_owned()));
        }
        let clean_desc = description.and_then(|d| {
            let s = sanitize_multiline(d, 2000);
            (!s.is_empty()).then_some(s)
        });
        let gov = match governance {
            Some(g) => g.validate().map_err(TaskError::Invalid)?,
            None => SpaceGovernanceInput::default(),
        };
        let now = now_iso();
        let space = TaskSpace {
            policy: None,
            space_id: format!("spc_{}", short_id()),
            name: clean_name,
            description: clean_desc,
            default_root: None,
            default_cwd_rel: None,
            default_out_of_scope: gov.default_out_of_scope,
            default_max_handoffs: gov.default_max_handoffs,
            default_max_revisions: gov.default_max_revisions,
            default_timeout_sec: gov.default_timeout_sec,
            guardrails: gov.guardrails,
            archived: false,
            created_at: now.clone(),
            updated_at: now,
        };
        let mut st = self.write_state();
        st.spaces.push(space.clone());
        st.pending.spaces = true;
        self.finish(st)?;
        Ok(space)
    }

    pub fn set_space_policy(
        &self,
        space_id: &str,
        policy: Option<SpacePolicy>,
    ) -> Result<TaskSpace, TaskError> {
        let mut st = self.write_state();
        let space = st
            .spaces
            .iter_mut()
            .find(|s| s.space_id == space_id)
            .ok_or(TaskError::NotFound)?;
        if space.archived {
            return Err(TaskError::Conflict(
                "cannot update policy of an archived space".into(),
            ));
        }
        space.policy = policy.filter(|p| !p.is_empty());
        space.updated_at = now_iso();
        let updated = space.clone();
        st.pending.spaces = true;
        self.finish(st)?;
        Ok(updated)
    }

    pub fn rename_space(
        &self,
        space_id: &str,
        name: &str,
        archived: Option<bool>,
    ) -> Result<TaskSpace, TaskError> {
        let clean_name = sanitize_single_line(name, 64);
        if clean_name.is_empty() {
            return Err(TaskError::Invalid("space name is required".to_owned()));
        }
        let mut st = self.current_state();
        let (was_archived, is_default) = {
            let Some(space) = st.spaces.iter().find(|s| s.space_id == space_id) else {
                return Err(TaskError::NotFound);
            };
            (space.archived, space.space_id == DEFAULT_SPACE_ID)
        };
        if let Some(arch) = archived
            && !is_default
        {
            if arch && !was_archived {
                if st.tasks.values().any(|t| {
                    t.space_id == space_id
                        && !t.archived
                        && !t.status.is_terminal()
                        && !matches!(
                            t.status,
                            AgentTaskStatus::AwaitingApproval | AgentTaskStatus::Queued
                        )
                }) {
                    return Err(TaskError::Conflict(
                        "space still contains active tasks; finish or cancel them first".to_owned(),
                    ));
                }
            } else if !arch && was_archived {
                if st
                    .tasks
                    .values()
                    .any(|t| t.space_id == space_id && st.deleting.contains(&t.task_id))
                {
                    return Err(TaskError::Conflict(
                        "a task in this space is currently being deleted".to_owned(),
                    ));
                }
                let mut restoring_m2a = 0usize;
                let mut restoring_a2m = 0usize;
                for t in st
                    .tasks
                    .values()
                    .filter(|t| t.space_id == space_id && !t.archived && t.status.is_active())
                {
                    if t.direction == TaskDirection::AgentToMuse {
                        restoring_a2m += 1;
                    } else {
                        restoring_m2a += 1;
                    }
                }
                st.ensure_active_capacity_for(restoring_m2a, restoring_a2m)?;
            }
        }
        let Some(space) = st.spaces.iter_mut().find(|s| s.space_id == space_id) else {
            return Err(TaskError::NotFound);
        };
        space.name = clean_name;
        if let Some(arch) = archived
            && !is_default
        {
            space.archived = arch;
        }
        space.updated_at = now_iso();
        let updated = space.clone();
        if was_archived && !updated.archived {
            self.space_restored(&mut st, space_id);
        }
        st.pending.spaces = true;
        self.finish(st)?;
        Ok(updated)
    }

    pub fn update_space(
        &self,
        space_id: &str,
        name: Option<&str>,
        description: Option<&str>,
    ) -> Result<TaskSpace, TaskError> {
        self.update_space_with_governance_and_policy(space_id, name, description, None, None, false)
    }

    pub fn update_space_with_governance(
        &self,
        space_id: &str,
        name: Option<&str>,
        description: Option<&str>,
        governance: Option<SpaceGovernanceInput>,
    ) -> Result<TaskSpace, TaskError> {
        self.update_space_with_governance_and_policy(
            space_id,
            name,
            description,
            governance,
            None,
            false,
        )
    }

    pub fn update_space_with_policy(
        &self,
        space_id: &str,
        name: Option<&str>,
        description: Option<&str>,
        policy: Option<SpacePolicy>,
        update_policy: bool,
    ) -> Result<TaskSpace, TaskError> {
        self.update_space_with_governance_and_policy(
            space_id,
            name,
            description,
            None,
            policy,
            update_policy,
        )
    }

    pub fn update_space_with_governance_and_policy(
        &self,
        space_id: &str,
        name: Option<&str>,
        description: Option<&str>,
        governance: Option<SpaceGovernanceInput>,
        policy: Option<SpacePolicy>,
        update_policy: bool,
    ) -> Result<TaskSpace, TaskError> {
        let validated_gov = match governance {
            Some(g) => Some(g.validate().map_err(TaskError::Invalid)?),
            None => None,
        };
        let mut st = self.write_state();
        let Some(space) = st.spaces.iter_mut().find(|s| s.space_id == space_id) else {
            return Err(TaskError::NotFound);
        };
        if update_policy && space.archived {
            return Err(TaskError::Conflict(
                "cannot update policy of an archived space".into(),
            ));
        }
        if let Some(raw_name) = name
            && space.space_id != DEFAULT_SPACE_ID
        {
            let clean_name = sanitize_single_line(raw_name, 64);
            if clean_name.is_empty() {
                return Err(TaskError::Invalid("space name is required".to_owned()));
            }
            space.name = clean_name;
        }
        if let Some(raw_desc) = description {
            let clean_desc = sanitize_multiline(raw_desc, 2000);
            space.description = (!clean_desc.is_empty()).then_some(clean_desc);
        }
        if let Some(gov) = validated_gov {
            space.default_out_of_scope = gov.default_out_of_scope;
            space.default_max_handoffs = gov.default_max_handoffs;
            space.default_max_revisions = gov.default_max_revisions;
            space.default_timeout_sec = gov.default_timeout_sec;
            space.guardrails = gov.guardrails;
        }
        if update_policy {
            space.policy = policy.filter(|p| !p.is_empty());
        }
        space.updated_at = now_iso();
        let updated = space.clone();
        st.pending.spaces = true;
        self.finish(st)?;
        Ok(updated)
    }

    pub fn move_task_to_space(&self, task_id: &str, space_id: &str) -> Result<(), TaskError> {
        let mut st = self.current_state();
        if st.deleting.contains(task_id) {
            return Err(TaskError::Conflict("task is being deleted".to_owned()));
        }
        let Some(target_space) = st.spaces.iter().find(|s| s.space_id == space_id) else {
            return Err(TaskError::NotFound);
        };
        let target_archived = target_space.archived;
        let Some(task) = st.tasks.get(task_id) else {
            return Err(TaskError::NotFound);
        };
        if task.space_id != space_id {
            if let Some(ref pid) = task.spec.parent_task_id
                && st
                    .tasks
                    .get(pid)
                    .is_some_and(|parent| parent.space_id != space_id)
            {
                return Err(TaskError::Conflict(
                    "subtask cannot be moved out of its parent task's space".to_owned(),
                ));
            }
            if st.tasks.values().any(|t| {
                t.spec.parent_task_id.as_deref() == Some(task_id)
                    && !st.is_effectively_archived(t)
                    && t.status.is_active()
            }) {
                return Err(TaskError::Conflict(
                    "cannot move a parent task while active subtasks exist".to_owned(),
                ));
            }
        }
        if target_archived
            && !task.archived
            && !task.status.is_terminal()
            && !matches!(
                task.status,
                AgentTaskStatus::AwaitingApproval | AgentTaskStatus::Queued
            )
        {
            return Err(TaskError::Conflict(
                "cannot move an active task into an archived space".to_owned(),
            ));
        }
        if !target_archived
            && !task.archived
            && st.is_space_archived(&task.space_id)
            && task.status.is_active()
        {
            if task.direction == TaskDirection::AgentToMuse {
                st.ensure_active_capacity_for(0, 1)?;
            } else {
                st.ensure_active_capacity_for(1, 0)?;
            }
        }
        let task = st.tasks.get_mut(task_id).ok_or(TaskError::NotFound)?;
        task.space_id = space_id.to_owned();
        task.updated_at = now_iso();
        self.push_event(task, "moved", "desktop:local", None, None);
        self.finish(st)?;
        Ok(())
    }

    // ---------- Muse Side: Submit / Poll / Reply / Result / Cancel ----------

    pub(crate) fn submit_task(
        &self,
        principal: &AgentPrincipal,
        req: AgentTaskSubmitRequest,
        client_ip: &str,
    ) -> Result<(u16, AgentTaskStatusView), TaskError> {
        if !self.available_for(principal) {
            return Err(TaskError::Disabled);
        }
        if !principal.agent_task_role.allows_dispatch() {
            return Err(TaskError::Forbidden(
                "token role is assistant_only and cannot dispatch tasks".to_owned(),
            ));
        }
        let timeout_omitted = req.timeout_sec.is_none();
        let revisions_omitted = req.max_revisions.is_none();
        let mut spec = req.validate().map_err(TaskError::Invalid)?;

        // Verify directory authorization & reject drive roots / network shares / protected dirs.
        let source_cwd = self.resolve_task_cwd(principal, &spec.root, &spec.cwd)?;
        let idem_key = format!("{}:{}", principal.token_id, spec.idempotency_key);
        // Fast pre-check for disabled state or idempotency replay before hashing up to 48 MiB of context_refs.
        {
            let st = self.current_state();
            if !st.enabled {
                return Err(TaskError::Disabled);
            }
            if let Some(existing) = st.idempotency.get(&idem_key)
                && let Some(record) = st.tasks.get(&existing.task_id)
                && record.token_id == principal.token_id
                && record.direction == TaskDirection::MuseToAgent
            {
                if record.spec.target_worker != spec.target_worker {
                    return Err(TaskError::Conflict(
                        "idempotency_key already exists with a different target_worker".into(),
                    ));
                }
                let view = status_view_of(record, &st.tasks, chrono::Utc::now().timestamp_millis());
                return Ok((202, view));
            }
        }
        // Compute context_refs SHA-256 baseline outside the state mutex via core/handle/.
        let context_ref_hashes = self.hash_context_refs_for_submit(principal, &spec);

        let mut st = self.current_state();
        if !st.enabled {
            return Err(TaskError::Disabled);
        }

        // Idempotency check by (token_id, idempotency_key).
        if let Some(existing) = st.idempotency.get(&idem_key)
            && let Some(record) = st.tasks.get(&existing.task_id)
            && record.token_id == principal.token_id
            && record.direction == TaskDirection::MuseToAgent
        {
            if record.spec.target_worker != spec.target_worker {
                return Err(TaskError::Conflict(
                    "idempotency_key already exists with a different target_worker".into(),
                ));
            }
            let view = status_view_of(record, &st.tasks, chrono::Utc::now().timestamp_millis());
            return Ok((202, view));
        }

        st.ensure_active_capacity_for(1, 0)?;

        let task_id = format!("tsk_{}", short_id());
        // A guessed upstream ID must not disclose an unapproved handoff or deletion state.
        if spec.depends_on.iter().any(|id| {
            !st.tasks
                .get(id)
                .is_some_and(|t| t.visible_for(&principal.token_id))
        }) {
            return Err(TaskError::Invalid("unknown dependency".into()));
        }
        if spec.depends_on.iter().any(|id| st.deleting.contains(id)) {
            return Err(TaskError::Conflict(
                "dependency task is being deleted".into(),
            ));
        }
        st.validate_dependencies(&task_id, &principal.token_id, &spec.depends_on)?;
        // Enforce subtask privilege capping when parent_task_id is set (fail-closed, never wider than parent).
        let parent_caps = if let Some(parent_id) = spec.parent_task_id.clone() {
            let parent = st
                .tasks
                .get(&parent_id)
                .filter(|t| {
                    t.token_id == principal.token_id
                        && t.direction != TaskDirection::AgentToMuse
                        && !st.is_effectively_archived(t)
                        && t.status.is_active()
                        && t.status != AgentTaskStatus::AwaitingApproval
                })
                .ok_or_else(|| TaskError::Invalid("unknown or unavailable parent task".into()))?
                .clone();

            // 1) Nesting depth cap (root = 0, direct child = 1, max = MAX_SUBTASK_DEPTH).
            let mut depth = 1usize;
            let mut seen_ancestors = std::collections::HashSet::from([parent_id.clone()]);
            let mut cur = parent.spec.parent_task_id.as_deref();
            while let Some(anc_id) = cur {
                if !seen_ancestors.insert(anc_id.to_owned()) {
                    return Err(TaskError::Invalid(
                        "parent task hierarchy cycle detected".into(),
                    ));
                }
                depth += 1;
                if depth > MAX_SUBTASK_DEPTH {
                    return Err(TaskError::Invalid(format!(
                        "subtask nesting exceeds maximum depth ({MAX_SUBTASK_DEPTH})"
                    )));
                }
                cur = st
                    .tasks
                    .get(anc_id)
                    .and_then(|t| t.spec.parent_task_id.as_deref());
            }

            // 2) Active child concurrency cap per parent task.
            let active_children = st
                .tasks
                .values()
                .filter(|t| {
                    t.spec.parent_task_id.as_deref() == Some(parent_id.as_str())
                        && !st.is_effectively_archived(t)
                        && t.status.is_active()
                })
                .count();
            if active_children >= MAX_ACTIVE_SUBTASKS_PER_PARENT {
                return Err(TaskError::Busy(format!(
                    "too many active subtasks for parent task (maximum {MAX_ACTIVE_SUBTASKS_PER_PARENT})"
                )));
            }

            // 3) Same space enforcement (prevents bypassing space guardrails).
            if let Some(ref requested_space) = spec.space {
                let parent_space_name = st
                    .spaces
                    .iter()
                    .find(|s| s.space_id == parent.space_id)
                    .map(|s| s.name.as_str())
                    .unwrap_or_default();
                if requested_space != &parent.space_id
                    && !requested_space.eq_ignore_ascii_case(parent_space_name)
                {
                    return Err(TaskError::Invalid(
                        "subtask must remain in the same space as its parent task".into(),
                    ));
                }
            }

            // 4) Root & directory containment cap.
            if spec.root != parent.spec.root {
                return Err(TaskError::Forbidden(
                    "subtask root cannot escape parent task root".into(),
                ));
            }
            let rel_sub = relative_subpath_if_contained(&source_cwd, &parent.source_cwd)
                .ok_or_else(|| {
                    TaskError::Forbidden("subtask cwd cannot escape parent task directory".into())
                })?;

            // 5) Scope paths cap (inherit or strictly narrow within parent scope_paths).
            if !parent.spec.scope_paths.is_empty() {
                cap_subtask_scope_paths(&mut spec.scope_paths, &parent.spec.scope_paths, &rel_sub)
                    .map_err(TaskError::Forbidden)?;
            }

            // 6) Plan-first gate cannot be weakened.
            if parent.spec.require_plan_review && !spec.require_plan_review {
                return Err(TaskError::Forbidden(
                    "subtask cannot disable require_plan_review when parent requires plan review"
                        .into(),
                ));
            }

            // 7) Workspace isolation cannot be downgraded from ManagedWorktree to Inplace/ExternalWorktree.
            if parent.workspace_mode == WorkspaceMode::ManagedWorktree
                && spec
                    .workspace_mode
                    .is_some_and(|m| m != WorkspaceMode::ManagedWorktree)
            {
                return Err(TaskError::Forbidden(
                    "subtask cannot downgrade workspace_mode when parent uses managed_worktree"
                        .into(),
                ));
            }
            let inherited_out_of_scope = st.effective_out_of_scope_for(&parent);

            Some((
                parent.space_id,
                parent.spec.timeout_sec,
                parent.spec.max_revisions,
                parent.max_handoffs,
                parent.workspace_mode,
                inherited_out_of_scope,
                parent.require_human_confirmation,
            ))
        } else {
            None
        };

        // Resolve or auto-create target space (explicitly targeting an archived space is rejected).
        let space_id = if let Some((ref parent_space_id, _, _, _, _, _, _)) = parent_caps {
            parent_space_id.clone()
        } else {
            self.resolve_or_create_space_locked(&mut st, &spec)?
        };
        let (space_max_handoffs, space_timeout, space_revisions) = st
            .spaces
            .iter()
            .find(|s| s.space_id == space_id)
            .map(|s| {
                (
                    s.default_max_handoffs,
                    s.default_timeout_sec,
                    s.default_max_revisions,
                )
            })
            .unwrap_or((None, None, None));
        if timeout_omitted && let Some(t) = space_timeout {
            spec.timeout_sec = t.clamp(MIN_TIMEOUT_SEC, MAX_TIMEOUT_SEC);
        }
        if revisions_omitted && let Some(r) = space_revisions {
            spec.max_revisions = r.clamp(1, MAX_ALLOWED_REVISIONS);
        }
        let effective = effective_policy_for_space(&st, &space_id);
        let mut max_handoffs = space_max_handoffs
            .map(|h| h.clamp(1, MAX_ALLOWED_HANDOFFS))
            .unwrap_or(DEFAULT_MAX_HANDOFFS);
        let mut workspace_mode = spec.workspace_mode.unwrap_or(effective.workspace_mode);
        let mut inherited_out_of_scope = Vec::new();
        let mut parent_require_human_confirmation = false;
        if let Some((
            _,
            parent_timeout,
            parent_revisions,
            parent_handoffs,
            parent_mode,
            parent_out,
            parent_human_confirm,
        )) = parent_caps
        {
            spec.timeout_sec = spec.timeout_sec.min(parent_timeout);
            spec.max_revisions = spec.max_revisions.min(parent_revisions);
            max_handoffs = max_handoffs.min(parent_handoffs);
            if parent_mode == WorkspaceMode::ManagedWorktree {
                workspace_mode = WorkspaceMode::ManagedWorktree;
            }
            parent_require_human_confirmation = parent_human_confirm;
            inherited_out_of_scope = parent_out;
        }
        let spec_hash = spec.compute_hash();
        let now = now_iso();
        let now_ms = chrono::Utc::now().timestamp_millis();

        let direct_inbox = effective.inbox_mode == AgentTaskInboxMode::NotifyDirect
            && !principal.require_task_approval
            && principal.agent_task_role.allows_decisions();
        let (initial_status, terminal_reason) = if direct_inbox {
            st.gate(
                &spec.depends_on,
                TaskDirection::MuseToAgent,
                &principal.token_id,
            )
        } else {
            (AgentTaskStatus::AwaitingApproval, None)
        };
        let approval_expires_at_ms =
            (!direct_inbox).then_some(now_ms + (DEFAULT_APPROVAL_TTL_SECS as i64) * 1000);

        let short_code = st.allocate_short_code();
        let token_rotation_epoch = self.access.token_rotation_epoch(&principal.token_id);
        let mut record = TaskRecord {
            claimed_worker_target: None,
            space_default_worker: effective.default_worker,
            result_ack_required: false,
            result_acked_at: None,
            auto_accepted: false,
            completed_at: None,
            routing_override: None,
            routing_override_by: None,
            routing_generation: 0,
            last_requeued_routing_gen: None,
            cli_executions: Vec::new(),
            mcp_reported_model: None,
            previous_attempt: None,
            short_code,
            failed_attempts: Vec::new(),
            failed_attempts_dropped: 0,
            side_effects: Vec::new(),
            side_effects_dropped: 0,
            irreversible_side_effects_dropped: 0,
            handoff_count: 0,
            max_handoffs,
            context_ref_hashes,
            host_restarted_stale: false,
            dependency_override: false,
            pending_events: Vec::new(),
            direction: TaskDirection::MuseToAgent,
            from: Some(TaskEndpoint::Muse {
                token_id: principal.token_id.clone(),
                label: principal.display_label(),
            }),
            to: Some(TaskEndpoint::agent(None)),
            messages: Vec::new(),
            last_change_seq: 0,
            last_decision_seq: 0,
            muse_ack_note: None,
            muse_acked_at: None,
            muse_result: None,
            inherited_from_task_id: None,
            task_id: task_id.clone(),
            space_id,
            token_id: principal.token_id.clone(),
            token_label: principal.display_label(),
            token_rotation_epoch,
            spec,
            spec_hash,
            status: initial_status,
            workspace_mode,
            source_cwd: source_cwd.clone(),
            effective_cwd: source_cwd,
            managed_worktree: None,
            worker: None,
            revision: 1,
            event_seq: 0,
            approval_expires_at_ms,
            approved_by: direct_inbox.then(|| "inbox:notify_direct".to_owned()),
            plan: None,
            clarifications: Vec::new(),
            assistant_advices: Vec::new(),
            inherited_out_of_scope,
            advice_eval_count: 0,
            auto_continue_count: 0,
            managed_cli_session: false,
            managed_cli_tool: None,
            managed_cli_run_seq: 0,
            managed_cli_awaiting_claim: false,
            auto_continue_pending: false,
            last_status_event_kind: None,
            last_claim_drift_notices: Vec::new(),
            last_claim_stale_context_refs: Vec::new(),
            revisions: Vec::new(),
            latest_result: None,
            terminal_reason,
            archived: false,
            archived_at: None,
            require_human_confirmation: principal.require_task_approval
                || !principal.agent_task_role.allows_decisions()
                || parent_require_human_confirmation,
            active_review_seq: 0,
            queued_seq: 0,
            unclaimed_alerted_at: None,
            created_at: now.clone(),
            updated_at: now.clone(),
        };

        self.push_event(
            &mut record,
            "submitted",
            &format!("muse:{}", principal.display_label()),
            Some(initial_status),
            Some(if direct_inbox {
                "submitted to local MCP inbox (notify_direct)".to_owned()
            } else {
                "awaiting local or remote approval".to_owned()
            }),
        );

        self.record_initial_block(&mut record);
        st.idempotency.insert(
            idem_key,
            IdempotencyEntry {
                task_id: task_id.clone(),
                created_at: now,
            },
        );
        st.pending.index = true;

        let approval_view = (initial_status == AgentTaskStatus::AwaitingApproval)
            .then(|| approval_view_with_policy(&record, now_ms, effective.force_plan_review));
        let task_title = record.spec.title.clone();
        st.tasks.insert(task_id.clone(), record);
        let status_view = self.finish_view(st, &task_id)?;

        self.audit_event(
            client_ip,
            Some(principal),
            "POST",
            "/agent/v1/agent-tasks",
            Some(&task_id),
            202,
            Some(&task_title),
        );

        if let Some(ref approval) = approval_view
            && let Some(cb) = self.on_approval_created.get()
        {
            cb(approval);
        }

        Ok((202, status_view))
    }

    pub fn get_status_for(
        &self,
        token_id: &str,
        task_id: &str,
    ) -> Result<AgentTaskStatusView, TaskError> {
        let viewer = self.visibility_for(token_id);
        let st = self.current_state();
        let record = st.tasks.get(task_id).ok_or(TaskError::NotFound)?;
        if !viewer.allows(record) {
            return Err(TaskError::NotFound);
        }
        let mut view = status_view_of(record, &st.tasks, chrono::Utc::now().timestamp_millis());
        viewer.filter_status(&mut view, &st);
        Ok(view)
    }

    pub fn wait_for_change(
        &self,
        token_id: Option<&str>,
        task_id: &str,
        since_event: u64,
        wait_ms: u64,
    ) -> Result<AgentTaskStatusView, TaskError> {
        let viewer = token_id.map(|id| self.visibility_for(id));
        let capped = wait_ms.min(MAX_TASK_WAIT_MS);
        let deadline = Instant::now() + Duration::from_millis(capped);
        let mut st = self.current_state();
        loop {
            let record = st.tasks.get(task_id).ok_or(TaskError::NotFound)?;
            if viewer.as_ref().is_some_and(|v| !v.allows(record)) {
                return Err(TaskError::NotFound);
            }
            if token_id.is_none() && !st.mcp_visible(record) {
                return Err(TaskError::NotFound);
            }
            // 本机 Agent（MCP）可对已签收、但 Muse 尚未交回结果的逆向交接继续长轮询。
            let awaiting_muse_result = token_id.is_none()
                && record.direction == TaskDirection::AgentToMuse
                && record.status == AgentTaskStatus::MuseAcked
                && record.muse_result.is_none();
            if record.event_seq > since_event
                || (record.status.is_terminal() && !awaiting_muse_result)
                || capped == 0
            {
                let mut view =
                    status_view_of(record, &st.tasks, chrono::Utc::now().timestamp_millis());
                if since_event > 0 {
                    view.messages.retain(|m| m.seq > since_event);
                }
                // respond_hint 是写给 Muse 的操作提示，不返回给本机 Agent（MCP）。
                if let Some(v) = &viewer {
                    v.filter_status(&mut view, &st);
                } else {
                    view.respond_hint = None;
                }
                return Ok(view);
            }
            let now = Instant::now();
            if now >= deadline {
                let mut view =
                    status_view_of(record, &st.tasks, chrono::Utc::now().timestamp_millis());
                if since_event > 0 {
                    view.messages.retain(|m| m.seq > since_event);
                }
                // respond_hint 是写给 Muse 的操作提示，不返回给本机 Agent（MCP）。
                if let Some(v) = &viewer {
                    v.filter_status(&mut view, &st);
                } else {
                    view.respond_hint = None;
                }
                return Ok(view);
            }
            let remaining = deadline - now;
            #[cfg(test)]
            if let Some(cb) = self.on_wait_entered.lock().unwrap().clone() {
                cb(task_id);
            }
            st = self.wait_state(st, remaining);
        }
    }

    pub fn get_result_for(&self, token_id: &str, task_id: &str) -> Result<TaskResult, TaskError> {
        let viewer = self.visibility_for(token_id);
        let st = self.current_state();
        let record = st.tasks.get(task_id).ok_or(TaskError::NotFound)?;
        if !viewer.allows(record) {
            return Err(TaskError::NotFound);
        }
        let mut result = record
            .latest_result
            .clone()
            .ok_or_else(|| TaskError::Conflict("task result is not available yet".to_owned()))?;
        result.self_reported_usage =
            crate::core::cli_model::sanitize_public_usage(result.self_reported_usage);
        if viewer.assistant {
            result.worker = None;
            result.full_log_rel_path = None;
        }
        Ok(result)
    }

    fn accept_review(
        &self,
        record: &mut TaskRecord,
        actor: &str,
        note: Option<String>,
        remote: bool,
    ) {
        let now = now_iso();
        record.status = AgentTaskStatus::Completed;
        if let Some(result) = &mut record.latest_result {
            result.status = AgentTaskStatus::Completed;
        }
        record.completed_at = Some(now.clone());
        record.result_ack_required = !remote && record.direction == TaskDirection::MuseToAgent;
        record.result_acked_at = remote.then(|| now.clone());
        record.updated_at = now;
        self.push_event(
            record,
            "accepted",
            actor,
            Some(AgentTaskStatus::Completed),
            note,
        );
    }

    pub fn batch_accept_tasks(
        &self,
        items: &[BatchAcceptItem],
        actor_label: &str,
        note: Option<&str>,
    ) -> Result<BatchAcceptOutcome, TaskError> {
        if !(1..=50).contains(&items.len()) {
            return Err(TaskError::Invalid("expected 1 to 50 task IDs".into()));
        }
        let mut seen = std::collections::HashSet::new();
        let mut outcome = BatchAcceptOutcome {
            accepted_ids: Vec::new(),
            skipped: Vec::new(),
        };
        let note = note
            .map(|s| sanitize_multiline(s, 4000))
            .filter(|s| !s.is_empty());
        let mut st = self.write_state();
        for item in items.iter().filter(|it| seen.insert(it.task_id.as_str())) {
            let id = &item.task_id;
            let reason = match st.tasks.get(id) {
                None => "task_not_found",
                Some(_) if st.deleting.contains(id) => "task_being_deleted",
                Some(t) if st.is_effectively_archived(t) => "task_archived",
                Some(t) if t.direction != TaskDirection::MuseToAgent => "wrong_direction",
                Some(t) if t.space_id != item.expected_space_id => "space_changed",
                Some(t) if t.last_change_seq != item.expected_change_seq => "task_changed",
                Some(t) if t.status != AgentTaskStatus::AwaitingReview => "not_awaiting_review",
                Some(_) => {
                    self.accept_review(
                        st.tasks.get_mut(id).unwrap(),
                        actor_label,
                        note.clone(),
                        false,
                    );
                    outcome.accepted_ids.push(id.clone());
                    continue;
                }
            };
            outcome.skipped.push(BatchAcceptSkipped {
                task_id: id.clone(),
                reason: reason.into(),
            });
        }
        if !outcome.accepted_ids.is_empty() {
            self.finish(st)?;
        }
        Ok(outcome)
    }

    pub fn ack_result(
        &self,
        token: &str,
        task_id: &str,
        note: Option<&str>,
    ) -> Result<Value, TaskError> {
        let mut st = self.write_state();
        st.check_visible(task_id, Some(token))?;
        if st.deleting.contains(task_id) {
            return Err(TaskError::Conflict("task is being deleted".into()));
        }
        let record = st.tasks.get_mut(task_id).ok_or(TaskError::NotFound)?;
        if record.direction != TaskDirection::MuseToAgent
            || record.status != AgentTaskStatus::Completed
        {
            return Err(TaskError::Conflict("task is not completed".into()));
        }
        let already_acked = record.result_acked_at.is_some();
        let timestamp = record.result_acked_at.get_or_insert_with(now_iso).clone();
        if !already_acked {
            record.updated_at = timestamp.clone();
            let actor = format!("muse:{}", record.token_label);
            self.push_event(
                record,
                "result_acked",
                &actor,
                Some(AgentTaskStatus::Completed),
                note.map(|s| sanitize_single_line(s, 500))
                    .filter(|s| !s.is_empty()),
            );
            self.finish(st)?;
        }
        Ok(
            serde_json::json!({"task_id":task_id,"status":"completed","result_acked_at":timestamp,"already_acked":already_acked}),
        )
    }

    pub fn reply_task(
        &self,
        token_id: Option<&str>,
        actor_label: &str,
        task_id: &str,
        req: AgentTaskReplyRequest,
    ) -> Result<AgentTaskStatusView, TaskError> {
        if token_id.is_some() && req.action == AgentTaskReplyAction::EvaluateAdvice {
            return Err(TaskError::Forbidden(
                "evaluate_advice is restricted to human confirmation on desktop or /approval"
                    .into(),
            ));
        }
        let viewer = token_id.map(|id| self.visibility_for(id));
        let mut st = self.current_state();
        if let Some(v) = &viewer {
            if v.assistant && req.action != AgentTaskReplyAction::Advise {
                return Err(TaskError::Forbidden(
                    "assistant_only can only submit advise recommendations".into(),
                ));
            }
            if !st.tasks.get(task_id).is_some_and(|t| v.allows(t)) {
                return Err(TaskError::NotFound);
            }
        } else {
            st.check_visible(task_id, None)?;
        }
        if st.deleting.contains(task_id) {
            return Err(TaskError::Conflict("task is being deleted".to_owned()));
        }
        let is_review_action = matches!(
            req.action,
            AgentTaskReplyAction::ApprovePlan
                | AgentTaskReplyAction::RejectPlan
                | AgentTaskReplyAction::Accept
                | AgentTaskReplyAction::RequestRevision
        );
        if is_review_action && !st.enabled {
            return Err(TaskError::Disabled);
        }
        let effectively_archived = st
            .tasks
            .get(task_id)
            .is_some_and(|t| st.is_effectively_archived(t));
        let human_only = token_id.is_some()
            && req.action == AgentTaskReplyAction::Accept
            && (effective_policy_for_space(&st, &st.tasks[task_id].space_id).acceptance_mode
                == AcceptanceMode::User
                || st.tasks[task_id].require_human_confirmation);
        let record = st.tasks.get_mut(task_id).ok_or(TaskError::NotFound)?;
        if is_review_action {
            if record.direction != TaskDirection::MuseToAgent {
                return Err(TaskError::Conflict(
                    "reverse handoff tasks do not support plan or result reviews".to_owned(),
                ));
            }
            if effectively_archived {
                return Err(TaskError::Conflict(
                    "archived task cannot be reviewed; restore it first".to_owned(),
                ));
            }
            if let Some(expected_seq) = req.expected_review_seq
                && expected_seq != record.effective_review_seq()
            {
                return Err(TaskError::Conflict(
                    "review version changed; refresh to inspect the latest submission".to_owned(),
                ));
            }
        }
        if record.status == AgentTaskStatus::EscalatedToUser
            && req.action == AgentTaskReplyAction::Requeue
            && token_id.is_some()
        {
            return Err(TaskError::Conflict(
                "task escalated to user; requires manual desktop confirmation to resume".to_owned(),
            ));
        }
        if record.status.is_terminal()
            && !(req.action == AgentTaskReplyAction::Requeue
                && matches!(
                    record.status,
                    AgentTaskStatus::TimedOut
                        | AgentTaskStatus::Failed
                        | AgentTaskStatus::EscalatedToUser
                ))
            && !(req.action == AgentTaskReplyAction::Advise
                && record.status == AgentTaskStatus::EscalatedToUser)
        {
            return Err(TaskError::Conflict(
                "task is already in a terminal state".to_owned(),
            ));
        }

        let now = now_iso();
        let message = req
            .message
            .as_deref()
            .map(|m| sanitize_multiline(m, 4000))
            .filter(|m| !m.is_empty());

        match req.action {
            AgentTaskReplyAction::Requeue => {
                return self.release_to_queue(
                    task_id,
                    st,
                    None,
                    actor_label,
                    req.message
                        .as_deref()
                        .unwrap_or("claim reclaimed by controller"),
                    ReleaseDetails::default(),
                    None,
                );
            }
            AgentTaskReplyAction::Comment => {
                if record.direction == TaskDirection::AgentToMuse {
                    return Err(TaskError::Conflict(
                        "reverse handoff tasks do not accept comment replies".into(),
                    ));
                }
                if effectively_archived {
                    return Err(TaskError::Conflict(
                        "archived task cannot receive comments; restore it first".into(),
                    ));
                }
                if record.status == AgentTaskStatus::AwaitingApproval {
                    return Err(TaskError::Conflict("task is awaiting approval".into()));
                }
                let role = if token_id.is_some() {
                    MessageSenderRole::Muse
                } else {
                    MessageSenderRole::User
                };
                self.message(
                    record,
                    role,
                    actor_label,
                    TaskMessageKind::Steer,
                    message.unwrap_or_default(),
                )?;
            }
            AgentTaskReplyAction::Advise => {
                if record.direction == TaskDirection::AgentToMuse {
                    return Err(TaskError::Conflict(
                        "reverse handoff tasks do not accept assistant advice".into(),
                    ));
                }
                if effectively_archived {
                    return Err(TaskError::Conflict(
                        "archived task cannot receive assistant advice; restore it first".into(),
                    ));
                }
                if record.status == AgentTaskStatus::AwaitingApproval {
                    return Err(TaskError::Conflict("task is awaiting approval".into()));
                }
                let summary = req
                    .message
                    .as_deref()
                    .map(|m| sanitize_multiline(m, MAX_ADVICE_SUMMARY_CHARS))
                    .filter(|m| !m.is_empty())
                    .ok_or_else(|| {
                        TaskError::Invalid("message is required for advise action".to_owned())
                    })?;
                let stance = req.stance.unwrap_or_default();
                let referenced_guardrails: Vec<String> = req
                    .referenced_guardrails
                    .into_iter()
                    .map(|g| sanitize_single_line(&g, MAX_SPACE_GUARDRAIL_CHARS))
                    .filter(|g| !g.is_empty())
                    .take(MAX_SPACE_GUARDRAILS)
                    .collect();
                let suggested_options: Vec<String> = req
                    .suggested_options
                    .into_iter()
                    .map(|o| sanitize_single_line(&o, 200))
                    .filter(|o| !o.is_empty())
                    .take(MAX_ADVICE_OPTIONS)
                    .collect();
                let current_status = record.status;
                record.assistant_advices.push(AssistantAdvice {
                    id: format!("adv_{}", short_id()),
                    actor: actor_label.to_owned(),
                    stance,
                    summary: summary.clone(),
                    referenced_guardrails,
                    suggested_options,
                    task_status: Some(current_status),
                    created_at: now.clone(),
                });
                let excess = record
                    .assistant_advices
                    .len()
                    .saturating_sub(MAX_ASSISTANT_ADVICES);
                if excess > 0 {
                    record.assistant_advices.drain(..excess);
                }
                // 仅在非计时状态更新 updated_at，避免助理非否决建言无意延长卡死任务的执行超时或重置排队超时。
                if !matches!(
                    record.status,
                    AgentTaskStatus::Queued
                        | AgentTaskStatus::Claimed
                        | AgentTaskStatus::Planning
                        | AgentTaskStatus::Running
                ) {
                    record.updated_at = now;
                }
                let detail = format!(
                    "[{}] {}",
                    stance.as_str(),
                    sanitize_single_line(&summary, 240)
                );
                self.push_event(record, "assistant_advised", actor_label, None, Some(detail));
            }
            AgentTaskReplyAction::Answer => {
                if record.status != AgentTaskStatus::NeedsInput {
                    return Err(TaskError::Conflict(
                        "task is not waiting for clarification".to_owned(),
                    ));
                }
                let pending = record
                    .clarifications
                    .iter_mut()
                    .rev()
                    .find(|q| q.answer.is_none());
                let (answer, selected_idx) = match (req.selected_option_index, pending) {
                    (Some(idx), Some(q)) => {
                        let Some(opt_label) = q.options.get(idx).cloned() else {
                            return Err(TaskError::Invalid(
                                "selected_option_index out of range".to_owned(),
                            ));
                        };
                        q.selected_option_index = Some(idx);
                        let text = match message {
                            Some(custom) if custom != opt_label => {
                                format!("{opt_label} — {custom}")
                            }
                            _ => opt_label,
                        };
                        q.answer = Some(text.clone());
                        q.answered_by = Some(actor_label.to_owned());
                        q.answered_at = Some(now.clone());
                        (text, Some(idx))
                    }
                    (Some(_), None) => {
                        return Err(TaskError::Invalid(
                            "selected_option_index out of range".to_owned(),
                        ));
                    }
                    (None, Some(q)) => {
                        let text = message.ok_or_else(|| {
                            TaskError::Invalid("message is required for answer action".to_owned())
                        })?;
                        q.answer = Some(text.clone());
                        q.answered_by = Some(actor_label.to_owned());
                        q.answered_at = Some(now.clone());
                        (text, None)
                    }
                    (None, None) => {
                        let text = message.ok_or_else(|| {
                            TaskError::Invalid("message is required for answer action".to_owned())
                        })?;
                        (text, None)
                    }
                };
                record.status = AgentTaskStatus::Running;
                record.updated_at = now;
                let detail = match selected_idx {
                    Some(idx) => format!("[option #{idx}] {answer}"),
                    None => answer,
                };
                self.push_event(
                    record,
                    "clarification_answered",
                    actor_label,
                    Some(AgentTaskStatus::Running),
                    Some(detail),
                );
            }
            AgentTaskReplyAction::EvaluateAdvice => {
                let next = match record.status {
                    AgentTaskStatus::AwaitingPlanReview => AgentTaskStatus::Planning,
                    AgentTaskStatus::AwaitingReview => AgentTaskStatus::Running,
                    _ => {
                        return Err(TaskError::Conflict(
                            "task is not awaiting plan or result review".into(),
                        ));
                    }
                };
                if record.advice_eval_count >= MAX_ADVICE_EVALS {
                    return Err(TaskError::Conflict("max advice evaluation forwards reached; decide directly or request revision".into()));
                }
                let advice = message
                    .or_else(|| {
                        record
                            .assistant_advices
                            .last()
                            .map(|a| sanitize_multiline(&a.summary, 4000))
                            .filter(|s| !s.is_empty())
                    })
                    .ok_or_else(|| {
                        TaskError::Invalid("message or assistant advice is required".into())
                    })?;
                let request = crate::profile::msg(
                    "请结合当前工作区代码与任务现状独立核实以下远端助理参考意见。若认同，请据此修订方案或代码。若认为是误报，请给出代码证据后再提交。",
                    "Independently check the assistant's advice against the current code and task. If it is valid, revise the plan or code. If it is a false alarm, cite code evidence when resubmitting.",
                    "現在のコードとタスクの状況に照らして、次のアシスタントの提案を独自に検証してください。妥当なら計画またはコードを修正し、誤報ならコード上の根拠を示して再提出してください。",
                    "현재 코드와 작업 상태를 바탕으로 다음 어시스턴트 의견을 독립적으로 검토하세요. 타당하면 계획이나 코드를 수정하고, 오탐이면 코드 근거를 제시하여 다시 제출하세요.",
                );
                let instruction = format!("[Assistant Advice Review Request]\n{request}\n{advice}");
                self.message(
                    record,
                    MessageSenderRole::User,
                    actor_label,
                    TaskMessageKind::Steer,
                    instruction,
                )?;
                if next == AgentTaskStatus::Planning
                    && let Some(plan) = record.plan.as_mut()
                {
                    plan.approved = Some(false);
                    plan.reviewed_at = Some(now.clone());
                    plan.reviewed_by = Some(actor_label.to_owned());
                    plan.review_note = Some(advice.clone());
                }
                record.advice_eval_count = record.advice_eval_count.saturating_add(1);
                record.status = next;
                record.updated_at = now;
                self.push_event(
                    record,
                    "advice_forwarded",
                    actor_label,
                    Some(next),
                    Some(sanitize_single_line(&advice, 240)),
                );
            }
            AgentTaskReplyAction::ApprovePlan => {
                if record.status != AgentTaskStatus::AwaitingPlanReview {
                    return Err(TaskError::Conflict(
                        "task is not waiting for plan review".to_owned(),
                    ));
                }
                if let Some(plan) = record.plan.as_mut() {
                    plan.approved = Some(true);
                    plan.reviewed_at = Some(now.clone());
                    plan.reviewed_by = Some(actor_label.to_owned());
                    plan.review_note = message.clone();
                }
                record.status = AgentTaskStatus::Running;
                record.updated_at = now;
                self.push_event(
                    record,
                    "plan_approved",
                    actor_label,
                    Some(AgentTaskStatus::Running),
                    message,
                );
            }
            AgentTaskReplyAction::RejectPlan => {
                if record.status != AgentTaskStatus::AwaitingPlanReview {
                    return Err(TaskError::Conflict(
                        "task is not waiting for plan review".to_owned(),
                    ));
                }
                let reason = message.ok_or_else(|| {
                    TaskError::Invalid("message is required when rejecting a plan".to_owned())
                })?;
                if let Some(plan) = record.plan.as_mut() {
                    plan.approved = Some(false);
                    plan.reviewed_at = Some(now.clone());
                    plan.reviewed_by = Some(actor_label.to_owned());
                    plan.review_note = Some(reason.clone());
                }
                record.status = AgentTaskStatus::Planning;
                record.updated_at = now;
                self.push_event(
                    record,
                    "plan_rejected",
                    actor_label,
                    Some(AgentTaskStatus::Planning),
                    Some(reason),
                );
            }
            AgentTaskReplyAction::Accept => {
                if record.status != AgentTaskStatus::AwaitingReview {
                    return Err(TaskError::Conflict(
                        "task is not awaiting review".to_owned(),
                    ));
                }
                if human_only {
                    return Err(TaskError::Conflict(
                        "space policy requires desktop user acceptance".into(),
                    ));
                }
                self.accept_review(record, actor_label, message, token_id.is_some());
            }
            AgentTaskReplyAction::RequestRevision => {
                if record.status != AgentTaskStatus::AwaitingReview {
                    return Err(TaskError::Conflict(
                        "task is not awaiting review".to_owned(),
                    ));
                }
                let feedback = message.ok_or_else(|| {
                    TaskError::Invalid("message is required when requesting revision".to_owned())
                })?;
                let failed_criteria: Vec<String> = req
                    .failed_criteria
                    .into_iter()
                    .map(|c| sanitize_single_line(&c, 200))
                    .filter(|c| !c.is_empty())
                    .take(12)
                    .collect();

                if record.revision >= record.spec.max_revisions {
                    record.status = AgentTaskStatus::EscalatedToUser;
                    record.terminal_reason = Some(format!(
                        "max revisions ({}) reached; escalated to user",
                        record.spec.max_revisions
                    ));
                    record.revisions.push(RevisionFeedback {
                        revision: record.revision,
                        feedback: feedback.clone(),
                        failed_criteria,
                        actor: actor_label.to_owned(),
                        created_at: now.clone(),
                    });
                    if let Some(res) = record.latest_result.as_mut() {
                        res.status = AgentTaskStatus::EscalatedToUser;
                    }
                    record.updated_at = now;
                    self.push_event(
                        record,
                        "escalated_to_user",
                        actor_label,
                        Some(AgentTaskStatus::EscalatedToUser),
                        Some(feedback),
                    );
                } else {
                    record.revision += 1;
                    record.revisions.push(RevisionFeedback {
                        revision: record.revision,
                        feedback: feedback.clone(),
                        failed_criteria,
                        actor: actor_label.to_owned(),
                        created_at: now.clone(),
                    });
                    record.status = AgentTaskStatus::Running;
                    record.updated_at = now;
                    self.push_event(
                        record,
                        "revision_requested",
                        actor_label,
                        Some(AgentTaskStatus::Running),
                        Some(feedback),
                    );
                }
            }
        }

        self.finish_view_for(st, task_id, viewer.as_ref())
    }

    pub fn cancel_task(
        &self,
        token_id: Option<&str>,
        actor_label: &str,
        task_id: &str,
        reason: Option<&str>,
    ) -> Result<AgentTaskStatusView, TaskError> {
        let mut st = self.current_state();
        st.check_visible(task_id, token_id)?;
        if st.deleting.contains(task_id) {
            return Err(TaskError::Conflict("task is being deleted".to_owned()));
        }
        if st.worktree_ops.contains(task_id) {
            return Err(TaskError::Conflict(
                "another worktree operation is in progress for this task".to_owned(),
            ));
        }
        let record = st.tasks.get_mut(task_id).ok_or(TaskError::NotFound)?;
        if record.status.is_terminal() {
            return Ok(status_view_of(
                &st.tasks[task_id],
                &st.tasks,
                chrono::Utc::now().timestamp_millis(),
            ));
        }
        record.status = AgentTaskStatus::Cancelled;
        let reason_str = reason
            .map(|r| sanitize_single_line(r, 200))
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| "cancelled".to_owned());
        record.terminal_reason = Some(reason_str.clone());
        record.updated_at = now_iso();
        let cleanup_wt = (record.worker.is_none() && record.previous_attempt.is_none())
            .then(|| {
                record
                    .managed_worktree
                    .as_ref()
                    .filter(|wt| !wt.cleaned)
                    .cloned()
            })
            .flatten();
        self.push_event(
            record,
            "cancelled",
            actor_label,
            Some(AgentTaskStatus::Cancelled),
            Some(reason_str),
        );
        let _wt_guard = if cleanup_wt.is_some() {
            st.worktree_ops.insert(task_id.to_owned());
            Some(TaskWorktreeOpGuard {
                runtime: self,
                task_id: task_id.to_owned(),
            })
        } else {
            None
        };
        let view = self.finish_view(st, task_id)?;
        if let Some(wt) = cleanup_wt
            && !git_ops::worktree_has_unmerged_changes(&wt)
            && git_ops::discard_managed_worktree(&wt).is_ok()
        {
            self.invalidate_worktree_unmerged_cache(task_id);
            let mut st = self.write_state();
            if let Some(record) = st.tasks.get_mut(task_id)
                && let Some(mwt) = record.managed_worktree.as_mut()
                && !mwt.cleaned
            {
                mwt.cleaned = true;
                record.updated_at = now_iso();
                self.push_event(
                    record,
                    "worktree_discarded",
                    "system",
                    None,
                    Some(wt.branch),
                );
                let _ = self.finish(st);
            }
        }
        Ok(view)
    }

    // ---------- Approval Decisions (Desktop / Remote /approval) ----------

    pub fn decide_approval(
        &self,
        task_id: &str,
        approve: bool,
        actor_label: &str,
        reason: Option<&str>,
    ) -> Result<AgentTaskStatusView, TaskError> {
        let mut st = self.current_state();
        if st.deleting.contains(task_id) {
            return Err(TaskError::Conflict("task is being deleted".to_owned()));
        }
        let Some(record) = st.tasks.get(task_id) else {
            return Err(TaskError::NotFound);
        };
        let now_ms = chrono::Utc::now().timestamp_millis();
        if record.status == AgentTaskStatus::Expired
            || (record.status == AgentTaskStatus::AwaitingApproval
                && record.expires_at_ms().is_some_and(|ms| ms <= now_ms))
        {
            return Err(TaskError::Conflict("task approval expired".to_owned()));
        }
        if record.status != AgentTaskStatus::AwaitingApproval {
            return Err(TaskError::Conflict(
                "task is not awaiting approval".to_owned(),
            ));
        }
        if approve {
            if !st.enabled {
                return Err(TaskError::Conflict("agent tasks are disabled".to_owned()));
            }
            if st.is_effectively_archived(record) {
                return Err(TaskError::Conflict("task or space is archived".to_owned()));
            }
        }
        let now = now_iso();
        if approve {
            let deps = record.spec.depends_on.clone();
            let token = record.token_id.clone();
            let direction = record.direction;
            let (status, reason) = st.gate(&deps, direction, &token);
            let record = st.tasks.get_mut(task_id).unwrap();
            record.status = status;
            record.terminal_reason = reason;
            record.approved_by = Some(actor_label.to_owned());
            record.approval_expires_at_ms = None;
            record.updated_at = now;
            self.push_event(
                record,
                "approved",
                actor_label,
                Some(status),
                Some(
                    if direction == TaskDirection::AgentToMuse {
                        "approved for delivery to Muse"
                    } else {
                        "released to local MCP inbox"
                    }
                    .to_owned(),
                ),
            );
            self.record_initial_block(record);
        } else {
            let record = st.tasks.get_mut(task_id).unwrap();
            let deny_reason = reason
                .map(|r| sanitize_single_line(r, 200))
                .filter(|r| !r.is_empty())
                .unwrap_or_else(|| "denied by user".to_owned());
            record.status = AgentTaskStatus::Denied;
            record.approval_expires_at_ms = None;
            record.terminal_reason = Some(deny_reason.clone());
            record.updated_at = now;
            self.push_event(
                record,
                "denied",
                actor_label,
                Some(AgentTaskStatus::Denied),
                Some(deny_reason),
            );
        }
        self.finish_view(st, task_id)
    }

    /// 令牌紧急停用、撤销、轮换或收回协作权限时原子撤销该令牌名下所有活跃任务。
    /// 若批量落盘失败（例如 Windows 上个别 `meta.json` 被临时占用），自动降级为逐任务隔离落盘
    /// （不把同批后代拉进同一事务），并将失败的精确 `task_id` 持久化至 `pending-revocations.json`
    /// 供跨重启与解锁后精确补偿，同时显式返回 `Err`。
    pub fn revoke_token_tasks(&self, token_id: &str, reason: &str) -> Result<usize, TaskError> {
        self.revoke_matching(Some(token_id), None, reason)
    }

    /// 令牌降级为受控确认时，同步收紧该令牌全部在途任务的 `require_human_confirmation` 快照。
    pub fn enforce_token_human_confirmation(&self, token_id: &str) -> Result<usize, TaskError> {
        let mut st = self.current_state();
        let mut updated_ids = Vec::new();
        for (id, task) in st.tasks.iter_mut() {
            if task.token_id == token_id
                && task.direction == TaskDirection::MuseToAgent
                && !task.status.is_terminal()
                && !task.require_human_confirmation
            {
                task.require_human_confirmation = true;
                updated_ids.push(id.clone());
            }
        }
        if updated_ids.is_empty() {
            return Ok(0);
        }
        for id in &updated_ids {
            if let Some(task) = st.tasks.get(id) {
                self.store
                    .save_task_meta(task)
                    .map_err(TaskError::Internal)?;
            }
        }
        let count = updated_ids.len();
        self.finish(st)?;
        Ok(count)
    }

    /// 令牌轮换时仅撤销旧代次（`token_rotation_epoch < new_rotation_epoch`）活跃任务，
    /// 避免并发或跨重启补偿时误伤轮换后新建任务。
    pub fn revoke_rotated_token_tasks(
        &self,
        token_id: &str,
        new_rotation_epoch: u64,
        reason: &str,
    ) -> Result<usize, TaskError> {
        self.revoke_matching(Some(token_id), Some(new_rotation_epoch), reason)
    }

    pub fn revoke_all_tasks(&self, reason: &str) -> Result<usize, TaskError> {
        self.revoke_matching(None, None, reason)
    }

    /// 将内存中尚未落盘的待补偿撤销记录与磁盘账本合并持久化（用于正常关闭或更新前收尾）。
    /// 若磁盘账本当前不可读或格式损坏，绝不覆盖磁盘文件，原样保留并返回 `Err`。
    pub fn flush_pending_revocations(&self) -> Result<(), String> {
        let mut guard = self.pending_revocations.lock().unwrap();
        if guard.entries.is_empty() {
            return Ok(());
        }
        self.sync_pending_revocations_locked(&mut guard, true)
            .map(|_| ())
    }

    /// 全局幂等对账：处理持久化待补偿撤销账本 + 扫描所有失效令牌及轮换旧代次活跃任务并补偿取消落盘。
    /// 仅影响活跃任务，不触碰已终结的历史任务（含 `MuseAcked` 结果记录）；
    /// 令牌库损坏或阻断时不误杀正常任务，但账本中已记录的待撤销任务仍会继续核验与补偿。
    pub fn reconcile_revoked_tokens(&self) -> Result<usize, TaskError> {
        self.reconcile_revoked_matching(None)
    }

    /// 针对单个 `token_id` 的幂等对账（用于该令牌恢复权限/重新启用前的守门，避免误阻断其他正常令牌）。
    pub fn reconcile_revoked_token(&self, token_id: &str) -> Result<usize, TaskError> {
        self.reconcile_revoked_matching(Some(token_id))
    }

    /// 检查针对 `token_id` 是否存在待补偿撤销记录、轮换旧代次活跃任务，或账本文件本身当前不可读/损坏。
    /// 每次都会复核磁盘账本一致性，确保运行中账本损坏时同样 fail-closed 阻断恢复；
    /// 账本健康且不包含该令牌或全局撤销记录时，不误阻断未失权的其他正常令牌。
    pub fn has_pending_revocations_for(&self, token_id: &str) -> bool {
        let ledger_needs_reconcile = {
            let mut guard = self.pending_revocations.lock().unwrap();
            let sync_err = self
                .sync_pending_revocations_locked(&mut guard, true)
                .is_err();
            sync_err
                || !guard.synced_from_disk
                || guard
                    .entries
                    .values()
                    .any(|e| e.token_id.is_empty() || e.token_id == token_id)
        };
        if ledger_needs_reconcile {
            return true;
        }
        let has_stale_in_memory = {
            let st = self.state.lock().unwrap();
            st.tasks.values().any(|t| {
                t.status.is_active()
                    && t.token_id == token_id
                    && self
                        .access
                        .token_task_revocation_reason_for_task(&t.token_id, t.token_rotation_epoch)
                        .is_some()
            })
        };
        if has_stale_in_memory {
            return true;
        }
        if self.access.token_rotation_epoch(token_id) > 0 {
            match self.reload_unloaded_disk_tasks(Some(token_id)) {
                Ok(unreadable) => {
                    if !unreadable.is_empty() {
                        return true;
                    }
                    let st = self.state.lock().unwrap();
                    return st.tasks.values().any(|t| {
                        t.status.is_active()
                            && t.token_id == token_id
                            && self
                                .access
                                .token_task_revocation_reason_for_task(
                                    &t.token_id,
                                    t.token_rotation_epoch,
                                )
                                .is_some()
                    });
                }
                Err(_) => return true,
            }
        }
        false
    }

    fn merge_max_rotation_epoch(a: Option<u64>, b: Option<u64>) -> Option<u64> {
        match (a, b) {
            (Some(ea), Some(eb)) => Some(ea.max(eb)),
            _ => None,
        }
    }

    /// 每次调用均重新校验并读取磁盘 `pending-revocations.json`（不因历史 `synced_from_disk == true` 跳过），
    /// 与内存中尚未落盘的待补偿项做保守并集合并：
    /// - 磁盘不可读或 JSON 损坏时：将 `synced_from_disk` 置 `false`，原样保留磁盘文件与内存待补偿项并返回 `Err`；
    /// - 磁盘正常时：合并磁盘与内存项，若 `flush_mem_only == true` 且内存存在尚未落盘的增量或更严格项，则回写持久化。
    /// 返回 `Ok(needs_flush)` 表示合并后是否存在未落盘增量。
    fn sync_pending_revocations_locked(
        &self,
        guard: &mut PendingRevocationLedger,
        flush_mem_only: bool,
    ) -> Result<bool, String> {
        match self.store.load_pending_revocations() {
            Ok(disk_entries) => {
                let mut disk_map: HashMap<(String, String), PendingTaskRevocation> =
                    HashMap::with_capacity(disk_entries.len());
                for entry in disk_entries {
                    let key = (entry.task_id.clone(), entry.token_id.clone());
                    disk_map
                        .entry(key)
                        .and_modify(|existing| {
                            if !entry.verify_token_match {
                                existing.verify_token_match = false;
                            }
                            existing.max_rotation_epoch = Self::merge_max_rotation_epoch(
                                existing.max_rotation_epoch,
                                entry.max_rotation_epoch,
                            );
                        })
                        .or_insert(entry);
                }
                let needs_flush = guard.entries.iter().any(|(k, mem)| match disk_map.get(k) {
                    None => true,
                    Some(disk) => {
                        (!mem.verify_token_match && disk.verify_token_match)
                            || Self::merge_max_rotation_epoch(
                                mem.max_rotation_epoch,
                                disk.max_rotation_epoch,
                            ) != disk.max_rotation_epoch
                    }
                });
                for (key, entry) in disk_map {
                    match guard.entries.get_mut(&key) {
                        Some(existing) => {
                            if !entry.verify_token_match {
                                existing.verify_token_match = false;
                            }
                            existing.max_rotation_epoch = Self::merge_max_rotation_epoch(
                                existing.max_rotation_epoch,
                                entry.max_rotation_epoch,
                            );
                        }
                        None => {
                            guard.entries.insert(key, entry);
                        }
                    }
                }
                guard.synced_from_disk = true;
                guard.last_load_error = None;
                if flush_mem_only && needs_flush {
                    let merged = guard.sorted_entries();
                    self.store.save_pending_revocations(&merged)?;
                    return Ok(false);
                }
                Ok(needs_flush)
            }
            Err(err) => {
                guard.synced_from_disk = false;
                guard.last_load_error = Some(err.clone());
                Err(err)
            }
        }
    }

    fn sync_pending_revocations_from_disk(&self) -> Result<(), String> {
        let mut guard = self.pending_revocations.lock().unwrap();
        self.sync_pending_revocations_locked(&mut guard, true)
            .map(|_| ())
    }

    fn record_pending_revocations(
        &self,
        entries: Vec<PendingTaskRevocation>,
    ) -> Result<(), String> {
        if entries.is_empty() {
            return Ok(());
        }
        let mut guard = self.pending_revocations.lock().unwrap();
        let sync_res = self.sync_pending_revocations_locked(&mut guard, false);
        for entry in entries {
            let key = (entry.task_id.clone(), entry.token_id.clone());
            match guard.entries.get_mut(&key) {
                Some(existing) => {
                    // 绝不把已确认归属的精确记录（verify_token_match=false）降级为待核验记录，
                    // 也绝不收窄已有的轮换代次边界。
                    let keep_exact = !existing.verify_token_match;
                    let merged_epoch = Self::merge_max_rotation_epoch(
                        existing.max_rotation_epoch,
                        entry.max_rotation_epoch,
                    );
                    *existing = entry;
                    if keep_exact {
                        existing.verify_token_match = false;
                    }
                    existing.max_rotation_epoch = merged_epoch;
                }
                None => {
                    guard.entries.insert(key, entry);
                }
            }
        }
        if !guard.synced_from_disk {
            return Err(sync_res
                .err()
                .or_else(|| guard.last_load_error.clone())
                .unwrap_or_else(|| {
                    "pending revocations ledger could not be loaded from disk; refusing to overwrite"
                        .to_owned()
                }));
        }
        let snapshot = guard.sorted_entries();
        self.store.save_pending_revocations(&snapshot)
    }

    fn clear_pending_revocation_keys(
        &self,
        exact_keys: &[(String, String)],
        cancelled_task_ids: &[String],
    ) -> Result<(), String> {
        if exact_keys.is_empty() && cancelled_task_ids.is_empty() {
            return Ok(());
        }
        let mut guard = self.pending_revocations.lock().unwrap();
        let had_mem_only = self.sync_pending_revocations_locked(&mut guard, false)?;
        let key_set: std::collections::HashSet<&(String, String)> = exact_keys.iter().collect();
        let cancelled_set: std::collections::HashSet<&str> =
            cancelled_task_ids.iter().map(String::as_str).collect();
        let would_remove = guard
            .entries
            .keys()
            .any(|k| key_set.contains(k) || cancelled_set.contains(k.0.as_str()));
        if !would_remove && !had_mem_only {
            return Ok(());
        }
        let mut next_entries: Vec<PendingTaskRevocation> = guard
            .entries
            .iter()
            .filter(|(k, _)| !key_set.contains(k) && !cancelled_set.contains(k.0.as_str()))
            .map(|(_, v)| v.clone())
            .collect();
        next_entries.sort_by(|a, b| {
            a.task_id
                .cmp(&b.task_id)
                .then_with(|| a.token_id.cmp(&b.token_id))
        });
        self.store.save_pending_revocations(&next_entries)?;
        guard
            .entries
            .retain(|k, _| !key_set.contains(k) && !cancelled_set.contains(k.0.as_str()));
        Ok(())
    }

    /// 若 `task_id` 因启动时 `meta.json` 被独占占用而未加载进内存，主动重读磁盘单条任务：
    /// - `Ok(true)`：任务已在内存（或已成功重载进内存）；
    /// - `Ok(false)`：任务文件在磁盘上已不存在（已彻底删除，可清理账本）；
    /// - `Err(_)`：文件仍被占用或损坏，绝不可视为“无残留”。
    fn reload_missing_task_for_revocation(&self, task_id: &str) -> Result<bool, TaskError> {
        {
            let st = self.state.lock().unwrap();
            if st.tasks.contains_key(task_id) {
                return Ok(true);
            }
        }
        let loaded = self
            .store
            .load_single_task(task_id)
            .map_err(TaskError::Internal)?;
        let Some((mut record, baseline)) = loaded else {
            return Ok(false);
        };
        let max_logged_seq = self
            .store
            .read_events(task_id)
            .into_iter()
            .map(|e| e.seq)
            .max()
            .unwrap_or(0);
        if max_logged_seq > record.event_seq {
            record.event_seq = max_logged_seq;
        }
        let mut st = self.write_state();
        if !st.tasks.contains_key(task_id) {
            // A recovered historical record changes the visible set even if
            // its own sequence predates the current cursor. Keep its history.
            st.change_seq = st.change_seq.max(record.last_change_seq).saturating_add(1);
            if let Some(seq) = record.short_code.as_deref().and_then(parse_short_code_seq) {
                st.short_code_seq = st.short_code_seq.max(seq);
                st.committed_short_code_seq = st.committed_short_code_seq.max(seq);
            }
            if let Some(b) = baseline {
                st.baselines.insert(task_id.to_owned(), b.clone());
                st.committed_baselines.insert(task_id.to_owned(), b);
            }
            st.committed_tasks
                .insert(task_id.to_owned(), record.clone());
            st.tasks.insert(task_id.to_owned(), record);
            let cursor = st.change_seq;
            let _ = self.store.save_cursor(cursor);
            drop(st);
            self.notify_after_commit(cursor);
        }
        Ok(true)
    }

    /// 扫描磁盘 `tasks/` 目录，尝试把启动时因独占占用漏载且不在内存中的任务重载进内存。
    /// 返回仍无法读取的 `(task_id, error_msg)` 列表；在按单令牌对账时跳过已明确登记归属其他令牌的账本项。
    fn reload_unloaded_disk_tasks(
        &self,
        exclude_other_known_token: Option<&str>,
    ) -> Result<Vec<(String, String)>, String> {
        let disk_ids = self.store.list_disk_task_ids()?;
        let missing_ids: Vec<String> = {
            let st = self.state.lock().unwrap();
            disk_ids
                .into_iter()
                .filter(|id| !st.tasks.contains_key(id))
                .collect()
        };
        if missing_ids.is_empty() {
            return Ok(Vec::new());
        }
        let known_other_ids: std::collections::HashSet<String> = if let Some(target_token) =
            exclude_other_known_token
        {
            let guard = self.pending_revocations.lock().unwrap();
            guard
                .entries
                .values()
                .filter(|e| {
                    !e.verify_token_match && !e.token_id.is_empty() && e.token_id != target_token
                })
                .map(|e| e.task_id.clone())
                .collect()
        } else {
            std::collections::HashSet::new()
        };
        let mut unreadable = Vec::new();
        for id in missing_ids {
            if known_other_ids.contains(&id) {
                continue;
            }
            if let Err(err) = self.reload_missing_task_for_revocation(&id) {
                unreadable.push((id, err.message().to_owned()));
            }
        }
        Ok(unreadable)
    }

    fn collect_pending_revocations_for(
        &self,
        filter_token: Option<&str>,
    ) -> (
        Vec<PendingTaskRevocation>,
        Vec<(String, String)>,
        Vec<String>,
    ) {
        let pending_entries: Vec<PendingTaskRevocation> = {
            let guard = self.pending_revocations.lock().unwrap();
            let mut list: Vec<PendingTaskRevocation> = guard
                .entries
                .values()
                .filter(|e| filter_token.is_none_or(|id| e.token_id.is_empty() || e.token_id == id))
                .cloned()
                .collect();
            list.sort_by(|a, b| {
                a.task_id
                    .cmp(&b.task_id)
                    .then_with(|| a.token_id.cmp(&b.token_id))
            });
            list
        };
        let mut active_targets = Vec::new();
        let mut resolved_keys = Vec::new();
        let mut load_errors = Vec::new();
        for entry in pending_entries {
            let key = (entry.task_id.clone(), entry.token_id.clone());
            match self.reload_missing_task_for_revocation(&entry.task_id) {
                Ok(false) => resolved_keys.push(key),
                Ok(true) => {
                    let action = {
                        let st = self.state.lock().unwrap();
                        match st.tasks.get(&entry.task_id) {
                            None => None,
                            Some(t) if !t.status.is_active() => None,
                            Some(t)
                                if entry.verify_token_match
                                    && !entry.token_id.is_empty()
                                    && t.token_id != entry.token_id =>
                            {
                                None
                            }
                            Some(t)
                                if entry.max_rotation_epoch.is_some_and(|max_epoch| {
                                    t.token_rotation_epoch >= max_epoch
                                }) =>
                            {
                                None
                            }
                            Some(t) => Some(t.token_id.clone()),
                        }
                    };
                    if let Some(real_token_id) = action {
                        let mut concrete = entry;
                        concrete.token_id = real_token_id;
                        concrete.verify_token_match = false;
                        active_targets.push(concrete);
                    } else {
                        resolved_keys.push(key);
                    }
                }
                Err(err) => load_errors.push(format!("{}: {}", entry.task_id, err.message())),
            }
        }
        (active_targets, resolved_keys, load_errors)
    }

    fn combine_revocation_errors(errors: Vec<String>) -> Option<TaskError> {
        if errors.is_empty() {
            None
        } else {
            Some(TaskError::Internal(errors.join("; ")))
        }
    }

    fn reconcile_revoked_matching(&self, filter_token: Option<&str>) -> Result<usize, TaskError> {
        let mut errors = Vec::new();
        if let Err(err) = self.sync_pending_revocations_from_disk() {
            errors.push(format!("failed to load pending-revocations ledger: {err}"));
        }

        match self.reload_unloaded_disk_tasks(filter_token) {
            Ok(unreadable) => {
                for (id, err) in unreadable {
                    errors.push(format!("failed to reload unloaded task {id}: {err}"));
                }
            }
            Err(err) => errors.push(err),
        }

        let (mut targets, resolved_keys, load_errors) =
            self.collect_pending_revocations_for(filter_token);
        for err in load_errors {
            errors.push(format!("failed to reload pending revocation task {err}"));
        }
        if let Err(err) = self.clear_pending_revocation_keys(&resolved_keys, &[]) {
            errors.push(format!(
                "failed to clear resolved pending revocations: {err}"
            ));
        }

        let mut seen: std::collections::HashSet<String> =
            targets.iter().map(|t| t.task_id.clone()).collect();
        {
            let st = self.state.lock().unwrap();
            let mut extra: Vec<PendingTaskRevocation> = st
                .tasks
                .values()
                .filter(|t| {
                    t.status.is_active()
                        && filter_token.is_none_or(|id| t.token_id == id)
                        && !seen.contains(&t.task_id)
                })
                .filter_map(|t| {
                    self.access
                        .token_task_revocation_reason_for_task(&t.token_id, t.token_rotation_epoch)
                        .map(|reason| PendingTaskRevocation {
                            task_id: t.task_id.clone(),
                            token_id: t.token_id.clone(),
                            reason: reason.to_owned(),
                            event_kind: "revoked_by_token".to_owned(),
                            verify_token_match: false,
                            max_rotation_epoch: (reason == "token rotated")
                                .then(|| self.access.token_rotation_epoch(&t.token_id)),
                        })
                })
                .collect();
            extra.sort_by(|a, b| a.task_id.cmp(&b.task_id));
            for entry in extra {
                seen.insert(entry.task_id.clone());
                targets.push(entry);
            }
        }

        let cancelled = if targets.is_empty() {
            0
        } else {
            match self.revoke_target_list(targets) {
                Ok(count) => count,
                Err(err) => {
                    errors.push(err.message().to_owned());
                    0
                }
            }
        };

        if let Some(err) = Self::combine_revocation_errors(errors) {
            Err(err)
        } else {
            Ok(cancelled)
        }
    }

    fn revoke_matching(
        &self,
        token: Option<&str>,
        max_rotation_epoch: Option<u64>,
        reason: &str,
    ) -> Result<usize, TaskError> {
        let mut errors = Vec::new();
        if let Err(err) = self.sync_pending_revocations_from_disk() {
            errors.push(format!("failed to load pending-revocations ledger: {err}"));
        }

        let event_kind = if token.is_some() {
            "revoked_by_token"
        } else {
            "revoked_all"
        };

        // 先扫描磁盘上不在内存中的任务：
        // - 若已解锁则立刻重载进内存，进入下方正常撤销集合；
        // - 若仍被占用而无法判定归属，则按 (task_id, target_token_id, verify_token_match=true)
        //   记入持久化账本，确保解锁或跨重启后按真实归属精准补偿，绝不漏掉启动漏载任务。
        match self.reload_unloaded_disk_tasks(token) {
            Ok(unreadable) if !unreadable.is_empty() => {
                let mut deferred = Vec::with_capacity(unreadable.len());
                for (id, err) in unreadable {
                    errors.push(format!("failed to reload unloaded task {id}: {err}"));
                    deferred.push(PendingTaskRevocation {
                        task_id: id,
                        token_id: token.unwrap_or_default().to_owned(),
                        reason: reason.to_owned(),
                        event_kind: event_kind.to_owned(),
                        verify_token_match: true,
                        max_rotation_epoch,
                    });
                }
                if let Err(err) = self.record_pending_revocations(deferred) {
                    errors.push(format!(
                        "failed to record deferred unloaded task revocation(s): {err}"
                    ));
                }
            }
            Ok(_) => {}
            Err(err) => errors.push(err),
        }

        let (mut targets, resolved_keys, load_errors) = self.collect_pending_revocations_for(token);
        for err in load_errors {
            errors.push(format!("failed to reload pending revocation task {err}"));
        }
        if let Err(err) = self.clear_pending_revocation_keys(&resolved_keys, &[]) {
            errors.push(format!(
                "failed to clear resolved pending revocations: {err}"
            ));
        }

        let mut seen: std::collections::HashSet<String> =
            targets.iter().map(|t| t.task_id.clone()).collect();
        {
            let st = self.state.lock().unwrap();
            let mut extra: Vec<PendingTaskRevocation> = st
                .tasks
                .values()
                .filter(|t| {
                    token.is_none_or(|id| t.token_id == id)
                        && t.status.is_active()
                        && max_rotation_epoch
                            .is_none_or(|max_epoch| t.token_rotation_epoch < max_epoch)
                        && !seen.contains(&t.task_id)
                })
                .map(|t| PendingTaskRevocation {
                    task_id: t.task_id.clone(),
                    token_id: t.token_id.clone(),
                    reason: reason.to_owned(),
                    event_kind: event_kind.to_owned(),
                    verify_token_match: false,
                    max_rotation_epoch,
                })
                .collect();
            extra.sort_by(|a, b| a.task_id.cmp(&b.task_id));
            for entry in extra {
                seen.insert(entry.task_id.clone());
                targets.push(entry);
            }
        }

        let cancelled = if targets.is_empty() {
            0
        } else {
            match self.revoke_target_list(targets) {
                Ok(count) => count,
                Err(err) => {
                    errors.push(err.message().to_owned());
                    0
                }
            }
        };

        if let Some(err) = Self::combine_revocation_errors(errors) {
            Err(err)
        } else {
            Ok(cancelled)
        }
    }

    fn revoke_target_list(&self, targets: Vec<PendingTaskRevocation>) -> Result<usize, TaskError> {
        let mut deduped: HashMap<String, PendingTaskRevocation> = HashMap::new();
        for entry in targets {
            deduped.entry(entry.task_id.clone()).or_insert(entry);
        }
        let ordered: Vec<PendingTaskRevocation> = {
            let st = self.state.lock().unwrap();
            let (mut roots, mut children): (
                Vec<PendingTaskRevocation>,
                Vec<PendingTaskRevocation>,
            ) = deduped
                .into_values()
                .filter(|e| {
                    st.tasks
                        .get(&e.task_id)
                        .is_some_and(|t| t.status.is_active())
                })
                .partition(|e| {
                    st.tasks[&e.task_id]
                        .spec
                        .depends_on
                        .iter()
                        .all(|p| st.tasks.get(p).is_none_or(|t| t.status.is_terminal()))
                });
            roots.sort_by(|a, b| a.task_id.cmp(&b.task_id));
            children.sort_by(|a, b| a.task_id.cmp(&b.task_id));
            roots.extend(children);
            roots
        };
        let count = ordered.len();
        if count == 0 {
            return Ok(0);
        }
        let all_ids: Vec<String> = ordered.iter().map(|e| e.task_id.clone()).collect();

        // Fast path: cancel all affected tasks atomically in a single flush.
        let batch_err = 'batch: {
            let mut st = self.write_state();
            // The token is already disabled. Never wait for Git while revoking
            // access. Defer only reserved records via the existing retry ledger.
            if ordered.iter().any(|e| st.deleting.contains(&e.task_id)) {
                break 'batch Some(TaskError::Conflict("task is being deleted".into()));
            }
            let now = now_iso();
            let (roots, children): (Vec<_>, Vec<_>) = ordered.iter().cloned().partition(|e| {
                st.tasks.get(&e.task_id).is_some_and(|t| {
                    t.spec
                        .depends_on
                        .iter()
                        .all(|p| st.tasks.get(p).is_none_or(|dep| dep.status.is_terminal()))
                })
            });
            // Capture the causal block in the audit timeline. Revocation still
            // cancels every affected task atomically, including blocked children.
            for group in [roots, children] {
                for entry in group {
                    let Some(t) = st.tasks.get_mut(&entry.task_id) else {
                        continue;
                    };
                    if !t.status.is_active() {
                        continue;
                    }
                    t.status = AgentTaskStatus::Cancelled;
                    t.approval_expires_at_ms = None;
                    t.terminal_reason = Some(entry.reason.clone());
                    t.updated_at = now.clone();
                    self.push_event(
                        t,
                        &entry.event_kind,
                        "system:token_revoke",
                        Some(t.status),
                        Some(entry.reason),
                    );
                }
                self.reconcile_dependents_locked(&mut st);
            }
            self.finish(st).err()
        };

        let Some(first_err) = batch_err else {
            self.clear_pending_revocation_keys(&[], &all_ids)
                .map_err(|e| {
                    TaskError::Internal(format!(
                        "cancelled {count} task(s), but failed to clear pending-revocations ledger: {e}"
                    ))
                })?;
            return Ok(count);
        };

        // Degraded path: flush rolled back the whole batch because one or more task
        // files could not be replaced. Persist each target task strictly in isolation
        // (without pulling sibling/descendant targets into the same transaction via
        // dependency propagation) so a locked child/grandchild never rolls back a
        // writable ancestor, then record failed targets in pending-revocations.json.
        let target_set: std::collections::HashSet<String> = all_ids.iter().cloned().collect();
        let mut succeeded_ids = Vec::new();
        let mut failed_entries = Vec::new();
        let mut last_err = first_err;
        for entry in ordered {
            let mut st = self.write_state();
            if st.deleting.contains(&entry.task_id) {
                failed_entries.push(entry);
                last_err = TaskError::Conflict("task is being deleted".into());
                continue;
            }
            let Some(t) = st.tasks.get_mut(&entry.task_id) else {
                continue;
            };
            if !t.status.is_active() {
                succeeded_ids.push(entry.task_id);
                continue;
            }
            let now = now_iso();
            t.status = AgentTaskStatus::Cancelled;
            t.approval_expires_at_ms = None;
            t.terminal_reason = Some(entry.reason.clone());
            t.updated_at = now;
            self.push_event(
                t,
                &entry.event_kind,
                "system:token_revoke",
                Some(t.status),
                Some(entry.reason.clone()),
            );
            match self.finish_without_reconcile(st) {
                Ok(()) => succeeded_ids.push(entry.task_id),
                Err(err) => {
                    failed_entries.push(entry);
                    last_err = err;
                }
            }
        }

        // Reconcile any external dependents outside this target batch without risking
        // rollback of already-persisted cancellations above.
        if !succeeded_ids.is_empty() {
            let mut st = self.write_state();
            let has_external_dependent = st.tasks.values().any(|t| {
                !target_set.contains(&t.task_id)
                    && t.status.is_active()
                    && t.spec
                        .depends_on
                        .iter()
                        .any(|dep| succeeded_ids.iter().any(|s| s == dep))
            });
            if has_external_dependent {
                self.reconcile_dependents_locked(&mut st);
                let _ = self.finish(st);
            }
        }

        let clear_err = self
            .clear_pending_revocation_keys(&[], &succeeded_ids)
            .err();
        if failed_entries.is_empty() {
            if let Some(err) = clear_err {
                return Err(TaskError::Internal(format!(
                    "cancelled {count} task(s), but failed to clear pending-revocations ledger: {err}"
                )));
            }
            Ok(count)
        } else {
            let failed_ids: Vec<String> =
                failed_entries.iter().map(|e| e.task_id.clone()).collect();
            let ledger_err = self.record_pending_revocations(failed_entries).err();
            let mut notes = Vec::new();
            if let Some(e) = clear_err {
                notes.push(format!("failed to clear resolved ledger entries: {e}"));
            }
            if let Some(e) = ledger_err {
                notes.push(format!("failed to persist pending-revocations ledger: {e}"));
            }
            let suffix = if notes.is_empty() {
                String::new()
            } else {
                format!("; {}", notes.join("; "))
            };
            Err(TaskError::Internal(format!(
                "failed to persist cancellation for {} active task(s) ({}): {last_err}{suffix}",
                failed_ids.len(),
                failed_ids.join(", ")
            )))
        }
    }

    // ---------- Local MCP Worker Operations ----------

    /// 列出对本地 MCP 可见的任务（严格排除未审批的 `AwaitingApproval`、已归档及已归档空间内的任务）。
    pub fn list_tasks_for_mcp(
        &self,
        space_id: Option<&str>,
        status_filter: Option<AgentTaskStatus>,
    ) -> Vec<McpTaskSummary> {
        self.list_tasks_for_worker(space_id, status_filter, None)
    }

    pub(crate) fn list_tasks_for_worker(
        &self,
        space_id: Option<&str>,
        status_filter: Option<AgentTaskStatus>,
        worker_kind: Option<&str>,
    ) -> Vec<McpTaskSummary> {
        let worker_target = worker_kind.and_then(infer_mcp_client_target_worker);
        let st = self.current_state();
        let mut list: Vec<McpTaskSummary> = st
            .tasks
            .values()
            .filter(|t| st.mcp_visible(t))
            .filter(|t| {
                worker_kind.is_none()
                    || t.effective_target_worker()
                        .is_none_or(|expected| Some(expected) == worker_target)
            })
            .filter(|t| space_id.is_none_or(|s| t.space_id == s))
            .filter(|t| match status_filter {
                Some(s) => t.status == s,
                None => t.status.is_active(),
            })
            .map(|t| {
                let goal = if t.spec.goal.chars().count() > 240 {
                    let prefix: String = t.spec.goal.chars().take(240).collect();
                    format!("{prefix}…")
                } else {
                    t.spec.goal.clone()
                };
                McpTaskSummary {
                    target_worker: t.spec.target_worker,
                    effective_target_worker: t.effective_target_worker(),
                    routing_generation: t.routing_generation,
                    task_id: t.task_id.clone(),
                    short_code: t.short_code.clone(),
                    space_id: t.space_id.clone(),
                    title: t.spec.title.clone(),
                    goal,
                    root: t.spec.root.clone(),
                    cwd: t.spec.cwd.clone(),
                    status: t.status,
                    workspace_mode: t.workspace_mode,
                    require_plan_review: t.spec.require_plan_review
                        || effective_policy_for_space(&st, &t.space_id).force_plan_review,
                    revision: t.revision,
                    max_revisions: t.spec.max_revisions,
                    handoff_count: t.handoff_count,
                    claimed_by: t.worker.as_ref().map(|w| {
                        w.worker_name
                            .clone()
                            .unwrap_or_else(|| w.worker_kind.clone())
                    }),
                    created_at: t.created_at.clone(),
                    updated_at: t.updated_at.clone(),
                }
            })
            .collect();
        list.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        list
    }

    /// 托管 CLI 拉起前幂等预创建隔离 Worktree（若任务处于 `Queued` 且为 `ManagedWorktree`），
    /// 确保 Claude Code / Codex / Antigravity 从启动第一刻就工作在隔离副本目录中而非主仓库，
    /// 避免工具将自动编辑或沙箱写边界绑定到主仓库导致隔离失效。
    pub fn prepare_managed_worktree_for_cli(
        &self,
        task_id: &str,
    ) -> Result<PreparedCliWorkspace, TaskError> {
        self.prepare_cli_workspace(task_id, None)
    }

    pub(crate) fn prepare_cli_workspace(
        &self,
        task_id: &str,
        auto_seq: Option<u64>,
    ) -> Result<PreparedCliWorkspace, TaskError> {
        // Phase 1: Inspect under lock; fast-path if non-worktree or already prepared.
        let (source_cwd, dep_count, upstreams) = {
            let mut st = self.current_state();
            if st.deleting.contains(task_id) {
                return Err(TaskError::Conflict("task is being deleted".into()));
            }
            if st.preparing.contains(task_id) {
                return Err(TaskError::Conflict(
                    "workspace is still being prepared; retry".into(),
                ));
            }
            let archived_spaces: std::collections::HashSet<String> = st
                .spaces
                .iter()
                .filter(|s| s.archived)
                .map(|s| s.space_id.clone())
                .collect();
            let record = st.tasks.get(task_id).ok_or(TaskError::NotFound)?;
            if auto_seq.is_some_and(|seq| {
                seq != record.last_change_seq || !st.allows_auto_dispatch(record)
            }) {
                return Err(TaskError::Conflict(
                    "auto-dispatch candidate changed".into(),
                ));
            }
            if record.archived || archived_spaces.contains(&record.space_id) {
                return Err(TaskError::Conflict(
                    "archived task cannot be prepared".to_owned(),
                ));
            }
            if record.direction == TaskDirection::AgentToMuse
                || record.status != AgentTaskStatus::Queued
            {
                return Err(TaskError::Conflict(format!(
                    "task is not waiting to be claimed (status {:?})",
                    record.status
                )));
            }
            if record.workspace_mode != WorkspaceMode::ManagedWorktree {
                let effective_cwd = if !record.effective_cwd.as_os_str().is_empty() {
                    record.effective_cwd.clone()
                } else {
                    record.source_cwd.clone()
                };
                return Ok(PreparedCliWorkspace {
                    effective_cwd,
                    last_change_seq: record.last_change_seq,
                    workspace_mode: record.workspace_mode,
                });
            }
            if let Some(wt) = record.managed_worktree.as_ref().filter(|wt| !wt.cleaned) {
                if wt.worktree_dir != self.store.worktree_path_for(task_id)
                    || !wt.effective_cwd.starts_with(&wt.worktree_dir)
                    || super::super::access::reject_reparse_ancestors(&wt.effective_cwd).is_err()
                    || !wt.worktree_dir.is_dir()
                    || !wt.effective_cwd.is_dir()
                {
                    return Err(TaskError::Conflict(
                        "preserved worktree is unavailable".into(),
                    ));
                }
                return Ok(PreparedCliWorkspace {
                    effective_cwd: wt.effective_cwd.clone(),
                    last_change_seq: record.last_change_seq,
                    workspace_mode: WorkspaceMode::ManagedWorktree,
                });
            }
            let deps = record.spec.depends_on.clone();
            let owner = record.token_id.clone();
            let source_cwd = record.source_cwd.clone();
            let upstreams: Vec<_> = deps
                .iter()
                .filter_map(|id| st.tasks.get(id))
                .filter(|t| {
                    t.token_id == owner
                        && t.status.visible_to_mcp()
                        && (t.status != AgentTaskStatus::Cancelled || t.approved_by.is_some())
                })
                .cloned()
                .collect();
            st.preparing.insert(task_id.to_owned());
            (source_cwd, deps.len(), upstreams)
        };

        #[cfg(test)]
        if let Some(hook) = self.before_cli_prepare.get() {
            hook();
        }
        // Phase 2: Create managed worktree & capture both worktree and primary-repo baselines outside lock.
        let _ = self.store.ensure_handoff_dir(task_id);
        let WorktreeSetup {
            mode: final_mode,
            effective_cwd,
            managed_worktree: managed_wt,
            baseline,
            inheritance,
            fallback: _fallback,
        } = match self.create_managed_worktree_for_task(task_id, &source_cwd, dep_count, &upstreams)
        {
            Ok(prepared) => prepared,
            Err(reason) => {
                self.current_state().preparing.remove(task_id);
                return Err(TaskError::Conflict(format!(
                    "failed to prepare isolated git worktree: {reason}"
                )));
            }
        };

        // Phase 3: Commit prepared workspace while task remains Queued.
        let mut st = self.current_state();
        st.preparing.remove(task_id);
        let Some(record) = st.tasks.get_mut(task_id) else {
            drop(st);
            if let Some(ref wt) = managed_wt {
                let _ = git_ops::discard_managed_worktree(wt);
            }
            return Err(TaskError::NotFound);
        };
        if record.status != AgentTaskStatus::Queued
            || record.archived
            || record
                .managed_worktree
                .as_ref()
                .is_some_and(|wt| !wt.cleaned)
        {
            drop(st);
            if let Some(ref wt) = managed_wt {
                let _ = git_ops::discard_managed_worktree(wt);
            }
            return Err(TaskError::Conflict(
                "task changed while preparing workspace".to_owned(),
            ));
        }

        record.workspace_mode = final_mode;
        record.effective_cwd = effective_cwd.clone();
        record.managed_worktree = managed_wt.clone();
        record.inherited_from_task_id = inheritance;
        record.updated_at = now_iso();
        self.push_event(
            record,
            "worktree_prepared",
            "system",
            None,
            Some(format!("workspace_mode={final_mode:?}")),
        );
        st.baselines.insert(task_id.to_owned(), baseline);
        self.bump_locked(&mut st);
        let last_change_seq = st.tasks[task_id].last_change_seq;
        if let Err(err) = self.flush(st) {
            if let Some(ref wt) = managed_wt {
                let _ = git_ops::discard_managed_worktree(wt);
            }
            return Err(err);
        }
        Ok(PreparedCliWorkspace {
            effective_cwd,
            last_change_seq,
            workspace_mode: final_mode,
        })
    }

    fn create_managed_worktree_for_task(
        &self,
        task_id: &str,
        source_cwd: &Path,
        dep_count: usize,
        upstreams: &[TaskRecord],
    ) -> Result<WorktreeSetup, String> {
        let mut inheritance = None;
        let mut fallback = None;
        let wt_dir = self.store.worktree_path_for(task_id);
        let branch = format!("muselink/{task_id}");
        let inherited = match (dep_count, upstreams) {
            (0, _) => None,
            (1, [parent]) if parent.status == AgentTaskStatus::Completed => {
                let head_evidence = parent
                    .latest_result
                    .as_ref()
                    .and_then(|r| r.git_evidence.head_commit.as_deref());
                let head = parent
                    .managed_worktree
                    .as_ref()
                    .ok_or("no upstream managed worktree")
                    .and_then(|wt| git_ops::verified_upstream_head(source_cwd, wt, head_evidence));
                match head.and_then(|hash| {
                    git_ops::create_managed_worktree_from_ref(
                        source_cwd,
                        &wt_dir,
                        &branch,
                        Some(&hash),
                    )
                    .map_err(|_| "upstream commit unavailable")
                }) {
                    Ok(wt) => {
                        inheritance = Some(parent.task_id.clone());
                        Some(wt)
                    }
                    Err(reason) => {
                        fallback = Some(reason);
                        None
                    }
                }
            }
            (1, _) => {
                fallback = Some("no completed upstream managed worktree");
                None
            }
            _ => {
                fallback = Some("multiple upstream dependencies");
                None
            }
        };
        match inherited
            .map(Ok)
            .unwrap_or_else(|| git_ops::create_managed_worktree(source_cwd, &wt_dir, &branch))
        {
            Ok(wt_state) => {
                let mut base = git_ops::capture_baseline(&wt_state.effective_cwd);
                git_ops::attach_managed_source_baseline(&mut base, source_cwd);
                let eff = wt_state.effective_cwd.clone();
                Ok(WorktreeSetup {
                    mode: WorkspaceMode::ManagedWorktree,
                    effective_cwd: eff,
                    managed_worktree: Some(wt_state),
                    baseline: base,
                    inheritance,
                    fallback,
                })
            }
            Err(
                git_ops::WorktreeCreateError::NotGitRepo
                | git_ops::WorktreeCreateError::NoHeadCommit,
            ) => {
                // Non-git repository or unborn empty repo: gracefully fall back to inplace.
                let base = git_ops::capture_baseline(source_cwd);
                Ok(WorktreeSetup {
                    mode: WorkspaceMode::Inplace,
                    effective_cwd: source_cwd.to_path_buf(),
                    managed_worktree: None,
                    baseline: base,
                    inheritance: None,
                    fallback,
                })
            }
            Err(git_ops::WorktreeCreateError::Failed(reason)) => Err(reason),
        }
    }

    // The local execution ledger does not create task events or expose local settings.
    fn upsert_cli_execution(next: &mut TaskRecord, mut run: crate::core::cli_model::Execution) {
        const MAX_CLI_EXECUTIONS: usize = 32;
        if let Some(prev) = next
            .cli_executions
            .iter_mut()
            .find(|r| r.run_id == run.run_id)
        {
            run.claimed = prev.claimed;
            run.delivered |= prev.delivered;
            run.worker_id = prev.worker_id.clone();
            run.handoff = prev.handoff;
            for existing in &prev.reported {
                if !run.reported.iter().any(|m| m == existing) && run.reported.len() < 16 {
                    run.reported.push(existing.clone());
                }
            }
            if run.reported_effort.is_none() {
                run.reported_effort = prev.reported_effort.clone();
            }
            *prev = run;
        } else {
            run.handoff = next.handoff_count;
            next.cli_executions.push(run);
            if next.cli_executions.len() > MAX_CLI_EXECUTIONS {
                let excess = next.cli_executions.len() - MAX_CLI_EXECUTIONS;
                next.cli_executions.drain(..excess);
            }
        }
    }

    // Atomically persists execution record, optional handoff generation consumption, and managed
    // CLI launch markers in a single metadata write so any failure leaves zero partial state.
    pub(crate) fn record_managed_cli_launch(
        &self,
        id: &str,
        run: crate::core::cli_model::Execution,
        auto_generation: Option<u64>,
        tool_key: &str,
        run_seq: u64,
    ) -> Result<(), String> {
        let st = self.write_state();
        let Some(task) = st.tasks.get(id) else {
            return Err(format!("task_id={id} auto_task_missing"));
        };
        let run_id = run.run_id.clone();
        if !task.status.is_active() || st.is_effectively_archived(task) {
            return Err(format!("task_id={id} run_id={run_id} task_not_active"));
        }
        let mut next = task.clone();
        if let Some(generation) = auto_generation {
            if task.status != AgentTaskStatus::Queued
                || task.routing_generation != generation
                || !st.allows_auto_dispatch(task)
            {
                return Err(format!("task_id={id} run_id={run_id} auto_route_changed"));
            }
            if task.previous_attempt.is_some() {
                next.last_requeued_routing_gen = Some(generation);
            }
        }
        Self::upsert_cli_execution(&mut next, run);
        next.managed_cli_session = true;
        next.managed_cli_tool = Some(tool_key.to_owned());
        next.managed_cli_run_seq = run_seq;
        next.managed_cli_awaiting_claim = task.status == AgentTaskStatus::Queued;
        let io_guard = self.begin_metadata_io(st);
        #[cfg(test)]
        if let Some(hook) = self.before_execution_save.get() {
            hook();
        }
        let saved = self.store.save_task_meta(&next);
        let mut st = io_guard.finish();
        saved.map_err(|_| format!("task_id={id} run_id={run_id} task_metadata_save_failed"))?;
        st.committed_tasks.insert(id.to_owned(), next.clone());
        st.tasks.insert(id.to_owned(), next);
        Ok(())
    }

    // The initial save must succeed before spawn, including any handoff pickup.
    pub(crate) fn record_execution(
        &self,
        id: &str,
        run: crate::core::cli_model::Execution,
        auto_generation: Option<u64>,
    ) -> Result<(), String> {
        let st = self.write_state();
        let Some(task) = st.tasks.get(id) else {
            if auto_generation.is_some() {
                return Err(format!("task_id={id} auto_task_missing"));
            }
            return Ok(());
        };
        let run_id = run.run_id.clone();
        let mut next = task.clone();
        // Save the handoff pickup and execution in the same metadata write before spawn.
        // A failed write must leave the generation eligible for retry.
        if let Some(generation) = auto_generation {
            if task.status != AgentTaskStatus::Queued
                || task.routing_generation != generation
                || !st.allows_auto_dispatch(task)
            {
                return Err(format!("task_id={id} run_id={run_id} auto_route_changed"));
            }
            if task.previous_attempt.is_some() {
                next.last_requeued_routing_gen = Some(generation);
            }
        }
        Self::upsert_cli_execution(&mut next, run);
        // Reserve the writer before unlocking. Readers see the last commit,
        // and no event/approval writer can race a whole-record replacement.
        let io_guard = self.begin_metadata_io(st);
        #[cfg(test)]
        if let Some(hook) = self.before_execution_save.get() {
            hook();
        }
        let saved = self.store.save_task_meta(&next);
        let mut st = io_guard.finish();
        saved.map_err(|_| format!("task_id={id} run_id={run_id} task_metadata_save_failed"))?;
        st.committed_tasks.insert(id.to_owned(), next.clone());
        st.tasks.insert(id.to_owned(), next);
        Ok(())
    }

    pub(crate) fn mcp_reported_model(&self, id: &str) -> Option<String> {
        self.state
            .lock()
            .unwrap()
            .tasks
            .get(id)
            .and_then(|t| t.mcp_reported_model.clone())
    }

    pub(crate) fn recent_models(
        &self,
    ) -> std::collections::BTreeMap<crate::core::cli_runner::LocalCliTool, Vec<String>> {
        let mut recent = std::collections::BTreeMap::<_, Vec<String>>::new();
        let st = self.state.lock().unwrap();
        let mut runs = st
            .tasks
            .values()
            .filter(|task| !task.archived)
            .flat_map(|t| t.cli_executions.iter())
            .filter(|r| r.claimed)
            .collect::<Vec<_>>();
        runs.sort_unstable_by(|a, b| b.started_at.cmp(&a.started_at));
        for run in runs {
            let names = recent.entry(run.tool).or_default();
            for name in run.requested.iter().chain(run.reported.iter()) {
                if names.len() < 8 && !names.contains(name) {
                    names.push(name.clone());
                }
            }
        }
        recent
    }

    pub(crate) fn executions(&self, id: &str) -> Vec<crate::core::cli_model::Execution> {
        self.state
            .lock()
            .unwrap()
            .tasks
            .get(id)
            .map(|t| t.cli_executions.clone())
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub fn claim_task(
        &self,
        task_id: &str,
        worker: WorkerIdentity,
        external_worktree_path: Option<&str>,
    ) -> Result<McpClaimPayload, TaskError> {
        self.claim_with_run(task_id, worker, external_worktree_path, None)
    }

    /// CAS 原子认领任务：防止多客户端/Orca 多 Bot 抢单；按需创建隔离 Worktree 并拍摄 Git 基线。
    pub fn claim_with_run(
        &self,
        task_id: &str,
        mut worker: WorkerIdentity,
        external_worktree_path: Option<&str>,
        cli_run_id: Option<&str>,
    ) -> Result<McpClaimPayload, TaskError> {
        let worker_target = infer_mcp_client_target_worker(&worker.worker_kind);
        let raw_worker_target = worker_target.or_else(|| {
            worker
                .worker_name
                .as_deref()
                .and_then(infer_mcp_client_target_worker)
        });
        let worker_tool = worker_target.and_then(TargetWorker::as_managed_cli);
        worker.validate().map_err(TaskError::Invalid)?;

        // Phase 1: CAS check under lock to avoid holding mutex during git worktree creation.
        let (
            source_cwd,
            prev_effective_cwd,
            requested_mode,
            dep_count,
            upstreams,
            existing_wt,
            original_baseline,
            prev_head_commit,
            context_refs,
            recorded_context_ref_hashes,
        ) = {
            let mut st = self.current_state();
            if st.deleting.contains(task_id) {
                return Err(TaskError::Conflict("task is being deleted".into()));
            }
            if st.preparing.contains(task_id) {
                return Err(TaskError::Conflict(
                    "workspace is still being prepared; retry".into(),
                ));
            }
            let archived_spaces: std::collections::HashSet<String> = st
                .spaces
                .iter()
                .filter(|s| s.archived)
                .map(|s| s.space_id.clone())
                .collect();
            let record = st.tasks.get_mut(task_id).ok_or(TaskError::NotFound)?;
            if record.archived || archived_spaces.contains(&record.space_id) {
                return Err(TaskError::Conflict(
                    "archived task cannot be claimed".to_owned(),
                ));
            }
            if record.status == AgentTaskStatus::WaitingDependencies {
                return Err(TaskError::Conflict(
                    "task is waiting for upstream dependencies".into(),
                ));
            }
            if record.status == AgentTaskStatus::BlockedByDependency {
                return Err(TaskError::Conflict(
                    "task is blocked by failed upstream dependency".into(),
                ));
            }
            if record.direction == TaskDirection::AgentToMuse
                || record.status != AgentTaskStatus::Queued
            {
                return Err(TaskError::Conflict(format!(
                    "task cannot be claimed in status {:?}",
                    record.status
                )));
            }
            if let Some(expected) = record.effective_target_worker()
                && worker_target != Some(expected)
            {
                return Err(TaskError::Conflict(format!(
                    "task is targeted to '{}'; current worker_kind '{}' is not eligible",
                    expected.id(),
                    worker.worker_kind
                )));
            }
            if let Some(id) = cli_run_id {
                if record
                    .effective_target_worker()
                    .is_some_and(|w| w.as_managed_cli().is_none())
                    || worker_target.is_some_and(|w| w.as_managed_cli().is_none())
                {
                    return Err(TaskError::Conflict(
                        "cli_run_id does not match the current assignment".into(),
                    ));
                }
                let expected_tool = record
                    .effective_target_worker()
                    .and_then(TargetWorker::as_managed_cli);
                let matches_active_run = record.cli_executions.last().is_some_and(|run| {
                    run.run_id == id
                        && expected_tool
                            .or(worker_tool)
                            .is_none_or(|tool| run.tool == tool)
                        && run.handoff == record.handoff_count
                        && run.finished_at.is_none()
                });
                if !matches_active_run {
                    return Err(TaskError::Conflict(
                        "cli_run_id does not match the current assignment".into(),
                    ));
                }
            }
            let deps = record.spec.depends_on.clone();
            let owner = record.token_id.clone();
            let upstreams: Vec<_> = deps
                .iter()
                .filter_map(|id| st.tasks.get(id))
                .filter(|t| {
                    t.token_id == owner
                        && t.status.visible_to_mcp()
                        && (t.status != AgentTaskStatus::Cancelled || t.approved_by.is_some())
                })
                .cloned()
                .collect();
            let record = st.tasks.get_mut(task_id).unwrap();
            record.status = AgentTaskStatus::Claimed;
            record.worker = Some(worker.clone());
            record.claimed_worker_target = raw_worker_target;
            record.to = Some(TaskEndpoint::agent(Some(&worker)));
            let expected_tool_p1 = record
                .effective_target_worker()
                .and_then(TargetWorker::as_managed_cli);
            if let Some(run) = record.cli_executions.last_mut()
                && expected_tool_p1
                    .or(worker_tool)
                    .is_none_or(|tool| run.tool == tool)
                && Some(run.run_id.as_str()) == cli_run_id
                && run.finished_at.is_none()
                && run.handoff == record.handoff_count
            {
                run.claimed = true;
                run.worker_id = Some(worker.worker_id.clone());
            }
            record.updated_at = now_iso();
            self.push_event(
                record,
                "claim_started",
                &format!("worker:{}", worker.worker_id),
                Some(AgentTaskStatus::Claimed),
                None,
            );
            let prev_head_commit = record
                .previous_attempt
                .as_ref()
                .and_then(|p| p.head_commit.clone());
            let context_refs = record.spec.context_refs.clone();
            let recorded_context_ref_hashes = record.context_ref_hashes.clone();
            let snapshot = (
                record.source_cwd.clone(),
                record.effective_cwd.clone(),
                record.workspace_mode,
                deps.len(),
                upstreams,
                record
                    .managed_worktree
                    .as_ref()
                    .filter(|wt| !wt.cleaned)
                    .cloned(),
                st.baselines.get(task_id).cloned(),
                prev_head_commit,
                context_refs,
                recorded_context_ref_hashes,
            );
            st.preparing.insert(task_id.to_owned());
            if let Err(error) = self.finish(st) {
                self.rollback_claim(task_id);
                return Err(error);
            }
            snapshot
        };

        #[cfg(test)]
        if let Some(hook) = self.after_claim_phase1_hook.lock().unwrap().clone() {
            hook();
        }

        // Phase 2: Prepare workspace (worktree or inplace), handoff dir & capture baseline outside lock.
        let handoff_dir = self
            .store
            .ensure_handoff_dir(task_id)
            .unwrap_or_else(|_| self.store.handoff_dir(task_id));
        let mut upstream_summary_budget = CLAIM_UPSTREAM_TOTAL_SUMMARY_MAX_BYTES;
        let upstream_contexts: Vec<_> = upstreams
            .iter()
            .map(|t| {
                let result = t.latest_result.as_ref();
                let (summary, summary_truncated) = match result {
                    Some(r) => {
                        let cap = CLAIM_UPSTREAM_SUMMARY_MAX_BYTES.min(upstream_summary_budget);
                        let (clipped, cut) = truncate_utf8_bytes(&r.summary, cap);
                        upstream_summary_budget =
                            upstream_summary_budget.saturating_sub(clipped.len());
                        (Some(clipped), cut || r.summary_truncated)
                    }
                    None => (None, false),
                };
                UpstreamTaskContext {
                    task_id: t.task_id.clone(),
                    title: t.spec.title.clone(),
                    status: t.status,
                    summary,
                    summary_truncated,
                    handoff_dir: self
                        .store
                        .handoff_dir(&t.task_id)
                        .to_string_lossy()
                        .into_owned(),
                    handoff_files: result.map(|r| r.handoff_files.clone()).unwrap_or_default(),
                    worktree_branch: t.managed_worktree.as_ref().map(|w| w.branch.clone()),
                    head_commit: result.and_then(|r| r.git_evidence.head_commit.clone()),
                    diff_stat: result
                        .map(|r| truncate_utf8_bytes(&r.git_evidence.diff_stat, 1024).0)
                        .unwrap_or_default(),
                }
            })
            .collect();
        let mut inheritance = None;
        let mut fallback = None;
        let reused = existing_wt.is_some() && requested_mode == WorkspaceMode::ManagedWorktree;
        let (final_mode, effective_cwd, managed_wt, baseline) = match requested_mode {
            WorkspaceMode::ManagedWorktree if existing_wt.is_some() => {
                let wt = existing_wt.unwrap();
                if wt.worktree_dir != self.store.worktree_path_for(task_id)
                    || !wt.effective_cwd.starts_with(&wt.worktree_dir)
                    || super::super::access::reject_reparse_ancestors(&wt.effective_cwd).is_err()
                    || !wt.worktree_dir.is_dir()
                    || !wt.effective_cwd.is_dir()
                {
                    self.rollback_claim(task_id);
                    return Err(TaskError::Conflict(
                        "preserved worktree is unavailable".into(),
                    ));
                }
                let baseline = match original_baseline {
                    Some(existing) => existing,
                    None => {
                        let mut captured = git_ops::capture_baseline(&wt.effective_cwd);
                        git_ops::attach_managed_source_baseline(&mut captured, &source_cwd);
                        // Preserved worktree whose original baseline record was lost/corrupted cannot certify clean auto-accept.
                        captured.baseline_complete = Some(false);
                        captured
                    }
                };
                (
                    WorkspaceMode::ManagedWorktree,
                    wt.effective_cwd.clone(),
                    Some(wt),
                    baseline,
                )
            }
            WorkspaceMode::ManagedWorktree => {
                let WorktreeSetup {
                    mode,
                    effective_cwd: eff,
                    managed_worktree: wt_opt,
                    baseline: base,
                    inheritance: inh,
                    fallback: fb,
                } = match self.create_managed_worktree_for_task(
                    task_id,
                    &source_cwd,
                    dep_count,
                    &upstreams,
                ) {
                    Ok(prepared) => prepared,
                    Err(reason) => {
                        self.rollback_claim(task_id);
                        return Err(TaskError::Conflict(format!(
                            "failed to prepare isolated git worktree: {reason}"
                        )));
                    }
                };
                inheritance = inh;
                fallback = fb;
                (mode, eff, wt_opt, base)
            }
            WorkspaceMode::ExternalWorktree => {
                let eff = if let Some(ext_path) =
                    external_worktree_path.filter(|p| !p.trim().is_empty())
                {
                    let candidate = PathBuf::from(ext_path.trim());
                    if !candidate.is_dir() {
                        self.rollback_claim(task_id);
                        return Err(TaskError::Invalid(
                            "external_worktree_path does not exist or is not a directory"
                                .to_owned(),
                        ));
                    }
                    candidate
                } else {
                    source_cwd.clone()
                };
                // 同一目录接力时保留任务初始基线；若同仓库发生历史改写，则刷新基线提交但仍保留初始 preexisting_dirty_files。
                let base = git_ops::resolve_handoff_baseline(
                    &eff,
                    original_baseline
                        .as_ref()
                        .filter(|_| prev_effective_cwd == eff),
                );
                (WorkspaceMode::ExternalWorktree, eff, None, base)
            }
            WorkspaceMode::Inplace => {
                // 原地模式接力保留任务初始基线；即使仓库历史被改写，也不把前任 Agent 未提交改动误归为已有脏文件。
                let base = git_ops::resolve_handoff_baseline(
                    &source_cwd,
                    original_baseline
                        .as_ref()
                        .filter(|_| prev_effective_cwd == source_cwd),
                );
                (WorkspaceMode::Inplace, source_cwd.clone(), None, base)
            }
        };

        // Check HEAD drift and context_refs SHA-256 staleness outside the state mutex.
        let current_head = git_ops::current_head_commit(&effective_cwd);
        let mut drift_notices = Vec::new();
        if let (Some(cur), Some(prev_head)) = (current_head.as_deref(), prev_head_commit.as_deref())
            && !git_ops::head_hash_matches(cur, prev_head)
        {
            drift_notices.push(format!(
                "Workspace HEAD drifted since previous attempt (previous={prev_head}, current={cur}); verify existing changes before editing."
            ));
        }
        for (up_record, up_ctx) in upstreams.iter().zip(upstream_contexts.iter()) {
            let (Some(cur), Some(up_head)) =
                (current_head.as_deref(), up_ctx.head_commit.as_deref())
            else {
                continue;
            };
            let up_dir = up_record
                .managed_worktree
                .as_ref()
                .map(|wt| {
                    if !wt.cleaned && wt.worktree_dir.is_dir() {
                        wt.worktree_dir.as_path()
                    } else {
                        wt.repo_root.as_path()
                    }
                })
                .unwrap_or_else(|| {
                    if !up_record.effective_cwd.as_os_str().is_empty() {
                        up_record.effective_cwd.as_path()
                    } else {
                        up_record.source_cwd.as_path()
                    }
                });
            let inherited_match = inheritance.as_deref() == Some(up_ctx.task_id.as_str());
            if (inherited_match || git_ops::same_git_repo(&effective_cwd, up_dir))
                && !git_ops::head_hash_matches(cur, up_head)
            {
                drift_notices.push(format!(
                    "Workspace HEAD ({cur}) differs from upstream {} head_commit ({up_head}); verify upstream state before editing.",
                    up_ctx.task_id
                ));
            }
        }
        let (stale_context_refs, newly_recorded_ref_hashes) = self.verify_context_refs_in_cwd(
            &effective_cwd,
            &context_refs,
            &recorded_context_ref_hashes,
        );
        let existing_handoff_files = self.store.scan_handoff_files(task_id);
        // Phase 3: Commit claim state & baseline under lock.
        let mut st = self.current_state();
        st.preparing.remove(task_id);
        let task = st.tasks.get(task_id).ok_or(TaskError::NotFound)?;
        let require_plan = task.spec.require_plan_review
            || effective_policy_for_space(&st, &task.space_id).force_plan_review;
        let record = st.tasks.get_mut(task_id).ok_or(TaskError::NotFound)?;
        if record.status != AgentTaskStatus::Claimed {
            // A controller may requeue while Git is creating the first checkout.
            // Finish attaching that workspace without reviving the old claim.
            if !reused && record.status == AgentTaskStatus::Queued && managed_wt.is_some() {
                record.effective_cwd = effective_cwd;
                record.managed_worktree = managed_wt;
                record.inherited_from_task_id = inheritance;
                if let Some(prev) = record.previous_attempt.as_mut() {
                    prev.worktree_preserved = true;
                }
                record.updated_at = now_iso();
                self.push_event(record, "worktree_preserved", "system", None, None);
                st.baselines.insert(task_id.into(), baseline);
                self.finish(st)?;
            } else {
                drop(st);
                if !reused && let Some(ref wt) = managed_wt {
                    let _ = git_ops::discard_managed_worktree(wt);
                }
            }
            return Err(TaskError::Conflict(
                "task changed while claiming".to_owned(),
            ));
        }

        let plan_already_approved = record
            .plan
            .as_ref()
            .is_some_and(|p| p.approved == Some(true));
        let next_status = if require_plan && !plan_already_approved {
            AgentTaskStatus::Planning
        } else {
            AgentTaskStatus::Running
        };
        record.status = next_status;
        let expected_tool = record
            .effective_target_worker()
            .and_then(TargetWorker::as_managed_cli);
        if let Some(run) = record.cli_executions.last_mut()
            && expected_tool
                .or(worker_tool)
                .is_none_or(|tool| run.tool == tool)
            && Some(run.run_id.as_str()) == cli_run_id
            && run.finished_at.is_none()
            && run.handoff == record.handoff_count
        {
            run.claimed = true;
            run.worker_id = Some(worker.worker_id.clone());
        }
        record.workspace_mode = final_mode;
        record.effective_cwd = effective_cwd.clone();
        record.managed_worktree = managed_wt;
        if !reused {
            record.inherited_from_task_id = inheritance.clone();
        }
        for (rel, digest) in newly_recorded_ref_hashes {
            record.context_ref_hashes.insert(rel, digest);
        }
        record.auto_continue_pending = false;
        if record.managed_cli_awaiting_claim
            && worker_compatible_with_managed_tool(&worker, record.managed_cli_tool.as_deref())
        {
            record.managed_cli_awaiting_claim = false;
        } else {
            // 非托管 CLI 发起的认领（例如外部 IDE MCP 抢单或手动接手）立即解除托管会话归属，杜绝误续跑或滞后崩溃误踢。
            record.managed_cli_session = false;
            record.managed_cli_tool = None;
            record.managed_cli_run_seq = 0;
            record.managed_cli_awaiting_claim = false;
        }
        record.last_claim_drift_notices = drift_notices.clone();
        record.last_claim_stale_context_refs = stale_context_refs.clone();
        let effective_inheritance = record.inherited_from_task_id.clone();
        let previous_attempt = record.previous_attempt.clone();
        record.updated_at = now_iso();
        let actor = format!(
            "worker:{}:{}",
            worker.worker_kind,
            worker.worker_name.as_deref().unwrap_or(&worker.worker_id)
        );
        self.push_event(
            record,
            "claimed",
            &actor,
            Some(next_status),
            Some(format!("workspace_mode={final_mode:?}")),
        );

        let record_task_id = record.task_id.clone();
        let record_short_code = record.short_code.clone();
        let record_failed_attempts = record.failed_attempts.clone();
        let record_failed_attempts_dropped = record.failed_attempts_dropped;
        let record_side_effects = record.side_effects.clone();
        let record_side_effects_dropped = record.side_effects_dropped;
        let record_irrev_dropped = record.irreversible_side_effects_dropped;
        let record_handoff_count = record.handoff_count;
        let record_max_handoffs = record.max_handoffs;
        let record_space_id = record.space_id.clone();
        let record_status = record.status;
        let record_revision = record.revision;
        let record_max_revisions = record.spec.max_revisions;
        let record_wt_branch = record.managed_worktree.as_ref().map(|w| w.branch.clone());
        let record_spec = record.spec.clone();
        let record_latest_feedback = record.revisions.last().cloned();
        let messages_total = record.messages.len();
        let messages_truncated = messages_total > CLAIM_MESSAGES_CAP;
        let record_messages = if messages_truncated {
            record.messages[messages_total - CLAIM_MESSAGES_CAP..].to_vec()
        } else {
            record.messages.clone()
        };
        let record_plan = record.plan.clone();
        let clarifications_total = record.clarifications.len();
        let record_clarifications =
            cap_claim_clarifications(&record.clarifications, CLAIM_ANSWERED_CLARIFICATIONS_CAP);
        let clarifications_truncated = record_clarifications.len() < clarifications_total;
        let (record_prev_result_summary, previous_result_summary_truncated) =
            match record.latest_result.as_ref() {
                Some(r) if !r.summary.trim().is_empty() => {
                    let (clipped, cut) =
                        truncate_utf8_bytes(&r.summary, CLAIM_PREVIOUS_RESULT_SUMMARY_MAX_BYTES);
                    (Some(clipped), cut || r.summary_truncated)
                }
                _ => (None, false),
            };

        let effective_out_of_scope = st.effective_out_of_scope_for(&st.tasks[task_id]);
        let parent_cap_label = record_spec.parent_task_id.as_deref().map(|pid| {
            st.tasks
                .get(pid)
                .and_then(|p| p.short_code.as_deref())
                .map(|code| format!("{code} ({pid})"))
                .unwrap_or_else(|| pid.to_owned())
        });
        let (space_context, space_guardrails, space_default_out_of_scope) = st
            .spaces
            .iter()
            .find(|s| s.space_id == record_space_id)
            .map(|s| {
                (
                    s.description.clone(),
                    s.guardrails.clone(),
                    s.default_out_of_scope.clone(),
                )
            })
            .unwrap_or((None, Vec::new(), Vec::new()));
        let mut notice = build_boundary_notice(
            &effective_cwd,
            &handoff_dir,
            &record_spec,
            &space_guardrails,
            &effective_out_of_scope,
            require_plan,
        );
        if let Some(parent_label) = parent_cap_label {
            notice.push_str(&format!(
                "\nSUBTASK PRIVILEGE CAP: Bounded by parent task {parent_label} (effective_cwd directory boundary {}, scope_paths, out_of_scope, workspace_mode, plan-review gate, and limits).",
                clean_display_path(&effective_cwd)
            ));
        }

        for context in &upstream_contexts {
            notice.push_str(&format!(
                "\nUpstream {} ({:?}): {}. Handoff: {}",
                context.task_id,
                context.status,
                sanitize_single_line(context.summary.as_deref().unwrap_or(&context.title), 320),
                context.handoff_dir
            ));
        }
        if let Some(id) = effective_inheritance {
            notice.push_str(&format!(
                "\nWorktree based on reviewed upstream commit from {id}."
            ));
        }
        if let Some(reason) = fallback {
            notice.push_str(&format!("\nUsing source HEAD: {reason}."));
        }
        if let Some(prev) = &previous_attempt {
            if prev.auto_drafted {
                notice.push_str(
                    "\nAUTO-DRAFTED HANDOFF: This progress summary was auto-drafted by MuseLink from Git and recent logs, NOT confirmed by the previous agent. Verify workspace state before editing.",
                );
            }
            let prev_excerpt = prev
                .progress_summary
                .as_deref()
                .map(|s| sanitize_single_line(s, 400))
                .filter(|s| !s.is_empty());
            if let Some(excerpt) = prev_excerpt {
                notice.push_str(&format!("\nPrevious attempt: {}. {excerpt}", prev.reason));
            } else {
                notice.push_str(&format!("\nPrevious attempt: {}.", prev.reason));
            }
            if let Some(user_note) = &prev.user_note {
                notice.push_str(&format!("\nUser handoff note: {user_note}"));
            }
            if let Some(next_step) = &prev.next_step {
                notice.push_str(&format!("\nNext step from previous attempt: {next_step}"));
            }
            if !prev.unverified.is_empty() {
                notice.push_str(&format!(
                    "\nUnverified items ({}): {}",
                    prev.unverified.len(),
                    prev.unverified.join("; ")
                ));
            }
        }
        if !record_failed_attempts.is_empty() || !record_side_effects.is_empty() {
            notice.push_str(&format!(
                "\nHANDOFF LEDGER: Review {} ruled-out failed_attempts and {} recorded side_effects before editing or running external commands.",
                record_failed_attempts.len(),
                record_side_effects.len()
            ));
        }
        if record_failed_attempts_dropped > 0 {
            notice.push_str(&format!(
                "\nNOTE: {} earlier failed_attempts were omitted due to the {}-item cap; review task messages or history if needed.",
                record_failed_attempts_dropped,
                super::model::MAX_FAILED_ATTEMPTS
            ));
        }
        if record_side_effects_dropped > 0 {
            notice.push_str(&format!(
                "\nWARNING: {} side_effects were evicted due to the 12-item cap ({} marked irreversible); verify full external actions with the prior agent or workspace before repeating.",
                record_side_effects_dropped,
                record_irrev_dropped
            ));
        }
        if reused && (previous_attempt.is_some() || record_handoff_count > 0) {
            notice.push_str("\nReusing the previous worker's managed worktree. Inspect existing changes before continuing.");
        }
        for drift in &drift_notices {
            notice.push_str(&format!("\nHEAD DRIFT WARNING: {drift}"));
        }
        if !stale_context_refs.is_empty() {
            notice.push_str(&format!(
                "\nSTALE CONTEXT REFS ({}): {} — file content changed or became unavailable since task creation; re-read before relying on prior assumptions.",
                stale_context_refs.len(),
                stale_context_refs.join(", ")
            ));
        }
        if messages_truncated
            || clarifications_truncated
            || previous_result_summary_truncated
            || upstream_contexts.iter().any(|u| u.summary_truncated)
        {
            notice.push_str(
                "\nTOKEN BUDGET: Some historical fields (messages, clarifications, previous_result_summary, or upstream summaries) were capped. Call muselink_get_task with sections=[\"messages\",\"clarifications\",\"result\",\"upstream_contexts\"] to fetch full text on demand.",
            );
        }
        if !record_messages.is_empty() || record_plan.is_some() || !record_clarifications.is_empty()
        {
            notice.push_str("\nReview bundled messages, prior plan, and answered clarifications in this claim payload before making changes.");
        }
        let payload = McpClaimPayload {
            effective_require_plan_review: require_plan,
            previous_attempt,
            short_code: record_short_code,
            failed_attempts: record_failed_attempts,
            failed_attempts_dropped: record_failed_attempts_dropped,
            side_effects: record_side_effects,
            side_effects_dropped: record_side_effects_dropped,
            irreversible_side_effects_dropped: record_irrev_dropped,
            handoff_count: record_handoff_count,
            max_handoffs: record_max_handoffs,
            upstream_contexts,
            task_id: record_task_id,
            space_id: record_space_id,
            status: record_status,
            revision: record_revision,
            max_revisions: record_max_revisions,
            effective_cwd: effective_cwd.to_string_lossy().into_owned(),
            handoff_dir: handoff_dir.to_string_lossy().into_owned(),
            workspace_mode: final_mode,
            worktree_branch: record_wt_branch,
            space_context,
            space_guardrails,
            space_default_out_of_scope,
            spec: record_spec,
            boundary_notice: notice,
            latest_revision_feedback: record_latest_feedback,
            messages: record_messages,
            messages_total,
            messages_truncated,
            plan: record_plan,
            clarifications: record_clarifications,
            clarifications_total,
            clarifications_truncated,
            existing_handoff_files,
            stale_context_refs,
            drift_notices,
            previous_result_summary: record_prev_result_summary,
            previous_result_summary_truncated,
        };

        st.baselines.insert(task_id.to_owned(), baseline);
        self.finish(st)?;
        Ok(payload)
    }

    pub fn submit_plan(
        &self,
        task_id: &str,
        worker_id: &str,
        input: PlanSubmitInput,
    ) -> Result<AgentTaskStatusView, TaskError> {
        let summary = sanitize_multiline(&input.summary, 4000);
        if summary.is_empty() {
            return Err(TaskError::Invalid("plan summary is required".to_owned()));
        }
        let files_to_touch: Vec<String> = input
            .files_to_touch
            .into_iter()
            .map(|f| sanitize_single_line(&f, 260).replace('\\', "/"))
            .filter(|f| !f.is_empty())
            .take(MAX_PLAN_FILES)
            .collect();
        let risks: Vec<String> = input
            .risks
            .into_iter()
            .map(|r| sanitize_single_line(&r, 300))
            .filter(|r| !r.is_empty())
            .take(12)
            .collect();

        let mut st = self.current_state();
        if st.deleting.contains(task_id) {
            return Err(TaskError::Conflict("task is being deleted".to_owned()));
        }
        let record = st.tasks.get_mut(task_id).ok_or(TaskError::NotFound)?;
        ensure_worker_owner(record, worker_id)?;
        if !matches!(
            record.status,
            AgentTaskStatus::Planning | AgentTaskStatus::Running
        ) {
            return Err(TaskError::Conflict(format!(
                "cannot submit plan in status {:?}",
                record.status
            )));
        }

        let now = now_iso();
        let plan = TaskPlan {
            revision: record.revision,
            summary,
            files_to_touch,
            risks,
            submitted_at: now.clone(),
            reviewed_at: None,
            reviewed_by: None,
            approved: None,
            review_note: None,
        };
        record.plan = Some(plan);
        record.status = AgentTaskStatus::AwaitingPlanReview;
        record.host_restarted_stale = false;
        record.updated_at = now;
        mark_run_delivered(record, worker_id);
        self.push_event(
            record,
            "plan_submitted",
            &format!("worker:{worker_id}"),
            Some(AgentTaskStatus::AwaitingPlanReview),
            None,
        );
        self.finish_view(st, task_id)
    }

    pub fn ask_clarification(
        &self,
        task_id: &str,
        worker_id: &str,
        question: &str,
        options: Vec<String>,
        recommended_index: Option<usize>,
    ) -> Result<AgentTaskStatusView, TaskError> {
        let clean_q = sanitize_multiline(question, 2000);
        if clean_q.is_empty() {
            return Err(TaskError::Invalid("question is required".to_owned()));
        }
        let mut clean_indexed: Vec<(usize, String)> = options
            .into_iter()
            .enumerate()
            .map(|(idx, o)| (idx, sanitize_single_line(&o, 200)))
            .filter(|(_, o)| !o.is_empty())
            .collect();
        let mut normalized_recommended = None;
        if let Some(target_idx) = recommended_index
            && let Some(pos) = clean_indexed
                .iter()
                .position(|(orig, _)| *orig == target_idx)
        {
            let rec_item = clean_indexed.remove(pos);
            clean_indexed.insert(0, rec_item);
            normalized_recommended = Some(0);
        }
        let clean_opts: Vec<String> = clean_indexed
            .into_iter()
            .take(MAX_QUESTION_OPTIONS)
            .map(|(_, o)| o)
            .collect();

        let mut st = self.current_state();
        if st.deleting.contains(task_id) {
            return Err(TaskError::Conflict("task is being deleted".to_owned()));
        }
        let record = st.tasks.get_mut(task_id).ok_or(TaskError::NotFound)?;
        ensure_worker_owner(record, worker_id)?;
        if !matches!(
            record.status,
            AgentTaskStatus::Planning | AgentTaskStatus::Running
        ) {
            return Err(TaskError::Conflict(format!(
                "cannot ask clarification in status {:?}",
                record.status
            )));
        }

        let now = now_iso();
        record.clarifications.push(ClarificationQuestion {
            id: format!("q_{}", short_id()),
            question: clean_q.clone(),
            options: clean_opts,
            recommended_index: normalized_recommended,
            asked_at: now.clone(),
            answer: None,
            selected_option_index: None,
            answered_by: None,
            answered_at: None,
        });
        record.status = AgentTaskStatus::NeedsInput;
        record.host_restarted_stale = false;
        record.updated_at = now;
        mark_run_delivered(record, worker_id);
        self.push_event(
            record,
            "clarification_asked",
            &format!("worker:{worker_id}"),
            Some(AgentTaskStatus::NeedsInput),
            Some(clean_q),
        );
        self.finish_view(st, task_id)
    }

    pub fn submit_result(
        &self,
        task_id: &str,
        worker_id: &str,
        input: ResultSubmitInput,
    ) -> Result<TaskResult, TaskError> {
        let (summary, summary_truncated) =
            truncate_utf8_bytes(input.summary.trim(), MAX_SUMMARY_BYTES);
        if summary.is_empty() {
            return Err(TaskError::Invalid("result summary is required".to_owned()));
        }

        let check_plan = |record: &TaskRecord, policy: &EffectivePolicy| {
            let auto = record.direction == TaskDirection::MuseToAgent
                && policy.acceptance_mode == AcceptanceMode::AutoWhenClean;
            // Preserve the existing manual-review submission path. A forced plan or
            // automatic completion cannot skip a required review, even after a move.
            if (policy.force_plan_review || (auto && record.spec.require_plan_review))
                && !record
                    .plan
                    .as_ref()
                    .is_some_and(|plan| plan.approved == Some(true))
            {
                return Err(TaskError::Conflict(
                    "plan approval required before result submission".into(),
                ));
            }

            Ok(())
        };
        let (
            source_cwd,
            effective_cwd,
            workspace_mode,
            baseline,
            scope_paths,
            out_of_scope,
            enforce_cwd_boundary,
            revision,
            version,
            managed_wt,
            task_title,
        ) = {
            let st = self.current_state();
            if st.deleting.contains(task_id) {
                return Err(TaskError::Conflict("task is being deleted".to_owned()));
            }
            let record = st.tasks.get(task_id).ok_or(TaskError::NotFound)?;
            ensure_worker_owner(record, worker_id)?;
            if !matches!(
                record.status,
                AgentTaskStatus::Running | AgentTaskStatus::Planning
            ) {
                return Err(TaskError::Conflict(format!(
                    "cannot submit result in status {:?}",
                    record.status
                )));
            }
            check_plan(record, &effective_policy_for_space(&st, &record.space_id))?;
            let baseline = st.baselines.get(task_id).cloned().unwrap_or_default();
            let effective_out_of_scope = st.effective_out_of_scope_for(record);
            (
                record.source_cwd.clone(),
                record.effective_cwd.clone(),
                record.workspace_mode,
                baseline,
                record.spec.scope_paths.clone(),
                effective_out_of_scope,
                record.spec.parent_task_id.is_some(),
                record.revision,
                record.last_change_seq,
                record.managed_worktree.clone(),
                record.spec.title.clone(),
            )
        };

        // Independently inspect git changes and handoff files outside the state mutex.
        let inspect = || {
            let mut git_evidence = git_ops::collect_git_evidence_with_boundary(
                &effective_cwd,
                workspace_mode,
                &baseline,
                &scope_paths,
                &out_of_scope,
                enforce_cwd_boundary,
            );
            git_ops::check_managed_source_repo_drift(&mut git_evidence, &source_cwd, &baseline);
            git_evidence
        };
        let mut git_evidence = inspect();
        let mut worktree_guard = None;
        if workspace_mode == WorkspaceMode::ManagedWorktree
            && let Some(wt) = managed_wt.as_ref()
            && wt.worktree_dir == self.store.worktree_path_for(task_id)
            && wt.effective_cwd == effective_cwd
            && wt.branch == format!("muselink/{task_id}")
            && git_evidence.has_uncommitted_changes
            && git_evidence.git_available
            && git_evidence.evidence_complete == Some(true)
            && git_evidence.sensitive_paths_touched.is_empty()
            && git_evidence.out_of_scope_paths_touched.is_empty()
            && git_evidence.drift_warnings.is_empty()
        {
            {
                let mut st = self.current_state();
                if st.deleting.contains(task_id)
                    || !st
                        .tasks
                        .get(task_id)
                        .is_some_and(|t| t.last_change_seq == version)
                    || !st.worktree_ops.insert(task_id.to_owned())
                {
                    return Err(TaskError::Conflict(
                        "task changed before worktree finalization".into(),
                    ));
                }
                worktree_guard = Some(TaskWorktreeOpGuard {
                    runtime: self,
                    task_id: task_id.to_owned(),
                });
            }
            self.invalidate_worktree_unmerged_cache(task_id);
            if let Ok(true) = git_ops::commit_managed_worktree_changes(
                git_ops::GitDeadline::after(60),
                wt,
                Some(&task_title),
                Some(&git_evidence),
            ) {
                git_evidence = inspect();
                git_evidence.server_finalized_commit = true;
            }
            self.invalidate_worktree_unmerged_cache(task_id);
        }
        let _worktree_guard = worktree_guard;
        let handoff_files = self.store.scan_handoff_files(task_id);

        let mut st = self.current_state();
        if st.deleting.contains(task_id) {
            return Err(TaskError::Conflict("task is being deleted".to_owned()));
        }
        let task = st
            .tasks
            .get(task_id)
            .filter(|t| t.last_change_seq == version)
            .ok_or_else(|| TaskError::Conflict("task changed before result submission".into()))?;
        let policy = effective_policy_for_space(&st, &task.space_id);
        let record = st.tasks.get_mut(task_id).ok_or(TaskError::NotFound)?;
        ensure_worker_owner(record, worker_id)?;
        if record.revision != revision
            || !matches!(
                record.status,
                AgentTaskStatus::Running | AgentTaskStatus::Planning
            )
        {
            return Err(TaskError::Conflict(
                "task changed before result submission".to_owned(),
            ));
        }

        let wants_auto = record.direction == TaskDirection::MuseToAgent
            && policy.acceptance_mode == AcceptanceMode::AutoWhenClean;
        let live_requires_human = self
            .access
            .token_requires_human_confirmation(&record.token_id);
        let auto = wants_auto && !record.require_human_confirmation && !live_requires_human;
        check_plan(record, &policy)?;
        if git_evidence.server_finalized_commit {
            self.push_event(
                record,
                "worktree_server_committed",
                "system:worktree_finalize",
                None,
                git_evidence.head_commit.clone(),
            );
        }

        if let Some(ext) = input.external_ref
            && let Ok(encoded) = serde_json::to_vec(&ext)
            && encoded.len() <= super::model::MAX_EXTERNAL_REF_BYTES
            && let Some(w) = record.worker.as_mut()
        {
            w.external_ref = Some(ext);
        }

        let now = now_iso();
        let actor_label = format!("worker:{worker_id}");
        let failed_attempts = clean_failed_attempts(input.failed_attempts, &actor_label, &now);
        // Evaluate the full submission before applying storage limits. A late
        // blocked checklist item or irreversible action must not disappear.
        let mut result = TaskResult {
            task_id: record.task_id.clone(),
            status: AgentTaskStatus::AwaitingReview,
            revision: record.revision,
            worker: record.worker.clone(),
            git_evidence,
            handoff_files,
            verification_runs: input.verification_runs.into_iter().take(24).collect(),
            checklist: input.checklist,
            failed_attempts,
            unverified: clean_unverified(input.unverified),
            side_effects: input.side_effects,
            summary,
            summary_truncated,
            full_log_rel_path: Some(self.store.full_log_rel_path(task_id)),
            self_reported_usage: None,
            submitted_at: now.clone(),
        };
        let decision = auto.then(|| {
            evaluate_auto_accept_gate(
                &result,
                &record.side_effects,
                record.irreversible_side_effects_dropped,
            )
        });
        result.checklist.truncate(24);
        result.side_effects = clean_side_effects(result.side_effects, &actor_label, &now);
        mark_run_delivered(record, worker_id);
        let dropped_failed =
            merge_failed_attempts(&mut record.failed_attempts, result.failed_attempts.clone());
        record.failed_attempts_dropped = record
            .failed_attempts_dropped
            .saturating_add(dropped_failed);
        let (dropped_effects, dropped_irrev) =
            merge_side_effects(&mut record.side_effects, result.side_effects.clone());
        record.side_effects_dropped = record.side_effects_dropped.saturating_add(dropped_effects);
        record.irreversible_side_effects_dropped = record
            .irreversible_side_effects_dropped
            .saturating_add(dropped_irrev);
        let reported_model =
            crate::core::cli_model::extract_mcp_reported_model(input.self_reported_usage.as_ref());
        let reported_effort =
            crate::core::cli_model::extract_mcp_reported_effort(input.self_reported_usage.as_ref());
        if let Some(reported) = reported_model {
            record.mcp_reported_model = Some(reported.clone());
            if let Some(run) = record.cli_executions.iter_mut().rev().find(|r| {
                r.claimed
                    && r.handoff == record.handoff_count
                    && r.worker_id.as_deref() == Some(worker_id)
            }) {
                if !run.reported.iter().any(|m| m == &reported) && run.reported.len() < 16 {
                    run.reported.push(reported);
                }
                if run.reported_effort.is_none()
                    && let Some(ref eff) = reported_effort
                {
                    run.reported_effort = Some(eff.clone());
                }
            }
        } else if let Some(eff) = reported_effort
            && let Some(run) = record.cli_executions.iter_mut().rev().find(|r| {
                r.claimed
                    && r.handoff == record.handoff_count
                    && r.worker_id.as_deref() == Some(worker_id)
            })
            && run.reported_effort.is_none()
        {
            run.reported_effort = Some(eff);
        }

        result.self_reported_usage =
            crate::core::cli_model::sanitize_public_usage(input.self_reported_usage);
        record.status = AgentTaskStatus::AwaitingReview;
        record.host_restarted_stale = false;
        record.updated_at = now;
        let drift_note = if result.git_evidence.drift_warnings.is_empty() {
            None
        } else {
            Some(result.git_evidence.drift_warnings.join(" | "))
        };
        self.push_event(
            record,
            "result_submitted",
            &format!("worker:{worker_id}"),
            Some(AgentTaskStatus::AwaitingReview),
            drift_note,
        );
        if let Some(decision) = decision {
            self.apply_auto_accept(record, &mut result, decision);
        } else if wants_auto && record.require_human_confirmation {
            self.push_event(
                record,
                "auto_accept_fallback",
                "policy:auto_accept_when_clean",
                Some(record.status),
                Some("require_human_confirmation".to_owned()),
            );
        }
        record.latest_result = Some(result.clone());
        self.finish(st)?;
        Ok(result)
    }

    fn apply_auto_accept(
        &self,
        record: &mut TaskRecord,
        result: &mut TaskResult,
        decision: Result<(), Vec<&'static str>>,
    ) {
        const ACTOR: &str = "policy:auto_accept_when_clean";
        match decision {
            Ok(()) => {
                result.status = AgentTaskStatus::Completed;
                record.status = result.status;
                record.auto_accepted = true;
                record.completed_at = Some(record.updated_at.clone());
                record.result_ack_required = true;
                record.result_acked_at = None;
                self.push_event(record, "auto_accepted", ACTOR, Some(record.status), None);
            }
            Err(reasons) => self.push_event(
                record,
                "auto_accept_fallback",
                ACTOR,
                Some(record.status),
                Some(reasons.join(", ")),
            ),
        }
    }

    // ---------- Managed Worktree Actions (Desktop UI) ----------

    pub fn merge_worktree(&self, task_id: &str) -> Result<String, TaskError> {
        let (wt, title, _wt_guard) = {
            let mut st = self.state.lock().unwrap();
            if st.deleting.contains(task_id) {
                return Err(TaskError::Conflict("task is being deleted".to_owned()));
            }
            if st.worktree_ops.contains(task_id) {
                return Err(TaskError::Conflict(
                    "another worktree operation is in progress for this task".to_owned(),
                ));
            }
            let (wt, title) = {
                let record = st.tasks.get(task_id).ok_or(TaskError::NotFound)?;
                let wt = record.managed_worktree.clone().ok_or_else(|| {
                    TaskError::Conflict("task does not have a managed worktree".to_owned())
                })?;
                (wt, record.spec.title.clone())
            };
            st.worktree_ops.insert(task_id.to_owned());
            (
                wt,
                title,
                TaskWorktreeOpGuard {
                    runtime: self,
                    task_id: task_id.to_owned(),
                },
            )
        };
        if self.sync_managed_worktree_merged(task_id) {
            return Ok("Already merged into primary repository".to_owned());
        }
        if wt.merged && !git_ops::worktree_has_unmerged_changes(&wt) {
            return Ok("Already merged into primary repository".to_owned());
        }
        self.invalidate_worktree_unmerged_cache(task_id);
        let output = git_ops::merge_managed_worktree_with_title(&wt, Some(&title))
            .map_err(TaskError::Conflict)?;
        self.invalidate_worktree_unmerged_cache(task_id);
        let mut st = self.write_state();
        if let Some(record) = st.tasks.get_mut(task_id) {
            if let Some(mwt) = record.managed_worktree.as_mut() {
                mwt.merged = true;
            }
            record.updated_at = now_iso();
            self.push_event(
                record,
                "worktree_merged",
                "desktop:local",
                None,
                Some(wt.branch),
            );
            self.finish(st)?;
        }
        Ok(output)
    }

    pub fn discard_worktree(&self, task_id: &str) -> Result<(), TaskError> {
        self.discard_worktree_with_options(task_id, false, None)
    }

    pub fn discard_worktree_with_options(
        &self,
        task_id: &str,
        force_unmerged: bool,
        expected_change_seq: Option<u64>,
    ) -> Result<(), TaskError> {
        let (wt, _wt_guard) = {
            let mut st = self.state.lock().unwrap();
            if st.deleting.contains(task_id) {
                return Err(TaskError::Conflict("task is being deleted".to_owned()));
            }
            if st.worktree_ops.contains(task_id) {
                return Err(TaskError::Conflict(
                    "another worktree operation is in progress for this task".to_owned(),
                ));
            }
            let record = st.tasks.get(task_id).ok_or(TaskError::NotFound)?;
            if let Some(seq) = expected_change_seq
                && record.last_change_seq != seq
            {
                return Err(TaskError::Conflict(
                    "task changed; refresh and retry".to_owned(),
                ));
            }
            let wt = record.managed_worktree.clone().ok_or_else(|| {
                TaskError::Conflict("task does not have a managed worktree".to_owned())
            })?;
            st.worktree_ops.insert(task_id.to_owned());
            (
                wt,
                TaskWorktreeOpGuard {
                    runtime: self,
                    task_id: task_id.to_owned(),
                },
            )
        };
        self.invalidate_worktree_unmerged_cache(task_id);
        if !force_unmerged && git_ops::worktree_has_unmerged_changes(&wt) {
            return Err(TaskError::Conflict(
                "worktree_discard_has_unmerged".to_owned(),
            ));
        }
        git_ops::discard_managed_worktree(&wt).map_err(TaskError::Internal)?;
        self.invalidate_worktree_unmerged_cache(task_id);
        let mut st = self.write_state();
        if let Some(record) = st.tasks.get_mut(task_id) {
            if let Some(mwt) = record.managed_worktree.as_mut() {
                mwt.cleaned = true;
            }
            record.updated_at = now_iso();
            self.push_event(
                record,
                "worktree_discarded",
                "desktop:local",
                None,
                Some(wt.branch),
            );
            self.finish(st)?;
        }
        Ok(())
    }

    // ---------- Handoff Files & Archive / Trash Lifecycle ----------

    pub fn handoff_dir_for_task(&self, task_id: &str) -> Result<PathBuf, TaskError> {
        let st = self.state.lock().unwrap();
        if !st.tasks.contains_key(task_id) {
            return Err(TaskError::NotFound);
        }
        drop(st);
        self.store
            .ensure_handoff_dir(task_id)
            .map_err(TaskError::Internal)
    }

    pub fn get_task_file_diffs(&self, task_id: &str) -> Result<Vec<TaskFileDiff>, TaskError> {
        let (cwd, base_commit, changed_files) = {
            let st = self.state.lock().unwrap();
            let record = st.tasks.get(task_id).ok_or(TaskError::NotFound)?;
            let Some(ref res) = record.latest_result else {
                return Ok(Vec::new());
            };
            if !res.git_evidence.git_available || res.git_evidence.task_changed_files.is_empty() {
                return Ok(Vec::new());
            }
            (
                record.effective_cwd.clone(),
                res.git_evidence.base_commit.clone(),
                res.git_evidence.task_changed_files.clone(),
            )
        };
        Ok(git_ops::collect_task_file_diffs(
            &cwd,
            base_commit.as_deref(),
            &changed_files,
        ))
    }

    pub fn preview_handoff_file(
        &self,
        task_id: &str,
        rel_path: &str,
    ) -> Result<HandoffFilePreview, TaskError> {
        {
            let st = self.state.lock().unwrap();
            if !st.tasks.contains_key(task_id) {
                return Err(TaskError::NotFound);
            }
        }
        let lower = rel_path.to_ascii_lowercase();
        let image_mime = if lower.ends_with(".png") {
            Some("image/png")
        } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
            Some("image/jpeg")
        } else if lower.ends_with(".webp") {
            Some("image/webp")
        } else if lower.ends_with(".gif") {
            Some("image/gif")
        } else {
            None
        };
        const MAX_IMAGE_PREVIEW_BYTES: usize = 4 * 1024 * 1024;
        const MAX_TEXT_PREVIEW_BYTES: usize = 256 * 1024;
        let read_cap = if image_mime.is_some() {
            MAX_IMAGE_PREVIEW_BYTES
        } else {
            MAX_TEXT_PREVIEW_BYTES
        };
        let (bytes, size_bytes, read_truncated) = self
            .store
            .read_handoff_file_bounded(task_id, rel_path, read_cap)
            .map_err(|msg| {
                if msg == "path changed; retry" {
                    TaskError::Conflict(msg)
                } else if msg.contains("not found") {
                    TaskError::NotFound
                } else {
                    TaskError::Invalid(msg)
                }
            })?;
        if let Some(mime) = image_mime {
            if !read_truncated {
                use base64::Engine as _;
                let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
                return Ok(HandoffFilePreview {
                    rel_path: rel_path.to_owned(),
                    kind: "image".to_owned(),
                    size_bytes,
                    mime: mime.to_owned(),
                    text: None,
                    data_url: Some(format!("data:{mime};base64,{encoded}")),
                    truncated: false,
                });
            }
            return Ok(HandoffFilePreview {
                rel_path: rel_path.to_owned(),
                kind: "binary".to_owned(),
                size_bytes,
                mime: mime.to_owned(),
                text: None,
                data_url: None,
                truncated: true,
            });
        }
        let sample_len = bytes.len().min(8192);
        if bytes[..sample_len].contains(&0) {
            return Ok(HandoffFilePreview {
                rel_path: rel_path.to_owned(),
                kind: "binary".to_owned(),
                size_bytes,
                mime: "application/octet-stream".to_owned(),
                text: None,
                data_url: None,
                truncated: false,
            });
        }
        let lossy = String::from_utf8_lossy(&bytes);
        let (text, text_truncated) = truncate_utf8_bytes(&lossy, MAX_TEXT_PREVIEW_BYTES);
        let is_md = lower.ends_with(".md") || lower.ends_with(".markdown");
        Ok(HandoffFilePreview {
            rel_path: rel_path.to_owned(),
            kind: if is_md { "markdown" } else { "text" }.to_owned(),
            size_bytes,
            mime: if is_md { "text/markdown" } else { "text/plain" }.to_owned(),
            text: Some(text),
            data_url: None,
            truncated: read_truncated || text_truncated,
        })
    }

    pub fn read_handoff_file_for(
        &self,
        token_id: &str,
        task_id: &str,
        rel_path: &str,
    ) -> Result<(Vec<u8>, String), TaskError> {
        let viewer = self.visibility_for(token_id);
        {
            let st = self.state.lock().unwrap();
            let record = st.tasks.get(task_id).ok_or(TaskError::NotFound)?;
            if !viewer.allows(record) {
                return Err(TaskError::NotFound);
            }
        }
        self.store
            .read_handoff_file(task_id, rel_path)
            .map_err(|msg| {
                if msg == "path changed; retry" {
                    TaskError::Conflict(msg)
                } else if msg.contains("not found") {
                    TaskError::NotFound
                } else {
                    TaskError::Invalid(msg)
                }
            })
    }

    pub fn set_task_archived(
        &self,
        task_id: &str,
        archived: bool,
    ) -> Result<TaskDetailView, TaskError> {
        let mut st = self.current_state();
        if st.deleting.contains(task_id) {
            return Err(TaskError::Conflict("task is being deleted".to_owned()));
        }
        let now = now_iso();
        let (space_id, needs_capacity_check, direction) = {
            let record = st.tasks.get(task_id).ok_or(TaskError::NotFound)?;
            if archived
                && !record.status.is_terminal()
                && !matches!(
                    record.status,
                    AgentTaskStatus::AwaitingApproval | AgentTaskStatus::Queued
                )
            {
                return Err(TaskError::Conflict(
                    "only finished, cancelled, or unclaimed tasks can be archived".to_owned(),
                ));
            }
            let restoring_active =
                !archived && st.is_effectively_archived(record) && record.status.is_active();
            (record.space_id.clone(), restoring_active, record.direction)
        };
        if needs_capacity_check {
            if direction == TaskDirection::AgentToMuse {
                st.ensure_active_capacity_for(0, 1)?;
            } else {
                st.ensure_active_capacity_for(1, 0)?;
            }
        }

        // Restoring a single task from an archived space auto-restores its parent space
        // while keeping sibling space-archived tasks archived so only the chosen task returns.
        if !archived {
            let space_was_archived = st
                .spaces
                .iter()
                .find(|s| s.space_id == space_id)
                .is_some_and(|s| s.archived);
            if space_was_archived {
                let sibling_ids: Vec<String> = st
                    .tasks
                    .values()
                    .filter(|t| t.space_id == space_id && t.task_id != task_id && !t.archived)
                    .map(|t| t.task_id.clone())
                    .collect();
                if sibling_ids.iter().any(|sid| st.deleting.contains(sid)) {
                    return Err(TaskError::Conflict("task is being deleted".to_owned()));
                }
                if sibling_ids.iter().any(|sid| st.worktree_ops.contains(sid)) {
                    return Err(TaskError::Conflict(
                        "another worktree operation is in progress for this task".to_owned(),
                    ));
                }
                if let Some(space) = st.spaces.iter_mut().find(|s| s.space_id == space_id) {
                    space.archived = false;
                    space.updated_at = now.clone();
                }
                for sid in sibling_ids {
                    if let Some(sib) = st.tasks.get_mut(&sid) {
                        sib.archived = true;
                        sib.archived_at = Some(now.clone());
                        sib.updated_at = now.clone();
                        self.push_event(sib, "archived", "desktop:local", None, None);
                    }
                }
                st.pending.spaces = true;
            }
        }

        let record = st.tasks.get_mut(task_id).ok_or(TaskError::NotFound)?;
        record.archived = archived;
        record.archived_at = archived.then(|| now.clone());
        record.updated_at = now;
        self.push_event(
            record,
            if archived { "archived" } else { "restored" },
            "desktop:local",
            None,
            None,
        );
        self.bump_locked(&mut st);
        let snapshot = st.tasks[task_id].clone();
        self.flush(st)?;
        Ok(self.detail_view_of(&snapshot))
    }

    pub fn set_space_archived(
        &self,
        space_id: &str,
        archived: bool,
    ) -> Result<TaskSpace, TaskError> {
        if space_id == DEFAULT_SPACE_ID {
            return Err(TaskError::Conflict(
                "default task space cannot be archived".to_owned(),
            ));
        }
        let mut st = self.current_state();
        if !st.spaces.iter().any(|s| s.space_id == space_id) {
            return Err(TaskError::NotFound);
        }
        if archived
            && st.tasks.values().any(|t| {
                t.space_id == space_id
                    && !t.archived
                    && !t.status.is_terminal()
                    && !matches!(
                        t.status,
                        AgentTaskStatus::AwaitingApproval | AgentTaskStatus::Queued
                    )
            })
        {
            return Err(TaskError::Conflict(
                "space still contains active tasks; finish or cancel them first".to_owned(),
            ));
        }
        if !archived && st.is_space_archived(space_id) {
            if st
                .tasks
                .values()
                .any(|t| t.space_id == space_id && st.deleting.contains(&t.task_id))
            {
                return Err(TaskError::Conflict(
                    "a task in this space is currently being deleted".to_owned(),
                ));
            }
            let mut restoring_m2a = 0usize;
            let mut restoring_a2m = 0usize;
            for t in st
                .tasks
                .values()
                .filter(|t| t.space_id == space_id && !t.archived && t.status.is_active())
            {
                if t.direction == TaskDirection::AgentToMuse {
                    restoring_a2m += 1;
                } else {
                    restoring_m2a += 1;
                }
            }
            st.ensure_active_capacity_for(restoring_m2a, restoring_a2m)?;
        }
        let now = now_iso();
        let (updated, restored) = {
            let space = st
                .spaces
                .iter_mut()
                .find(|s| s.space_id == space_id)
                .ok_or(TaskError::NotFound)?;
            let restored = space.archived && !archived;
            space.archived = archived;
            space.updated_at = now;
            (space.clone(), restored)
        };
        if restored {
            self.space_restored(&mut st, space_id);
        }
        st.pending.spaces = true;
        self.finish(st)?;
        Ok(updated)
    }

    fn check_delete_eligible_locked(
        st: &RuntimeState,
        task_id: &str,
        expected_change_seq: Option<u64>,
        expected_wt: Option<&ManagedWorktreeState>,
    ) -> Result<(), TaskError> {
        let record = st.tasks.get(task_id).ok_or(TaskError::NotFound)?;
        let space_archived = st
            .spaces
            .iter()
            .find(|s| s.space_id == record.space_id)
            .is_some_and(|s| s.archived);
        let can_delete_unclaimed = (record.archived || space_archived)
            && matches!(
                record.status,
                AgentTaskStatus::AwaitingApproval | AgentTaskStatus::Queued
            );
        if !record.status.is_terminal() && !can_delete_unclaimed {
            return Err(TaskError::Conflict(
                "cancel the active task before deleting it".to_owned(),
            ));
        }
        if st.tasks.values().any(|t| {
            t.status.is_active()
                && (t.spec.depends_on.iter().any(|id| id == task_id)
                    || t.spec.parent_task_id.as_deref() == Some(task_id))
        }) {
            return Err(TaskError::Conflict(
                "task has active dependents or subtasks".into(),
            ));
        }
        if let Some(seq) = expected_change_seq
            && record.last_change_seq != seq
        {
            return Err(TaskError::Conflict(
                "task changed during deletion; retry".into(),
            ));
        }
        if let Some(expected) = expected_wt {
            let matches = record.managed_worktree.as_ref().is_some_and(|actual| {
                actual.worktree_dir == expected.worktree_dir
                    && actual.branch == expected.branch
                    && actual.cleaned == expected.cleaned
            });
            if !matches {
                return Err(TaskError::Conflict(
                    "managed worktree changed during deletion; retry".into(),
                ));
            }
        }
        Ok(())
    }

    /// 将已结束的任务目录（含 `handoff/` 交接文件）移入系统回收站；
    /// 若为托管隔离副本（`managed_worktree`）且允许清理，清理前自动导出未合并改动补丁 `unmerged-changes.patch` 一并送入系统回收站，
    /// 绝不触碰用户原目录（`inplace`）或外部编排器工作区（`external_worktree`）。
    pub fn delete_task_to_trash(
        &self,
        task_id: &str,
        include_worktree: bool,
        force_unmerged_worktree: bool,
    ) -> Result<TaskDeleteOutcome, TaskError> {
        self.sync_managed_worktree_merged(task_id);
        let (title, mut managed_wt, mut expected_change_seq, _delete_guard) = {
            let mut st = self.current_state();
            if st.deleting.contains(task_id) {
                return Err(TaskError::Conflict(
                    "task is already being deleted".to_owned(),
                ));
            }
            if st.worktree_ops.contains(task_id) {
                return Err(TaskError::Conflict(
                    "another worktree operation is in progress for this task".to_owned(),
                ));
            }
            if st.preparing.contains(task_id) {
                return Err(TaskError::Conflict(
                    "workspace is still being prepared; retry".to_owned(),
                ));
            }
            Self::check_delete_eligible_locked(&st, task_id, None, None)?;
            let record = st.tasks.get(task_id).ok_or(TaskError::NotFound)?;
            let wt = record.managed_worktree.clone();
            let title = record.spec.title.clone();
            let seq = record.last_change_seq;
            st.deleting.insert(task_id.to_owned());
            (
                title,
                wt,
                seq,
                TaskDeleteGuard {
                    runtime: self,
                    task_id: task_id.to_owned(),
                },
            )
        };

        #[cfg(test)]
        if let Some(hook) = self.before_delete_disk_usage.get() {
            hook();
        }

        let wt_dir = managed_wt
            .as_ref()
            .filter(|w| !w.cleaned)
            .map(|w| w.worktree_dir.as_path());
        let usage = self.store.compute_task_disk_usage(task_id, wt_dir);

        let mut worktree_cleaned = false;
        let mut patch_saved = false;
        let mut freed_bytes = usage.record_bytes.saturating_add(usage.handoff_bytes);

        if include_worktree
            && let Some(ref wt) = managed_wt
            && !wt.cleaned
        {
            self.invalidate_worktree_unmerged_cache(task_id);
            let has_unmerged = git_ops::worktree_has_unmerged_changes(wt);
            if has_unmerged && !force_unmerged_worktree {
                return Err(TaskError::Conflict(
                    "managed worktree has unmerged changes; confirm deletion to export patch and clean up"
                        .to_owned(),
                ));
            }
            let patch = if has_unmerged {
                Some(git_ops::export_unmerged_patch(wt).map_err(|err| match err {
                    git_ops::PatchExportError::UnsupportedContent(kind) => {
                        TaskError::Conflict(format!("worktree_patch_unsupported:{kind}"))
                    }
                    git_ops::PatchExportError::Transient(reason) => {
                        TaskError::Conflict(format!("worktree_patch_transient:{reason}"))
                    }
                })?)
            } else {
                None
            };
            {
                let st = self.current_state();
                Self::check_delete_eligible_locked(
                    &st,
                    task_id,
                    Some(expected_change_seq),
                    Some(wt),
                )?;
            }
            #[cfg(test)]
            if let Some(hook) = self.before_worktree_cleanup.get() {
                hook();
            }
            if let Some(patch) = patch {
                self.store
                    .write_unmerged_patch(task_id, &patch)
                    .map_err(TaskError::Internal)?;
                patch_saved = true;
            }
            git_ops::discard_managed_worktree(wt).map_err(TaskError::Internal)?;
            self.invalidate_worktree_unmerged_cache(task_id);
            worktree_cleaned = true;
            freed_bytes = freed_bytes.saturating_add(usage.worktree_bytes);
            // Persist `cleaned = true` with an event so `meta.json` is flushed immediately;
            // verify the expected change_seq before mutating so concurrent changes are never masked.
            {
                let mut st = self.write_state();
                Self::check_delete_eligible_locked(
                    &st,
                    task_id,
                    Some(expected_change_seq),
                    Some(wt),
                )?;
                let record = st.tasks.get_mut(task_id).ok_or(TaskError::NotFound)?;
                if let Some(mwt) = record.managed_worktree.as_mut() {
                    mwt.cleaned = true;
                }
                record.updated_at = now_iso();
                self.push_event(
                    record,
                    "worktree_discarded",
                    "desktop:local",
                    None,
                    Some(format!("cleaned worktree {}", wt.branch)),
                );
                self.bump_locked(&mut st);
                expected_change_seq = st.tasks[task_id].last_change_seq;
                managed_wt = st.tasks[task_id].managed_worktree.clone();
                self.flush(st)?;
            }
        }

        let task_dir = self.store.task_dir(task_id);
        // Exclude late CLI finishes while moving the task directory.
        let io_guard = {
            let st = self.write_state();
            Self::check_delete_eligible_locked(
                &st,
                task_id,
                Some(expected_change_seq),
                managed_wt.as_ref(),
            )?;
            self.begin_metadata_io(st)
        };
        let recycled = trash::move_task_dir_to_trash(&task_dir, &title, task_id);
        let mut st = io_guard.finish();
        let recycled_name = recycled.map_err(TaskError::Internal)?;
        st.hook_claims.remove(task_id);
        st.tasks.remove(task_id);
        self.invalidate_worktree_unmerged_cache(task_id);
        st.baselines.remove(task_id);
        st.committed_tasks.remove(task_id);
        st.committed_baselines.remove(task_id);
        st.idempotency.retain(|_, v| v.task_id != task_id);
        st.pending.index = true;
        self.finish(st)?;

        Ok(TaskDeleteOutcome {
            task_id: task_id.to_owned(),
            recycled_name,
            worktree_cleaned,
            patch_saved,
            freed_bytes,
        })
    }

    pub fn purge_archived_tasks(
        &self,
        space_id: Option<&str>,
        include_unmerged_worktrees: bool,
    ) -> PurgeArchivedOutcome {
        let targets: Vec<String> = {
            let st = self.state.lock().unwrap();
            let archived_spaces: std::collections::HashSet<&str> = st
                .spaces
                .iter()
                .filter(|s| s.archived)
                .map(|s| s.space_id.as_str())
                .collect();
            st.tasks
                .values()
                .filter(|t| t.archived || archived_spaces.contains(t.space_id.as_str()))
                .filter(|t| {
                    t.status.is_terminal()
                        || matches!(
                            t.status,
                            AgentTaskStatus::AwaitingApproval | AgentTaskStatus::Queued
                        )
                })
                .filter(|t| space_id.is_none_or(|sid| t.space_id == sid))
                .map(|t| t.task_id.clone())
                .collect()
        };
        let mut deleted_count = 0usize;
        let mut skipped_unmerged = 0usize;
        let mut freed_bytes = 0u64;
        let mut errors = Vec::new();
        for tid in targets {
            match self.delete_task_to_trash(&tid, true, include_unmerged_worktrees) {
                Ok(out) => {
                    deleted_count += 1;
                    freed_bytes = freed_bytes.saturating_add(out.freed_bytes);
                }
                Err(TaskError::Conflict(msg)) if msg.contains("unmerged changes") => {
                    skipped_unmerged += 1;
                }
                Err(err) => errors.push(format!("{tid}: {}", err.message())),
            }
        }
        // Clean up any archived custom spaces that are now completely empty.
        {
            let mut st = self.write_state();
            let before = st.spaces.len();
            let remaining_space_ids: std::collections::HashSet<String> =
                st.tasks.values().map(|t| t.space_id.clone()).collect();
            st.spaces.retain(|s| {
                if !s.archived || s.space_id == DEFAULT_SPACE_ID {
                    return true;
                }
                if space_id.is_some_and(|sid| s.space_id != sid) {
                    return true;
                }
                remaining_space_ids.contains(&s.space_id)
            });
            if st.spaces.len() != before {
                st.pending.spaces = true;
                let _ = self.finish(st);
            }
        }
        PurgeArchivedOutcome {
            deleted_count,
            skipped_unmerged,
            freed_bytes,
            errors,
        }
    }

    pub fn delete_archived_space_to_trash(
        &self,
        space_id: &str,
        include_unmerged_worktrees: bool,
    ) -> Result<PurgeArchivedOutcome, TaskError> {
        if space_id == DEFAULT_SPACE_ID {
            return Err(TaskError::Conflict(
                "default task space cannot be deleted".to_owned(),
            ));
        }
        {
            let st = self.state.lock().unwrap();
            let space = st
                .spaces
                .iter()
                .find(|s| s.space_id == space_id)
                .ok_or(TaskError::NotFound)?;
            if !space.archived {
                return Err(TaskError::Conflict(
                    "archive the space before moving it to trash".to_owned(),
                ));
            }
        }
        Ok(self.purge_archived_tasks(Some(space_id), include_unmerged_worktrees))
    }

    pub fn delete_space(&self, space_id: &str) -> Result<(), TaskError> {
        if space_id == DEFAULT_SPACE_ID {
            return Err(TaskError::Conflict(
                "default task space cannot be deleted".to_owned(),
            ));
        }
        let mut st = self.write_state();
        if !st.spaces.iter().any(|s| s.space_id == space_id) {
            return Err(TaskError::NotFound);
        }
        if st
            .tasks
            .values()
            .any(|t| t.space_id == space_id && t.status.is_active())
        {
            return Err(TaskError::Conflict(
                "space still contains active tasks; finish or cancel them first".to_owned(),
            ));
        }
        // Reassign any remaining historical tasks in this space to default space so nothing is lost silently.
        let now = now_iso();
        let ids: Vec<String> = st
            .tasks
            .values()
            .filter(|t| t.space_id == space_id)
            .map(|t| t.task_id.clone())
            .collect();
        if ids.iter().any(|id| st.deleting.contains(id)) {
            return Err(TaskError::Conflict("task is being deleted".to_owned()));
        }
        if ids.iter().any(|id| st.worktree_ops.contains(id)) {
            return Err(TaskError::Conflict(
                "another worktree operation is in progress for this task".to_owned(),
            ));
        }
        for id in ids {
            if let Some(t) = st.tasks.get_mut(&id) {
                t.space_id = DEFAULT_SPACE_ID.to_owned();
                t.updated_at = now.clone();
                self.push_event(t, "moved", "desktop:local", None, None);
            }
        }
        st.spaces.retain(|s| s.space_id != space_id);
        st.pending.spaces = true;
        self.finish(st)?;
        Ok(())
    }

    // ---------- Internal Helpers ----------

    fn resolve_task_cwd(
        &self,
        principal: &AgentPrincipal,
        root: &str,
        cwd: &str,
    ) -> Result<PathBuf, TaskError> {
        let resolved = self
            .access
            .resolve_agent_file_for(principal, Operation::Read, root, cwd)
            .map_err(|err| match err {
                ERR_NOT_AUTHORIZED
                | ERR_PROTECTED
                | super::super::access::ERR_REPARSE
                | super::super::path_guard::ERR_UNKNOWN_ROOT => {
                    TaskError::Forbidden(err.to_owned())
                }
                _ => TaskError::Invalid(err.to_owned()),
            })?;
        if super::super::access::is_network_path(&resolved.root)
            || super::super::access::is_network_path(&resolved.path)
        {
            return Err(TaskError::Forbidden(
                "agent tasks are not supported on network folders".to_owned(),
            ));
        }
        if !resolved.path.is_dir() {
            return Err(TaskError::Invalid(
                "cwd must be an existing directory".to_owned(),
            ));
        }
        if super::super::access::is_drive_root(&resolved.path) {
            return Err(TaskError::Forbidden(
                "agent tasks cannot target a drive or filesystem root; specify a project subfolder in cwd"
                    .to_owned(),
            ));
        }
        if self.access.is_write_protected_path(&resolved.path) {
            return Err(TaskError::Forbidden(ERR_PROTECTED.to_owned()));
        }
        if let Err(err) = self
            .access
            .resolve_agent_file_for(principal, Operation::Write, root, cwd)
        {
            return Err(TaskError::Forbidden(err.to_owned()));
        }
        Ok(resolved.path)
    }

    fn hash_context_refs_for_submit(
        &self,
        principal: &AgentPrincipal,
        spec: &super::model::TaskSpec,
    ) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        if spec.context_refs.is_empty() {
            return out;
        }
        let cwd_prefix = spec.cwd.trim_matches('/');
        for rel in &spec.context_refs {
            if git_ops::is_sensitive_repo_path(rel) {
                continue;
            }
            let combined = if cwd_prefix.is_empty() || cwd_prefix == "." {
                rel.clone()
            } else {
                format!("{cwd_prefix}/{rel}")
            };
            let Ok(mut resolved) = self.access.resolve_agent_file_for(
                principal,
                Operation::Read,
                &spec.root,
                &combined,
            ) else {
                continue;
            };
            resolved.reject_reparse = true;
            if self.access.is_protected_path(&resolved.path) {
                continue;
            }
            if let Ok(Some(digest)) = hash_file_via_handle(&resolved) {
                out.insert(rel.clone(), digest);
            }
        }
        out
    }

    fn verify_context_refs_in_cwd(
        &self,
        effective_cwd: &Path,
        context_refs: &[String],
        recorded: &BTreeMap<String, String>,
    ) -> (Vec<String>, BTreeMap<String, String>) {
        let mut stale = Vec::new();
        let mut newly_recorded = BTreeMap::new();
        if context_refs.is_empty() || !effective_cwd.is_dir() {
            return (stale, newly_recorded);
        }
        let canonical_cwd =
            std::fs::canonicalize(effective_cwd).unwrap_or_else(|_| effective_cwd.to_path_buf());
        let roots = BTreeMap::from([("cwd".to_owned(), canonical_cwd)]);
        for rel in context_refs {
            if git_ops::is_sensitive_repo_path(rel) {
                continue;
            }
            let Ok(mut resolved) = super::super::path_guard::resolve(&roots, "cwd", rel) else {
                if recorded.contains_key(rel) {
                    stale.push(rel.clone());
                }
                continue;
            };
            resolved.reject_reparse = true;
            if self.access.is_protected_path(&resolved.path) {
                continue;
            }
            match hash_file_via_handle(&resolved) {
                Ok(Some(digest)) => {
                    if let Some(prev) = recorded.get(rel) {
                        if prev != &digest {
                            stale.push(rel.clone());
                            // 刷新基线摘要，避免后续正常续跑在文件未再次改动时无限重复告警。
                            newly_recorded.insert(rel.clone(), digest);
                        }
                    } else {
                        newly_recorded.insert(rel.clone(), digest);
                    }
                }
                Ok(None) | Err(()) => {
                    if recorded.contains_key(rel) {
                        stale.push(rel.clone());
                    }
                }
            }
        }
        (stale, newly_recorded)
    }

    fn resolve_or_create_space_locked(
        &self,
        st: &mut RuntimeState,
        spec: &super::model::TaskSpec,
    ) -> Result<String, TaskError> {
        if let Some(ref requested) = spec.space {
            let requested_lower = requested.to_lowercase();
            if let Some(found) = st
                .spaces
                .iter()
                .find(|s| s.space_id == *requested || s.name.to_lowercase() == requested_lower)
            {
                if found.archived {
                    return Err(TaskError::Conflict("space is archived".to_owned()));
                }
                return Ok(found.space_id.clone());
            }
            let now = now_iso();
            let space = TaskSpace {
                policy: None,
                space_id: format!("spc_{}", short_id()),
                name: requested.clone(),
                description: None,
                default_root: Some(spec.root.clone()),
                default_cwd_rel: (!spec.cwd.is_empty()).then(|| spec.cwd.clone()),
                default_out_of_scope: Vec::new(),
                default_max_handoffs: None,
                default_max_revisions: None,
                default_timeout_sec: None,
                guardrails: Vec::new(),
                archived: false,
                created_at: now.clone(),
                updated_at: now,
            };
            let id = space.space_id.clone();
            st.spaces.push(space);
            st.pending.spaces = true;
            return Ok(id);
        }
        // Match existing non-archived space by root + cwd if any.
        let cwd_opt = (!spec.cwd.is_empty()).then(|| spec.cwd.clone());
        if let Some(found) = st.spaces.iter().find(|s| {
            !s.archived
                && s.default_root.as_deref() == Some(spec.root.as_str())
                && s.default_cwd_rel == cwd_opt
        }) {
            return Ok(found.space_id.clone());
        }
        Ok(DEFAULT_SPACE_ID.to_owned())
    }

    fn rollback_claim(&self, task_id: &str) {
        let mut st = self.write_state();
        st.preparing.remove(task_id);
        if let Some(record) = st.tasks.get_mut(task_id)
            && record.status == AgentTaskStatus::Claimed
        {
            record.status = AgentTaskStatus::Queued;
            record.worker = None;
            record.claimed_worker_target = None;
            record.to = Some(TaskEndpoint::agent(None));
            if let Some(run) = record.cli_executions.last_mut()
                && run.handoff == record.handoff_count
                && !run.delivered
            {
                run.claimed = false;
                run.worker_id = None;
            }
            self.push_event(
                record,
                "claim_rolled_back",
                "system",
                Some(record.status),
                None,
            );
            record.updated_at = now_iso();
            let _ = self.finish(st);
        }
    }

    // All task writers, including expiration and dependency reconciliation,
    // must enter through this gate. Condvar waiting releases the state mutex.
    fn write_state(&self) -> MutexGuard<'_, RuntimeState> {
        self.metadata_idle
            .wait_while(self.state.lock().unwrap(), |s| s.metadata_busy)
            .unwrap()
    }

    fn begin_metadata_io(&self, mut st: MutexGuard<'_, RuntimeState>) -> MetadataIoGuard<'_> {
        st.metadata_busy = true;
        drop(st);
        MetadataIoGuard {
            runtime: self,
            active: true,
        }
    }

    fn current_state(&self) -> MutexGuard<'_, RuntimeState> {
        self.expire_if_needed(self.write_state())
    }

    fn wait_state<'a>(
        &'a self,
        st: MutexGuard<'a, RuntimeState>,
        remaining: Duration,
    ) -> MutexGuard<'a, RuntimeState> {
        let now = chrono::Utc::now().timestamp_millis();
        let until_next_timer = st
            .tasks
            .values()
            .flat_map(|t| [t.expires_at_ms(), t.unclaimed_alert_due_at_ms()])
            .flatten()
            .min()
            .map(|ms| Duration::from_millis(ms.saturating_sub(now).max(0) as u64));
        let retry_backoff = st
            .expire_retry_after
            .and_then(|until| until.checked_duration_since(Instant::now()));
        let effective_timer =
            until_next_timer.map(|t| retry_backoff.map_or(t, |backoff| t.max(backoff)));
        let (guard, _) = self
            .changed
            .wait_timeout(st, remaining.min(effective_timer.unwrap_or(remaining)))
            .unwrap();
        self.expire_if_needed(
            self.metadata_idle
                .wait_while(guard, |s| s.metadata_busy)
                .unwrap(),
        )
    }

    fn expire_if_needed<'a>(
        &'a self,
        mut st: MutexGuard<'a, RuntimeState>,
    ) -> MutexGuard<'a, RuntimeState> {
        if st
            .expire_retry_after
            .is_some_and(|until| Instant::now() < until)
        {
            return st;
        }
        let now_ms = chrono::Utc::now().timestamp_millis();
        let now_sec = now_ms / 1000;
        let mut changed = false;
        for record in st.tasks.values_mut() {
            if record.expires_at_ms().is_some_and(|ms| ms <= now_ms) {
                let (status, event, reason) = if record.status == AgentTaskStatus::AwaitingApproval
                {
                    (AgentTaskStatus::Expired, "expired", "approval timed out")
                } else {
                    (
                        AgentTaskStatus::TimedOut,
                        "timed_out",
                        "task timed out without worker activity",
                    )
                };
                record.status = status;
                record.approval_expires_at_ms = None;
                record.terminal_reason = Some(reason.into());
                record.updated_at = now_iso();
                self.push_event(
                    record,
                    event,
                    "system:timer",
                    Some(status),
                    Some(reason.into()),
                );
                changed = true;
            } else if record.queued_unclaimed_stale_at(now_sec)
                && record.unclaimed_alerted_at.as_deref() != Some(record.updated_at.as_str())
            {
                record.unclaimed_alerted_at = Some(record.updated_at.clone());
                self.push_event(
                    record,
                    "queued_unclaimed_timeout",
                    "system:timer",
                    None,
                    Some("queued without claim beyond threshold".to_owned()),
                );
                changed = true;
            }
        }
        if changed {
            let res = self.finish(st);
            let mut st = self.write_state();
            st.expire_retry_after = if res.is_err() {
                Some(Instant::now() + Duration::from_secs(5))
            } else {
                None
            };
            return st;
        }
        st.expire_retry_after = None;
        st
    }

    fn space_restored(&self, st: &mut RuntimeState, id: &str) {
        for t in st
            .tasks
            .values_mut()
            .filter(|t| t.space_id == id && !t.archived)
        {
            t.updated_at = now_iso();
            self.push_event(t, "space_restored", "desktop:local", None, None);
        }
    }

    fn record_initial_block(&self, t: &mut TaskRecord) {
        if t.status == AgentTaskStatus::BlockedByDependency {
            self.push_event(
                t,
                "blocked_by_dependency",
                "system:dependencies",
                Some(t.status),
                t.terminal_reason.clone(),
            );
        }
    }

    fn push_event(
        &self,
        record: &mut TaskRecord,
        kind: &str,
        actor: &str,
        status: Option<AgentTaskStatus>,
        detail: Option<String>,
    ) {
        record.event_seq += 1;
        let event = TaskEvent {
            seq: record.event_seq,
            ts: now_iso(),
            kind: kind.to_owned(),
            actor: actor.to_owned(),
            status,
            detail,
        };
        if status.is_some() {
            record.last_status_event_kind = Some(kind.to_owned());
        }
        record.pending_events.push(event);
    }

    fn bump_locked(&self, st: &mut RuntimeState) {
        self.bump_locked_inner(st, true);
    }

    fn bump_locked_inner(&self, st: &mut RuntimeState, reconcile_dependents: bool) {
        if reconcile_dependents {
            self.reconcile_dependents_locked(st);
        }
        let previous = st.change_seq;
        st.pending.previous_cursor = previous;
        for task in st
            .tasks
            .values_mut()
            .filter(|t| !t.pending_events.is_empty())
        {
            if task.status.is_terminal() {
                task.host_restarted_stale = false;
                task.auto_continue_pending = false;
                task.managed_cli_session = false;
                task.managed_cli_awaiting_claim = false;
                task.managed_cli_run_seq = 0;
            }
            if task.direction == TaskDirection::AgentToMuse
                && let Some(result) = task.latest_result.as_mut()
            {
                result.status = task.status;
            }
            if task.status != AgentTaskStatus::Queued {
                task.unclaimed_alerted_at = None;
            }
            let prev_change_seq = task.last_change_seq;
            st.change_seq += 1;
            task.last_change_seq = st.change_seq;
            let events = std::mem::take(&mut task.pending_events);
            let enters_or_refreshes_queue = task.status == AgentTaskStatus::Queued
                && events.iter().any(|e| {
                    e.status == Some(AgentTaskStatus::Queued)
                        || matches!(
                            e.kind.as_str(),
                            "routing_overridden" | "space_restored" | "restored"
                        )
                });
            if enters_or_refreshes_queue {
                task.queued_seq = task.last_change_seq;
            } else if task.queued_seq == 0
                && prev_change_seq > 0
                && (task.status == AgentTaskStatus::Queued
                    || events.iter().any(|e| e.kind == "claimed"))
            {
                task.queued_seq = prev_change_seq;
            }
            if events
                .iter()
                .any(|e| matches!(e.kind.as_str(), "plan_submitted" | "result_submitted"))
            {
                task.active_review_seq = task.last_change_seq;
            }
            if events.iter().any(|e| is_decision_event(&e.kind)) {
                task.last_decision_seq = task.last_change_seq;
            }
            let baseline = events
                .iter()
                .any(|e| {
                    matches!(
                        e.kind.as_str(),
                        "claimed" | "worktree_preserved" | "worktree_prepared"
                    )
                })
                .then(|| st.baselines.get(&task.task_id).cloned())
                .flatten();
            st.pending.tasks.push((task.clone(), events, baseline));
        }
        if previous == st.change_seq {
            st.change_seq += 1;
        }
    }

    fn finish_view(
        &self,
        st: MutexGuard<'_, RuntimeState>,
        id: &str,
    ) -> Result<AgentTaskStatusView, TaskError> {
        self.finish_view_for(st, id, None)
    }

    fn finish_view_for(
        &self,
        mut st: MutexGuard<'_, RuntimeState>,
        id: &str,
        viewer: Option<&TaskVisibility<'_>>,
    ) -> Result<AgentTaskStatusView, TaskError> {
        self.bump_locked(&mut st);
        let mut view = status_view_of(
            &st.tasks[id],
            &st.tasks,
            chrono::Utc::now().timestamp_millis(),
        );
        if let Some(v) = viewer {
            v.filter_status(&mut view, &st);
        }
        self.flush(st)?;
        Ok(view)
    }

    fn finish(&self, mut st: MutexGuard<'_, RuntimeState>) -> Result<(), TaskError> {
        self.bump_locked(&mut st);
        self.flush(st)
    }

    /// 供降级逐条撤销路径使用：跳过依赖级联传播，避免把同批中被锁定的后代拉入当前祖先的单条落盘事务。
    fn finish_without_reconcile(
        &self,
        mut st: MutexGuard<'_, RuntimeState>,
    ) -> Result<(), TaskError> {
        self.bump_locked_inner(&mut st, false);
        self.flush(st)
    }

    // 在持有状态锁期间执行全有或全无（all-or-nothing）本地 JSON 事务落盘：
    // - 每个任务先以可回滚方式追加 events.jsonl，再原子替换 meta.json，确保任一文件被锁时不产生状态/事件错位；
    // - 多任务联动、spaces.json 或 idempotency-index.json 任一步失败时，按 LIFO 逆序回滚磁盘与全部内存态；
    // - watch 通道推送、Condvar 唤醒与 on_change 回调均在释放状态锁后执行，避免读取方持借用阻塞状态锁或重入死锁。
    fn flush(&self, mut st: MutexGuard<'_, RuntimeState>) -> Result<(), TaskError> {
        enum DiskUndo {
            Events(EventsUndo),
            TaskMeta {
                task_id: String,
                prev: Option<TaskRecord>,
            },
            Baseline {
                task_id: String,
                prev: Option<GitBaseline>,
            },
            Plan {
                task_id: String,
                prev: Option<TaskPlan>,
            },
            Result {
                task_id: String,
                prev: Option<TaskResult>,
            },
            Spaces,
            Idempotency,
        }

        let writes = std::mem::take(&mut st.pending);
        let memory_only_commit = writes.tasks.is_empty() && !writes.spaces && !writes.index;
        if memory_only_commit {
            let cursor = st.change_seq;
            let cursor_res = self.store.save_cursor(cursor);
            drop(st);
            self.notify_after_commit(cursor);
            return cursor_res.map_err(TaskError::Internal);
        }

        let mut undo_log: Vec<DiskUndo> = Vec::new();
        let mut committed_batch: Vec<(String, TaskRecord, Option<GitBaseline>)> = Vec::new();
        let tx_res: Result<(), String> = (|| {
            for (task, events, baseline) in &writes.tasks {
                let id = &task.task_id;
                let prev_task = st.committed_tasks.get(id).cloned();
                if let Some(base) = baseline {
                    let prev_base = st.committed_baselines.get(id).cloned();
                    self.store.save_baseline(id, base)?;
                    undo_log.push(DiskUndo::Baseline {
                        task_id: id.clone(),
                        prev: prev_base,
                    });
                }
                if let Some(plan) = &task.plan
                    && events.iter().any(|e| e.kind.starts_with("plan_"))
                {
                    let prev_plan = prev_task.as_ref().and_then(|t| t.plan.clone());
                    self.store.save_plan(id, plan)?;
                    undo_log.push(DiskUndo::Plan {
                        task_id: id.clone(),
                        prev: prev_plan,
                    });
                }
                if let Some(res) = &task.latest_result
                    && events.iter().any(|e| e.status.is_some())
                {
                    let prev_res = prev_task.as_ref().and_then(|t| t.latest_result.clone());
                    self.store.save_result(id, res)?;
                    undo_log.push(DiskUndo::Result {
                        task_id: id.clone(),
                        prev: prev_res,
                    });
                }
                if let Some(ev_undo) = self.store.append_events_rollbackable(id, events)? {
                    undo_log.push(DiskUndo::Events(ev_undo));
                }
                self.store.save_task_meta(task)?;
                undo_log.push(DiskUndo::TaskMeta {
                    task_id: id.clone(),
                    prev: prev_task,
                });
                committed_batch.push((id.clone(), task.clone(), baseline.clone()));
            }
            if writes.spaces {
                self.store.save_spaces(&st.spaces)?;
                undo_log.push(DiskUndo::Spaces);
            }
            if writes.index {
                self.store.save_idempotency(&st.idempotency)?;
                undo_log.push(DiskUndo::Idempotency);
            }
            Ok(())
        })();

        if let Err(err) = tx_res {
            while let Some(step) = undo_log.pop() {
                match step {
                    DiskUndo::Idempotency => {
                        let _ = self.store.save_idempotency(&st.committed_idempotency);
                    }
                    DiskUndo::Spaces => {
                        let _ = self.store.save_spaces(&st.committed_spaces);
                    }
                    DiskUndo::TaskMeta { task_id, prev } => {
                        if let Some(old) = prev {
                            let _ = self.store.save_task_meta(&old);
                        } else {
                            self.store.remove_uncommitted_task_dir(&task_id);
                        }
                    }
                    DiskUndo::Events(ev_undo) => ev_undo.rollback(),
                    DiskUndo::Result { task_id, prev } => {
                        if let Some(old) = prev {
                            let _ = self.store.save_result(&task_id, &old);
                        } else {
                            self.store.remove_task_aux_file(&task_id, "result.json");
                        }
                    }
                    DiskUndo::Plan { task_id, prev } => {
                        if let Some(old) = prev {
                            let _ = self.store.save_plan(&task_id, &old);
                        } else {
                            self.store.remove_task_aux_file(&task_id, "plan.json");
                        }
                    }
                    DiskUndo::Baseline { task_id, prev } => {
                        if let Some(old) = prev {
                            let _ = self.store.save_baseline(&task_id, &old);
                        } else {
                            self.store
                                .remove_task_aux_file(&task_id, "git-baseline.json");
                        }
                    }
                }
            }
            for (task, _, _) in writes.tasks {
                let id = task.task_id;
                if let Some(prev) = st.committed_tasks.get(&id).cloned() {
                    st.tasks.insert(id.clone(), prev);
                } else {
                    st.tasks.remove(&id);
                }
                if let Some(prev_base) = st.committed_baselines.get(&id).cloned() {
                    st.baselines.insert(id, prev_base);
                } else {
                    st.baselines.remove(&id);
                }
            }
            if writes.spaces {
                st.spaces = st.committed_spaces.clone();
            }
            if writes.index {
                st.idempotency = st.committed_idempotency.clone();
            }
            if writes.short_code_seq {
                st.short_code_seq = st.committed_short_code_seq;
            }
            st.change_seq = writes.previous_cursor;
            drop(st);
            return Err(TaskError::Internal(err));
        }

        let committed_at = Instant::now();
        for (id, task, baseline) in committed_batch {
            if task.status == AgentTaskStatus::Claimed {
                st.hook_claims.entry(id.clone()).or_insert(committed_at);
            } else if task.status == AgentTaskStatus::Queued || task.status.is_terminal() {
                st.hook_claims.remove(&id);
            }
            st.committed_tasks.insert(id.clone(), task);
            if let Some(base) = baseline {
                st.committed_baselines.insert(id, base);
            }
        }
        if writes.spaces {
            st.committed_spaces = st.spaces.clone();
        }
        if writes.index {
            st.committed_idempotency = st.idempotency.clone();
        }
        if writes.short_code_seq {
            st.committed_short_code_seq = st.short_code_seq;
            // short-code-seq.json 是单调高水位缓存：任务 meta.json 与 idempotency 已落盘成功，
            // 重启时会自动从所有任务的 short_code 恢复最大值；因此该缓存偶发写盘失败不应把已创建任务误报为失败。
            let _ = self.store.save_short_code_seq(st.short_code_seq);
        }

        let cursor = st.change_seq;
        // cursor.json 为单调游标缓存（重启时由所有任务 last_change_seq 最大值兜底恢复）。
        let _ = self.store.save_cursor(cursor);
        drop(st);
        self.notify_after_commit(cursor);
        Ok(())
    }

    fn notify_after_commit(&self, cursor: u64) {
        self.events_tx.send_if_modified(|cur| {
            if cursor > *cur {
                *cur = cursor;
                true
            } else {
                false
            }
        });
        self.changed.notify_all();
        if let Some(cb) = self.on_change.get() {
            cb();
        }
    }

    fn detail_view_of(&self, record: &TaskRecord) -> TaskDetailView {
        self.detail_view_of_with_sync_hint(record, false)
    }

    fn detail_view_of_memory_only(&self, record: &TaskRecord) -> TaskDetailView {
        let handoff_dir = self.store.handoff_dir(&record.task_id);
        self.build_task_detail_view(
            record,
            handoff_dir,
            Vec::new(),
            false,
            TaskDiskUsage::default(),
            Vec::new(),
        )
    }

    fn detail_view_of_fast_list(&self, record: &TaskRecord) -> TaskDetailView {
        let handoff_dir = self.store.handoff_dir(&record.task_id);
        let handoff_files = self.store.scan_handoff_files(&record.task_id);
        let wt_unmerged = self.cached_worktree_has_unmerged(record);
        let events = self.store.read_events(&record.task_id);
        self.build_task_detail_view(
            record,
            handoff_dir,
            handoff_files,
            wt_unmerged,
            TaskDiskUsage::default(),
            events,
        )
    }

    fn detail_view_of_with_sync_hint(
        &self,
        record: &TaskRecord,
        already_verified_not_merged: bool,
    ) -> TaskDetailView {
        let handoff_dir = self.store.handoff_dir(&record.task_id);
        let handoff_files = self.store.scan_handoff_files(&record.task_id);
        let wt_unmerged = record.managed_worktree.as_ref().is_some_and(|wt| {
            git_ops::worktree_has_unmerged_changes_checked(wt, already_verified_not_merged)
        });
        if record.managed_worktree.is_some() {
            self.record_worktree_unmerged_cache(record, wt_unmerged);
        }
        let wt_dir = record
            .managed_worktree
            .as_ref()
            .filter(|w| !w.cleaned)
            .map(|w| w.worktree_dir.as_path());
        let disk_usage = self.store.compute_task_disk_usage(&record.task_id, wt_dir);
        let events = self.store.read_events(&record.task_id);
        self.build_task_detail_view(
            record,
            handoff_dir,
            handoff_files,
            wt_unmerged,
            disk_usage,
            events,
        )
    }

    fn build_task_detail_view(
        &self,
        record: &TaskRecord,
        handoff_dir: PathBuf,
        handoff_files: Vec<HandoffFileEntry>,
        wt_unmerged: bool,
        disk_usage: TaskDiskUsage,
        events: Vec<TaskEvent>,
    ) -> TaskDetailView {
        let policy = effective_policy_for_space(&self.state.lock().unwrap(), &record.space_id);
        let now_sec = chrono::Utc::now().timestamp();
        TaskDetailView {
            needs_attention: record.needs_attention_at(now_sec),
            attention_reason: record.attention_reason_at(now_sec).map(str::to_owned),
            space_default_worker: record.space_default_worker,
            effective_acceptance_mode: policy.acceptance_mode,
            effective_require_plan_review: record.spec.require_plan_review
                || policy.force_plan_review,
            result_ack_required: record.result_ack_required,
            result_acked_at: record.result_acked_at.clone(),
            target_worker: record.spec.target_worker,
            effective_target_worker: record.effective_target_worker(),
            routing_generation: record.routing_generation,
            routing_override: record.routing_override,
            task_id: record.task_id.clone(),
            previous_attempt: record.previous_attempt.clone(),
            short_code: record.short_code.clone(),
            failed_attempts: record.failed_attempts.clone(),
            failed_attempts_dropped: record.failed_attempts_dropped,
            side_effects: record.side_effects.clone(),
            side_effects_dropped: record.side_effects_dropped,
            irreversible_side_effects_dropped: record.irreversible_side_effects_dropped,
            handoff_count: record.handoff_count,
            max_handoffs: record.max_handoffs,
            host_restarted_stale: record.host_restarted_stale,
            direction: record.direction,
            from: record.effective_from(),
            to: record.effective_to(),
            messages: record.messages.clone(),
            last_change_seq: record.last_change_seq,
            active_review_seq: record.effective_review_seq(),
            muse_ack_note: record.muse_ack_note.clone(),
            muse_acked_at: record.muse_acked_at.clone(),
            muse_result: record.muse_result.clone(),
            inherited_from_task_id: record.inherited_from_task_id.clone(),
            space_id: record.space_id.clone(),
            token_id: record.token_id.clone(),
            token_label: record.token_label.clone(),
            spec: record.spec.clone(),
            spec_hash: record.spec_hash.clone(),
            status: record.status,
            workspace_mode: record.workspace_mode,
            source_cwd: clean_display_path(&record.source_cwd),
            effective_cwd: clean_display_path(&record.effective_cwd),
            handoff_dir: clean_display_path(&handoff_dir),
            handoff_files,
            worktree_branch: record.managed_worktree.as_ref().map(|w| w.branch.clone()),
            worktree_merged: record.managed_worktree.as_ref().is_some_and(|w| w.merged),
            worktree_cleaned: record.managed_worktree.as_ref().is_some_and(|w| w.cleaned),
            worktree_has_unmerged: wt_unmerged,
            archived: record.archived,
            archived_at: record.archived_at.clone(),
            disk_usage,
            worker: record.worker.clone(),
            revision: record.revision,
            event_seq: record.event_seq,
            approved_by: record.approved_by.clone(),
            plan: record.plan.clone(),
            clarifications: record.clarifications.clone(),
            assistant_advices: record.assistant_advices.clone(),
            revisions: record.revisions.clone(),
            latest_result: record.latest_result.clone().map(|mut res| {
                res.self_reported_usage =
                    crate::core::cli_model::sanitize_public_usage(res.self_reported_usage);
                res
            }),
            advice_eval_count: record.advice_eval_count,
            auto_continue_count: record.auto_continue_count,
            auto_continue_pending: record.auto_continue_pending,
            last_claim_drift_notices: record.last_claim_drift_notices.clone(),
            last_claim_stale_context_refs: record.last_claim_stale_context_refs.clone(),
            terminal_reason: record.terminal_reason.clone(),
            events,
            created_at: record.created_at.clone(),
            updated_at: record.updated_at.clone(),
        }
    }

    fn audit_event(
        &self,
        client_ip: &str,
        principal: Option<&AgentPrincipal>,
        method: &str,
        endpoint: &str,
        path: Option<&str>,
        code: u16,
        detail: Option<&str>,
    ) {
        if let Some(sink) = self.audit.get() {
            sink.record_task_audit(AuditEntry {
                ts: now_iso(),
                client: client_ip.to_owned(),
                method: method.to_owned(),
                endpoint: Some(endpoint.to_owned()),
                authed: principal.is_some(),
                root: None,
                path: path.map(str::to_owned),
                code,
                bytes: None,
                search_backend: None,
                search_ms: None,
                token_id: principal.map(|p| p.token_id.clone()),
                token_name: principal.map(|p| p.display_label()),
                actor: principal.map(|p| format!("muse:{}", p.display_label())),
                error: (code >= 400).then(|| detail.unwrap_or("error").to_owned()),
            });
        }
    }
}

fn ensure_worker_owner(record: &TaskRecord, worker_id: &str) -> Result<(), TaskError> {
    let Some(owner) = record.worker.as_ref() else {
        return Err(TaskError::Conflict("task has not been claimed".to_owned()));
    };
    if owner.worker_id != worker_id {
        return Err(TaskError::Forbidden(
            "task is claimed by a different worker".to_owned(),
        ));
    }
    Ok(())
}

fn approval_view_of(record: &TaskRecord, now_ms: i64) -> TaskApprovalView {
    approval_view_with_policy(record, now_ms, false)
}

fn approval_view_with_policy(
    record: &TaskRecord,
    now_ms: i64,
    force_plan_review: bool,
) -> TaskApprovalView {
    let expires_in_sec = record
        .approval_expires_at_ms
        .map(|exp| ((exp - now_ms).max(0) / 1000) as u64)
        .unwrap_or(0);
    TaskApprovalView {
        target_worker: record.spec.target_worker,
        effective_target_worker: record.effective_target_worker(),
        routing_generation: record.routing_generation,
        direction: record.direction,
        from: record.effective_from(),
        to: record.effective_to(),
        task_id: record.task_id.clone(),
        short_code: record.short_code.clone(),
        space_id: record.space_id.clone(),
        title: record.spec.title.clone(),
        goal: record.spec.goal.clone(),
        root: record.spec.root.clone(),
        cwd: record.spec.cwd.clone(),
        token_id: record.token_id.clone(),
        token_label: record.token_label.clone(),
        spec_hash: record.spec_hash.clone(),
        acceptance_count: record.spec.acceptance_criteria.len(),
        out_of_scope_count: record.spec.out_of_scope.len(),
        workspace_mode: record.workspace_mode,
        require_plan_review: record.spec.require_plan_review
            || (force_plan_review && record.direction == TaskDirection::MuseToAgent),
        created_at: record.created_at.clone(),
        expires_in_sec,
    }
}

fn status_view_of(
    record: &TaskRecord,
    tasks: &HashMap<String, TaskRecord>,
    now_ms: i64,
) -> AgentTaskStatusView {
    let approval_hint = (record.status == AgentTaskStatus::AwaitingApproval).then(|| {
        let expires_in_sec = record
            .approval_expires_at_ms
            .map(|exp| ((exp - now_ms).max(0) / 1000) as u64)
            .unwrap_or(0);
        TaskApprovalHint {
            task_id: record.task_id.clone(),
            spec_hash: record.spec_hash.clone(),
            expires_in_sec,
        }
    });
    let pending_question = (record.status == AgentTaskStatus::NeedsInput)
        .then(|| {
            record
                .clarifications
                .iter()
                .rev()
                .find(|q| q.answer.is_none())
                .cloned()
        })
        .flatten();
    let drift_warnings = record
        .latest_result
        .as_ref()
        .map(|r| r.git_evidence.drift_warnings.clone())
        .unwrap_or_default();
    let depends_on = record
        .spec
        .depends_on
        .iter()
        .filter(|id| {
            tasks
                .get(*id)
                .is_some_and(|t| t.visible_for(&record.token_id))
        })
        .cloned()
        .collect();
    // 逆向交接的正文本就是交给 Muse 的内容；其他方向维持原有公开范围。
    let handoff = record
        .latest_result
        .as_ref()
        .filter(|_| record.direction == TaskDirection::AgentToMuse);
    AgentTaskStatusView {
        needs_attention: record.needs_attention_at(now_ms / 1000),
        attention_reason: record.attention_reason_at(now_ms / 1000).map(str::to_owned),
        target_worker: record.spec.target_worker,
        result_ack_required: record.result_ack_required,
        result_acked_at: record.result_acked_at.clone(),
        effective_target_worker: record.effective_target_worker(),
        routing_generation: record.routing_generation,
        task_id: record.task_id.clone(),
        previous_attempt: record.previous_attempt.clone(),
        short_code: record.short_code.clone(),
        failed_attempts: record.failed_attempts.clone(),
        failed_attempts_dropped: record.failed_attempts_dropped,
        side_effects: record.side_effects.clone(),
        side_effects_dropped: record.side_effects_dropped,
        irreversible_side_effects_dropped: record.irreversible_side_effects_dropped,
        handoff_count: record.handoff_count,
        max_handoffs: record.max_handoffs,
        host_restarted_stale: record.host_restarted_stale,
        direction: record.direction,
        from: record.effective_from(),
        to: record.effective_to(),
        messages: record.messages.clone(),
        last_change_seq: record.last_change_seq,
        muse_ack_note: record.muse_ack_note.clone(),
        muse_acked_at: record.muse_acked_at.clone(),
        muse_result: record.muse_result.clone(),
        inherited_from_task_id: record.inherited_from_task_id.clone(),
        depends_on,
        space_id: record.space_id.clone(),
        status: record.status,
        spec_hash: record.spec_hash.clone(),
        workspace_mode: record.workspace_mode,
        revision: record.revision,
        max_revisions: record.spec.max_revisions,
        event_seq: record.event_seq,
        worker: record.worker.clone(),
        approval_hint,
        submitted_plan: record.plan.clone(),
        pending_question,
        assistant_advices: record.assistant_advices.clone(),
        latest_revision_feedback: record.revisions.last().cloned(),
        drift_warnings,
        terminal_reason: record.terminal_reason.clone(),
        respond_hint: record.muse_respond_hint(),
        summary: handoff.map(|r| r.summary.clone()),
        summary_truncated: handoff.map(|r| r.summary_truncated),
        handoff_files: handoff.map(|r| r.handoff_files.clone()),
        updated_at: record.updated_at.clone(),
    }
}

fn is_ephemeral_probe_client(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    matches!(
        lower.as_str(),
        "probe"
            | "ping"
            | "check"
            | "healthcheck"
            | "health-check"
            | "smoke"
            | "curl"
            | "wget"
            | "python"
            | "python-requests"
            | "node"
            | "test"
            | "test-client"
    ) || lower.ends_with("-probe")
        || lower.ends_with("_probe")
        || lower.ends_with("-check")
        || lower.ends_with("_check")
        || lower.ends_with("-healthcheck")
        || lower.contains("config-check")
}

fn build_boundary_notice(
    effective_cwd: &Path,
    handoff_dir: &Path,
    spec: &super::model::TaskSpec,
    space_guardrails: &[String],
    space_default_out_of_scope: &[String],
    require_plan: bool,
) -> String {
    let mut lines = vec![
        format!(
            "REMOTE TASK BOUNDARY: Make code changes strictly inside `{}`.",
            effective_cwd.display()
        ),
        format!(
            "HANDOFF ARTIFACTS: Write non-code deliverables (reports, screenshots, logs, summaries) into `{}` so the code repository stays clean.",
            handoff_dir.display()
        ),
        "Do NOT read or modify user credentials (~/.ssh, ~/.muse-bridge, browser profiles) or .git/hooks / .git/config.".to_owned(),
        "VERIFY BEFORE REPORTING: Cross-check actual git status/diff before releasing or submitting; record ruled-out failed_attempts, unverified items, and external side_effects.".to_owned(),
    ];
    if !spec.scope_paths.is_empty() {
        lines.push(format!(
            "Allowed scope_paths: {}",
            spec.scope_paths.join(", ")
        ));
    }
    let effective_out =
        merge_effective_out_of_scope(&spec.out_of_scope, space_default_out_of_scope);
    if !effective_out.is_empty() {
        lines.push(format!("Out of scope: {}", effective_out.join("; ")));
    }
    if !space_guardrails.is_empty() {
        lines.push(format!(
            "SPACE GUARDRAILS: {}",
            space_guardrails.join(" | ")
        ));
    }
    if require_plan {
        lines.push(
            "PLAN-FIRST GATE: Inspect code only, then call muselink_submit_plan and wait for approval before editing files."
                .to_owned(),
        );
    }
    lines.join("\n")
}

fn clean_display_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        return stripped.to_owned();
    }
    raw.into_owned()
}

fn hash_file_via_handle(
    resolved: &super::super::path_guard::Resolved,
) -> Result<Option<String>, ()> {
    let file = super::super::handle::read(resolved).map_err(|_| ())?;
    let meta = file.metadata().map_err(|_| ())?;
    if !meta.is_file() || meta.len() > MAX_CONTEXT_REF_HASH_BYTES {
        return Ok(None);
    }
    let mut reader = file.take(MAX_CONTEXT_REF_HASH_BYTES.saturating_add(1));
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 16 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|_| ())?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > MAX_CONTEXT_REF_HASH_BYTES {
            return Ok(None);
        }
        hasher.update(&buf[..n]);
    }
    Ok(Some(format!("sha256-{:x}", hasher.finalize())))
}

fn cap_claim_clarifications(
    items: &[ClarificationQuestion],
    answered_cap: usize,
) -> Vec<ClarificationQuestion> {
    let answered_indices: Vec<usize> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, q)| q.answer.is_some().then_some(idx))
        .collect();
    let keep_answered_from = answered_indices
        .len()
        .saturating_sub(answered_cap)
        .checked_sub(0)
        .map(|start| &answered_indices[start..])
        .unwrap_or(&[]);
    items
        .iter()
        .enumerate()
        .filter(|(idx, q)| q.answer.is_none() || keep_answered_from.contains(idx))
        .map(|(_, q)| q.clone())
        .collect()
}

fn worker_compatible_with_managed_tool(
    worker: &WorkerIdentity,
    managed_tool: Option<&str>,
) -> bool {
    let Some(tool) = managed_tool else {
        return true;
    };
    let kind_l = worker.worker_kind.to_ascii_lowercase();
    let name_l = worker
        .worker_name
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if kind_l.contains(tool)
        || name_l.contains(tool)
        || (tool == "antigravity" && (kind_l.contains("agy") || name_l.contains("agy")))
    {
        return true;
    }
    let explicitly_other = [
        "cursor",
        "antigravity",
        "windsurf",
        "cline",
        "roo",
        "copilot",
        "zed",
        "kiro",
        "trae",
        "opencode",
        "workbuddy",
        "codebuddy",
        "dsh",
        "deepseek-harness",
        "omp",
        "gemini",
        "qwen",
        "claude",
        "codex",
    ]
    .iter()
    .any(|brand| *brand != tool && (kind_l.contains(brand) || name_l.contains(brand)));
    !explicitly_other
}

fn relative_subpath_if_contained(child: &Path, parent: &Path) -> Option<String> {
    if super::super::access::reject_reparse_ancestors(child).is_err()
        || super::super::access::reject_reparse_ancestors(parent).is_err()
    {
        return None;
    }
    let child_can = std::fs::canonicalize(child).ok()?;
    let parent_can = std::fs::canonicalize(parent).ok()?;
    let rel = child_can.strip_prefix(&parent_can).ok()?;
    let rel_str = rel
        .to_string_lossy()
        .replace('\\', "/")
        .trim_matches('/')
        .to_owned();
    Some(rel_str)
}

fn scope_prefix_covered(candidate: &str, allowed_list: &[String]) -> bool {
    let norm = candidate.trim_start_matches("./").trim_matches('/');
    allowed_list.iter().any(|allowed| {
        let a = allowed.trim_start_matches("./").trim_matches('/');
        if a.is_empty() {
            return false;
        }
        #[cfg(windows)]
        {
            let norm_l = norm.to_ascii_lowercase();
            let a_l = a.to_ascii_lowercase();
            norm_l == a_l || norm_l.starts_with(&format!("{a_l}/"))
        }
        #[cfg(not(windows))]
        {
            norm == a || norm.starts_with(&format!("{a}/"))
        }
    })
}

fn strip_scope_prefix<'a>(norm: &'a str, rel_sub: &str) -> Option<&'a str> {
    let prefix = rel_sub.trim_matches('/');
    if prefix.is_empty() {
        return Some(norm);
    }
    #[cfg(windows)]
    {
        let norm_l = norm.to_ascii_lowercase();
        let prefix_l = format!("{}/", prefix.to_ascii_lowercase());
        if norm_l.starts_with(&prefix_l) {
            Some(&norm[prefix_l.len()..])
        } else {
            None
        }
    }
    #[cfg(not(windows))]
    {
        let prefix_s = format!("{prefix}/");
        norm.strip_prefix(&prefix_s)
    }
}

fn cap_subtask_scope_paths(
    child_scopes: &mut Vec<String>,
    parent_scopes: &[String],
    rel_sub: &str,
) -> Result<(), String> {
    if child_scopes.is_empty() {
        if rel_sub.is_empty() {
            *child_scopes = parent_scopes.to_vec();
            return Ok(());
        }
        if scope_prefix_covered(rel_sub, parent_scopes) {
            return Ok(());
        }
        let projected: Vec<String> = parent_scopes
            .iter()
            .filter_map(|p| {
                let norm = p.trim_start_matches("./").trim_matches('/');
                strip_scope_prefix(norm, rel_sub).map(str::to_owned)
            })
            .filter(|s| !s.is_empty())
            .collect();
        if projected.is_empty() {
            return Err("subtask cwd is outside parent scope_paths".to_owned());
        }
        *child_scopes = projected;
        return Ok(());
    }

    for scope in child_scopes.iter() {
        let combined = if rel_sub.is_empty() {
            scope.trim_start_matches("./").trim_matches('/').to_owned()
        } else {
            format!(
                "{rel_sub}/{}",
                scope.trim_start_matches("./").trim_matches('/')
            )
        };
        if !scope_prefix_covered(&combined, parent_scopes) {
            return Err("subtask scope_paths cannot exceed parent scope_paths".to_owned());
        }
    }
    Ok(())
}

fn short_id() -> String {
    token::generate().chars().take(12).collect()
}

#[cfg(test)]
mod tests {
    use super::super::model::AdviceStance;
    use super::*;
    use std::collections::BTreeMap;
    use std::process::Command;

    use crate::core::access::{AccessPolicy, GrantScope, ScopeMode};
    use crate::core::agent_tokens::AgentTokenScopes;
    use crate::profile::{ProfileKind, RuntimeProfile};

    fn run_git(cwd: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(args)
            .output()
            .expect("git must be installed");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn setup_test_env(
        inbox_mode: AgentTaskInboxMode,
    ) -> (PathBuf, PathBuf, Arc<AgentTaskRuntime>, AgentPrincipal) {
        let base = std::env::temp_dir().join(format!("muselink-at-test-{}", token::generate()));
        let home = base.join("home");
        let root_dir = base.join("workspace");
        let project_dir = root_dir.join("repo");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&project_dir).unwrap();

        run_git(&project_dir, &["init"]);
        run_git(
            &project_dir,
            &["config", "user.email", "test@muselink.local"],
        );
        run_git(&project_dir, &["config", "user.name", "MuseLink Test"]);
        std::fs::create_dir_all(project_dir.join("src")).unwrap();
        std::fs::write(project_dir.join("src/app.rs"), "fn main() {}\n").unwrap();
        std::fs::write(project_dir.join("README.md"), "# Demo\n").unwrap();
        run_git(&project_dir, &["add", "."]);
        run_git(&project_dir, &["commit", "-m", "initial commit"]);

        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: BTreeMap::from([("work".to_owned(), root_dir)]),
            network_roots: BTreeMap::new(),
            folder_grants: None,
            disks: None,
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
        };
        let profile = RuntimeProfile {
            kind: ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let (access, err) = AccessRuntime::open(&profile);
        assert!(err.is_none(), "access open failed: {err:?}");
        access.save_and_reconcile(policy, true, || {}).unwrap();

        let rt = AgentTaskRuntime::new(
            &home,
            true,
            WorkspaceMode::ManagedWorktree,
            inbox_mode,
            access,
        );
        let principal = AgentPrincipal {
            token_id: "tok_test_1".to_owned(),
            muse_name: Some("Landou".to_owned()),
            previous_muse_name: None,
            note: String::new(),
            token_hint: "mfa_test…1234".to_owned(),
            scopes: AgentTokenScopes {
                search: true,
                read: true,
                write: true,
                exec: false,
                agent_tasks: true,
            },
            agent_task_inbox_mode: inbox_mode,
            roots: None,
            ..Default::default()
        };
        (base, project_dir, rt, principal)
    }

    fn sample_req(idem: &str, mode: Option<WorkspaceMode>) -> AgentTaskSubmitRequest {
        AgentTaskSubmitRequest {
            target_worker: None,
            title: "Add helper function".to_owned(),
            goal: "Implement greeting helper in src/app.rs".to_owned(),
            root: "work".to_owned(),
            cwd: "repo".to_owned(),
            acceptance_criteria: vec!["src/app.rs contains greet()".to_owned()],
            out_of_scope: vec!["Do not touch README.md".to_owned()],
            scope_paths: vec!["src".to_owned()],
            context_refs: vec!["src/app.rs".to_owned()],
            instructions: Some("Keep changes minimal".to_owned()),
            require_plan_review: true,
            workspace_mode: mode,
            space: Some("Submachine".to_owned()),
            parent_task_id: None,
            depends_on: Vec::new(),
            timeout_sec: Some(600),
            max_revisions: Some(2),
            idempotency_key: idem.to_owned(),
        }
    }

    fn v075_request(key: &str) -> AgentTaskSubmitRequest {
        let mut req = sample_req(key, None);
        req.space = None;
        req.require_plan_review = false;
        req
    }

    fn v075_policy(mode: AcceptanceMode) -> SpacePolicy {
        SpacePolicy {
            workspace_mode: Some(WorkspaceMode::Inplace),
            acceptance_mode: Some(mode),
            ..Default::default()
        }
    }

    fn v075_deliver(rt: &AgentTaskRuntime, p: &AgentPrincipal, key: &str) -> TaskResult {
        let id = rt
            .submit_task(p, v075_request(key), "local")
            .unwrap()
            .1
            .task_id;
        rt.claim_task(&id, worker(), None).unwrap();
        rt.submit_result(&id, "worker-1", result_input()).unwrap()
    }

    #[test]
    fn v075_space_policy_inheritance_routing_snapshot_and_forced_plan() {
        use TargetWorker::{Antigravity, Claude, Codex};
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::StrictApproval);
        let space = rt.create_space("policy", None).unwrap();
        let sid = &space.space_id;
        let policy = SpacePolicy {
            inbox_mode: Some(AgentTaskInboxMode::NotifyDirect),
            workspace_mode: Some(WorkspaceMode::Inplace),
            default_worker: Some(Claude),
            acceptance_mode: Some(AcceptanceMode::User),
            force_plan_review: Some(true),
            disable_auto_cli: None,
        };
        assert!(matches!(
            rt.set_space_policy("missing", None),
            Err(TaskError::NotFound)
        ));
        rt.set_space_policy(sid, Some(policy.clone())).unwrap();
        let saved = rt
            .store
            .load_all()
            .0
            .into_iter()
            .find(|s| &s.space_id == sid)
            .unwrap();
        assert_eq!(saved.policy.as_ref(), Some(&policy));
        let effective = rt
            .snapshot()
            .spaces
            .into_iter()
            .find(|s| &s.space.space_id == sid)
            .unwrap()
            .effective_policy;
        assert_eq!(effective.inbox_mode, AgentTaskInboxMode::NotifyDirect);
        assert_eq!(effective.workspace_mode, WorkspaceMode::Inplace);
        assert_eq!(effective.default_worker, Some(Claude));
        assert_eq!(effective.acceptance_mode, AcceptanceMode::User);
        assert!(effective.force_plan_review);
        let mut req = v075_request("space");
        req.space = Some(sid.clone());
        let expected_hash = req.clone().validate().unwrap().compute_hash();
        let task = rt.submit_task(&p, req.clone(), "local").unwrap().1;
        assert_eq!(task.status, AgentTaskStatus::Queued);
        assert_eq!(task.workspace_mode, WorkspaceMode::Inplace);
        assert_eq!(task.target_worker, None);
        assert_eq!(task.effective_target_worker, Some(Claude));
        assert_eq!(task.spec_hash, expected_hash);
        let id = &task.task_id;
        let mut w = worker();
        w.worker_kind = "codex".into();
        assert!(matches!(
            rt.claim_task(id, w.clone(), None),
            Err(TaskError::Conflict(_))
        ));
        req.idempotency_key = "explicit".into();
        req.target_worker = Some("codex".into());
        req.workspace_mode = Some(WorkspaceMode::ExternalWorktree);
        let explicit = rt.submit_task(&p, req, "local").unwrap().1;
        assert_eq!(explicit.workspace_mode, WorkspaceMode::ExternalWorktree);
        assert_eq!(explicit.effective_target_worker, Some(Codex));
        let detail = rt.get_task_detail(&explicit.task_id).unwrap();
        let changed = rt
            .override_task_worker(
                &explicit.task_id,
                Some(Antigravity),
                detail.last_change_seq,
                "desktop",
            )
            .unwrap();
        assert_eq!(changed.effective_target_worker, Some(Antigravity));
        assert_eq!(changed.space_default_worker, Some(Claude));
        rt.set_space_policy(
            sid,
            Some(SpacePolicy {
                default_worker: Some(Codex),
                ..policy.clone()
            }),
        )
        .unwrap();
        assert_eq!(
            rt.get_task_detail(id).unwrap().effective_target_worker,
            Some(Claude)
        );
        rt.set_space_policy(DEFAULT_SPACE_ID, Some(policy)).unwrap();
        rt.move_task_to_space(id, DEFAULT_SPACE_ID).unwrap();
        rt.set_space_policy(
            DEFAULT_SPACE_ID,
            Some(SpacePolicy {
                force_plan_review: Some(true),
                ..Default::default()
            }),
        )
        .unwrap();
        let detail = rt.get_task_detail(id).unwrap();
        assert_eq!(detail.space_default_worker, Some(Claude));
        assert!(detail.effective_require_plan_review && !detail.spec.require_plan_review);
        assert!(rt.list_tasks_for_mcp(Some(DEFAULT_SPACE_ID), None)[0].require_plan_review);
        w.worker_kind = "claude".into();
        let claim = rt.claim_task(id, w, None).unwrap();
        assert_eq!(claim.status, AgentTaskStatus::Planning);
        assert!(claim.effective_require_plan_review && !claim.spec.require_plan_review);
        assert!(claim.boundary_notice.contains("PLAN-FIRST"));
        assert!(matches!(
            rt.submit_result(id, "worker-1", result_input()),
            Err(TaskError::Conflict(_))
        ));
        rt.submit_plan(
            id,
            "worker-1",
            PlanSubmitInput {
                summary: "inspect".into(),
                files_to_touch: vec![],
                risks: vec![],
            },
        )
        .unwrap();
        rt.reply_task(
            None,
            "desktop",
            id,
            reply(AgentTaskReplyAction::ApprovePlan),
        )
        .unwrap();
        assert_eq!(
            rt.submit_result(id, "worker-1", result_input())
                .unwrap()
                .status,
            AgentTaskStatus::AwaitingReview
        );
        assert!(
            rt.set_space_policy(sid, Some(SpacePolicy::default()))
                .unwrap()
                .policy
                .is_none()
        );
        let inherited = effective_policy_for_space(&rt.current_state(), sid);
        assert_eq!(inherited.inbox_mode, AgentTaskInboxMode::StrictApproval);
        assert_eq!(inherited.workspace_mode, WorkspaceMode::ManagedWorktree);
        assert_eq!(inherited.acceptance_mode, AcceptanceMode::Muse);
        assert!(!inherited.force_plan_review);
        assert_eq!(inherited.default_worker, None);
        rt.set_space_archived(sid, true).unwrap();
        assert!(matches!(
            rt.set_space_policy(sid, None),
            Err(TaskError::Conflict(_))
        ));
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn v075_clean_auto_accept_and_desktop_ack_survive_restart() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let token = &p.token_id;
        rt.set_space_policy(
            DEFAULT_SPACE_ID,
            Some(v075_policy(AcceptanceMode::AutoWhenClean)),
        )
        .unwrap();
        let result = v075_deliver(&rt, &p, "clean");
        let id = &result.task_id;
        assert_eq!(
            result.status,
            AgentTaskStatus::Completed,
            "{:?}",
            result.git_evidence
        );
        assert_eq!(evaluate_auto_accept_gate(&result, &[], 0), Ok(()));
        let detail = rt.get_task_detail(id).unwrap();
        assert!(detail.result_ack_required && detail.result_acked_at.is_none());
        let events = detail.events;
        assert_eq!(events[events.len() - 2].kind, "result_submitted");
        assert_eq!(events.last().unwrap().kind, "auto_accepted");
        assert_eq!(
            events.last().unwrap().actor,
            "policy:auto_accept_when_clean"
        );
        rt.set_space_policy(DEFAULT_SPACE_ID, Some(v075_policy(AcceptanceMode::User)))
            .unwrap();
        let manual = v075_deliver(&rt, &p, "manual");
        rt.reply_task(
            None,
            "desktop",
            &manual.task_id,
            reply(AgentTaskReplyAction::Accept),
        )
        .unwrap();
        let pending = rt.pending_results(token, None, None);
        assert_eq!(pending["total_pending"], 2);
        assert_eq!(rt.pending_results(token, None, Some(1))["has_more"], true);
        assert_eq!(
            rt.pending_results(token, Some("other"), None)["total_pending"],
            0
        );
        assert_eq!(rt.pending_results("other", None, None)["total_pending"], 0);
        for item in pending["pending_results"].as_array().unwrap() {
            assert_eq!(item["auto_accepted"], item["task_id"] == *id);
            assert_eq!(item["summary"], "Reviewed output");
            assert!(item["completed_at"].is_string());
        }
        let access = rt.access.clone();
        let restart = || {
            AgentTaskRuntime::new(
                &base.join("home"),
                true,
                WorkspaceMode::ManagedWorktree,
                AgentTaskInboxMode::NotifyDirect,
                access.clone(),
            )
        };
        drop(rt);
        let rt = restart();
        assert_eq!(rt.pending_results(token, None, None), pending);
        let feed = rt
            .inspect_tasks(
                token,
                &TaskQuery {
                    needs_attention: true,
                    ..Default::default()
                },
                true,
            )
            .unwrap();
        assert_eq!(feed["needs_attention_count"], 2);
        for item in feed["items"].as_array().unwrap() {
            assert_eq!(item["pending_result_ack"], true);
            assert_eq!(item["result_summary"], "Reviewed output");
            assert!(item["result_acked_at"].is_null());
            assert_eq!(item["available_actions"][0], "result_ack");
        }
        assert!(!rt.current_state().tasks[id].needs_local_attention());
        let ack = rt.ack_result(token, id, Some("seen")).unwrap();
        assert_eq!(ack["already_acked"], false);
        drop(rt);
        let rt = restart();
        let duplicate = rt.ack_result(token, id, None).unwrap();
        assert_eq!(duplicate["already_acked"], true);
        assert_eq!(duplicate["result_acked_at"], ack["result_acked_at"]);
        assert_eq!(
            rt.store
                .read_events(id)
                .iter()
                .filter(|e| e.kind == "result_acked")
                .count(),
            1
        );
        assert_eq!(rt.pending_results(token, None, None)["total_pending"], 1);
        assert!(!rt.current_state().tasks[id].needs_attention());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn v075_legacy_completed_and_muse_accept_never_flood() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let token = &p.token_id;
        let mut req = v075_request("legacy");
        req.workspace_mode = Some(WorkspaceMode::Inplace);
        let id = rt.submit_task(&p, req, "local").unwrap().1.task_id;
        let mut old = rt.current_state().tasks[&id].clone();
        old.status = AgentTaskStatus::Completed;
        rt.store.save_task_meta(&old).unwrap();
        let raw = serde_json::to_value(&old).unwrap();
        for field in [
            "space_default_worker",
            "result_ack_required",
            "result_acked_at",
            "auto_accepted",
            "completed_at",
        ] {
            assert!(raw.get(field).is_none());
        }
        let access = rt.access.clone();
        drop(rt);
        let rt = AgentTaskRuntime::new(
            &base.join("home"),
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::NotifyDirect,
            access,
        );
        let (spaces, tasks, _, _) = rt.store.load_all();
        assert!(
            spaces
                .iter()
                .any(|s| s.space_id == DEFAULT_SPACE_ID && s.policy.is_none())
        );
        assert!(!tasks[&id].needs_attention());
        assert!(!tasks[&id].result_ack_required && tasks[&id].result_acked_at.is_none());
        assert_eq!(tasks[&id].space_default_worker, None);
        let review = v075_deliver(&rt, &p, "muse");
        let done = rt
            .reply_task(
                Some(token),
                "muse",
                &review.task_id,
                reply(AgentTaskReplyAction::Accept),
            )
            .unwrap();
        assert!(!done.result_ack_required && done.result_acked_at.is_some());
        assert_eq!(rt.pending_results(token, None, None)["total_pending"], 0);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn v075_auto_accept_fallback_all_reasons_and_truncation() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        rt.set_space_policy(
            DEFAULT_SPACE_ID,
            Some(v075_policy(AcceptanceMode::AutoWhenClean)),
        )
        .unwrap();
        let id = rt
            .submit_task(&p, v075_request("fallback"), "local")
            .unwrap()
            .1
            .task_id;
        rt.claim_task(&id, worker(), None).unwrap();
        let mut input = result_input();
        let passed = ChecklistItem {
            criterion: "test".into(),
            status: ChecklistStatus::Passed,
            evidence: "pass".into(),
            source: Default::default(),
        };
        input.checklist = vec![passed.clone(); 25];
        input.checklist[24].status = ChecklistStatus::Blocked;
        let effect = SideEffectRecord {
            action: "post".into(),
            target: "sample".into(),
            reversible: Some(false),
            recorded_by: None,
            recorded_at: None,
        };
        input.side_effects = vec![effect.clone(); 13];
        for item in input.side_effects.iter_mut().take(12) {
            item.reversible = Some(true);
        }
        let result = rt.submit_result(&id, "worker-1", input).unwrap();
        assert_eq!(result.status, AgentTaskStatus::AwaitingReview);
        let events = rt.store.read_events(&id);
        assert_eq!(events[events.len() - 2].kind, "result_submitted");
        assert_eq!(events.last().unwrap().kind, "auto_accept_fallback");
        assert_eq!(
            events.last().unwrap().detail.as_deref(),
            Some("checklist_not_passed, irreversible_side_effects")
        );
        assert!(evaluate_auto_accept_gate(&result, &[], 0).is_ok());
        let record = rt.current_state().tasks[&id].clone();
        let cases = [
            "git_unavailable",
            "evidence_incomplete",
            "evidence_incomplete",
            "preexisting_dirty_baseline",
            "drift_warnings_present",
            "sensitive_paths_touched",
            "out_of_scope_paths_touched",
            "unverified_items_present",
            "checklist_not_passed",
            "checklist_not_passed",
            "irreversible_side_effects",
            "irreversible_side_effects",
            "irreversible_side_effects",
        ];
        for (idx, reason) in cases.into_iter().enumerate() {
            let mut r = result.clone();
            let mut existing_effects: Vec<SideEffectRecord> = Vec::new();
            let mut dropped_irrev = 0u32;
            let git = &mut r.git_evidence;
            match idx {
                0 => git.git_available = false,
                1 => git.evidence_complete = None,
                2 => git.evidence_complete = Some(false),
                3 => git.preexisting_dirty_files.push("dirty.txt".into()),
                4 => git.drift_warnings.push("secret".into()),
                5 => git.sensitive_paths_touched.push("secret".into()),
                6 => git.out_of_scope_paths_touched.push("secret".into()),
                7 => r.unverified.push("secret".into()),
                8 => r.checklist[0].status = ChecklistStatus::Failed,
                9 => r.checklist[0].status = ChecklistStatus::Blocked,
                10 => r.side_effects.push(effect.clone()),
                11 => existing_effects.push(effect.clone()),
                _ => dropped_irrev = 1,
            }
            let mut task = record.clone();
            let gate = evaluate_auto_accept_gate(&r, &existing_effects, dropped_irrev);
            assert_eq!(gate, Err(vec![reason]));
            rt.apply_auto_accept(&mut task, &mut r, gate);
            assert_eq!(task.status, AgentTaskStatus::AwaitingReview);
            assert_eq!(r.status, AgentTaskStatus::AwaitingReview);
            assert!(!task.result_ack_required);
            let event = task.pending_events.last().unwrap();
            assert_eq!(event.kind, "auto_accept_fallback");
            assert_eq!(event.status, Some(AgentTaskStatus::AwaitingReview));
            assert_eq!(event.actor, "policy:auto_accept_when_clean");
            assert_eq!(event.detail.as_deref(), Some(reason));
        }
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn p3_auto_accept_blocks_historical_irreversible_and_dirty_baseline() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        rt.set_space_policy(
            DEFAULT_SPACE_ID,
            Some(v075_policy(AcceptanceMode::AutoWhenClean)),
        )
        .unwrap();
        // Prior revision recorded irreversible side effect; next revision omits it.
        let (_, view) = rt
            .submit_task(&p, v075_request("irrev-history"), "local")
            .unwrap();
        let id = view.task_id;
        rt.claim_task(&id, worker(), None).unwrap();
        let mut irrev_res = result_input();
        irrev_res.checklist = vec![ChecklistItem {
            criterion: "ok".into(),
            status: ChecklistStatus::Failed,
            evidence: String::new(),
            source: Default::default(),
        }];
        irrev_res.side_effects = vec![SideEffectRecord {
            action: "drop table".into(),
            target: "db".into(),
            reversible: Some(false),
            recorded_by: None,
            recorded_at: None,
        }];
        rt.submit_result(&id, "worker-1", irrev_res).unwrap();
        rt.reply_task(
            Some(&p.token_id),
            "muse",
            &id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::RequestRevision,
                message: Some("retry".into()),
                failed_criteria: vec![],
                selected_option_index: None,
                stance: None,
                referenced_guardrails: vec![],
                suggested_options: vec![],
                expected_review_seq: None,
            },
        )
        .unwrap();
        let second = rt.submit_result(&id, "worker-1", result_input()).unwrap();
        assert_eq!(second.status, AgentTaskStatus::AwaitingReview);
        let detail = rt.get_task_detail(&id).unwrap();
        assert!(
            detail
                .events
                .last()
                .and_then(|e| e.detail.as_deref())
                .is_some_and(|d| d.contains("irreversible_side_effects"))
        );

        // Dropped irreversible side effect count also blocks auto-accept.
        let (_, view2) = rt
            .submit_task(&p, v075_request("irrev-dropped"), "local")
            .unwrap();
        let id2 = view2.task_id;
        rt.claim_task(&id2, worker(), None).unwrap();
        rt.write_state()
            .tasks
            .get_mut(&id2)
            .unwrap()
            .irreversible_side_effects_dropped = 1;
        let res2 = rt.submit_result(&id2, "worker-1", result_input()).unwrap();
        assert_eq!(res2.status, AgentTaskStatus::AwaitingReview);

        // Preexisting dirty file in repo blocks auto-accept even if modified again.
        let repo = base.join("workspace/repo");
        std::fs::write(repo.join("dirty.txt"), "initial\n").unwrap();
        std::process::Command::new("git")
            .args(["add", "dirty.txt"])
            .current_dir(&repo)
            .status()
            .unwrap();
        std::process::Command::new("git")
            .args(["commit", "-m", "add dirty"])
            .current_dir(&repo)
            .status()
            .unwrap();
        std::fs::write(repo.join("dirty.txt"), "preexisting dirty\n").unwrap();
        let (_, view3) = rt
            .submit_task(&p, v075_request("dirty-base"), "local")
            .unwrap();
        let id3 = view3.task_id;
        rt.claim_task(&id3, worker(), None).unwrap();
        std::fs::write(repo.join("dirty.txt"), "modified again\n").unwrap();
        let res3 = rt.submit_result(&id3, "worker-1", result_input()).unwrap();
        assert_eq!(res3.status, AgentTaskStatus::AwaitingReview);
        assert!(
            rt.get_task_detail(&id3)
                .unwrap()
                .events
                .last()
                .and_then(|e| e.detail.as_deref())
                .is_some_and(|d| d.contains("preexisting_dirty_baseline"))
        );

        // ManagedWorktree isolates from main-checkout uncommitted edits: a clean worktree task still auto-accepts.
        let mut wt_req = v075_request("managed-wt-dirty-main");
        wt_req.workspace_mode = Some(WorkspaceMode::ManagedWorktree);
        let (_, view4) = rt.submit_task(&p, wt_req, "local").unwrap();
        let id4 = view4.task_id;
        let claimed4 = rt.claim_task(&id4, worker(), None).unwrap();
        let src_dir = PathBuf::from(&claimed4.effective_cwd).join("src");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(src_dir.join("clean_wt.txt"), "worktree edit\n").unwrap();
        let res4 = rt.submit_result(&id4, "worker-1", result_input()).unwrap();
        assert_eq!(
            res4.status,
            AgentTaskStatus::Completed,
            "clean ManagedWorktree should auto-accept even when main checkout has preexisting dirty files"
        );

        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn p4_managed_worktree_auto_accept_source_drift_matrix() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        rt.set_space_policy(
            DEFAULT_SPACE_ID,
            Some(v075_policy(AcceptanceMode::AutoWhenClean)),
        )
        .unwrap();
        let repo = base.join("workspace/repo");
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        std::fs::write(repo.join("old.txt"), "v1\n").unwrap();
        git(&["add", "old.txt"]);
        git(&["commit", "-m", "add old"]);
        std::fs::write(repo.join("old.txt"), "preexisting-old\n").unwrap();
        std::fs::write(repo.join("draft.txt"), "preexisting-draft\n").unwrap();

        let run_wt_task = |key: &str, mutate_source: &dyn Fn()| -> (AgentTaskStatus, String) {
            let mut req = v075_request(key);
            req.workspace_mode = Some(WorkspaceMode::ManagedWorktree);
            let (_, view) = rt.submit_task(&p, req, "local").unwrap();
            let id = view.task_id;
            let claimed = rt.claim_task(&id, worker(), None).unwrap();
            let src_dir = PathBuf::from(&claimed.effective_cwd).join("src");
            std::fs::create_dir_all(&src_dir).unwrap();
            std::fs::write(src_dir.join("work.txt"), format!("{key}\n")).unwrap();
            mutate_source();
            let res = rt.submit_result(&id, "worker-1", result_input()).unwrap();
            let detail = rt
                .get_task_detail(&id)
                .unwrap()
                .events
                .last()
                .and_then(|e| e.detail.clone())
                .unwrap_or_default();
            (res.status, detail)
        };

        // 1. Untouched preexisting dirty tracked + untracked files -> still auto-accepts cleanly.
        let (st1, _) = run_wt_task("wt-untouched", &|| {});
        assert_eq!(st1, AgentTaskStatus::Completed);

        // 2. Preexisting dirty tracked file modified in-place -> blocked (drift_warnings_present).
        let (st2, d2) = run_wt_task("wt-modify-tracked", &|| {
            std::fs::write(repo.join("old.txt"), "overwritten-old\n").unwrap();
        });
        assert_eq!(st2, AgentTaskStatus::AwaitingReview);
        assert!(d2.contains("drift_warnings_present"), "{d2}");

        // 3. Preexisting untracked file modified in-place -> blocked (drift_warnings_present).
        let (st3, d3) = run_wt_task("wt-modify-untracked", &|| {
            std::fs::write(repo.join("draft.txt"), "overwritten-draft\n").unwrap();
        });
        assert_eq!(st3, AgentTaskStatus::AwaitingReview);
        assert!(d3.contains("drift_warnings_present"), "{d3}");

        // 4. Preexisting dirty tracked file reverted -> blocked (drift_warnings_present).
        let (st4, d4) = run_wt_task("wt-revert-tracked", &|| {
            git(&["checkout", "--", "old.txt"]);
        });
        assert_eq!(st4, AgentTaskStatus::AwaitingReview);
        assert!(d4.contains("drift_warnings_present"), "{d4}");

        // 5. Primary repo HEAD moves (leaving clean working tree) -> blocked (drift_warnings_present).
        std::fs::remove_file(repo.join("draft.txt")).unwrap();
        let (st5, d5) = run_wt_task("wt-head-move", &|| {
            std::fs::write(repo.join("head_move.txt"), "commit\n").unwrap();
            git(&["add", "head_move.txt"]);
            git(&["commit", "-m", "advance head"]);
        });
        assert_eq!(st5, AgentTaskStatus::AwaitingReview);
        assert!(d5.contains("drift_warnings_present"), "{d5}");

        // 6a. New dirty file added in primary repo -> blocked (drift_warnings_present).
        let (st6a, d6a) = run_wt_task("wt-new-dirty", &|| {
            std::fs::write(repo.join("new.txt"), "unexpected\n").unwrap();
        });
        assert_eq!(st6a, AgentTaskStatus::AwaitingReview);
        assert!(d6a.contains("drift_warnings_present"), "{d6a}");

        // 6b. Missing source_dirty_fingerprint in baseline -> fail-closed (evidence_incomplete).
        let mut req6b = v075_request("wt-missing-fp");
        req6b.workspace_mode = Some(WorkspaceMode::ManagedWorktree);
        let (_, view6b) = rt.submit_task(&p, req6b, "local").unwrap();
        let id6b = view6b.task_id;
        let claimed6b = rt.claim_task(&id6b, worker(), None).unwrap();
        let src6b = PathBuf::from(&claimed6b.effective_cwd).join("src");
        std::fs::create_dir_all(&src6b).unwrap();
        std::fs::write(src6b.join("work.txt"), "fp-missing\n").unwrap();
        if let Some(b) = rt.write_state().baselines.get_mut(&id6b) {
            b.source_dirty_fingerprint = None;
        }
        let res6b = rt.submit_result(&id6b, "worker-1", result_input()).unwrap();
        assert_eq!(res6b.status, AgentTaskStatus::AwaitingReview);
        let d6b = rt
            .get_task_detail(&id6b)
            .unwrap()
            .events
            .last()
            .and_then(|e| e.detail.clone())
            .unwrap_or_default();
        assert!(d6b.contains("evidence_incomplete"), "{d6b}");

        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn p4_worktree_unmerged_cache_evicts_oldest_instead_of_clearing() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let mut req = v075_request("cache-evict-wt");
        req.workspace_mode = Some(WorkspaceMode::ManagedWorktree);
        let (_, view) = rt.submit_task(&p, req, "local").unwrap();
        let claimed = rt.claim_task(&view.task_id, worker(), None).unwrap();
        let wt_state = rt
            .state
            .lock()
            .unwrap()
            .tasks
            .get(&view.task_id)
            .unwrap()
            .managed_worktree
            .clone()
            .unwrap();
        assert!(PathBuf::from(&claimed.effective_cwd).is_dir());

        let base_template = rt
            .state
            .lock()
            .unwrap()
            .tasks
            .get(&view.task_id)
            .unwrap()
            .clone();
        let start = Instant::now() - Duration::from_secs(10);
        {
            let mut cache = rt.worktree_unmerged_cache.lock().unwrap();
            for i in 0..WORKTREE_UNMERGED_CACHE_MAX_ENTRIES {
                cache.insert(
                    format!("old-{i}"),
                    WorktreeUnmergedCacheEntry {
                        change_seq: 1,
                        merged: false,
                        cleaned: false,
                        has_unmerged: false,
                        checked_at: start + Duration::from_millis(i as u64),
                    },
                );
            }
        }
        for i in 0..2 {
            let mut rec = base_template.clone();
            rec.task_id = format!("new-{i}");
            rec.managed_worktree = Some(wt_state.clone());
            rt.record_worktree_unmerged_cache(&rec, true);
        }
        let cache = rt.worktree_unmerged_cache.lock().unwrap();
        assert_eq!(cache.len(), WORKTREE_UNMERGED_CACHE_MAX_ENTRIES);
        assert!(!cache.contains_key("old-0"));
        assert!(!cache.contains_key("old-1"));
        assert!(cache.contains_key("old-2"));
        assert!(cache.contains_key("new-0"));
        assert!(cache.contains_key("new-1"));
        drop(cache);

        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn phase4_07_custom_slug_rejects_builtins_and_probes() {
        assert_eq!(
            normalize_custom_mcp_slug("__Acme... Studio_v2--").as_deref(),
            Some("acme-studio_v2")
        );
        assert_eq!(
            normalize_custom_mcp_slug(&"a".repeat(32)).unwrap().len(),
            32
        );
        for input in [
            "",
            "a",
            "7zip",
            "---",
            "cursor",
            "Codex",
            "dsh",
            "Claude Code",
            "DeepSeek Harness",
            "openai_codex",
            "oh-my-pi",
            "wget",
            "health-check",
            "My Probe",
            "curl",
            "test-client",
            "Cursor/1.0.0",
            &"a".repeat(33),
        ] {
            assert!(normalize_custom_mcp_slug(input).is_none(), "{input}");
        }
    }

    #[test]
    fn p4_mcp_raw_input_rejects_control_char_and_truncation_spoofing() {
        let (base, _, rt, _) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let padded = format!("dsh{}x", " ".repeat(45));
        rt.record_mcp_client_activity_with_eligibility(Some("ds\0h"), None, None, true, true);
        rt.record_mcp_client_activity_with_eligibility(None, None, Some("ds\0h"), true, true);
        rt.record_mcp_client_activity_with_eligibility(
            Some(&padded),
            None,
            Some(&padded),
            true,
            true,
        );
        assert!(
            rt.connected_mcp_workers().is_empty(),
            "control-char or truncated spoofed names must not resolve to TargetWorker::Dsh"
        );
        assert!(rt.snapshot().connected_mcp_workers.is_empty());

        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn p4b_expired_mcp_client_not_resurrected_by_truncated_worker_identity() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        // Register a real Dsh client, then age it past the 30-minute TTL.
        rt.record_mcp_client_activity_with_eligibility(Some("dsh"), None, Some("dsh"), true, true);
        assert_eq!(rt.connected_mcp_workers(), vec![TargetWorker::Dsh]);
        rt.backdate_mcp_client_for_test("dsh", "2020-01-01T00:00:00Z");
        assert!(rt.connected_mcp_workers().is_empty());

        // 49-char worker_kind claiming an untargeted task must be rejected before claim validation truncates it.
        let (_, v1) = rt
            .submit_task(&p, v075_request("p4b-kind-spoof"), "local")
            .unwrap();
        let bad_kind = format!("dsh{}x", " ".repeat(45));
        let mut w1 = worker();
        w1.worker_kind = bad_kind;
        w1.worker_name = None;
        let err = rt.claim_task(&v1.task_id, w1, None);
        assert!(
            err.is_ok(),
            "untargeted claim with non-matching 49-char kind should still pass validate <= 64 without truncating to 'dsh'"
        );
        assert!(rt.connected_mcp_workers().is_empty());

        // Long worker_name whose first 80 chars truncate to "dsh" must not resurrect expired Dsh either.
        let (_, v2) = rt
            .submit_task(&p, v075_request("p4b-name-spoof"), "local")
            .unwrap();
        let mut w2 = worker();
        w2.worker_id = "worker-2".into();
        w2.worker_kind = "custom".into();
        w2.worker_name = Some(format!("dsh{}x", " ".repeat(77)));
        rt.claim_task(&v2.task_id, w2, None).unwrap();
        assert!(
            rt.connected_mcp_workers().is_empty(),
            "expired Dsh must not be resurrected by display-truncated worker_kind/worker_name"
        );

        // Legacy active task with no pre-resolved claimed_worker_target (e.g. old 48-char truncated record)
        // must not resurrect an expired Dsh client either.
        let (_, v3) = rt
            .submit_task(&p, v075_request("p4c-legacy-no-enum"), "local")
            .unwrap();
        let mut w3 = worker();
        w3.worker_id = "worker-3".into();
        w3.worker_kind = "dsh".into();
        w3.worker_name = None;
        rt.claim_task(&v3.task_id, w3, None).unwrap();
        if let Some(t) = rt.write_state().tasks.get_mut(&v3.task_id) {
            t.claimed_worker_target = None;
        }
        assert!(
            rt.connected_mcp_workers().is_empty(),
            "legacy task without claimed_worker_target must not resurrect expired Dsh"
        );

        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn p4b_reused_worktree_missing_baseline_fails_closed() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        rt.set_space_policy(
            DEFAULT_SPACE_ID,
            Some(v075_policy(AcceptanceMode::AutoWhenClean)),
        )
        .unwrap();
        let mut req = v075_request("p4b-missing-baseline-reuse");
        req.workspace_mode = Some(WorkspaceMode::ManagedWorktree);
        let (_, view) = rt.submit_task(&p, req, "local").unwrap();
        let id = view.task_id;
        let claimed = rt.claim_task(&id, worker(), None).unwrap();
        let src_dir = PathBuf::from(&claimed.effective_cwd).join("src");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(src_dir.join("work.txt"), "hello\n").unwrap();
        rt.release_claim(&id, "worker-1", "handoff", None).unwrap();

        // Simulate lost/corrupted git-baseline.json on disk followed by restart recovery.
        let baseline_path = rt.task_dir_for_test(&id).join("git-baseline.json");
        assert!(
            baseline_path.is_file(),
            "git-baseline.json must exist before removal"
        );
        std::fs::remove_file(&baseline_path).unwrap();

        let reopened = AgentTaskRuntime::new(
            &base.join("home"),
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::NotifyDirect,
            rt.access_for_test().clone(),
        );
        reopened.claim_task(&id, worker(), None).unwrap();
        let res = reopened
            .submit_result(&id, "worker-1", result_input())
            .unwrap();
        assert_eq!(res.status, AgentTaskStatus::AwaitingReview);
        let detail = reopened
            .get_task_detail(&id)
            .unwrap()
            .events
            .last()
            .and_then(|e| e.detail.clone())
            .unwrap_or_default();
        assert!(detail.contains("evidence_incomplete"), "{detail}");

        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn p3_update_space_with_policy_is_atomic_and_decide_approval_error_codes() {
        let (base, _root, rt, p) = setup_test_env(AgentTaskInboxMode::StrictApproval);
        let sp = rt.create_space("atomic-space", Some("old desc")).unwrap();
        rt.rename_space(&sp.space_id, "atomic-space", Some(true))
            .unwrap();
        let err = rt
            .update_space_with_policy(
                &sp.space_id,
                Some("new-name"),
                Some("new desc"),
                Some(v075_policy(AcceptanceMode::User)),
                true,
            )
            .unwrap_err();
        assert!(err.message().contains("archived"), "{err}");
        let after = rt
            .snapshot()
            .spaces
            .into_iter()
            .find(|s| s.space.space_id == sp.space_id)
            .unwrap();
        assert_eq!(after.space.name, "atomic-space");
        assert_eq!(after.space.description.as_deref(), Some("old desc"));

        // P2-10: real state-driven decide_approval error messages for expired/archived/disabled.
        let (_, view) = rt
            .submit_task(&p, v075_request("exp-approval"), "local")
            .unwrap();
        rt.write_state()
            .tasks
            .get_mut(&view.task_id)
            .unwrap()
            .status = AgentTaskStatus::Expired;
        let exp_err = rt
            .decide_approval(&view.task_id, true, "remote_web", None)
            .unwrap_err();
        assert!(exp_err.message().contains("expired"), "{exp_err}");

        let (_, view_arch) = rt
            .submit_task(&p, v075_request("arch-approval"), "local")
            .unwrap();
        rt.set_task_archived(&view_arch.task_id, true).unwrap();
        let arch_err = rt
            .decide_approval(&view_arch.task_id, true, "remote_web", None)
            .unwrap_err();
        assert!(arch_err.message().contains("archived"), "{arch_err}");

        let (_, view_dis) = rt
            .submit_task(&p, v075_request("dis-approval"), "local")
            .unwrap();
        rt.set_enabled(false);
        let dis_err = rt
            .decide_approval(&view_dis.task_id, true, "remote_web", None)
            .unwrap_err();
        assert!(dis_err.message().contains("disabled"), "{dis_err}");

        // P2-07: Two tokens targeting the same space name stay isolated on tasks/acks.
        rt.set_enabled(true);
        let p_b = AgentPrincipal {
            token_id: "tok_test_b".to_owned(),
            ..p.clone()
        };
        let sp_shared = rt.create_space("shared-policy-space", None).unwrap();
        rt.set_space_policy(&sp_shared.space_id, Some(v075_policy(AcceptanceMode::User)))
            .unwrap();
        let mut req_a = v075_request("shared-a");
        req_a.space = Some("shared-policy-space".into());
        let mut req_b = v075_request("shared-b");
        req_b.space = Some("shared-policy-space".into());
        let (_, ta) = rt.submit_task(&p, req_a, "local").unwrap();
        let (_, tb) = rt.submit_task(&p_b, req_b, "local").unwrap();
        assert_eq!(ta.space_id, tb.space_id);
        assert!(rt.get_status_for(&p_b.token_id, &ta.task_id).is_err());
        assert!(rt.ack_result(&p_b.token_id, &ta.task_id, None).is_err());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn v075_batch_accept_preserves_order_and_skips_invalid_without_writes() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        rt.set_space_policy(DEFAULT_SPACE_ID, Some(v075_policy(AcceptanceMode::User)))
            .unwrap();
        let a = v075_deliver(&rt, &p, "first").task_id;
        let b = v075_deliver(&rt, &p, "second").task_id;
        let queued = rt
            .submit_task(&p, v075_request("queued"), "local")
            .unwrap()
            .1
            .task_id;
        let archived = rt
            .submit_task(&p, v075_request("archived"), "local")
            .unwrap()
            .1
            .task_id;
        rt.set_task_archived(&archived, true).unwrap();
        let deleting = v075_deliver(&rt, &p, "deleting").task_id;
        rt.write_state().deleting.insert(deleting.clone());
        let item = |id: &str| {
            let detail = rt.get_task_detail(id);
            BatchAcceptItem {
                task_id: id.into(),
                expected_space_id: detail
                    .as_ref()
                    .map_or_else(|| DEFAULT_SPACE_ID.into(), |d| d.space_id.clone()),
                expected_change_seq: detail.map_or(0, |d| d.last_change_seq),
            }
        };
        assert!(serde_json::from_str::<BatchAcceptItem>(r#"{"task_id":"only"}"#).is_err());
        assert!(matches!(
            rt.batch_accept_tasks(&[], "desktop", None),
            Err(TaskError::Invalid(_))
        ));
        assert!(matches!(
            rt.batch_accept_tasks(&vec![item(&a); 51], "desktop", None),
            Err(TaskError::Invalid(_))
        ));
        let ids: Vec<BatchAcceptItem> = [
            b.clone(),
            queued,
            archived,
            a.clone(),
            b.clone(),
            "absent".into(),
            deleting,
        ]
        .into_iter()
        .map(|id| item(&id))
        .collect();
        let out = rt.batch_accept_tasks(&ids, "desktop", Some("ok")).unwrap();
        assert_eq!(out.accepted_ids, [b, a]);
        assert_eq!(
            out.skipped
                .iter()
                .map(|s| s.reason.as_str())
                .collect::<Vec<_>>(),
            [
                "not_awaiting_review",
                "task_archived",
                "task_not_found",
                "task_being_deleted"
            ]
        );
        for id in &out.accepted_ids {
            let t = rt.get_task_detail(id).unwrap();
            assert_eq!(t.status, AgentTaskStatus::Completed);
            assert_eq!(t.latest_result.unwrap().status, AgentTaskStatus::Completed);
            assert!(t.result_ack_required && t.result_acked_at.is_none());
            assert_eq!(t.events.last().unwrap().kind, "accepted");
        }
        let cursor = rt.store.load_cursor();
        assert!(
            rt.batch_accept_tasks(&ids, "desktop", None)
                .unwrap()
                .accepted_ids
                .is_empty()
        );
        assert_eq!(rt.store.load_cursor(), cursor);
        assert_eq!(
            rt.pending_results(&p.token_id, None, None)["total_pending"],
            2
        );

        // P1-05: snapshot checks skip moved spaces and re-delivered tasks.
        let moved = v075_deliver(&rt, &p, "moved");
        let moved_seq = rt.get_task_detail(&moved.task_id).unwrap().last_change_seq;
        let other_space = rt.create_space("other", None).unwrap();
        rt.move_task_to_space(&moved.task_id, &other_space.space_id)
            .unwrap();
        let redelivered = v075_deliver(&rt, &p, "redelivered");
        let old_seq = rt
            .get_task_detail(&redelivered.task_id)
            .unwrap()
            .last_change_seq;
        rt.reply_task(
            Some(&p.token_id),
            "muse",
            &redelivered.task_id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::RequestRevision,
                message: Some("more changes".into()),
                failed_criteria: vec![],
                selected_option_index: None,
                stance: None,
                referenced_guardrails: vec![],
                suggested_options: vec![],
                expected_review_seq: None,
            },
        )
        .unwrap();
        rt.submit_result(&redelivered.task_id, "worker-1", result_input())
            .unwrap();
        let snap_out = rt
            .batch_accept_tasks(
                &[
                    BatchAcceptItem {
                        task_id: moved.task_id.clone(),
                        expected_space_id: DEFAULT_SPACE_ID.into(),
                        expected_change_seq: moved_seq,
                    },
                    BatchAcceptItem {
                        task_id: redelivered.task_id.clone(),
                        expected_space_id: DEFAULT_SPACE_ID.into(),
                        expected_change_seq: old_seq,
                    },
                ],
                "desktop",
                None,
            )
            .unwrap();
        assert!(snap_out.accepted_ids.is_empty());
        assert_eq!(
            snap_out
                .skipped
                .iter()
                .map(|s| s.reason.as_str())
                .collect::<Vec<_>>(),
            ["space_changed", "task_changed"]
        );
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn p2_override_preserves_approval_and_rejects_stale_or_active_changes() {
        use TargetWorker::{Claude, Codex};
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let mut request = sample_req("override", Some(WorkspaceMode::ManagedWorktree));
        request.target_worker = Some("claude".into());
        request.require_plan_review = false;
        let id = rt.submit_task(&p, request, "127.0.0.1").unwrap().1.task_id;
        let original = rt.get_task_detail(&id).unwrap();
        let mut identity = worker();
        identity.worker_kind = "codex".into();
        assert!(
            matches!(rt.claim_task(&id,identity.clone(),None),Err(TaskError::Conflict(reason)) if reason.contains("targeted to 'claude'"))
        );
        assert!(!rt.store.worktree_path_for(&id).exists());
        assert_eq!(
            rt.get_task_detail(&id).unwrap().event_seq,
            original.event_seq
        );
        let changed = rt
            .override_task_worker(&id, Some(Codex), original.last_change_seq, "desktop:local")
            .unwrap();
        assert_eq!(changed.spec, original.spec);
        assert_eq!(changed.spec_hash, original.spec_hash);
        assert_eq!(changed.target_worker, Some(Claude));
        assert_eq!(changed.effective_target_worker, Some(Codex));
        assert_eq!(changed.routing_generation, 1);
        assert_eq!(changed.events.last().unwrap().kind, "worker_overridden");
        assert_eq!(
            rt.current_state().tasks[&id].routing_override_by.as_deref(),
            Some("desktop:local")
        );
        assert!(
            matches!(rt.override_task_worker(&id,None,original.last_change_seq,"desktop:local"),
            Err(TaskError::Conflict(reason)) if reason=="task changed; refresh and retry")
        );
        rt.claim_task(&id, identity, None).unwrap();
        let running = rt.get_task_detail(&id).unwrap();
        assert_eq!(running.status, AgentTaskStatus::Running);
        assert!(
            matches!(rt.override_task_worker(&id,None,running.last_change_seq,"desktop:local"),
            Err(TaskError::Conflict(reason)) if reason.contains("stop or requeue"))
        );
        assert_eq!(rt.get_task_detail(&id).unwrap().routing_generation, 1);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn full_lifecycle_worktree_plan_clarify_drift_and_revision_escalation() {
        let (base, project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::StrictApproval);

        // 1. Submit task -> awaits approval & invisible to MCP.
        let (code, view) = rt
            .submit_task(&principal, sample_req("idem-1", None), "127.0.0.1")
            .unwrap();
        assert_eq!(code, 202);
        assert_eq!(view.status, AgentTaskStatus::AwaitingApproval);
        assert!(rt.list_tasks_for_mcp(None, None).is_empty());

        // Idempotent duplicate returns same task_id.
        let (_, dup) = rt
            .submit_task(&principal, sample_req("idem-1", None), "127.0.0.1")
            .unwrap();
        assert_eq!(dup.task_id, view.task_id);

        // 2. Approve -> visible in MCP inbox.
        let approved = rt
            .decide_approval(&view.task_id, true, "desktop:local", None)
            .unwrap();
        assert_eq!(approved.status, AgentTaskStatus::Queued);
        assert_eq!(rt.list_tasks_for_mcp(None, None).len(), 1);

        // 3. CAS claim: first succeeds, second conflicts.
        let w1 = WorkerIdentity {
            worker_kind: "antigravity".to_owned(),
            worker_id: "agy-1".to_owned(),
            worker_name: Some("Antigravity".to_owned()),
            worker_session_id: Some("conv-1".to_owned()),
            external_ref: None,
            identity_verified: true,
            identity_source: "spoofed".to_owned(),
        };
        let snap_queued = rt.snapshot();
        assert_eq!(snap_queued.queued_count, 1);
        assert_eq!(rt.attention_counts(), (1, 0));
        let claimed = rt.claim_task(&view.task_id, w1, None).unwrap();
        assert_eq!(claimed.status, AgentTaskStatus::Planning);
        let claimed_detail = rt.get_task_detail(&view.task_id).unwrap();
        let claimed_worker = claimed_detail.worker.unwrap();
        assert!(!claimed_worker.identity_verified);
        assert_eq!(claimed_worker.identity_source, "self_reported");
        assert_eq!(claimed.workspace_mode, WorkspaceMode::ManagedWorktree);
        assert_ne!(PathBuf::from(&claimed.effective_cwd), project_dir);
        assert!(
            PathBuf::from(&claimed.effective_cwd)
                .join("src/app.rs")
                .exists()
        );

        let w2 = WorkerIdentity {
            worker_kind: "orca".to_owned(),
            worker_id: "orca-bot-2".to_owned(),
            worker_name: None,
            worker_session_id: None,
            external_ref: None,
            identity_verified: false,
            identity_source: "self_reported".to_owned(),
        };
        assert!(matches!(
            rt.claim_task(&view.task_id, w2, None),
            Err(TaskError::Conflict(_))
        ));

        // 4. Plan-first submit & approve.
        let plan_view = rt
            .submit_plan(
                &view.task_id,
                "agy-1",
                PlanSubmitInput {
                    summary: "Add greet() to src/app.rs".to_owned(),
                    files_to_touch: vec!["src/app.rs".to_owned()],
                    risks: vec![],
                },
            )
            .unwrap();
        assert_eq!(plan_view.status, AgentTaskStatus::AwaitingPlanReview);

        let running_view = rt
            .reply_task(
                Some(&principal.token_id),
                "muse:Landou",
                &view.task_id,
                AgentTaskReplyRequest {
                    action: AgentTaskReplyAction::ApprovePlan,
                    message: Some("LGTM".to_owned()),
                    failed_criteria: vec![],
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(running_view.status, AgentTaskStatus::Running);

        // 5. Clarification pause & answer (verify recommended_index promotes option to index 0).
        let asked = rt
            .ask_clarification(
                &view.task_id,
                "agy-1",
                "Should greet return String?",
                vec!["No".to_owned(), "   ".to_owned(), "Yes".to_owned()],
                Some(2),
            )
            .unwrap();
        assert_eq!(asked.status, AgentTaskStatus::NeedsInput);
        let pq = asked
            .pending_question
            .as_ref()
            .expect("pending question should exist");
        assert_eq!(pq.options, vec!["Yes".to_owned(), "No".to_owned()]);
        assert_eq!(pq.recommended_index, Some(0));

        let answered = rt
            .reply_task(
                Some(&principal.token_id),
                "muse:Landou",
                &view.task_id,
                AgentTaskReplyRequest {
                    action: AgentTaskReplyAction::Answer,
                    message: Some("Yes, return String".to_owned()),
                    failed_criteria: vec![],
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(answered.status, AgentTaskStatus::Running);

        // 6. Modify files inside isolated worktree (including an out-of-scope & sensitive path to test drift detection).
        let wt_cwd = PathBuf::from(&claimed.effective_cwd);
        std::fs::write(
            wt_cwd.join("src/app.rs"),
            "fn main() {}\npub fn greet() -> String { \"hi\".into() }\n",
        )
        .unwrap();
        std::fs::write(wt_cwd.join("README.md"), "# Touched out of scope\n").unwrap();
        std::fs::create_dir_all(wt_cwd.join(".github")).unwrap();
        std::fs::write(wt_cwd.join(".github/ci.yml"), "name: test\n").unwrap();

        let result = rt
            .submit_result(
                &view.task_id,
                "agy-1",
                ResultSubmitInput {
                    summary: "Implemented greet()".to_owned(),
                    checklist: vec![ChecklistItem {
                        criterion: "src/app.rs contains greet()".to_owned(),
                        status: super::super::model::ChecklistStatus::Passed,
                        evidence: "Added pub fn greet()".to_owned(),
                        source: super::super::model::EvidenceSource::SelfReported,
                    }],
                    verification_runs: vec![VerificationRun {
                        command: "cargo test".to_owned(),
                        exit_code: 0,
                        summary: "ok".to_owned(),
                        source: super::super::model::EvidenceSource::SelfReported,
                    }],
                    external_ref: None,
                    self_reported_usage: None,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(result.status, AgentTaskStatus::AwaitingReview);
        assert!(result.git_evidence.git_available);
        assert!(
            result
                .git_evidence
                .task_changed_files
                .iter()
                .any(|f| f == "src/app.rs")
        );
        assert!(
            result
                .git_evidence
                .out_of_scope_paths_touched
                .iter()
                .any(|f| f == "README.md")
        );
        assert!(
            result
                .git_evidence
                .sensitive_paths_touched
                .iter()
                .any(|f| f == ".github/ci.yml")
        );
        assert!(!result.git_evidence.drift_warnings.is_empty());

        // Primary repo stayed untouched!
        assert_eq!(
            std::fs::read_to_string(project_dir.join("README.md")).unwrap(),
            "# Demo\n"
        );

        // 7. Request revisions until max_revisions (2) triggers escalation.
        let rev2 = rt
            .reply_task(
                Some(&principal.token_id),
                "muse:Landou",
                &view.task_id,
                AgentTaskReplyRequest {
                    action: AgentTaskReplyAction::RequestRevision,
                    message: Some("Revert README.md".to_owned()),
                    failed_criteria: vec!["Do not touch README.md".to_owned()],
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(rev2.status, AgentTaskStatus::Running);
        assert_eq!(rev2.revision, 2);

        rt.submit_result(
            &view.task_id,
            "agy-1",
            ResultSubmitInput {
                summary: "Second attempt".to_owned(),
                checklist: vec![],
                verification_runs: vec![],
                external_ref: None,
                self_reported_usage: None,
                ..Default::default()
            },
        )
        .unwrap();

        let escalated = rt
            .reply_task(
                Some(&principal.token_id),
                "muse:Landou",
                &view.task_id,
                AgentTaskReplyRequest {
                    action: AgentTaskReplyAction::RequestRevision,
                    message: Some("Still failing".to_owned()),
                    failed_criteria: vec![],
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(escalated.status, AgentTaskStatus::EscalatedToUser);

        // 8. Safe discard refuses unmerged worktree; explicit force_unmerged cleans up directory and branch.
        assert!(matches!(
            rt.discard_worktree(&view.task_id),
            Err(TaskError::Conflict(ref msg)) if msg == "worktree_discard_has_unmerged"
        ));
        rt.discard_worktree_with_options(&view.task_id, true, None)
            .unwrap();
        assert!(!wt_cwd.exists());

        // 9. Uncommitted worktree changes auto-commit safely on merge_worktree.
        let mut req2 = sample_req("auto-commit-merge-1", Some(WorkspaceMode::ManagedWorktree));
        req2.require_plan_review = false;
        let (_, view2) = rt.submit_task(&principal, req2, "127.0.0.1").unwrap();
        rt.decide_approval(&view2.task_id, true, "desktop:local", None)
            .unwrap();
        let w_merge = worker();
        let w_merge_id = w_merge.worker_id.clone();
        let claimed2 = rt.claim_task(&view2.task_id, w_merge, None).unwrap();
        let wt2_cwd = PathBuf::from(&claimed2.effective_cwd);
        std::fs::write(wt2_cwd.join("hello.txt"), "hello auto-merge\n").unwrap();
        rt.submit_result(
            &view2.task_id,
            &w_merge_id,
            ResultSubmitInput {
                summary: "Added hello.txt without committing".to_owned(),
                checklist: vec![],
                verification_runs: vec![],
                external_ref: None,
                self_reported_usage: None,
                ..Default::default()
            },
        )
        .unwrap();
        rt.reply_task(
            Some(&principal.token_id),
            "muse:Landou",
            &view2.task_id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::Accept,
                message: None,
                failed_criteria: vec![],
                ..Default::default()
            },
        )
        .unwrap();
        rt.merge_worktree(&view2.task_id).unwrap();
        assert_eq!(
            std::fs::read_to_string(project_dir.join("hello.txt"))
                .unwrap()
                .trim(),
            "hello auto-merge"
        );
        rt.discard_worktree(&view2.task_id).unwrap();

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn token_revoke_cancels_active_tasks_and_notify_direct_queues_immediately() {
        let (base, _, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);

        let (_, view) = rt
            .submit_task(
                &principal,
                sample_req("idem-direct", Some(WorkspaceMode::Inplace)),
                "127.0.0.1",
            )
            .unwrap();
        assert_eq!(view.status, AgentTaskStatus::Queued);
        assert_eq!(rt.list_tasks_for_mcp(None, None).len(), 1);

        let cancelled = rt
            .revoke_token_tasks(&principal.token_id, "emergency disable")
            .unwrap();
        assert_eq!(cancelled, 1);

        let after = rt
            .get_status_for(&principal.token_id, &view.task_id)
            .unwrap();
        assert_eq!(after.status, AgentTaskStatus::Cancelled);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn handoff_files_archive_restore_and_unmerged_guard_work() {
        let (base, _, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);

        let (_, view) = rt
            .submit_task(&principal, sample_req("idem-handoff", None), "127.0.0.1")
            .unwrap();
        let worker = WorkerIdentity {
            worker_kind: "antigravity".to_owned(),
            worker_id: "agy-h1".to_owned(),
            worker_name: Some("Antigravity".to_owned()),
            worker_session_id: None,
            external_ref: None,
            identity_verified: false,
            identity_source: "self_reported".to_owned(),
        };
        let claimed = rt.claim_task(&view.task_id, worker, None).unwrap();
        // Active task cannot be archived or deleted.
        assert!(matches!(
            rt.set_task_archived(&view.task_id, true),
            Err(TaskError::Conflict(_))
        ));
        assert!(matches!(
            rt.delete_task_to_trash(&view.task_id, true, true),
            Err(TaskError::Conflict(_))
        ));

        // Write handoff deliverable and an unmerged code edit in the isolated worktree.
        let handoff_dir = PathBuf::from(&claimed.handoff_dir);
        std::fs::write(handoff_dir.join("report.md"), "# QA Report\nAll passed.\n").unwrap();
        std::fs::write(
            PathBuf::from(&claimed.effective_cwd).join("src/app.rs"),
            "fn main() { println!(\"changed\"); }\n",
        )
        .unwrap();

        let res = rt
            .submit_result(
                &view.task_id,
                "agy-h1",
                ResultSubmitInput {
                    summary: "Done with report".to_owned(),
                    checklist: vec![],
                    verification_runs: vec![],
                    external_ref: None,
                    self_reported_usage: None,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(res.handoff_files.len(), 1);
        assert_eq!(res.handoff_files[0].rel_path, "report.md");

        // Muse token can read handoff file; path traversal is rejected.
        let (bytes, digest) = rt
            .read_handoff_file_for(&principal.token_id, &view.task_id, "report.md")
            .unwrap();
        assert_eq!(bytes, b"# QA Report\nAll passed.\n");
        assert!(digest.starts_with("sha256-"));
        assert!(
            rt.read_handoff_file_for(&principal.token_id, &view.task_id, "../meta.json")
                .is_err()
        );

        // Verify inline handoff preview and per-file diff collection.
        let preview = rt.preview_handoff_file(&view.task_id, "report.md").unwrap();
        assert_eq!(preview.kind, "markdown");
        assert_eq!(preview.text.as_deref(), Some("# QA Report\nAll passed.\n"));
        let diffs = rt.get_task_file_diffs(&view.task_id).unwrap();
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "src/app.rs");
        assert!(diffs[0].additions >= 1);
        assert!(diffs[0].patch.contains("println!"));

        // Update space context and verify persistence.
        let updated_space = rt
            .update_space(&view.space_id, None, Some("Always run cargo test"))
            .unwrap();
        assert_eq!(
            updated_space.description.as_deref(),
            Some("Always run cargo test")
        );

        // Accept -> terminal -> archive & restore.
        rt.reply_task(
            Some(&principal.token_id),
            "muse:Landou",
            &view.task_id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::Accept,
                message: None,
                failed_criteria: vec![],
                ..Default::default()
            },
        )
        .unwrap();
        let archived = rt.set_task_archived(&view.task_id, true).unwrap();
        assert!(archived.archived);
        assert!(archived.worktree_has_unmerged);

        // Deleting without forcing unmerged worktree is blocked fail-safe.
        assert!(matches!(
            rt.delete_task_to_trash(&view.task_id, true, false),
            Err(TaskError::Conflict(_))
        ));

        // Verify unmerged patch export captures the diff cleanly.
        let wt_state = {
            let st = rt.state.lock().unwrap();
            st.tasks
                .get(&view.task_id)
                .unwrap()
                .managed_worktree
                .clone()
                .unwrap()
        };
        let patch = git_ops::export_unmerged_patch(&wt_state).unwrap();
        assert!(patch.contains("println!"));

        let restored = rt.set_task_archived(&view.task_id, false).unwrap();
        assert!(!restored.archived);

        rt.discard_worktree_with_options(&view.task_id, true, None)
            .unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn space_archive_pending_task_archive_and_single_task_restore_work() {
        let (base, _, rt, principal) = setup_test_env(AgentTaskInboxMode::StrictApproval);

        let custom = rt.create_space("Release", Some("v0.7 context")).unwrap();
        let mut req1 = sample_req("idem-sp-1", Some(WorkspaceMode::Inplace));
        req1.space = Some(custom.space_id.clone());
        let mut req2 = sample_req("idem-sp-2", Some(WorkspaceMode::Inplace));
        req2.space = Some(custom.space_id.clone());

        let (_, t1) = rt.submit_task(&principal, req1, "127.0.0.1").unwrap();
        let (_, t2) = rt.submit_task(&principal, req2, "127.0.0.1").unwrap();
        assert_eq!(t1.status, AgentTaskStatus::AwaitingApproval);

        // Hover-archiving an AwaitingApproval task succeeds and can be undone cleanly.
        let t1_arch = rt.set_task_archived(&t1.task_id, true).unwrap();
        assert!(t1_arch.archived);
        assert_eq!(rt.snapshot().archived_tasks_count, 1);
        let t1_restored = rt.set_task_archived(&t1.task_id, false).unwrap();
        assert!(!t1_restored.archived);
        assert_eq!(rt.snapshot().archived_tasks_count, 0);

        // Archiving default space is rejected.
        assert!(matches!(
            rt.set_space_archived(DEFAULT_SPACE_ID, true),
            Err(TaskError::Conflict(_))
        ));

        // Archiving custom space hides both tasks from active counts and reports archived stats.
        let archived_sp = rt.set_space_archived(&custom.space_id, true).unwrap();
        assert!(archived_sp.archived);
        let snap = rt.snapshot();
        assert_eq!(snap.archived_spaces_count, 1);
        assert_eq!(snap.archived_tasks_count, 2);
        assert_eq!(snap.active_count, 0);

        // Restoring a single task from an archived space auto-unarchives the space
        // while keeping sibling space-archived tasks individually archived.
        let single_restored = rt.set_task_archived(&t1.task_id, false).unwrap();
        assert!(!single_restored.archived);
        let snap_after = rt.snapshot();
        assert_eq!(snap_after.archived_spaces_count, 0);
        assert_eq!(snap_after.archived_tasks_count, 1);
        let t2_after = rt.get_task_detail(&t2.task_id).unwrap();
        assert!(t2_after.archived);

        let _ = std::fs::remove_dir_all(&base);
    }

    fn worker() -> WorkerIdentity {
        WorkerIdentity {
            worker_id: "worker-1".into(),
            worker_kind: "test".into(),
            worker_name: Some("Worker".into()),
            worker_session_id: None,
            external_ref: None,
            identity_verified: true,
            identity_source: "spoof".into(),
        }
    }
    fn post(
        rt: &AgentTaskRuntime,
        p: &AgentPrincipal,
        key: &str,
        deps: &[&str],
    ) -> AgentTaskStatusView {
        let mut req = sample_req(key, Some(WorkspaceMode::ManagedWorktree));
        req.require_plan_review = false;
        req.max_revisions = Some(1);
        req.depends_on = deps.iter().map(|s| s.to_string()).collect();
        rt.submit_task(p, req, "local").unwrap().1
    }
    fn result_input() -> ResultSubmitInput {
        ResultSubmitInput {
            summary: "Reviewed output".into(),
            checklist: vec![],
            verification_runs: vec![],
            external_ref: None,
            self_reported_usage: None,
            ..Default::default()
        }
    }
    fn reply(action: AgentTaskReplyAction) -> AgentTaskReplyRequest {
        AgentTaskReplyRequest {
            action,
            message: Some("Review note".into()),
            failed_criteria: vec![],
            ..Default::default()
        }
    }

    #[test]
    fn handoff_rejects_stale_scan_and_consumes_one_pickup_across_comments_and_restart() {
        use crate::core::{
            cli_model::{Execution, Selection},
            cli_runner::{LocalCliTool, TargetWorker},
        };
        let (base, project, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        rt.set_mcp_status(true, None, None);
        let issued = rt
            .access
            .create_agent_token(
                crate::core::agent_tokens::AgentTokenDraft {
                    note: "Pickup test".into(),
                    scopes: p.scopes,
                    agent_task_inbox_mode: AgentTaskInboxMode::NotifyDirect,
                    agent_task_role: Default::default(),
                    require_task_approval: false,
                    roots: None,
                },
                false,
                |_| {},
            )
            .unwrap();
        let p = rt.access.principal_by_id(&issued.token.id).unwrap();
        let mut req = sample_req("one-pickup", Some(WorkspaceMode::Inplace));
        req.require_plan_review = false;
        let id = rt.submit_task(&p, req, "local").unwrap().1.task_id;
        let stale = rt.list_queued_auto_dispatch_candidates().pop().unwrap();
        rt.claim_task(&id, worker(), None).unwrap();
        let released = rt.release_claim(&id, "worker-1", "handoff", None).unwrap();
        assert!(
            rt.prepare_cli_workspace(&id, Some(stale.last_change_seq))
                .is_err()
        );
        assert!(
            rt.cli_route_guard(&id, 0, None, released.last_change_seq, true)
                .is_err()
        );
        assert!(
            rt.cli_route_guard(&id, 0, None, released.last_change_seq, false)
                .is_ok()
        );
        assert!(rt.executions(&id).is_empty());

        // A legacy record with no recorded generation must remain idle until explicit override.
        rt.write_state()
            .tasks
            .get_mut(&id)
            .unwrap()
            .last_requeued_routing_gen = None;
        assert!(rt.list_queued_auto_dispatch_candidates().is_empty());
        rt.override_task_worker(
            &id,
            Some(TargetWorker::Codex),
            released.last_change_seq,
            "desktop",
        )
        .unwrap();
        let candidate = rt.list_queued_auto_dispatch_candidates().pop().unwrap();
        assert!(candidate.is_resume);
        let prepared = rt
            .prepare_cli_workspace(&id, Some(candidate.last_change_seq))
            .unwrap();
        assert!(
            rt.cli_route_guard(
                &id,
                candidate.routing_generation,
                candidate.target_worker,
                prepared.last_change_seq,
                true
            )
            .is_ok()
        );
        let mut run = Execution::new(
            LocalCliTool::Codex,
            Selection::default(),
            &project,
            &[],
            &[],
        );
        rt.record_execution(&id, run.clone(), Some(candidate.routing_generation))
            .unwrap();
        run.finished_at = Some(now_iso());
        run.outcome = "exited".into();
        rt.record_execution(&id, run, None).unwrap();
        rt.reply_task(None, "desktop", &id, reply(AgentTaskReplyAction::Comment))
            .unwrap();
        let seq = rt.get_task_detail(&id).unwrap().last_change_seq;
        assert!(seq > prepared.last_change_seq);
        assert!(rt.list_queued_auto_dispatch_candidates().is_empty());
        let reopened = AgentTaskRuntime::new(
            &base.join("home"),
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::NotifyDirect,
            rt.access.clone(),
        );
        assert!(reopened.list_queued_auto_dispatch_candidates().is_empty());
        reopened
            .override_task_worker(&id, None, seq, "desktop")
            .unwrap();
        let restored = reopened
            .list_queued_auto_dispatch_candidates()
            .pop()
            .unwrap();
        assert_eq!(restored.target_worker, None);
        assert!(restored.routing_generation > candidate.routing_generation);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn execution_io_failure_is_private_and_concurrent_cancel_survives() {
        use crate::core::cli_runner::{CliRunner, LocalCliTool};
        use std::fs;
        use std::sync::mpsc;

        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let task = post(&rt, &p, "execution-write", &[]);
        let id = &task.task_id;
        let run = crate::core::cli_model::Execution {
            run_id: "demo-run".into(),
            tool: LocalCliTool::Codex,
            started_at: now_iso(),
            finished_at: None,
            outcome: "running".into(),
            requested: Some("private-model".into()),
            requested_effort: Some("private-effort".into()),
            source: "once".into(),
            effort_source: None,
            configured: None,
            reported: vec![],
            reported_effort: None,
            claimed: false,
            delivered: false,
            worker_id: None,
            handoff: 0,
        };
        let meta = rt.store.task_dir(id).join("meta.json");
        let original = meta.with_extension("backup");
        fs::rename(&meta, &original).unwrap();
        fs::create_dir(&meta).unwrap();
        let summary = rt.record_execution(id, run.clone(), None).unwrap_err();
        assert_eq!(
            summary,
            format!("task_id={id} run_id=demo-run task_metadata_save_failed")
        );
        let runner = CliRunner::new(BTreeMap::new(), Arc::new(|| {}));
        let (logged, log) = mpsc::channel();
        runner.set_local_diagnostic(Arc::new(move |msg| logged.send(msg.to_owned()).unwrap()));
        runner.finish_for_test(Arc::downgrade(&rt), id, run.clone());
        assert_eq!(runner.active_count(), 0);
        assert_eq!(log.try_recv().unwrap(), summary);
        {
            let st = rt.state.lock().unwrap();
            assert!(st.tasks[id].cli_executions.is_empty());
            assert!(st.committed_tasks[id].cli_executions.is_empty());
            assert_eq!(st.tasks[id].event_seq, task.event_seq);
        }
        fs::remove_dir(&meta).unwrap();
        fs::rename(original, &meta).unwrap();

        let (started, ready) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        let wait = Mutex::new(wait);
        assert!(
            rt.before_execution_save
                .set(Box::new(move || {
                    started.send(()).unwrap();
                    wait.lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(10))
                        .unwrap();
                }))
                .is_ok()
        );
        std::thread::scope(|scope| {
            let save = scope.spawn(|| rt.record_execution(id, run, None));
            ready.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(rt.state.try_lock().unwrap().metadata_busy);
            assert!(rt.executions(id).is_empty());
            let (attempt, entered) = mpsc::channel();
            let rt = &rt;
            let cancel = scope.spawn(move || {
                attempt.send(()).unwrap();
                rt.cancel_task(None, "desktop:local", id, Some("demo"))
            });
            entered.recv_timeout(Duration::from_secs(5)).unwrap();
            resume.send(()).unwrap();
            save.join().unwrap().unwrap();
            cancel.join().unwrap().unwrap();
        });
        let (disk, _) = rt.store.load_single_task(id).unwrap().unwrap();
        assert_eq!(disk.status, AgentTaskStatus::Cancelled);
        assert!(disk.event_seq > task.event_seq);
        assert_eq!(disk.cli_executions[0].run_id, "demo-run");
        assert_eq!(rt.get_task_detail(id).unwrap().status, disk.status);
        assert_eq!(
            rt.state.lock().unwrap().committed_tasks[id].event_seq,
            disk.event_seq
        );
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn local_model_history_is_private_and_never_redispatches() {
        use crate::core::{cli_model::Execution, cli_runner::LocalCliTool};
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let v = post(&rt, &p, "private-history", &[]);
        let id = &v.task_id;
        let mut run = Execution {
            run_id: "first".into(),
            tool: LocalCliTool::Codex,
            started_at: now_iso(),
            finished_at: None,
            outcome: "running".into(),
            requested: Some("private-test-model".into()),
            source: "once".into(),
            requested_effort: Some("high".into()),
            effort_source: Some("once".into()),
            configured: None,
            reported: vec![],
            reported_effort: None,
            claimed: false,
            delivered: false,
            worker_id: None,
            handoff: 0,
        };
        rt.record_execution(id, run.clone(), None).unwrap();
        run.finished_at = Some(now_iso());
        rt.record_execution(id, run.clone(), None).unwrap();
        run.run_id = "second".into();
        run.finished_at = None;
        rt.record_execution(id, run.clone(), None).unwrap();
        assert_eq!(
            rt.get_task_detail(id).unwrap().last_change_seq,
            v.last_change_seq
        );
        let claim = rt
            .claim_with_run(id, worker(), None, Some("second"))
            .unwrap();
        assert_eq!(rt.snapshot().in_progress_count, 1);
        let claimed_seq = rt.get_task_detail(id).unwrap().last_change_seq;
        run.finished_at = Some(now_iso());
        run.outcome = "failed".into();
        rt.record_execution(id, run, None).unwrap();
        assert_eq!(rt.snapshot().in_progress_count, 0);
        assert_eq!(rt.snapshot().needs_attention_count, 1);
        assert_eq!(rt.attention_counts(), (0, 1));
        assert_eq!(rt.get_task_detail(id).unwrap().last_change_seq, claimed_seq);
        let disk: TaskRecord = serde_json::from_slice(
            &std::fs::read(rt.store.task_dir(id).join("meta.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(disk.cli_executions.len(), 2);
        assert!(!disk.cli_executions[0].claimed);
        assert!(disk.cli_executions[1].claimed);
        assert!(disk.needs_local_attention());
        assert!(!disk.needs_attention());
        let mut other = disk.clone();
        other.handoff_count += 1;
        assert!(!other.needs_local_attention());
        other.handoff_count = disk.handoff_count;
        other.worker.as_mut().unwrap().worker_id = "external".into();
        assert!(!other.needs_local_attention());
        for outcome in ["stopped", "exited"] {
            let mut ended = disk.clone();
            ended.cli_executions[1].outcome = outcome.into();
            assert!(ended.needs_local_attention());
        }
        let mut res_input = result_input();
        res_input.self_reported_usage = Some(serde_json::json!({ "model": "mcp-reported-v1" }));
        rt.submit_result(id, "worker-1", res_input).unwrap();
        // A late finish_run update must not wipe the MCP-reported model already recorded on the run.
        let mut late_finish = Execution {
            run_id: "second".into(),
            tool: LocalCliTool::Codex,
            started_at: now_iso(),
            finished_at: Some(now_iso()),
            outcome: "exited".into(),
            requested: Some("private-test-model".into()),
            source: "once".into(),
            requested_effort: Some("high".into()),
            effort_source: Some("once".into()),
            configured: None,
            reported: vec!["cli-reported-v1".into()],
            reported_effort: Some("high".into()),
            claimed: false,
            delivered: false,
            worker_id: None,
            handoff: 0,
        };
        rt.record_execution(id, late_finish.clone(), None).unwrap();
        let reopened = AgentTaskRuntime::new(
            &base.join("home"),
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::NotifyDirect,
            rt.access.clone(),
        );
        let reopened_runs = reopened.executions(id);
        assert_eq!(reopened_runs.len(), 2);
        assert_eq!(
            reopened_runs[1].reported,
            vec!["cli-reported-v1".to_owned(), "mcp-reported-v1".to_owned()]
        );
        assert_eq!(
            reopened.mcp_reported_model(id).as_deref(),
            Some("mcp-reported-v1")
        );
        // Execution history is capped at 32 entries.
        for i in 0..40 {
            late_finish.run_id = format!("cap-{i}");
            reopened
                .record_execution(id, late_finish.clone(), None)
                .unwrap();
        }
        assert_eq!(reopened.executions(id).len(), 32);
        let reviewed = reopened.get_task_detail(id).unwrap();
        assert!(!crate::core::cli_model::interrupted(
            reviewed.status,
            reviewed.worker.as_ref(),
            reviewed.handoff_count,
            &reopened.executions(id)
        ));
        for out in [
            serde_json::to_string(&claim).unwrap(),
            serde_json::to_string(&rt.get_status_for(&p.token_id, id).unwrap()).unwrap(),
            serde_json::to_string(&rt.get_task_for_mcp(id).unwrap()).unwrap(),
            serde_json::to_string(&rt.get_task_detail(id).unwrap()).unwrap(),
        ] {
            assert!(
                !out.contains("private-test-model")
                    && !out.contains("cli_executions")
                    && !out.contains("mcp_reported_model")
            );
        }
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn legacy_record_infers_endpoints_and_restart_preserves_cursor() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let v = post(&rt, &p, "legacy", &[]);
        let mut data = serde_json::to_value(&rt.state.lock().unwrap().tasks[&v.task_id]).unwrap();
        for key in [
            "direction",
            "from",
            "to",
            "messages",
            "last_change_seq",
            "previous_attempt",
            "host_restarted_stale",
            "muse_ack_note",
            "muse_acked_at",
            "inherited_from_task_id",
        ] {
            data.as_object_mut().unwrap().remove(key);
        }
        let mut old: TaskRecord = serde_json::from_value(data).unwrap();
        assert_eq!(old.direction, TaskDirection::MuseToAgent);
        assert!(old.cli_executions.is_empty());
        assert!(old.messages.is_empty());
        assert_eq!(old.last_change_seq, 0);
        assert!(old.previous_attempt.is_none());
        assert!(!old.host_restarted_stale);
        assert!(
            matches!(old.effective_from(),TaskEndpoint::Muse{token_id,label} if token_id==p.token_id && label==p.display_label())
        );
        assert!(matches!(
            old.effective_to(),
            TaskEndpoint::Agent {
                worker_id: None,
                ..
            }
        ));
        old.worker = Some(worker());
        assert!(
            matches!(old.effective_to(),TaskEndpoint::Agent{worker_id:Some(id),..} if id=="worker-1")
        );
        let rt2 = AgentTaskRuntime::new(
            &base.join("home"),
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::NotifyDirect,
            rt.access.clone(),
        );
        assert_eq!(
            rt2.get_status_for(&p.token_id, &v.task_id)
                .unwrap()
                .last_change_seq,
            v.last_change_seq
        );
        let next = post(&rt2, &p, "next", &[]);
        assert!(next.last_change_seq > v.last_change_seq);
        let page = rt2
            .inspect_tasks(
                &p.token_id,
                &TaskQuery {
                    limit: Some(1),
                    ..Default::default()
                },
                true,
            )
            .unwrap();
        assert_eq!(page["next_since_seq"], v.last_change_seq);
        assert_eq!(page["cursor"], next.last_change_seq);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn dependency_cycles_and_cross_token_edges_are_invalid() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let a = post(&rt, &p, "a", &[]);
        let b = post(&rt, &p, "b", &[&a.task_id]);
        let mut other = p.clone();
        other.token_id = "other".into();
        let mut req = sample_req("other", None);
        req.depends_on = vec![a.task_id.clone()];
        assert!(
            matches!(rt.submit_task(&other,req,"local"),Err(TaskError::Invalid(s)) if s=="unknown dependency")
        );
        let st = rt.state.lock().unwrap();
        for dep in [&a.task_id, &b.task_id] {
            assert!(
                matches!(st.validate_dependencies(&a.task_id,&p.token_id,std::slice::from_ref(dep)),Err(TaskError::Invalid(s)) if s=="dependency cycle detected")
            );
        }
        drop(st);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn managed_child_inherits_reviewed_commit_and_dirty_parent_falls_back() {
        use AgentTaskStatus::*;
        let (base, project, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let a = post(&rt, &p, "a", &[]);
        let b = post(&rt, &p, "b", &[&a.task_id]);
        assert_eq!(b.status, WaitingDependencies);
        assert!(
            matches!(rt.claim_task(&b.task_id,worker(),None),Err(TaskError::Conflict(s)) if s=="task is waiting for upstream dependencies")
        );
        let claim = rt.claim_task(&a.task_id, worker(), None).unwrap();
        let wt = Path::new(&claim.effective_cwd);
        assert_eq!(claim.workspace_mode, WorkspaceMode::ManagedWorktree);
        std::fs::write(wt.join("src/upstream.rs"), "pub const VALUE:u8=7;").unwrap();
        run_git(wt, &["add", "src/upstream.rs"]);
        run_git(wt, &["commit", "-m", "upstream fixture"]);
        std::fs::write(
            Path::new(&claim.handoff_dir).join("notes.md"),
            "upstream notes",
        )
        .unwrap();
        rt.submit_result(&a.task_id, "worker-1", result_input())
            .unwrap();
        rt.reply_task(
            Some(&p.token_id),
            "muse",
            &a.task_id,
            reply(AgentTaskReplyAction::Accept),
        )
        .unwrap();
        assert_eq!(
            rt.get_status_for(&p.token_id, &b.task_id).unwrap().status,
            Queued
        );
        let child = rt.claim_task(&b.task_id, worker(), None).unwrap();
        assert_eq!(child.workspace_mode, WorkspaceMode::ManagedWorktree);
        assert_eq!(child.upstream_contexts.len(), 1);
        assert_eq!(
            child.upstream_contexts[0].handoff_files[0].rel_path,
            "notes.md"
        );
        assert!(child.boundary_notice.contains("Reviewed output"));
        assert_eq!(
            std::fs::read_to_string(Path::new(&child.effective_cwd).join("src/upstream.rs"))
                .unwrap(),
            "pub const VALUE:u8=7;"
        );
        assert!(!project.join("src/upstream.rs").exists());
        let view = rt.get_task_detail(&b.task_id).unwrap();
        assert_eq!(view.inherited_from_task_id.as_ref(), Some(&a.task_id));
        assert!(
            view.events
                .iter()
                .any(|e| e.kind == "dependencies_satisfied")
        );
        std::fs::write(wt.join("uncommitted"), "dirty").unwrap();
        let c = post(&rt, &p, "c", &[&a.task_id]);
        let fallback = rt.claim_task(&c.task_id, worker(), None).unwrap();
        assert!(fallback.boundary_notice.contains("uncommitted"));
        assert_eq!(fallback.workspace_mode, WorkspaceMode::ManagedWorktree);
        assert!(
            !Path::new(&fallback.effective_cwd)
                .join("src/upstream.rs")
                .exists()
        );
        assert!(
            rt.get_task_detail(&c.task_id)
                .unwrap()
                .inherited_from_task_id
                .is_none()
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn dependency_failures_cascade_through_approval_and_manual_unblock() {
        use AgentTaskStatus::*;
        for cause in [
            Denied,
            Cancelled,
            EscalatedToUser,
            Expired,
            Failed,
            TimedOut,
        ] {
            let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::StrictApproval);
            let a = post(&rt, &p, "a", &[]);
            assert!(matches!(
                rt.reply_task(
                    None,
                    "local",
                    &a.task_id,
                    reply(AgentTaskReplyAction::Comment)
                ),
                Err(TaskError::Conflict(_))
            ));
            assert!(matches!(
                rt.get_task_for_mcp(&a.task_id),
                Err(TaskError::NotFound)
            ));
            assert!(matches!(
                rt.wait_for_change(None, &a.task_id, 0, 0),
                Err(TaskError::NotFound)
            ));
            let b = post(&rt, &p, "b", &[&a.task_id]);
            assert_eq!(b.depends_on, vec![a.task_id.clone()]);
            assert_eq!(
                rt.get_status_for(&p.token_id, &b.task_id)
                    .unwrap()
                    .depends_on,
                vec![a.task_id.clone()]
            );
            let c = post(&rt, &p, "c", &[&b.task_id]);
            for id in [&b.task_id, &c.task_id] {
                assert_eq!(
                    rt.decide_approval(id, true, "desktop", None)
                        .unwrap()
                        .status,
                    WaitingDependencies
                );
            }
            match cause {
                Denied => {
                    rt.decide_approval(&a.task_id, false, "desktop", None)
                        .unwrap();
                }
                Cancelled => {
                    rt.cancel_task(None, "desktop", &a.task_id, None).unwrap();
                }
                EscalatedToUser => {
                    rt.decide_approval(&a.task_id, true, "desktop", None)
                        .unwrap();
                    rt.claim_task(&a.task_id, worker(), None).unwrap();
                    rt.submit_result(&a.task_id, "worker-1", result_input())
                        .unwrap();
                    rt.reply_task(
                        None,
                        "desktop",
                        &a.task_id,
                        reply(AgentTaskReplyAction::RequestRevision),
                    )
                    .unwrap();
                }
                Expired => {
                    rt.state
                        .lock()
                        .unwrap()
                        .tasks
                        .get_mut(&a.task_id)
                        .unwrap()
                        .approval_expires_at_ms = Some(0);
                }
                Failed | TimedOut => {
                    let mut st = rt.state.lock().unwrap();
                    let task = st.tasks.get_mut(&a.task_id).unwrap();
                    task.status = cause;
                    rt.push_event(task, "failure", "test", Some(cause), None);
                    rt.finish(st).unwrap();
                }
                _ => unreachable!(),
            }
            assert_eq!(
                rt.get_status_for(&p.token_id, &a.task_id).unwrap().status,
                cause
            );
            for id in [&b.task_id, &c.task_id] {
                let detail = rt.get_task_detail(id).unwrap();
                assert_eq!(detail.status, BlockedByDependency);
                assert!(
                    detail
                        .events
                        .iter()
                        .any(|e| e.kind == "blocked_by_dependency")
                );
                assert!(
                    matches!(rt.claim_task(id,worker(),None),Err(TaskError::Conflict(s)) if s=="task is blocked by failed upstream dependency")
                );
            }
            let unblocked = rt.unblock_task(&b.task_id, "desktop").unwrap();
            assert_eq!(unblocked.status, Queued);
            assert!(
                unblocked
                    .events
                    .iter()
                    .any(|e| e.kind == "dependency_unblocked")
            );
            assert_eq!(
                rt.get_status_for(&p.token_id, &c.task_id).unwrap().status,
                BlockedByDependency
            );
            assert!(rt.unblock_task(&b.task_id, "desktop").is_err());
            let _ = std::fs::remove_dir_all(base);
        }
    }

    #[test]
    fn message_retention_roles_and_worker_ownership() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let a = post(&rt, &p, "a", &[]);
        rt.claim_task(&a.task_id, worker(), None).unwrap();
        assert!(matches!(
            rt.post_worker_update(&a.task_id, "wrong", "test", TaskMessageKind::Note),
            Err(TaskError::Forbidden(_))
        ));
        let first = rt
            .reply_task(
                None,
                "desktop",
                &a.task_id,
                reply(AgentTaskReplyAction::Comment),
            )
            .unwrap();
        assert_eq!(first.messages[0].sender_role, MessageSenderRole::User);
        let mut t = rt.state.lock().unwrap().tasks[&a.task_id].clone();
        for i in 0..101 {
            rt.message(
                &mut t,
                MessageSenderRole::Agent,
                "worker",
                TaskMessageKind::Note,
                i.to_string(),
            )
            .unwrap();
        }
        assert_eq!(t.messages.len(), 100);
        assert_eq!(t.messages[0].body, "1");
        let v = rt
            .post_worker_update(
                &a.task_id,
                "worker-1",
                &"测".repeat(4100),
                TaskMessageKind::Note,
            )
            .unwrap();
        assert_eq!(v.messages.last().unwrap().body.chars().count(), 4000);
        assert_eq!(v.messages.last().unwrap().seq, v.event_seq);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn concurrent_messages_persist_in_event_order_and_revocation_cannot_be_unblocked() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let root = post(&rt, &p, "root", &[]);
        let child = post(&rt, &p, "child", &[&root.task_id]);
        let leaf = post(&rt, &p, "leaf", &[&child.task_id]);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    rt.reply_task(
                        None,
                        "desktop",
                        &root.task_id,
                        reply(AgentTaskReplyAction::Comment),
                    )
                    .unwrap()
                });
            }
        });
        let events = rt.store.read_events(&root.task_id);
        assert_eq!(events.len(), 9);
        assert!(events.windows(2).all(|pair| pair[1].seq == pair[0].seq + 1));
        let (_, on_disk, _, _) = rt.store.load_all();
        assert_eq!(on_disk[&root.task_id].messages.len(), 8);
        assert_eq!(rt.revoke_token_tasks(&p.token_id, "disabled").unwrap(), 3);
        for id in [&child.task_id, &leaf.task_id] {
            let view = rt.get_task_detail(id).unwrap();
            assert_eq!(view.status, AgentTaskStatus::Cancelled);
            assert!(
                view.events
                    .iter()
                    .any(|e| e.kind == "blocked_by_dependency")
            );
            assert!(rt.unblock_task(id, "desktop").is_err());
        }
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn archived_space_is_hidden_until_restoration_advances_feed() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let a = post(&rt, &p, "archive", &[]);
        rt.set_space_archived(&a.space_id, true).unwrap();
        assert!(rt.get_task_for_mcp(&a.task_id).is_err());
        let q = TaskQuery::default();
        let hidden = rt.inspect_tasks(&p.token_id, &q, true).unwrap();
        assert_eq!(hidden["has_updates"], false);
        let all = rt
            .inspect_tasks(
                &p.token_id,
                &TaskQuery {
                    include_archived: true,
                    ..Default::default()
                },
                false,
            )
            .unwrap();
        assert_eq!(all["total"], 1);
        rt.set_space_archived(&a.space_id, false).unwrap();
        let page = rt
            .inspect_tasks(
                &p.token_id,
                &TaskQuery {
                    since_seq: hidden["cursor"].as_u64().unwrap(),
                    ..Default::default()
                },
                true,
            )
            .unwrap();
        assert_eq!(page["items"][0]["task_id"], a.task_id);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn running_task_timeout_cascades_and_never_expires_awaiting_muse_ack() {
        use AgentTaskStatus::*;
        use serde_json::json;
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let issued = rt
            .access
            .create_agent_token(
                crate::core::agent_tokens::AgentTokenDraft {
                    note: "Inbox".into(),
                    scopes: AgentTokenScopes {
                        agent_tasks: true,
                        exec: false,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                false,
                |_| {},
            )
            .unwrap();
        let request = || {
            serde_json::from_value(
                json!({"worker_kind":"test","worker_id":"local","title":"report",
            "summary":"ready","target_token_id":issued.token.id}),
            )
            .unwrap()
        };
        let inbox = rt.handoff_to_muse(request()).unwrap();
        let id = inbox["task_id"].as_str().unwrap();
        let root = post(&rt, &p, "root", &[]);
        let child = post(&rt, &p, "downstream", &[&root.task_id]);
        rt.claim_task(&root.task_id, worker(), None).unwrap();
        rt.set_inbox_mode(AgentTaskInboxMode::StrictApproval);
        let pending = rt.handoff_to_muse(request()).unwrap();
        let pending_id = pending["task_id"].as_str().unwrap();
        {
            let mut st = rt.state.lock().unwrap();
            let old = "2000-01-01T00:00:00Z";
            for t in st.tasks.values_mut() {
                t.updated_at = old.into();
            }
            st.tasks.get_mut(pending_id).unwrap().approval_expires_at_ms = Some(0);
            let mut sample = st.tasks[&root.task_id].clone();
            for state in [
                Queued,
                AwaitingMuseAck,
                WaitingDependencies,
                BlockedByDependency,
                AwaitingPlanReview,
                NeedsInput,
                AwaitingReview,
            ] {
                sample.status = state;
                assert!(sample.expires_at_ms().is_none(), "{state:?}");
            }
            for state in [Claimed, Planning, Running] {
                sample.status = state;
                assert!(sample.expires_at_ms().unwrap() < chrono::Utc::now().timestamp_millis());
            }
            sample.updated_at = "not RFC3339".into();
            assert!(sample.expires_at_ms().is_none());
        }
        let timed = rt.get_task_detail(&root.task_id).unwrap();
        assert_eq!(timed.status, TimedOut);
        assert_eq!(
            timed.terminal_reason.as_deref(),
            Some("task timed out without worker activity")
        );
        assert!(timed.events.iter().any(|e| e.kind == "timed_out"));
        assert_eq!(
            rt.get_task_detail(&child.task_id).unwrap().status,
            BlockedByDependency
        );
        assert_eq!(
            rt.get_status_for(&issued.token.id, id).unwrap().status,
            AwaitingMuseAck
        );
        assert_eq!(rt.get_task_detail(pending_id).unwrap().status, Expired);
        assert!(matches!(
            rt.get_result_for(&issued.token.id, pending_id),
            Err(TaskError::NotFound)
        ));
        assert!(
            rt.post_worker_update(&root.task_id, "worker-1", "late", TaskMessageKind::Progress)
                .is_err()
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn restart_marks_active_running_tasks_stale_and_clears_on_activity_or_requeue() {
        use AgentTaskStatus::*;
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let a = post(&rt, &p, "active", &[]);
        let claim = rt.claim_task(&a.task_id, worker(), None).unwrap();
        let before = rt.get_status_for(&p.token_id, &a.task_id).unwrap();
        let reload = || {
            AgentTaskRuntime::new(
                &base.join("home"),
                true,
                WorkspaceMode::ManagedWorktree,
                AgentTaskInboxMode::NotifyDirect,
                rt.access.clone(),
            )
        };
        let resumed = reload();
        let detail = resumed.get_task_detail(&a.task_id).unwrap();
        assert_eq!(detail.status, Running);
        assert!(detail.host_restarted_stale);
        assert!(detail.last_change_seq > before.last_change_seq);
        assert_eq!(detail.effective_cwd, claim.effective_cwd);
        assert_eq!(
            detail.events.last().unwrap().kind,
            "host_restarted_while_active"
        );
        let snap_stale = resumed.snapshot();
        assert_eq!(snap_stale.needs_attention_count, 1);
        assert_eq!(snap_stale.stale_count, 1);
        assert_eq!(snap_stale.queued_count, 0);
        assert_eq!(snap_stale.in_progress_count, 0);
        assert_eq!(resumed.attention_counts().1, 1);
        let query = TaskQuery {
            since_seq: before.last_change_seq,
            needs_attention: true,
            ..Default::default()
        };
        let feed = resumed.inspect_tasks(&p.token_id, &query, true).unwrap();
        assert_eq!(feed["needs_attention_count"], 1);
        assert_eq!(feed["items"][0]["host_restarted_stale"], true);
        assert!(
            feed["items"][0]["available_actions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "requeue")
        );
        assert_eq!(
            reload().get_task_detail(&a.task_id).unwrap().event_seq,
            detail.event_seq
        );
        let active = resumed
            .post_worker_update(
                &a.task_id,
                "worker-1",
                "connected",
                TaskMessageKind::Progress,
            )
            .unwrap();
        assert!(!active.host_restarted_stale);
        let snap_running = resumed.snapshot();
        assert_eq!(snap_running.needs_attention_count, 0);
        assert_eq!(snap_running.stale_count, 0);
        assert_eq!(snap_running.queued_count, 0);
        assert_eq!(snap_running.in_progress_count, 1);
        let restarted = reload();
        assert!(
            restarted
                .get_status_for(&p.token_id, &a.task_id)
                .unwrap()
                .host_restarted_stale
        );
        let queued = restarted
            .reply_task(
                None,
                "desktop:local",
                &a.task_id,
                reply(AgentTaskReplyAction::Requeue),
            )
            .unwrap();
        assert!(!queued.host_restarted_stale);
        assert_eq!(queued.status, Queued);
        let snap_requeued = restarted.snapshot();
        assert_eq!(snap_requeued.needs_attention_count, 0);
        assert_eq!(snap_requeued.stale_count, 0);
        assert_eq!(snap_requeued.queued_count, 1);
        assert_eq!(snap_requeued.in_progress_count, 0);
        let next = reload();
        let mut second = worker();
        second.worker_id = "second".into();
        let reclaimed = next.claim_task(&a.task_id, second, None).unwrap();
        assert_eq!(reclaimed.effective_cwd, claim.effective_cwd);
        assert!(
            reclaimed.messages.iter().any(|m| m.body == "connected"),
            "reclaimed payload must carry prior task messages for context handoff"
        );
        assert!(
            reclaimed
                .boundary_notice
                .contains("Review bundled messages")
        );
        assert_eq!(
            reclaimed.previous_attempt.unwrap().released_by,
            "desktop:local"
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn scope_gate_display_path_and_mcp_telemetry_work() {
        assert_eq!(
            clean_display_path(Path::new(r"\\?\C:\Users\demo\repo")),
            r"C:\Users\demo\repo"
        );
        assert_eq!(
            clean_display_path(Path::new(r"\\?\UNC\server\share\proj")),
            r"\\server\share\proj"
        );

        let (base, _, rt, mut principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        assert!(rt.available_for(&principal));
        principal.scopes.agent_tasks = false;
        assert!(!rt.available_for(&principal));

        rt.record_mcp_auth_failure();
        let snap_err = rt.snapshot();
        assert!(snap_err.mcp_last_auth_error_at.is_some());
        assert!(snap_err.mcp_last_seen_at.is_none());

        rt.record_mcp_activity(Some("Codex CLI"));
        let snap_ok = rt.snapshot();
        assert_eq!(snap_ok.mcp_last_client.as_deref(), Some("Codex CLI"));
        assert!(snap_ok.mcp_last_seen_at.is_some());
        assert!(snap_ok.mcp_last_auth_error_at.is_none());

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn timed_out_task_can_requeue_and_poll_filters_messages() {
        let (base, _project, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let a = post(&rt, &p, "Timed out recovery", &[]);
        let w1 = worker();
        let w1_id = w1.worker_id.clone();
        let first = rt.claim_task(&a.task_id, w1, None).unwrap();
        rt.post_worker_update(&a.task_id, &w1_id, "msg-one", TaskMessageKind::Progress)
            .unwrap();
        let after_first = rt.get_status_for(&p.token_id, &a.task_id).unwrap();
        let first_seq = after_first.event_seq;
        rt.post_worker_update(&a.task_id, &w1_id, "msg-two", TaskMessageKind::Progress)
            .unwrap();

        // Incremental poll with since_event only returns newer messages.
        let delta = rt
            .wait_for_change(Some(&p.token_id), &a.task_id, first_seq, 0)
            .unwrap();
        assert_eq!(delta.messages.len(), 1);
        assert_eq!(delta.messages[0].body, "msg-two");

        // Force timeout, then verify requeue recovers the task cleanly.
        {
            let mut st = rt.state.lock().unwrap();
            let rec = st.tasks.get_mut(&a.task_id).unwrap();
            rec.status = AgentTaskStatus::TimedOut;
            rec.terminal_reason = Some("task timed out without worker activity".into());
        }
        let requeued = rt
            .reply_task(
                None,
                "desktop:local",
                &a.task_id,
                AgentTaskReplyRequest {
                    action: AgentTaskReplyAction::Requeue,
                    message: Some("previous agent hit quota limit".into()),
                    failed_criteria: vec![],
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(requeued.status, AgentTaskStatus::Queued);
        assert!(requeued.terminal_reason.is_none());
        let mut second = worker();
        second.worker_id = "w2".into();
        let resumed = rt.claim_task(&a.task_id, second, None).unwrap();
        assert_eq!(resumed.effective_cwd, first.effective_cwd);
        assert_eq!(resumed.messages.len(), 2);

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn upstream_requeue_and_completion_automatically_unblocks_dependents() {
        let (base, _project, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let a = post(&rt, &p, "Upstream A", &[]);
        let b = post(&rt, &p, "Downstream B", &[&a.task_id]);
        let c = post(&rt, &p, "Downstream C", &[&b.task_id]);
        assert_eq!(b.status, AgentTaskStatus::WaitingDependencies);
        assert_eq!(c.status, AgentTaskStatus::WaitingDependencies);

        let w1 = worker();
        let _claim_a = rt.claim_task(&a.task_id, w1, None).unwrap();

        // Force A to fail and reconcile so B and C cascade to BlockedByDependency.
        {
            let mut st = rt.state.lock().unwrap();
            let rec = st.tasks.get_mut(&a.task_id).unwrap();
            rec.status = AgentTaskStatus::Failed;
            rec.terminal_reason = Some("worker crashed".into());
            rt.push_event(
                rec,
                "failed",
                "system:test",
                Some(AgentTaskStatus::Failed),
                None,
            );
            rt.reconcile_dependents_locked(&mut st);
        }
        assert_eq!(
            rt.get_task_detail(&b.task_id).unwrap().status,
            AgentTaskStatus::BlockedByDependency
        );
        assert_eq!(
            rt.get_task_detail(&c.task_id).unwrap().status,
            AgentTaskStatus::BlockedByDependency
        );

        // Requeue A for another agent -> B and C automatically recover to WaitingDependencies.
        rt.reply_task(
            None,
            "desktop:local",
            &a.task_id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::Requeue,
                message: Some("retry with another agent".into()),
                failed_criteria: vec![],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            rt.get_task_detail(&b.task_id).unwrap().status,
            AgentTaskStatus::WaitingDependencies
        );
        assert_eq!(
            rt.get_task_detail(&c.task_id).unwrap().status,
            AgentTaskStatus::WaitingDependencies
        );

        // Second agent completes A and user accepts -> B automatically unlocks to Queued.
        let mut w2 = worker();
        w2.worker_id = "worker-2".into();
        let _claim_a2 = rt.claim_task(&a.task_id, w2, None).unwrap();
        rt.submit_result(
            &a.task_id,
            "worker-2",
            ResultSubmitInput {
                summary: "fixed".into(),
                verification_runs: vec![],
                checklist: vec![],
                external_ref: None,
                self_reported_usage: None,
                ..Default::default()
            },
        )
        .unwrap();
        rt.reply_task(
            None,
            "desktop:local",
            &a.task_id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::Accept,
                message: None,
                failed_criteria: vec![],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            rt.get_task_detail(&b.task_id).unwrap().status,
            AgentTaskStatus::Queued
        );
        assert_eq!(
            rt.get_task_detail(&c.task_id).unwrap().status,
            AgentTaskStatus::WaitingDependencies
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn requeued_approved_plan_resumes_running_escalated_grants_revision_and_closes_pending_question()
     {
        let (base, _project, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let req = AgentTaskSubmitRequest {
            target_worker: None,
            title: "Plan and revision handoff".into(),
            goal: "Verify handoff preserves approved plan, clears stale questions, and grants revision on escalation recovery".into(),
            root: "work".into(),
            cwd: ".".into(),
            acceptance_criteria: vec!["passes".into()],
            out_of_scope: vec!["do not touch unrelated files".into()],
            scope_paths: vec![],
            context_refs: vec![],
            instructions: None,
            require_plan_review: true,
            workspace_mode: Some(WorkspaceMode::Inplace),
            space: None,
            parent_task_id: None,
            depends_on: vec![],
            timeout_sec: Some(600),
            max_revisions: Some(1),
            idempotency_key: "plan-handoff-1".into(),
        };
        let (_, submitted) = rt.submit_task(&p, req, "127.0.0.1").unwrap();
        let tid = submitted.task_id.clone();

        // 1. Worker 1 claims -> Planning, submits plan, user approves -> Running.
        let mut w1 = worker();
        w1.worker_id = "worker-1".into();
        let c1 = rt.claim_task(&tid, w1, None).unwrap();
        assert_eq!(c1.status, AgentTaskStatus::Planning);
        rt.submit_plan(
            &tid,
            "worker-1",
            PlanSubmitInput {
                summary: "Implement cleanly".into(),
                files_to_touch: vec![],
                risks: vec![],
            },
        )
        .unwrap();
        rt.reply_task(
            None,
            "desktop:local",
            &tid,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::ApprovePlan,
                message: None,
                failed_criteria: vec![],
                ..Default::default()
            },
        )
        .unwrap();

        // 2. Worker 1 asks a clarification question -> NeedsInput, then user hands off via Requeue.
        rt.ask_clarification(
            &tid,
            "worker-1",
            "Which port should we bind?",
            vec!["18796".to_owned(), "8080".to_owned()],
            Some(99),
        )
        .unwrap();
        let detail_with_oob_rec = rt.get_task_detail(&tid).unwrap();
        assert_eq!(
            detail_with_oob_rec.clarifications[0].options,
            vec!["18796".to_owned(), "8080".to_owned()]
        );
        assert_eq!(
            detail_with_oob_rec.clarifications[0].recommended_index,
            None
        );
        let feed_before = rt
            .inspect_tasks(&p.token_id, &TaskQuery::default(), false)
            .unwrap();
        assert!(feed_before["tasks"][0]["pending_question"].is_object());

        rt.reply_task(
            None,
            "desktop:local",
            &tid,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::Requeue,
                message: Some("worker-1 ran out of quota".into()),
                failed_criteria: vec![],
                ..Default::default()
            },
        )
        .unwrap();

        // Stale pending_question is no longer exposed and unanswered clarification was closed.
        let feed_after = rt
            .inspect_tasks(&p.token_id, &TaskQuery::default(), false)
            .unwrap();
        assert!(feed_after["tasks"][0]["pending_question"].is_null());
        let detail_after_requeue = rt.get_task_detail(&tid).unwrap();
        assert_eq!(
            detail_after_requeue.clarifications[0]
                .answered_by
                .as_deref(),
            Some("system:handoff")
        );

        // 3. Worker 2 claims -> directly enters Running because plan was already approved.
        let mut w2 = worker();
        w2.worker_id = "worker-2".into();
        let c2 = rt.claim_task(&tid, w2, None).unwrap();
        assert_eq!(c2.status, AgentTaskStatus::Running);

        // 4. Worker 2 submits result -> user requests revision -> hits max_revisions (1) -> EscalatedToUser.
        rt.submit_result(
            &tid,
            "worker-2",
            ResultSubmitInput {
                summary: "first attempt".into(),
                verification_runs: vec![],
                checklist: vec![],
                external_ref: None,
                self_reported_usage: None,
                ..Default::default()
            },
        )
        .unwrap();
        let esc = rt
            .reply_task(
                None,
                "desktop:local",
                &tid,
                AgentTaskReplyRequest {
                    action: AgentTaskReplyAction::RequestRevision,
                    message: Some("needs polish".into()),
                    failed_criteria: vec![],
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(esc.status, AgentTaskStatus::EscalatedToUser);

        // 5. User requeues from EscalatedToUser -> grants +1 revision allowance so Worker 3 gets a real revision round.
        rt.reply_task(
            None,
            "desktop:local",
            &tid,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::Requeue,
                message: Some("try another agent after escalation".into()),
                failed_criteria: vec![],
                ..Default::default()
            },
        )
        .unwrap();
        let mut w3 = worker();
        w3.worker_id = "worker-3".into();
        let c3 = rt.claim_task(&tid, w3, None).unwrap();
        assert_eq!(c3.status, AgentTaskStatus::Running);
        assert_eq!(c3.max_revisions, 2);

        rt.submit_result(
            &tid,
            "worker-3",
            ResultSubmitInput {
                summary: "second attempt".into(),
                verification_runs: vec![],
                checklist: vec![],
                external_ref: None,
                self_reported_usage: None,
                ..Default::default()
            },
        )
        .unwrap();
        let rev = rt
            .reply_task(
                None,
                "desktop:local",
                &tid,
                AgentTaskReplyRequest {
                    action: AgentTaskReplyAction::RequestRevision,
                    message: Some("one more tweak".into()),
                    failed_criteria: vec![],
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(rev.status, AgentTaskStatus::Running);
        assert_eq!(rev.revision, 2);

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn handoff_to_muse_copies_binary_source_path_and_claim_bundles_previous_context() {
        use super::handoff::HandoffRequest;
        use crate::core::agent_tokens::AgentTokenDraft;
        let (base, project, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let issued = rt
            .access
            .create_agent_token(
                AgentTokenDraft {
                    note: "Landou".into(),
                    scopes: AgentTokenScopes {
                        search: true,
                        read: true,
                        write: true,
                        exec: false,
                        agent_tasks: true,
                    },
                    agent_task_inbox_mode: AgentTaskInboxMode::NotifyDirect,
                    roots: None,
                    ..Default::default()
                },
                false,
                |_| {},
            )
            .unwrap();
        let target_id = issued.token.id.clone();

        // 1. Reverse handoff with a binary PNG file via `source_path` inside the authorized project dir.
        let png_bytes: Vec<u8> = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01];
        let src_png = project.join("screenshot.png");
        std::fs::write(&src_png, &png_bytes).unwrap();

        let req: HandoffRequest = serde_json::from_value(serde_json::json!({
            "worker_kind": "codex",
            "worker_id": "w-img",
            "target_token_id": target_id,
            "title": "Share screenshot with Muse",
            "summary": "Attached preview PNG via local source_path",
            "artifacts": [
                { "rel_path": "preview.png", "source_path": src_png.to_string_lossy() }
            ]
        }))
        .unwrap();
        let receipt = rt.handoff_to_muse(req).unwrap();
        let hid = receipt["task_id"].as_str().unwrap().to_owned();
        let (read_bytes, _) = rt
            .read_handoff_file_for(&target_id, &hid, "preview.png")
            .unwrap();
        assert_eq!(read_bytes, png_bytes);

        // Reject relative source_path and conflicting content+source_path.
        let bad_req: HandoffRequest = serde_json::from_value(serde_json::json!({
            "worker_kind": "codex",
            "worker_id": "w-img",
            "target_token_id": target_id,
            "title": "Bad source path",
            "summary": "Should reject relative path",
            "artifacts": [
                { "rel_path": "a.png", "source_path": "relative/a.png" }
            ]
        }))
        .unwrap();
        assert!(rt.handoff_to_muse(bad_req).is_err());

        let conflict_req: HandoffRequest = serde_json::from_value(serde_json::json!({
            "worker_kind": "codex",
            "worker_id": "w-img",
            "target_token_id": target_id,
            "title": "Conflicting artifact fields",
            "summary": "Should reject both content and source_path",
            "artifacts": [
                { "rel_path": "a.txt", "content": "hi", "source_path": src_png.to_string_lossy() }
            ]
        }))
        .unwrap();
        assert!(rt.handoff_to_muse(conflict_req).is_err());

        // 2. Claim payload after requeue includes existing_handoff_files and previous_result_summary.
        let task = post(&rt, &p, "Carry handoff files across agents", &[]);
        let mut w1 = worker();
        w1.worker_id = "w-first".into();
        let c1 = rt.claim_task(&task.task_id, w1, None).unwrap();
        std::fs::write(
            PathBuf::from(&c1.handoff_dir).join("notes.md"),
            "prior notes",
        )
        .unwrap();
        rt.submit_result(
            &task.task_id,
            "w-first",
            ResultSubmitInput {
                summary: "Completed phase 1, tests still pending".into(),
                verification_runs: vec![],
                checklist: vec![],
                external_ref: None,
                self_reported_usage: None,
                ..Default::default()
            },
        )
        .unwrap();
        rt.requeue_task_with_progress(
            &task.task_id,
            "desktop:local",
            "switching to second agent",
            Some("UI done, please finish unit tests"),
        )
        .unwrap();
        let mut w2 = worker();
        w2.worker_id = "w-second".into();
        let c2 = rt.claim_task(&task.task_id, w2, None).unwrap();
        assert_eq!(
            c2.previous_attempt
                .as_ref()
                .and_then(|pa| pa.progress_summary.as_deref()),
            Some("UI done, please finish unit tests")
        );
        assert_eq!(
            c2.previous_result_summary.as_deref(),
            Some("Completed phase 1, tests still pending")
        );
        assert!(
            c2.existing_handoff_files
                .iter()
                .any(|f| f.rel_path == "notes.md")
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn external_manual_conflict_resolution_syncs_worktree_merged_state() {
        let (base, project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::StrictApproval);

        let mut req = sample_req(
            "manual-conflict-sync-1",
            Some(WorkspaceMode::ManagedWorktree),
        );
        req.require_plan_review = false;
        let (_, view) = rt.submit_task(&principal, req, "127.0.0.1").unwrap();
        rt.decide_approval(&view.task_id, true, "desktop:local", None)
            .unwrap();
        let w = worker();
        let wid = w.worker_id.clone();
        let claimed = rt.claim_task(&view.task_id, w, None).unwrap();
        let wt_cwd = PathBuf::from(&claimed.effective_cwd);

        // Agent edits README.md in worktree and commits.
        std::fs::write(wt_cwd.join("README.md"), "agent-side change\n").unwrap();
        let run_git = |dir: &Path, args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(dir)
                .status()
                .unwrap();
            assert!(status.success(), "git {:?} failed in {:?}", args, dir);
        };
        run_git(&wt_cwd, &["add", "README.md"]);
        run_git(
            &wt_cwd,
            &[
                "-c",
                "user.name=Agent",
                "-c",
                "user.email=agent@local",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "agent change",
            ],
        );

        rt.submit_result(
            &view.task_id,
            &wid,
            ResultSubmitInput {
                summary: "Updated README".into(),
                verification_runs: vec![],
                checklist: vec![],
                external_ref: None,
                self_reported_usage: None,
                ..Default::default()
            },
        )
        .unwrap();
        rt.reply_task(
            None,
            "desktop:local",
            &view.task_id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::Accept,
                message: None,
                failed_criteria: vec![],
                ..Default::default()
            },
        )
        .unwrap();

        // Create a conflicting commit on the primary repository branch.
        std::fs::write(project_dir.join("README.md"), "main-side conflict\n").unwrap();
        run_git(&project_dir, &["add", "README.md"]);
        run_git(
            &project_dir,
            &[
                "-c",
                "user.name=Owner",
                "-c",
                "user.email=owner@local",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "main conflicting edit",
            ],
        );

        // Automated merge fails on conflict and leaves merged = false.
        assert!(rt.merge_worktree(&view.task_id).is_err());
        let before = rt.get_task_detail(&view.task_id).unwrap();
        assert!(!before.worktree_merged);
        let branch = before.worktree_branch.clone().unwrap();

        // Checking out a detached HEAD at the task commit must NOT falsely mark merged.
        let main_branch_name = String::from_utf8(
            std::process::Command::new("git")
                .args(["symbolic-ref", "--short", "HEAD"])
                .current_dir(&project_dir)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_owned();
        let wt_commit = String::from_utf8(
            std::process::Command::new("git")
                .args(["rev-parse", &branch])
                .current_dir(&project_dir)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_owned();
        run_git(&project_dir, &["checkout", "--detach", &wt_commit]);
        let detached_list = rt.list_space_tasks(None);
        let detached_item = detached_list
            .iter()
            .find(|t| t.task_id == view.task_id)
            .unwrap();
        assert!(
            !detached_item.worktree_merged,
            "detached HEAD at task commit must not falsely mark merged"
        );
        run_git(&project_dir, &["checkout", &main_branch_name]);

        // User resolves the conflict manually in the primary repo and commits.
        let merge_start = std::process::Command::new("git")
            .args(["merge", &branch])
            .current_dir(&project_dir)
            .output()
            .unwrap();
        assert!(
            !merge_start.status.success(),
            "expected real merge conflict"
        );
        // Mid-merge (MERGE_HEAD present) must NOT falsely mark merged.
        let mid = rt.get_task_detail(&view.task_id).unwrap();
        assert!(!mid.worktree_merged);

        std::fs::write(
            project_dir.join("README.md"),
            "resolved both main and agent changes\n",
        )
        .unwrap();
        run_git(&project_dir, &["add", "README.md"]);
        run_git(
            &project_dir,
            &[
                "-c",
                "user.name=Owner",
                "-c",
                "user.email=owner@local",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--no-edit",
            ],
        );

        // Listing tasks directly (as the Tasks page does) automatically syncs merged = true.
        let listed = rt.list_space_tasks(None);
        let listed_item = listed.iter().find(|t| t.task_id == view.task_id).unwrap();
        assert!(listed_item.worktree_merged);
        assert!(!listed_item.worktree_has_unmerged);

        // Opening task details stays consistent and emits `worktree_merged` only once.
        let after = rt.get_task_detail(&view.task_id).unwrap();
        assert!(after.worktree_merged);
        assert!(!after.worktree_has_unmerged);
        let merge_event_count = after
            .events
            .iter()
            .filter(|e| e.kind == "worktree_merged")
            .count();
        assert_eq!(merge_event_count, 1);

        // Clicking merge again succeeds idempotently instead of failing.
        assert!(rt.merge_worktree(&view.task_id).is_ok());

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn merge_worktree_refuses_wrong_branch_and_detached_head() {
        let (base, project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::StrictApproval);

        let run_git = |dir: &Path, args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(dir)
                .status()
                .unwrap();
            assert!(status.success(), "git {:?} failed in {:?}", args, dir);
        };
        let git_rev = |dir: &Path, spec: &str| -> String {
            let out = std::process::Command::new("git")
                .args(["rev-parse", spec])
                .current_dir(dir)
                .output()
                .unwrap();
            assert!(out.status.success());
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };

        let target_branch = String::from_utf8(
            std::process::Command::new("git")
                .args(["symbolic-ref", "--short", "HEAD"])
                .current_dir(&project_dir)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_owned();

        let mut req = sample_req("branch-guard-merge", Some(WorkspaceMode::ManagedWorktree));
        req.require_plan_review = false;
        let (_, view) = rt.submit_task(&principal, req, "127.0.0.1").unwrap();
        rt.decide_approval(&view.task_id, true, "desktop:local", None)
            .unwrap();

        let w = worker();
        let wid = w.worker_id.clone();
        let claim = rt.claim_task(&view.task_id, w, None).unwrap();
        let wt_cwd = PathBuf::from(&claim.effective_cwd);
        std::fs::write(wt_cwd.join("feature.txt"), "task commit\n").unwrap();
        run_git(&wt_cwd, &["add", "feature.txt"]);
        run_git(
            &wt_cwd,
            &[
                "-c",
                "user.name=Agent",
                "-c",
                "user.email=agent@local",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "task feature",
            ],
        );
        let task_tip = git_rev(&wt_cwd, "HEAD");

        rt.submit_result(
            &view.task_id,
            &wid,
            ResultSubmitInput {
                summary: "Added feature.txt".into(),
                verification_runs: vec![],
                checklist: vec![],
                external_ref: None,
                self_reported_usage: None,
                ..Default::default()
            },
        )
        .unwrap();
        rt.reply_task(
            None,
            "desktop:local",
            &view.task_id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::Accept,
                message: None,
                failed_criteria: vec![],
                ..Default::default()
            },
        )
        .unwrap();

        // Switch primary repository to a clean unrelated branch.
        let target_before = git_rev(&project_dir, &format!("refs/heads/{target_branch}"));
        run_git(&project_dir, &["checkout", "-b", "unrelated"]);
        let unrelated_before = git_rev(&project_dir, "refs/heads/unrelated");

        // Active merge MUST be rejected and leave both branches and task state untouched.
        let wrong_branch_err = rt
            .merge_worktree(&view.task_id)
            .expect_err("merge into unrelated branch must be rejected");
        let err_debug = format!("{wrong_branch_err:?}");
        assert!(
            err_debug.contains(&target_branch),
            "error should guide switching back to target branch: {err_debug}"
        );
        assert_eq!(
            git_rev(&project_dir, "refs/heads/unrelated"),
            unrelated_before
        );
        assert_eq!(
            git_rev(&project_dir, &format!("refs/heads/{target_branch}")),
            target_before
        );
        assert!(!rt.get_task_detail(&view.task_id).unwrap().worktree_merged);

        // Detached HEAD MUST also be rejected.
        run_git(&project_dir, &["checkout", "--detach", &target_before]);
        assert!(rt.merge_worktree(&view.task_id).is_err());
        assert!(!rt.get_task_detail(&view.task_id).unwrap().worktree_merged);

        // Switching back to the recorded target branch succeeds and merges task_tip into target_branch.
        run_git(&project_dir, &["checkout", &target_branch]);
        rt.merge_worktree(&view.task_id)
            .expect("merge on original target branch should succeed");
        let is_ancestor = std::process::Command::new("git")
            .args([
                "merge-base",
                "--is-ancestor",
                &task_tip,
                &format!("refs/heads/{target_branch}"),
            ])
            .current_dir(&project_dir)
            .status()
            .unwrap();
        assert!(is_ancestor.success());
        assert!(rt.get_task_detail(&view.task_id).unwrap().worktree_merged);

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn handoff_ledger_survives_multi_hop_circuit_breaks_and_persists_short_codes() {
        use crate::core::agent_tokens::AgentTokenDraft;
        let (base, _project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let home = base.join("home");
        rt.access
            .create_agent_token(
                AgentTokenDraft {
                    note: "Muse".into(),
                    scopes: AgentTokenScopes {
                        search: true,
                        read: true,
                        write: true,
                        exec: false,
                        agent_tasks: true,
                    },
                    agent_task_inbox_mode: AgentTaskInboxMode::NotifyDirect,
                    roots: None,
                    ..Default::default()
                },
                false,
                |_| {},
            )
            .unwrap();

        // Global monotonic short codes across normal tasks & reverse handoffs.
        let mut req1 = sample_req("ledger-t1", Some(WorkspaceMode::Inplace));
        req1.require_plan_review = false;
        let (_, t1) = rt.submit_task(&principal, req1, "127.0.0.1").unwrap();
        assert_eq!(t1.short_code.as_deref(), Some("#1"));

        let rev = rt
            .handoff_to_muse(
                serde_json::from_value(serde_json::json!({
                    "worker_kind": "codex",
                    "worker_id": "w-rev",
                    "title": "Reverse check",
                    "summary": "Review done"
                }))
                .unwrap(),
            )
            .unwrap();
        assert_eq!(rev["short_code"].as_str(), Some("#2"));

        // Hop 1: Worker A records a ruled-out approach + an irreversible side effect.
        let mut w1 = worker();
        w1.worker_id = "w-hop-1".into();
        let c1 = rt.claim_task(&t1.task_id, w1, None).unwrap();
        assert_eq!(c1.short_code.as_deref(), Some("#1"));
        assert!(c1.boundary_notice.contains("VERIFY BEFORE REPORTING"));
        let r1 = rt
            .release_claim_with_details(
                &t1.task_id,
                "w-hop-1",
                "quota reached on hop 1",
                ReleaseDetails {
                    progress_summary: Some("Tried cache approach".into()),
                    next_step: Some("Switch to streaming parser".into()),
                    unverified: vec!["integration test".into()],
                    pointers: vec![ContextPointer {
                        path: "src/parser.rs".into(),
                        note: "entry point".into(),
                    }],
                    failed_attempts: vec![FailedAttempt {
                        approach: "in-memory cache".into(),
                        outcome: "OOM on large file".into(),
                        reason_ruled_out: "exceeds 512MB budget".into(),
                        recorded_by: None,
                        recorded_at: None,
                    }],
                    side_effects: vec![SideEffectRecord {
                        action: "applied DB migration 004".into(),
                        target: "staging-db".into(),
                        reversible: Some(false),
                        recorded_by: None,
                        recorded_at: None,
                    }],
                },
            )
            .unwrap();
        assert_eq!(r1.status, AgentTaskStatus::Queued);
        assert_eq!(r1.handoff_count, 1);

        // Hop 2: Worker B releases with its own approach; Hop 1 ledger entries must survive.
        let mut w2 = worker();
        w2.worker_id = "w-hop-2".into();
        let c2 = rt.claim_task(&t1.task_id, w2, None).unwrap();
        assert_eq!(c2.failed_attempts.len(), 1);
        assert_eq!(c2.side_effects.len(), 1);
        assert_eq!(
            c2.previous_attempt
                .as_ref()
                .and_then(|p| p.next_step.as_deref()),
            Some("Switch to streaming parser")
        );
        assert!(c2.boundary_notice.contains("HANDOFF LEDGER"));

        let r2 = rt
            .release_claim_with_details(
                &t1.task_id,
                "w-hop-2",
                "quota reached on hop 2",
                ReleaseDetails {
                    progress_summary: Some("Streaming prototype half done".into()),
                    next_step: Some("Finish error handling".into()),
                    unverified: vec!["error path test".into()],
                    pointers: vec![ContextPointer {
                        path: "src/stream.rs".into(),
                        note: "partial implementation".into(),
                    }],
                    failed_attempts: vec![
                        // Duplicate approach (case-insensitive) updates existing entry.
                        FailedAttempt {
                            approach: "In-Memory Cache".into(),
                            outcome: "OOM confirmed".into(),
                            reason_ruled_out: "do not retry".into(),
                            recorded_by: None,
                            recorded_at: None,
                        },
                        FailedAttempt {
                            approach: "regex line split".into(),
                            outcome: "breaks multiline strings".into(),
                            reason_ruled_out: "needs state machine".into(),
                            recorded_by: None,
                            recorded_at: None,
                        },
                    ],
                    side_effects: vec![],
                },
            )
            .unwrap();
        assert_eq!(r2.status, AgentTaskStatus::Queued);
        assert_eq!(r2.handoff_count, 2);
        assert_eq!(r2.failed_attempts.len(), 2);
        assert_eq!(r2.side_effects.len(), 1);
        assert_eq!(r2.side_effects[0].action, "applied DB migration 004");
        assert_eq!(r2.side_effects[0].reversible, Some(false));

        // Hop 3 -> Queued (handoff_count = 3); Hop 4 -> circuit breaker EscalatedToUser (4/4).
        let mut w3 = worker();
        w3.worker_id = "w-hop-3".into();
        let c3 = rt.claim_task(&t1.task_id, w3, None).unwrap();
        assert_eq!(c3.failed_attempts.len(), 2);
        assert_eq!(c3.side_effects.len(), 1);
        assert_eq!(
            c3.previous_attempt
                .as_ref()
                .and_then(|p| p.next_step.as_deref()),
            Some("Finish error handling")
        );
        let r3 = rt
            .release_claim(&t1.task_id, "w-hop-3", "hop 3 pause", None)
            .unwrap();
        assert_eq!(r3.status, AgentTaskStatus::Queued);
        assert_eq!(r3.handoff_count, 3);

        let mut w4 = worker();
        w4.worker_id = "w-hop-4".into();
        rt.claim_task(&t1.task_id, w4, None).unwrap();
        let r4 = rt
            .release_claim(&t1.task_id, "w-hop-4", "hop 4 pause", None)
            .unwrap();
        assert_eq!(r4.status, AgentTaskStatus::EscalatedToUser);
        assert_eq!(r4.handoff_count, 4);
        assert_eq!(r4.max_handoffs, 4);
        assert_eq!(
            r4.terminal_reason.as_deref(),
            Some("max handoffs (4) reached; escalated to user")
        );
        let detail = rt.get_task_detail(&t1.task_id).unwrap();
        assert!(
            detail
                .events
                .iter()
                .any(|e| e.kind == "handoff_limit_reached")
        );

        // Human explicit requeue from EscalatedToUser bumps max_handoffs and resumes cleanly.
        let resumed = rt
            .reply_task(
                None,
                "desktop:local",
                &t1.task_id,
                AgentTaskReplyRequest {
                    action: AgentTaskReplyAction::Requeue,
                    message: Some("try once more with stronger model".into()),
                    failed_criteria: vec![],
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(resumed.status, AgentTaskStatus::Queued);
        assert_eq!(resumed.max_handoffs, 5);
        assert_eq!(resumed.failed_attempts.len(), 2);
        assert_eq!(resumed.side_effects.len(), 1);

        // Desktop user manual requeue right at the boundary (4/5 -> 5) must NOT self-escalate;
        // it reopens directly to Queued and keeps max_handoffs > handoff_count.
        let mut w5 = worker();
        w5.worker_id = "w-hop-5".into();
        rt.claim_task(&t1.task_id, w5, None).unwrap();
        let desktop_requeued = rt
            .requeue_task_with_progress(&t1.task_id, "desktop:local", "manual switch", None)
            .unwrap();
        assert_eq!(desktop_requeued.status, AgentTaskStatus::Queued);
        assert_eq!(desktop_requeued.handoff_count, 5);
        assert!(desktop_requeued.max_handoffs > desktop_requeued.handoff_count);

        // Oversized next_step (> 500 chars) is safely truncated instead of rejecting handoff.
        let mut w6 = worker();
        w6.worker_id = "w-hop-6".into();
        rt.claim_task(&t1.task_id, w6, None).unwrap();
        let long_next = "a".repeat(620);
        let r6 = rt
            .release_claim_with_details(
                &t1.task_id,
                "w-hop-6",
                "hit limit with verbose next_step",
                ReleaseDetails {
                    next_step: Some(long_next),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            r6.previous_attempt
                .as_ref()
                .and_then(|p| p.next_step.as_ref())
                .map(|s| s.chars().count()),
            Some(500)
        );

        // Reload from disk: short code sequence persists monotonically & allocates T-3.
        let profile = RuntimeProfile {
            kind: ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let (reloaded_access, _) = AccessRuntime::open(&profile);
        let reloaded = AgentTaskRuntime::new(
            &home,
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::NotifyDirect,
            reloaded_access,
        );
        let mut req3 = sample_req("ledger-t3", Some(WorkspaceMode::Inplace));
        req3.require_plan_review = false;
        let (_, t3) = reloaded.submit_task(&principal, req3, "127.0.0.1").unwrap();
        assert_eq!(t3.short_code.as_deref(), Some("#3"));
        let reloaded_t1 = reloaded.get_task_detail(&t1.task_id).unwrap();
        assert_eq!(reloaded_t1.short_code.as_deref(), Some("#1"));
        assert_eq!(parse_short_code_seq("#12"), Some(12));
        assert_eq!(parse_short_code_seq("T-12"), Some(12));
        assert_eq!(parse_short_code_seq("t-9"), Some(9));
        assert_eq!(reloaded_t1.failed_attempts.len(), 2);
        assert_eq!(reloaded_t1.failed_attempts_dropped, 0);
        assert_eq!(reloaded_t1.side_effects.len(), 1);

        // Verify failed_attempts_dropped counts evictions beyond MAX_FAILED_ATTEMPTS (10).
        let mut attempts = Vec::new();
        let batch1: Vec<FailedAttempt> = (1..=8)
            .map(|i| FailedAttempt {
                approach: format!("approach-{i}"),
                outcome: "failed".into(),
                reason_ruled_out: "n/a".into(),
                recorded_by: None,
                recorded_at: None,
            })
            .collect();
        assert_eq!(merge_failed_attempts(&mut attempts, batch1), 0);
        let batch2: Vec<FailedAttempt> = (9..=13)
            .map(|i| FailedAttempt {
                approach: format!("approach-{i}"),
                outcome: "failed".into(),
                reason_ruled_out: "n/a".into(),
                recorded_by: None,
                recorded_at: None,
            })
            .collect();
        assert_eq!(merge_failed_attempts(&mut attempts, batch2), 3);
        assert_eq!(attempts.len(), super::super::model::MAX_FAILED_ATTEMPTS);

        // Backward compatibility: legacy PreviousAttempt JSON without new fields deserializes cleanly.
        let legacy_prev: PreviousAttempt = serde_json::from_value(serde_json::json!({
            "worker": null,
            "reason": "old reason",
            "released_by": "desktop:local",
            "released_at": "2026-12-01T00:00:00Z"
        }))
        .unwrap();
        assert!(legacy_prev.next_step.is_none());
        assert!(legacy_prev.unverified.is_empty());
        assert!(legacy_prev.pointers.is_empty());
        assert!(!legacy_prev.auto_drafted);

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn audit_regressions_escalation_guard_snapshot_preservation_stale_requeue_and_side_effects() {
        let (base, _home, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let mut req = sample_req("audit-regression-1", Some(WorkspaceMode::Inplace));
        req.require_plan_review = false;
        req.max_revisions = Some(1);
        let (_, task) = rt.submit_task(&principal, req, "127.0.0.1").unwrap();
        let orig_spec_hash = rt.get_task_detail(&task.task_id).unwrap().spec_hash;

        // 4 hops ending in EscalatedToUser (4/4), with rich 4th handoff payload + case-sensitive targets.
        for hop in 1..=4 {
            let mut w = worker();
            w.worker_id = format!("w-audit-{hop}");
            w.worker_name = Some(format!("Agent-{hop}"));
            rt.claim_task(&task.task_id, w, None).unwrap();
            let details = if hop == 4 {
                ReleaseDetails {
                    progress_summary: Some("hop4 summary".into()),
                    next_step: Some("NEXT_HOP4_MARKER".into()),
                    unverified: vec!["verify-hop4".into()],
                    pointers: vec![ContextPointer {
                        path: "src/hop4.rs".into(),
                        note: "entry".into(),
                    }],
                    side_effects: vec![
                        SideEffectRecord {
                            action: "write table".into(),
                            target: "server/Order".into(),
                            reversible: Some(false),
                            recorded_by: None,
                            recorded_at: None,
                        },
                        SideEffectRecord {
                            action: "write table".into(),
                            target: "server/order".into(),
                            reversible: Some(true),
                            recorded_by: None,
                            recorded_at: None,
                        },
                    ],
                    ..Default::default()
                }
            } else {
                ReleaseDetails::default()
            };
            rt.release_claim_with_details(&task.task_id, &format!("w-audit-{hop}"), "hop", details)
                .unwrap();
        }
        let escalated = rt.get_task_detail(&task.task_id).unwrap();
        assert_eq!(escalated.status, AgentTaskStatus::EscalatedToUser);
        assert_eq!(escalated.handoff_count, 4);
        assert_eq!(escalated.max_handoffs, 4);
        // #22: Case-sensitive targets stay distinct and irreversible flag stays on server/Order only.
        assert_eq!(escalated.side_effects.len(), 2);
        assert_eq!(
            escalated
                .side_effects
                .iter()
                .find(|s| s.target == "server/Order")
                .and_then(|s| s.reversible),
            Some(false)
        );
        assert_eq!(
            escalated
                .side_effects
                .iter()
                .find(|s| s.target == "server/order")
                .and_then(|s| s.reversible),
            Some(true)
        );

        // #01: Muse control-plane /requeue MUST NOT bypass EscalatedToUser manual confirmation.
        let muse_bypass = rt.reply_task(
            Some(&principal.token_id),
            &format!("muse:{}", principal.display_label()),
            &task.task_id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::Requeue,
                message: Some("muse auto retry".into()),
                failed_criteria: vec![],
                ..Default::default()
            },
        );
        assert!(matches!(muse_bypass, Err(TaskError::Conflict(_))));
        assert_eq!(
            rt.get_task_detail(&task.task_id).unwrap().status,
            AgentTaskStatus::EscalatedToUser
        );

        // #02 + #19: Desktop approval with empty note preserves 4th handoff snapshot AND does NOT bump spec.max_revisions.
        let resumed = rt
            .requeue_task_with_progress_checked(
                &task.task_id,
                "desktop:local",
                "handed off by user to another agent",
                None,
                Some(escalated.last_change_seq),
            )
            .unwrap();
        assert_eq!(resumed.status, AgentTaskStatus::Queued);
        assert_eq!(resumed.handoff_count, 4);
        assert_eq!(resumed.max_handoffs, 5);
        assert_eq!(resumed.max_revisions, 1);
        let detail_after_resume = rt.get_task_detail(&task.task_id).unwrap();
        assert_eq!(detail_after_resume.spec.max_revisions, 1);
        assert_eq!(detail_after_resume.spec_hash, orig_spec_hash);
        let prev = detail_after_resume
            .previous_attempt
            .as_ref()
            .expect("4th handoff snapshot must be preserved");
        assert_eq!(
            prev.worker.as_ref().map(|w| w.worker_id.as_str()),
            Some("w-audit-4")
        );
        assert_eq!(prev.progress_summary.as_deref(), Some("hop4 summary"));
        assert_eq!(prev.next_step.as_deref(), Some("NEXT_HOP4_MARKER"));
        assert_eq!(prev.unverified, vec!["verify-hop4".to_owned()]);
        assert_eq!(prev.pointers.len(), 1);
        assert_eq!(prev.pointers[0].path, "src/hop4.rs");

        // Worker 5 claims and receives the preserved 4th handoff snapshot intact.
        let mut w5 = worker();
        w5.worker_id = "w-audit-5".into();
        let claim5 = rt.claim_task(&task.task_id, w5, None).unwrap();
        assert_eq!(
            claim5
                .previous_attempt
                .as_ref()
                .and_then(|p| p.next_step.as_deref()),
            Some("NEXT_HOP4_MARKER")
        );

        // #16 + #18: Stale expected_change_seq and >300-char reason are both rejected without mutating claim.
        let stale_seq = detail_after_resume.last_change_seq;
        let stale_err = rt.requeue_task_with_progress_checked(
            &task.task_id,
            "desktop:local",
            "handed off by user",
            None,
            Some(stale_seq),
        );
        assert!(matches!(stale_err, Err(TaskError::Conflict(_))));
        let long_reason = "x".repeat(301);
        let current_seq = rt.get_task_detail(&task.task_id).unwrap().last_change_seq;
        let long_reason_err = rt.requeue_task_with_progress_checked(
            &task.task_id,
            "desktop:local",
            &long_reason,
            None,
            Some(current_seq),
        );
        assert!(matches!(long_reason_err, Err(TaskError::Invalid(_))));
        assert_eq!(
            rt.get_task_detail(&task.task_id)
                .unwrap()
                .worker
                .as_ref()
                .map(|w| w.worker_id.as_str()),
            Some("w-audit-5")
        );

        // #04: Submitting result with unverified then requeuing carries unverified to next worker.
        rt.submit_result(
            &task.task_id,
            "w-audit-5",
            ResultSubmitInput {
                summary: "ready for review".into(),
                unverified: vec!["RESULT_UNVERIFIED_CHECK".into()],
                ..Default::default()
            },
        )
        .unwrap();
        let review_seq = rt.get_task_detail(&task.task_id).unwrap().last_change_seq;
        rt.requeue_task_with_progress_checked(
            &task.task_id,
            "desktop:local",
            "handed off by user",
            None,
            Some(review_seq),
        )
        .unwrap();
        let mut w6 = worker();
        w6.worker_id = "w-audit-6".into();
        let claim6 = rt.claim_task(&task.task_id, w6, None).unwrap();
        assert_eq!(
            claim6.previous_attempt.as_ref().unwrap().unverified,
            vec!["RESULT_UNVERIFIED_CHECK".to_owned()]
        );

        // #05: Overflowing 12 irreversible side effects increments dropped counters and surfaces warning on claim.
        let batch_a: Vec<SideEffectRecord> = (1..=12)
            .map(|i| SideEffectRecord {
                action: format!("irrev-op-{i}"),
                target: format!("db-{i}"),
                reversible: Some(false),
                recorded_by: None,
                recorded_at: None,
            })
            .collect();
        rt.release_claim_with_details(
            &task.task_id,
            "w-audit-6",
            "batch a",
            ReleaseDetails {
                side_effects: batch_a,
                ..Default::default()
            },
        )
        .unwrap();
        // Manually resume since 6/6 hit escalation, then add 13th irreversible item.
        let esc_seq = rt.get_task_detail(&task.task_id).unwrap().last_change_seq;
        rt.requeue_task_with_progress_checked(
            &task.task_id,
            "desktop:local",
            "allow overflow hop",
            None,
            Some(esc_seq),
        )
        .unwrap();
        let mut w7 = worker();
        w7.worker_id = "w-audit-7".into();
        let claim7 = rt.claim_task(&task.task_id, w7, None).unwrap();
        assert!(claim7.side_effects_dropped >= 2);
        assert!(claim7.irreversible_side_effects_dropped >= 1);
        assert!(
            claim7
                .boundary_notice
                .contains("evicted due to the 12-item cap")
        );

        // #11: Explicit max_handoffs: 0 deserializes to DEFAULT_MAX_HANDOFFS (4).
        let raw_task_json =
            serde_json::to_value(rt.current_state().tasks.get(&task.task_id).unwrap()).unwrap();
        let mut zero_json = raw_task_json.clone();
        zero_json["max_handoffs"] = serde_json::json!(0);
        let parsed: TaskRecord = serde_json::from_value(zero_json).unwrap();
        assert_eq!(
            parsed.max_handoffs,
            super::super::model::DEFAULT_MAX_HANDOFFS
        );

        // #10: Short code exhaustion at u64::MAX returns None instead of duplicating T-u64::MAX.
        {
            let mut st = rt.current_state();
            st.short_code_seq = u64::MAX;
            assert_eq!(st.allocate_short_code(), None);
            assert_eq!(st.allocate_short_code(), None);
        }

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn audit_r2_user_note_lossless_unverified_isolation_atomic_git_and_u32_cap() {
        let (base, project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let home = base.join("home");

        // --- Scenario A (3.1 + 3.3): 4,000-char previous progress + 1,000-char user note + reverted clean repo with new empty commit ---
        let mut req_a = sample_req("r2-lossless-note", Some(WorkspaceMode::Inplace));
        req_a.require_plan_review = false;
        let (_, task_a) = rt.submit_task(&principal, req_a, "127.0.0.1").unwrap();
        let full_progress = "P".repeat(4000);
        let user_note_1000 = format!("{}NO_RESEND_END", "U".repeat(987));
        assert_eq!(user_note_1000.chars().count(), 1000);

        for hop in 1..=4 {
            let mut w = worker();
            w.worker_id = format!("r2-a-{hop}");
            rt.claim_task(&task_a.task_id, w, None).unwrap();
            if hop == 4 {
                // Modify src/app.rs before hop 4 releases so changed_files contains src/app.rs.
                std::fs::write(project_dir.join("src/app.rs"), "fn main() { /* hop4 */ }\n")
                    .unwrap();
            }
            let details = if hop == 4 {
                ReleaseDetails {
                    progress_summary: Some(full_progress.clone()),
                    next_step: Some("CONTINUE_STEP".into()),
                    unverified: vec!["HOP4_UNVERIFIED".into()],
                    pointers: vec![ContextPointer {
                        path: "src/app.rs".into(),
                        note: "hop4 entry".into(),
                    }],
                    ..Default::default()
                }
            } else {
                ReleaseDetails::default()
            };
            rt.release_claim_with_details(&task_a.task_id, &format!("r2-a-{hop}"), "hop", details)
                .unwrap();
        }
        let before_resume = rt.get_task_detail(&task_a.task_id).unwrap();
        assert_eq!(before_resume.status, AgentTaskStatus::EscalatedToUser);
        let prev_before = before_resume.previous_attempt.as_ref().unwrap();
        assert!(prev_before.changed_files.iter().any(|f| f == "src/app.rs"));
        let old_head = prev_before.head_commit.clone();

        // Revert src/app.rs cleanly AND create an empty commit changing HEAD before desktop resumes.
        std::fs::write(project_dir.join("src/app.rs"), "fn main() {}\n").unwrap();
        run_git(
            &project_dir,
            &["commit", "--allow-empty", "-m", "empty head bump"],
        );

        rt.requeue_task_with_progress_checked(
            &task_a.task_id,
            "desktop:local",
            "handed off by user to another agent",
            Some(&user_note_1000),
            Some(before_resume.last_change_seq),
        )
        .unwrap();

        // Reload runtime from disk to ensure persistence preserves both 4,000-char progress and 1,000-char user_note.
        let profile = RuntimeProfile {
            kind: ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let (reloaded_access, _) = AccessRuntime::open(&profile);
        let reloaded = AgentTaskRuntime::new(
            &home,
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::NotifyDirect,
            reloaded_access,
        );
        let mut w5 = worker();
        w5.worker_id = "r2-a-5".into();
        let claim5 = reloaded.claim_task(&task_a.task_id, w5, None).unwrap();
        let prev5 = claim5.previous_attempt.as_ref().unwrap();
        assert_eq!(
            prev5.progress_summary.as_deref(),
            Some(full_progress.as_str())
        );
        assert_eq!(prev5.user_note.as_deref(), Some(user_note_1000.as_str()));
        assert_eq!(prev5.next_step.as_deref(), Some("CONTINUE_STEP"));
        assert_eq!(prev5.unverified, vec!["HOP4_UNVERIFIED".to_owned()]);
        assert_eq!(prev5.pointers.len(), 1);
        assert!(claim5.boundary_notice.contains("NO_RESEND_END"));
        // 3.3: Git evidence updated atomically — new head_commit paired with clean empty changed_files.
        assert_ne!(prev5.head_commit, old_head);
        assert!(prev5.changed_files.is_empty());
        assert!(prev5.diff_stat.is_empty());

        // --- Scenario B (3.2): w1 submits CHECK_A -> revised -> CHECK_B -> requeue -> w2 gets CHECK_B,
        //     but w2/w3/w4 releasing without unverified + desktop resume MUST NOT attribute w1's CHECK_B to w4 ---
        let mut req_b = sample_req("r2-unverified-attribution", Some(WorkspaceMode::Inplace));
        req_b.require_plan_review = false;
        req_b.max_revisions = Some(3);
        let (_, task_b) = reloaded
            .submit_task(&principal, req_b, "127.0.0.1")
            .unwrap();

        let mut wb1 = worker();
        wb1.worker_id = "w1".into();
        reloaded.claim_task(&task_b.task_id, wb1, None).unwrap();
        reloaded
            .submit_result(
                &task_b.task_id,
                "w1",
                ResultSubmitInput {
                    summary: "rev1".into(),
                    unverified: vec!["CHECK_A".into()],
                    ..Default::default()
                },
            )
            .unwrap();
        reloaded
            .reply_task(
                None,
                "desktop:local",
                &task_b.task_id,
                AgentTaskReplyRequest {
                    action: AgentTaskReplyAction::RequestRevision,
                    message: Some("fix rev1".into()),
                    failed_criteria: vec![],
                    ..Default::default()
                },
            )
            .unwrap();
        reloaded
            .submit_result(
                &task_b.task_id,
                "w1",
                ResultSubmitInput {
                    summary: "rev2".into(),
                    unverified: vec!["CHECK_B".into()],
                    ..Default::default()
                },
            )
            .unwrap();
        // Desktop requeue right from AwaitingReview passes CHECK_B to w2.
        let seq_rev2 = reloaded
            .get_task_detail(&task_b.task_id)
            .unwrap()
            .last_change_seq;
        reloaded
            .requeue_task_with_progress_checked(
                &task_b.task_id,
                "desktop:local",
                "switch from review",
                None,
                Some(seq_rev2),
            )
            .unwrap();
        let mut wb2 = worker();
        wb2.worker_id = "w2".into();
        let claim_b2 = reloaded.claim_task(&task_b.task_id, wb2, None).unwrap();
        assert_eq!(
            claim_b2.previous_attempt.as_ref().unwrap().unverified,
            vec!["CHECK_B".to_owned()]
        );

        // Even if w1 reclaims later in Running state and releases without unverified, old CHECK_B must NOT reappear.
        reloaded
            .release_claim_with_details(&task_b.task_id, "w2", "hop2", ReleaseDetails::default())
            .unwrap();
        let mut wb1_again = worker();
        wb1_again.worker_id = "w1".into();
        reloaded
            .claim_task(&task_b.task_id, wb1_again, None)
            .unwrap();
        reloaded
            .release_claim_with_details(&task_b.task_id, "w1", "hop3", ReleaseDetails::default())
            .unwrap();
        let mut wb4 = worker();
        wb4.worker_id = "w4".into();
        let claim_b4 = reloaded.claim_task(&task_b.task_id, wb4, None).unwrap();
        assert!(
            claim_b4
                .previous_attempt
                .as_ref()
                .unwrap()
                .unverified
                .is_empty()
        );

        reloaded
            .release_claim_with_details(&task_b.task_id, "w4", "hop4", ReleaseDetails::default())
            .unwrap();
        let esc_b = reloaded.get_task_detail(&task_b.task_id).unwrap();
        assert_eq!(esc_b.status, AgentTaskStatus::EscalatedToUser);
        assert!(
            esc_b
                .previous_attempt
                .as_ref()
                .unwrap()
                .unverified
                .is_empty()
        );

        reloaded
            .requeue_task_with_progress_checked(
                &task_b.task_id,
                "desktop:local",
                "resume b",
                None,
                Some(esc_b.last_change_seq),
            )
            .unwrap();
        let mut wb5 = worker();
        wb5.worker_id = "w5".into();
        let claim_b5 = reloaded.claim_task(&task_b.task_id, wb5, None).unwrap();
        let prev_b5 = claim_b5.previous_attempt.as_ref().unwrap();
        assert_eq!(
            prev_b5.worker.as_ref().map(|w| w.worker_id.as_str()),
            Some("w4")
        );
        assert!(prev_b5.unverified.is_empty());

        // --- Scenario C (#11): handoff_count at u32::MAX returns explicit Conflict ---
        {
            let mut st = reloaded.current_state();
            let t = st.tasks.get_mut(&task_b.task_id).unwrap();
            t.status = AgentTaskStatus::EscalatedToUser;
            t.handoff_count = u32::MAX;
            t.max_handoffs = u32::MAX;
        }
        let sat_err = reloaded.requeue_task_with_progress_checked(
            &task_b.task_id,
            "desktop:local",
            "try resume saturated",
            None,
            None,
        );
        assert!(matches!(sat_err, Err(TaskError::Conflict(_))));

        // --- Scenario D (3.3 index unreadable): when .git/index is temporarily unreadable on Windows,
        //     desktop resume MUST preserve historical head_commit, changed_files, and diff_stat across reload ---
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;

            let mut req_d = sample_req("r2-index-locked", Some(WorkspaceMode::Inplace));
            req_d.require_plan_review = false;
            let (_, task_d) = reloaded
                .submit_task(&principal, req_d, "127.0.0.1")
                .unwrap();
            for hop in 1..=4 {
                let mut w = worker();
                w.worker_id = format!("r2-d-{hop}");
                reloaded.claim_task(&task_d.task_id, w, None).unwrap();
                if hop == 4 {
                    std::fs::write(
                        project_dir.join("src/app.rs"),
                        "fn main() { /* locked */ }\n",
                    )
                    .unwrap();
                }
                reloaded
                    .release_claim_with_details(
                        &task_d.task_id,
                        &format!("r2-d-{hop}"),
                        "hop",
                        ReleaseDetails::default(),
                    )
                    .unwrap();
            }
            let esc_d = reloaded.get_task_detail(&task_d.task_id).unwrap();
            assert_eq!(esc_d.status, AgentTaskStatus::EscalatedToUser);
            let prev_d_before = esc_d.previous_attempt.as_ref().unwrap();
            assert!(
                prev_d_before
                    .changed_files
                    .iter()
                    .any(|f| f == "src/app.rs")
            );
            assert!(!prev_d_before.diff_stat.is_empty());

            // Hold an exclusive handle on .git/index so rev-parse succeeds while git status/diff fail.
            let index_guard = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(project_dir.join(".git").join("index"))
                .unwrap();
            reloaded
                .requeue_task_with_progress_checked(
                    &task_d.task_id,
                    "desktop:local",
                    "resume while index locked",
                    None,
                    Some(esc_d.last_change_seq),
                )
                .unwrap();
            drop(index_guard);

            // Reload from disk and claim as worker 5: historical changed_files & diff_stat must remain intact.
            let (reloaded_access2, _) = AccessRuntime::open(&profile);
            let reloaded2 = AgentTaskRuntime::new(
                &home,
                true,
                WorkspaceMode::Inplace,
                AgentTaskInboxMode::NotifyDirect,
                reloaded_access2,
            );
            let mut wd5 = worker();
            wd5.worker_id = "r2-d-5".into();
            let claim_d5 = reloaded2.claim_task(&task_d.task_id, wd5, None).unwrap();
            let prev_d5 = claim_d5.previous_attempt.as_ref().unwrap();
            assert_eq!(prev_d5.head_commit, prev_d_before.head_commit);
            assert!(prev_d5.changed_files.iter().any(|f| f == "src/app.rs"));
            assert_eq!(prev_d5.diff_stat, prev_d_before.diff_stat);
        }

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn stability_21_inplace_handoff_preserves_initial_baseline_and_preexisting_dirty_filter() {
        let (base, project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);

        // Pre-existing uncommitted user edit BEFORE task starts must remain excluded from task diff.
        std::fs::write(project_dir.join("user_wip.txt"), "user dirty before task\n").unwrap();

        let mut req = sample_req("s21-inplace-handoff", Some(WorkspaceMode::Inplace));
        req.require_plan_review = false;
        let (_, task) = rt.submit_task(&principal, req, "127.0.0.1").unwrap();

        // Worker A claims, edits src/app.rs without committing, and releases.
        let mut wa = worker();
        wa.worker_id = "wa".into();
        rt.claim_task(&task.task_id, wa, None).unwrap();
        std::fs::write(project_dir.join("src/app.rs"), "fn main() { /* v1 */ }\n").unwrap();
        rt.release_claim_with_details(&task.task_id, "wa", "handoff", ReleaseDetails::default())
            .unwrap();
        let after_a = rt.get_task_detail(&task.task_id).unwrap();
        let prev_a = after_a.previous_attempt.as_ref().unwrap();
        assert!(prev_a.changed_files.iter().any(|f| f == "src/app.rs"));
        assert!(!prev_a.changed_files.iter().any(|f| f == "user_wip.txt"));

        // Worker B claims in the same Inplace dir, edits src/app.rs again, and submits result.
        let mut wb = worker();
        wb.worker_id = "wb".into();
        rt.claim_task(&task.task_id, wb, None).unwrap();
        std::fs::write(project_dir.join("src/app.rs"), "fn main() { /* v2 */ }\n").unwrap();
        let res = rt
            .submit_result(
                &task.task_id,
                "wb",
                ResultSubmitInput {
                    summary: "done".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            res.git_evidence
                .task_changed_files
                .iter()
                .any(|f| f == "src/app.rs"),
            "src/app.rs must stay in final review changed_files after Inplace handoff"
        );
        assert!(
            !res.git_evidence
                .task_changed_files
                .iter()
                .any(|f| f == "user_wip.txt"),
            "pre-existing user dirty file must remain excluded"
        );
        let diffs = rt.get_task_file_diffs(&task.task_id).unwrap();
        assert!(
            diffs.iter().any(|d| d.path == "src/app.rs"),
            "per-file diff must include src/app.rs"
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn stability_23_and_24_archived_space_and_active_quota_consistency() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);

        // --- #23: Archived space rejects explicit submit_task and hides queued auto-dispatch candidates ---
        let sp = rt.create_space("ArchiveTarget", None).unwrap();
        rt.set_space_archived(&sp.space_id, true).unwrap();

        let mut req_by_id = sample_req("s23-by-id", Some(WorkspaceMode::Inplace));
        req_by_id.space = Some(sp.space_id.clone());
        assert!(matches!(
            rt.submit_task(&p, req_by_id, "127.0.0.1"),
            Err(TaskError::Conflict(msg)) if msg == "space is archived"
        ));

        let mut req_by_name = sample_req("s23-by-name", Some(WorkspaceMode::Inplace));
        req_by_name.space = Some("archivetarget".into());
        assert!(matches!(
            rt.submit_task(&p, req_by_name, "127.0.0.1"),
            Err(TaskError::Conflict(msg)) if msg == "space is archived"
        ));

        // Restore space, submit a queued task, then archive space: auto-dispatch, MCP, attention, claim all agree.
        rt.set_space_archived(&sp.space_id, false).unwrap();
        let mut req_in_sp = sample_req("s23-queued", Some(WorkspaceMode::Inplace));
        req_in_sp.space = Some(sp.space_id.clone());
        let (_, t_sp) = rt.submit_task(&p, req_in_sp, "127.0.0.1").unwrap();
        assert_eq!(rt.list_queued_auto_dispatch_candidates().len(), 1);
        assert!(rt.is_task_still_queued(&t_sp.task_id));

        rt.set_space_archived(&sp.space_id, true).unwrap();
        assert_eq!(rt.snapshot().active_count, 0);
        assert_eq!(rt.attention_counts(), (0, 0));
        assert!(!rt.is_task_still_queued(&t_sp.task_id));
        assert!(rt.list_queued_auto_dispatch_candidates().is_empty());
        assert!(rt.list_tasks_for_mcp(None, None).is_empty());
        assert!(matches!(
            rt.claim_task(&t_sp.task_id, worker(), None),
            Err(TaskError::Conflict(_))
        ));

        // Clean up t_sp for quota tests.
        rt.set_space_archived(&sp.space_id, false).unwrap();
        rt.cancel_task(None, "desktop:local", &t_sp.task_id, Some("cleanup"))
            .unwrap();

        // --- #24A: Escalated task cannot bypass max_active_tasks on desktop resume ---
        let mut req_esc = sample_req("s24-esc", Some(WorkspaceMode::Inplace));
        req_esc.require_plan_review = false;
        let (_, t_esc) = rt.submit_task(&p, req_esc, "127.0.0.1").unwrap();
        for hop in 1..=4 {
            let mut w = worker();
            w.worker_id = format!("s24-w-{hop}");
            rt.claim_task(&t_esc.task_id, w, None).unwrap();
            rt.release_claim_with_details(
                &t_esc.task_id,
                &format!("s24-w-{hop}"),
                "hop",
                ReleaseDetails::default(),
            )
            .unwrap();
        }
        assert_eq!(
            rt.get_task_detail(&t_esc.task_id).unwrap().status,
            AgentTaskStatus::EscalatedToUser
        );

        let mut active_ids = Vec::new();
        for i in 0..DEFAULT_MAX_ACTIVE_TASKS {
            let req = sample_req(&format!("s24-fill-{i}"), Some(WorkspaceMode::Inplace));
            let (_, t) = rt.submit_task(&p, req, "127.0.0.1").unwrap();
            active_ids.push(t.task_id);
        }
        assert!(matches!(
            rt.submit_task(
                &p,
                sample_req("s24-overflow", Some(WorkspaceMode::Inplace)),
                "127.0.0.1"
            ),
            Err(TaskError::Busy(_))
        ));
        assert!(matches!(
            rt.requeue_task_with_progress(&t_esc.task_id, "desktop:local", "resume", None),
            Err(TaskError::Busy(_))
        ));
        assert_eq!(rt.snapshot().active_count, DEFAULT_MAX_ACTIVE_TASKS);

        // Cancel one active task -> resuming escalated task succeeds and stays within cap.
        let freed = active_ids.pop().unwrap();
        rt.cancel_task(None, "desktop:local", &freed, Some("make room"))
            .unwrap();
        rt.requeue_task_with_progress(&t_esc.task_id, "desktop:local", "resume", None)
            .unwrap();
        assert_eq!(rt.snapshot().active_count, DEFAULT_MAX_ACTIVE_TASKS);
        active_ids.push(t_esc.task_id);

        // --- #24B: Archiving queued tasks frees capacity, and restoring enforces capacity ---
        for id in &active_ids {
            rt.set_task_archived(id, true).unwrap();
        }
        assert_eq!(rt.snapshot().active_count, 0);

        let mut fresh_ids = Vec::new();
        for i in 0..DEFAULT_MAX_ACTIVE_TASKS {
            let req = sample_req(&format!("s24-fresh-{i}"), Some(WorkspaceMode::Inplace));
            let (_, t) = rt.submit_task(&p, req, "127.0.0.1").unwrap();
            fresh_ids.push(t.task_id);
        }
        assert_eq!(rt.snapshot().active_count, DEFAULT_MAX_ACTIVE_TASKS);
        assert!(matches!(
            rt.set_task_archived(&active_ids[0], false),
            Err(TaskError::Busy(_))
        ));
        rt.cancel_task(None, "desktop:local", &fresh_ids[0], Some("free one"))
            .unwrap();
        rt.set_task_archived(&active_ids[0], false).unwrap();
        assert_eq!(rt.snapshot().active_count, DEFAULT_MAX_ACTIVE_TASKS);

        // Cancel all remaining active tasks before testing space archive/restore quota.
        for id in fresh_ids.iter().skip(1) {
            rt.cancel_task(None, "desktop:local", id, Some("reset"))
                .unwrap();
        }
        rt.cancel_task(None, "desktop:local", &active_ids[0], Some("reset"))
            .unwrap();
        assert_eq!(rt.snapshot().active_count, 0);

        // --- #24C: Archiving a space frees quota, and restoring that space enforces quota ---
        let sp_q = rt.create_space("QuotaSpace", None).unwrap();
        for i in 0..DEFAULT_MAX_ACTIVE_TASKS {
            let mut req = sample_req(&format!("s24-sp-{i}"), Some(WorkspaceMode::Inplace));
            req.space = Some(sp_q.space_id.clone());
            rt.submit_task(&p, req, "127.0.0.1").unwrap();
        }
        assert_eq!(rt.snapshot().active_count, DEFAULT_MAX_ACTIVE_TASKS);
        rt.set_space_archived(&sp_q.space_id, true).unwrap();
        assert_eq!(rt.snapshot().active_count, 0);

        // With 0 active tasks, creating a new task succeeds.
        let (_, blocker) = rt
            .submit_task(
                &p,
                sample_req("s24-blocker", Some(WorkspaceMode::Inplace)),
                "127.0.0.1",
            )
            .unwrap();
        // Restoring sp_q (8 queued tasks) while 1 is active would make 9 > 8: both paths reject Busy.
        assert!(matches!(
            rt.set_space_archived(&sp_q.space_id, false),
            Err(TaskError::Busy(_))
        ));
        assert!(matches!(
            rt.rename_space(&sp_q.space_id, "QuotaSpace", Some(false)),
            Err(TaskError::Busy(_))
        ));
        rt.cancel_task(None, "desktop:local", &blocker.task_id, Some("unblock"))
            .unwrap();
        rt.set_space_archived(&sp_q.space_id, false).unwrap();
        assert_eq!(rt.snapshot().active_count, DEFAULT_MAX_ACTIVE_TASKS);

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn stability_20_meta_write_failure_rolls_back_memory_and_keeps_unique_event_seqs() {
        let (base, _, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let home = base.join("home");
        let profile = RuntimeProfile {
            kind: ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };

        let mut req = sample_req("s20-meta-lock", Some(WorkspaceMode::Inplace));
        req.require_plan_review = false;
        let (_, task) = rt.submit_task(&principal, req, "127.0.0.1").unwrap();
        let mut w1 = worker();
        w1.worker_id = "w1".into();
        rt.claim_task(&task.task_id, w1, None).unwrap();

        let before = rt.get_task_detail(&task.task_id).unwrap();
        assert_eq!(before.status, AgentTaskStatus::Running);
        let events_before = rt.store.read_events(&task.task_id);
        let max_seq_before = events_before.iter().map(|e| e.seq).max().unwrap_or(0);

        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;

            // Exclusively lock meta.json so atomic_write_json fails to replace it.
            let meta_path = rt.store.task_dir(&task.task_id).join("meta.json");
            let meta_lock = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&meta_path)
                .unwrap();

            let err = rt.release_claim_with_details(
                &task.task_id,
                "w1",
                "handoff under lock",
                ReleaseDetails {
                    side_effects: vec![SideEffectRecord {
                        action: "migrated staging DB".into(),
                        target: "staging-db".into(),
                        reversible: Some(false),
                        recorded_by: None,
                        recorded_at: None,
                    }],
                    ..Default::default()
                },
            );
            assert!(matches!(err, Err(TaskError::Internal(_))));

            // Memory must be rolled back cleanly and events.jsonl must NOT contain an orphan event.
            let after_fail = rt.get_task_detail(&task.task_id).unwrap();
            assert_eq!(after_fail.status, AgentTaskStatus::Running);
            assert_eq!(
                after_fail.worker.as_ref().map(|w| w.worker_id.as_str()),
                Some("w1")
            );
            assert_eq!(after_fail.handoff_count, 0);
            assert!(after_fail.side_effects.is_empty());
            assert_eq!(after_fail.last_change_seq, before.last_change_seq);
            assert_eq!(
                rt.store.read_events(&task.task_id).len(),
                events_before.len()
            );

            drop(meta_lock);

            // Scenario 1: Immediate restart without retry produces strictly increasing unique event seqs.
            let (access_restarted, _) = AccessRuntime::open(&profile);
            let rt_restarted = AgentTaskRuntime::new(
                &home,
                true,
                WorkspaceMode::Inplace,
                AgentTaskInboxMode::NotifyDirect,
                access_restarted,
            );
            let restarted_detail = rt_restarted.get_task_detail(&task.task_id).unwrap();
            assert_eq!(restarted_detail.status, AgentTaskStatus::Running);
            assert!(restarted_detail.host_restarted_stale);
            assert_eq!(restarted_detail.handoff_count, 0);
            assert!(restarted_detail.side_effects.is_empty());
            let restarted_events = rt_restarted.store.read_events(&task.task_id);
            let seqs: Vec<u64> = restarted_events.iter().map(|e| e.seq).collect();
            let unique: std::collections::BTreeSet<u64> = seqs.iter().copied().collect();
            assert_eq!(
                seqs.len(),
                unique.len(),
                "event seqs must be unique: {seqs:?}"
            );
            assert!(seqs.windows(2).all(|w| w[0] < w[1]));

            // Scenario 2: Original worker can retry release cleanly after unlock/restart.
            rt_restarted
                .release_claim_with_details(
                    &task.task_id,
                    "w1",
                    "retry after unlock",
                    ReleaseDetails {
                        side_effects: vec![SideEffectRecord {
                            action: "migrated staging DB".into(),
                            target: "staging-db".into(),
                            reversible: Some(false),
                            recorded_by: None,
                            recorded_at: None,
                        }],
                        ..Default::default()
                    },
                )
                .unwrap();
            let released = rt_restarted.get_task_detail(&task.task_id).unwrap();
            assert_eq!(released.status, AgentTaskStatus::Queued);
            assert_eq!(released.handoff_count, 1);
            assert_eq!(released.side_effects.len(), 1);
        }

        // Cross-platform recovery check: even if events.jsonl already has a higher seq than meta.json
        // (e.g. from a hard crash), startup recovery must reconcile event_seq and never reuse a seq.
        let mut req2 = sample_req("s20-orphan-event", Some(WorkspaceMode::Inplace));
        req2.require_plan_review = false;
        let (_, task2) = rt.submit_task(&principal, req2, "127.0.0.1").unwrap();
        let mut w2 = worker();
        w2.worker_id = "w2".into();
        rt.claim_task(&task2.task_id, w2, None).unwrap();
        let next_orphan_seq = max_seq_before + 10;
        rt.store
            .append_event(
                &task2.task_id,
                &TaskEvent {
                    seq: next_orphan_seq,
                    ts: now_iso(),
                    kind: "simulated_crash_event".into(),
                    actor: "test".into(),
                    status: None,
                    detail: None,
                },
            )
            .unwrap();
        let (access_crash, _) = AccessRuntime::open(&profile);
        let rt_crash = AgentTaskRuntime::new(
            &home,
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::NotifyDirect,
            access_crash,
        );
        let crash_events = rt_crash.store.read_events(&task2.task_id);
        let crash_seqs: Vec<u64> = crash_events.iter().map(|e| e.seq).collect();
        let crash_unique: std::collections::BTreeSet<u64> = crash_seqs.iter().copied().collect();
        assert_eq!(
            crash_seqs.len(),
            crash_unique.len(),
            "startup recovery must not duplicate event seqs: {crash_seqs:?}"
        );
        assert_eq!(crash_seqs.last().copied(), Some(next_orphan_seq + 1));

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn stability_git_evidence_marks_incomplete_on_head_or_log_failure_but_allows_unborn_repo() {
        let base = std::env::temp_dir().join(format!("ml_git_comp_{}", token::generate()));
        let unborn_dir = base.join("unborn");
        let repo_dir = base.join("repo");
        std::fs::create_dir_all(&unborn_dir).unwrap();
        std::fs::create_dir_all(&repo_dir).unwrap();

        let run_git = |dir: &Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };

        // 1. Unborn repo (0 commits, valid symbolic HEAD) -> collection_complete stays true.
        run_git(&unborn_dir, &["init"]);
        let unborn_base = git_ops::capture_baseline(&unborn_dir);
        assert!(unborn_base.git_available);
        assert!(unborn_base.base_commit.is_none());
        let unborn_ev = git_ops::collect_git_evidence(
            &unborn_dir,
            WorkspaceMode::Inplace,
            &unborn_base,
            &[],
            &[],
        );
        assert!(unborn_ev.git_available);
        assert!(unborn_ev.collection_complete);

        // 2. Committed repo with invalid baseline commit -> git log / diff range fails -> incomplete.
        std::fs::write(repo_dir.join("a.txt"), "hello\n").unwrap();
        run_git(&repo_dir, &["init"]);
        run_git(&repo_dir, &["config", "user.name", "Test"]);
        run_git(&repo_dir, &["config", "user.email", "test@example.com"]);
        run_git(&repo_dir, &["add", "."]);
        run_git(&repo_dir, &["commit", "-m", "init"]);

        let valid_base = git_ops::capture_baseline(&repo_dir);
        assert!(valid_base.base_commit.is_some());
        let ok_ev =
            git_ops::collect_git_evidence(&repo_dir, WorkspaceMode::Inplace, &valid_base, &[], &[]);
        assert!(ok_ev.collection_complete);

        let mut bad_base = valid_base.clone();
        bad_base.base_commit = Some("deadbeefdead".into());
        let bad_log_ev =
            git_ops::collect_git_evidence(&repo_dir, WorkspaceMode::Inplace, &bad_base, &[], &[]);
        assert!(!bad_log_ev.collection_complete);

        // 3. Committed repo whose HEAD points to an unborn/missing ref -> rev-parse HEAD fails -> incomplete.
        std::fs::write(
            repo_dir.join(".git").join("HEAD"),
            "ref: refs/heads/missing-branch\n",
        )
        .unwrap();
        let bad_head_ev =
            git_ops::collect_git_evidence(&repo_dir, WorkspaceMode::Inplace, &valid_base, &[], &[]);
        assert!(bad_head_ev.head_commit.is_none());
        assert!(!bad_head_ev.collection_complete);

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn stability_20_multi_file_transactions_and_bonus_boundaries() {
        let (base, project_dir, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let home = base.join("home");
        #[cfg_attr(not(windows), allow(unused_variables))]
        let profile = RuntimeProfile {
            kind: ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };

        // --- Bonus 3: Unicode case-insensitive archived space check (Résumé vs RÉSUMÉ) ---
        let sp_uni = rt.create_space("Résumé", None).unwrap();
        rt.set_space_archived(&sp_uni.space_id, true).unwrap();
        let mut req_uni = sample_req("s-uni-case", Some(WorkspaceMode::Inplace));
        req_uni.space = Some("RÉSUMÉ".into());
        assert!(matches!(
            rt.submit_task(&p, req_uni, "127.0.0.1"),
            Err(TaskError::Conflict(msg)) if msg == "space is archived"
        ));

        // --- Bonus 2 (#21 history rewrite): amending HEAD invalidates old base_commit, yet
        //     preexisting_dirty_files stays preserved so Agent A's uncommitted edits are not lost ---
        std::fs::write(project_dir.join("user_wip.txt"), "pre-task user edit\n").unwrap();
        let mut req_rw = sample_req("s21-rewrite", Some(WorkspaceMode::Inplace));
        req_rw.require_plan_review = false;
        let (_, t_rw) = rt.submit_task(&p, req_rw, "127.0.0.1").unwrap();
        let mut wa = worker();
        wa.worker_id = "rw-a".into();
        rt.claim_task(&t_rw.task_id, wa, None).unwrap();
        std::fs::write(project_dir.join("src/app.rs"), "fn main() { /* rw-a */ }\n").unwrap();
        rt.release_claim_with_details(&t_rw.task_id, "rw-a", "handoff", ReleaseDetails::default())
            .unwrap();
        // Rewrite HEAD hash (amend initial commit without touching working tree).
        run_git(
            &project_dir,
            &["commit", "--amend", "--allow-empty", "-m", "amended init"],
        );
        let mut wb = worker();
        wb.worker_id = "rw-b".into();
        rt.claim_task(&t_rw.task_id, wb, None).unwrap();
        let rw_res = rt
            .submit_result(
                &t_rw.task_id,
                "rw-b",
                ResultSubmitInput {
                    summary: "done after amend".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            rw_res
                .git_evidence
                .task_changed_files
                .iter()
                .any(|f| f == "src/app.rs"),
            "src/app.rs must remain tracked after HEAD rewrite"
        );
        assert!(
            !rw_res
                .git_evidence
                .task_changed_files
                .iter()
                .any(|f| f == "user_wip.txt"),
            "user_wip.txt must remain excluded after HEAD rewrite"
        );
        rt.cancel_task(None, "desktop:local", &t_rw.task_id, Some("done"))
            .unwrap();

        // --- Bonus 1: Holding watch::Receiver::borrow() must NOT block state mutex ---
        {
            let rx = rt.subscribe();
            let held_ref = rx.borrow();
            let rt_bg = Arc::clone(&rt);
            let writer_thread = std::thread::spawn(move || {
                rt_bg.create_space("WatchNonBlocking", None).unwrap();
            });
            // Wait briefly for writer_thread to finish disk commit and block on watch::Sender,
            // then verify reading snapshot() does NOT deadlock against self.state.
            std::thread::sleep(Duration::from_millis(80));
            let _snap = rt.snapshot();
            drop(held_ref);
            writer_thread.join().unwrap();
        }

        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;

            // --- Codex #1: Locking idempotency-index.json rolls back the brand-new task completely ---
            let idem_path = home.join("agent-tasks").join("idempotency-index.json");
            let count_before_idem = rt.list_queued_auto_dispatch_candidates().len();
            let idem_lock = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&idem_path)
                .unwrap();
            let req_idem = sample_req("tx-idem-lock", Some(WorkspaceMode::Inplace));
            assert!(matches!(
                rt.submit_task(&p, req_idem.clone(), "127.0.0.1"),
                Err(TaskError::Internal(_))
            ));
            assert_eq!(
                rt.list_queued_auto_dispatch_candidates().len(),
                count_before_idem,
                "rolled-back task must not appear in auto-dispatch candidates"
            );
            drop(idem_lock);

            // Retrying with the exact same idempotency key creates exactly ONE task (and stays 1 after reload).
            let (_, created) = rt.submit_task(&p, req_idem.clone(), "127.0.0.1").unwrap();
            let (_, deduped) = rt.submit_task(&p, req_idem, "127.0.0.1").unwrap();
            assert_eq!(created.task_id, deduped.task_id);
            let (acc1, _) = AccessRuntime::open(&profile);
            let rt1 = AgentTaskRuntime::new(
                &home,
                true,
                WorkspaceMode::Inplace,
                AgentTaskInboxMode::NotifyDirect,
                acc1,
            );
            let matching_idem: Vec<_> = rt1
                .list_space_tasks(None)
                .into_iter()
                .filter(|t| t.spec.idempotency_key == "tx-idem-lock")
                .collect();
            assert_eq!(
                matching_idem.len(),
                1,
                "retrying after idempotency-index lock must never leave duplicate tasks"
            );
            rt1.cancel_task(None, "desktop:local", &created.task_id, Some("cleanup"))
                .unwrap();

            // --- Codex #2A: Multi-task reconcile_dependents rollback when EITHER parent or child meta.json is locked ---
            let (_, parent) = rt1
                .submit_task(
                    &p,
                    sample_req("tx-dag-parent", Some(WorkspaceMode::Inplace)),
                    "127.0.0.1",
                )
                .unwrap();
            let mut req_child = sample_req("tx-dag-child", Some(WorkspaceMode::Inplace));
            req_child.depends_on = vec![parent.task_id.clone()];
            let (_, child) = rt1.submit_task(&p, req_child, "127.0.0.1").unwrap();
            assert_eq!(child.status, AgentTaskStatus::WaitingDependencies);

            for locked_id in [&parent.task_id, &child.task_id] {
                let meta_lock = std::fs::OpenOptions::new()
                    .read(true)
                    .share_mode(0)
                    .open(rt1.store.task_dir(locked_id).join("meta.json"))
                    .unwrap();
                let res = rt1.cancel_task(
                    None,
                    "desktop:local",
                    &parent.task_id,
                    Some("cancel under lock"),
                );
                assert!(matches!(res, Err(TaskError::Internal(_))));
                assert_eq!(
                    rt1.get_task_detail(&parent.task_id).unwrap().status,
                    AgentTaskStatus::Queued
                );
                assert_eq!(
                    rt1.get_task_detail(&child.task_id).unwrap().status,
                    AgentTaskStatus::WaitingDependencies
                );
                drop(meta_lock);

                // Reload from disk to confirm neither parent nor child was partially persisted.
                let (acc_chk, _) = AccessRuntime::open(&profile);
                let rt_chk = AgentTaskRuntime::new(
                    &home,
                    true,
                    WorkspaceMode::Inplace,
                    AgentTaskInboxMode::NotifyDirect,
                    acc_chk,
                );
                assert_eq!(
                    rt_chk.get_task_detail(&parent.task_id).unwrap().status,
                    AgentTaskStatus::Queued
                );
                assert_eq!(
                    rt_chk.get_task_detail(&child.task_id).unwrap().status,
                    AgentTaskStatus::WaitingDependencies
                );
            }
            rt1.cancel_task(None, "desktop:local", &parent.task_id, Some("cleanup"))
                .unwrap();
            rt1.cancel_task(None, "desktop:local", &child.task_id, Some("cleanup"))
                .unwrap();

            // --- Codex #2B: Restoring a task from an archived space rolls back sibling flags & events if spaces.json is locked ---
            let sp_tx = rt1.create_space("TxArchiveSpace", None).unwrap();
            let mut r_s1 = sample_req("tx-sp-1", Some(WorkspaceMode::Inplace));
            r_s1.space = Some(sp_tx.space_id.clone());
            let mut r_s2 = sample_req("tx-sp-2", Some(WorkspaceMode::Inplace));
            r_s2.space = Some(sp_tx.space_id.clone());
            let (_, s1) = rt1.submit_task(&p, r_s1, "127.0.0.1").unwrap();
            let (_, s2) = rt1.submit_task(&p, r_s2, "127.0.0.1").unwrap();
            rt1.set_space_archived(&sp_tx.space_id, true).unwrap();
            let s1_ev_before = rt1.store.read_events(&s1.task_id).len();
            let s2_ev_before = rt1.store.read_events(&s2.task_id).len();

            let spaces_lock = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(home.join("agent-tasks").join("spaces.json"))
                .unwrap();
            assert!(matches!(
                rt1.set_task_archived(&s1.task_id, false),
                Err(TaskError::Internal(_))
            ));
            drop(spaces_lock);

            // Space must stay archived, sibling s2 must NOT be left archived, and no orphan events written.
            assert!(
                rt1.snapshot()
                    .spaces
                    .iter()
                    .find(|s| s.space.space_id == sp_tx.space_id)
                    .unwrap()
                    .space
                    .archived
            );
            assert!(!rt1.get_task_detail(&s1.task_id).unwrap().archived);
            assert!(!rt1.get_task_detail(&s2.task_id).unwrap().archived);
            assert_eq!(rt1.store.read_events(&s1.task_id).len(), s1_ev_before);
            assert_eq!(rt1.store.read_events(&s2.task_id).len(), s2_ev_before);

            let (acc_sp, _) = AccessRuntime::open(&profile);
            let rt_sp = AgentTaskRuntime::new(
                &home,
                true,
                WorkspaceMode::Inplace,
                AgentTaskInboxMode::NotifyDirect,
                acc_sp,
            );
            assert!(!rt_sp.get_task_detail(&s2.task_id).unwrap().archived);

            // --- Codex #3: Locking events.jsonl rolls back release completely without advancing meta.json ---
            let mut req_ev = sample_req("tx-events-lock", Some(WorkspaceMode::Inplace));
            req_ev.require_plan_review = false;
            let (_, t_ev) = rt_sp.submit_task(&p, req_ev, "127.0.0.1").unwrap();
            let mut wev = worker();
            wev.worker_id = "ev-w1".into();
            rt_sp.claim_task(&t_ev.task_id, wev, None).unwrap();

            let ev_lock = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(rt_sp.store.task_dir(&t_ev.task_id).join("events.jsonl"))
                .unwrap();
            let ev_err = rt_sp.release_claim_with_details(
                &t_ev.task_id,
                "ev-w1",
                "release under events lock",
                ReleaseDetails {
                    side_effects: vec![SideEffectRecord {
                        action: "sent webhook".into(),
                        target: "hooks.example".into(),
                        reversible: Some(false),
                        recorded_by: None,
                        recorded_at: None,
                    }],
                    ..Default::default()
                },
            );
            assert!(matches!(ev_err, Err(TaskError::Internal(_))));
            let d_ev = rt_sp.get_task_detail(&t_ev.task_id).unwrap();
            assert_eq!(d_ev.status, AgentTaskStatus::Running);
            assert_eq!(
                d_ev.worker.as_ref().map(|w| w.worker_id.as_str()),
                Some("ev-w1")
            );
            assert_eq!(d_ev.handoff_count, 0);
            assert!(d_ev.side_effects.is_empty());
            drop(ev_lock);

            // Unlock -> original worker retries release cleanly and records both meta & claim_released event.
            rt_sp
                .release_claim_with_details(
                    &t_ev.task_id,
                    "ev-w1",
                    "retry release after events unlock",
                    ReleaseDetails {
                        side_effects: vec![SideEffectRecord {
                            action: "sent webhook".into(),
                            target: "hooks.example".into(),
                            reversible: Some(false),
                            recorded_by: None,
                            recorded_at: None,
                        }],
                        ..Default::default()
                    },
                )
                .unwrap();
            let d_ev_ok = rt_sp.get_task_detail(&t_ev.task_id).unwrap();
            assert_eq!(d_ev_ok.status, AgentTaskStatus::Queued);
            assert_eq!(d_ev_ok.handoff_count, 1);
            assert_eq!(d_ev_ok.side_effects.len(), 1);
            assert!(
                rt_sp
                    .store
                    .read_events(&t_ev.task_id)
                    .iter()
                    .any(|e| e.kind == "claim_released")
            );
        }

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn stage2_m1_auto_draft_handoff_and_cli_abnormal_exit() {
        let (base, project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);

        let mut req = sample_req("m1-auto-draft", Some(WorkspaceMode::Inplace));
        req.require_plan_review = true;
        let (_, view) = rt.submit_task(&principal, req, "127.0.0.1").unwrap();

        let mut w1 = worker();
        w1.worker_id = "w-draft-1".into();
        rt.claim_task(&view.task_id, w1, None).unwrap();

        // Submit plan, approve it, post 5 updates, make a commit and uncommitted change.
        rt.submit_plan(
            &view.task_id,
            "w-draft-1",
            PlanSubmitInput {
                summary: "Refactor parser and add unit tests".into(),
                files_to_touch: vec!["src/app.rs".into()],
                risks: vec![],
            },
        )
        .unwrap();
        rt.reply_task(
            Some(&principal.token_id),
            "muse:test",
            &view.task_id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::ApprovePlan,
                message: Some("approved".into()),
                failed_criteria: vec![],
                ..Default::default()
            },
        )
        .unwrap();
        for idx in 1..=5 {
            rt.post_worker_update(
                &view.task_id,
                "w-draft-1",
                &format!("progress-step-{idx}"),
                TaskMessageKind::Progress,
            )
            .unwrap();
        }
        std::fs::write(
            project_dir.join("src/app.rs"),
            "fn main() { println!(\"v2\"); }\n",
        )
        .unwrap();
        run_git(&project_dir, &["add", "src/app.rs"]);
        run_git(&project_dir, &["commit", "-m", "feat: update app"]);
        std::fs::write(project_dir.join("src/wip.rs"), "pub fn wip() {}\n").unwrap();

        // Requeue without progress_summary -> auto_drafted = true with Git + plan + last 3 messages.
        rt.requeue_task_with_progress(&view.task_id, "desktop:local", "session dropped", None)
            .unwrap();
        let detail = rt.get_task_detail(&view.task_id).unwrap();
        let prev = detail.previous_attempt.as_ref().unwrap();
        assert!(prev.auto_drafted);
        let summary = prev.progress_summary.as_deref().unwrap();
        assert!(summary.contains("Auto-drafted"));
        assert!(summary.contains("feat: update app"));
        assert!(summary.contains("src/wip.rs"));
        assert!(summary.contains("Refactor parser and add unit tests"));
        assert!(summary.contains("progress-step-3"));
        assert!(summary.contains("progress-step-5"));
        assert!(!summary.contains("progress-step-1"));
        assert!(!summary.contains("progress-step-2"));

        // Next worker claims -> boundary_notice explicitly flags AUTO-DRAFTED HANDOFF.
        let mut w2 = worker();
        w2.worker_id = "w-draft-2".into();
        let claim2 = rt.claim_task(&view.task_id, w2, None).unwrap();
        assert!(claim2.boundary_notice.contains("AUTO-DRAFTED HANDOFF"));
        assert!(claim2.previous_attempt.as_ref().unwrap().auto_drafted);

        // Explicit manual progress_summary keeps auto_drafted = false.
        rt.requeue_task_with_progress(
            &view.task_id,
            "desktop:local",
            "manual handoff",
            Some("Explicitly written handoff summary"),
        )
        .unwrap();
        let prev_manual = rt
            .get_task_detail(&view.task_id)
            .unwrap()
            .previous_attempt
            .unwrap();
        assert!(!prev_manual.auto_drafted);
        assert_eq!(
            prev_manual.progress_summary.as_deref(),
            Some("Explicitly written handoff summary")
        );

        // CLI abnormal exit on Queued task must be a no-op.
        assert!(
            rt.release_on_cli_abnormal_exit(&view.task_id, "cli crashed", None)
                .unwrap()
                .is_none()
        );

        // Claim via managed CLI launch (plan already approved -> Running), then simulate CLI abnormal exit.
        rt.begin_managed_cli_launch(&view.task_id, "codex", 10);
        let mut w3 = worker();
        w3.worker_id = "w-draft-3".into();
        rt.claim_task(&view.task_id, w3, None).unwrap();
        let cli_rel = rt
            .release_on_cli_abnormal_exit(
                &view.task_id,
                "Codex exited abnormally (code 1)",
                Some(10),
            )
            .unwrap();
        assert!(cli_rel.is_some());
        let after_cli = rt.get_task_detail(&view.task_id).unwrap();
        assert_eq!(after_cli.status, AgentTaskStatus::Queued);
        assert!(after_cli.previous_attempt.as_ref().unwrap().auto_drafted);
        assert_eq!(
            after_cli.previous_attempt.as_ref().unwrap().released_by,
            "system:cli_exit"
        );

        // Claim again via managed CLI, move to NeedsInput -> CLI abnormal exit must NOT release NeedsInput!
        rt.begin_managed_cli_launch(&view.task_id, "codex", 11);
        let mut w4 = worker();
        w4.worker_id = "w-draft-4".into();
        rt.claim_task(&view.task_id, w4, None).unwrap();
        rt.ask_clarification(&view.task_id, "w-draft-4", "Need choice?", vec![], None)
            .unwrap();
        assert!(
            rt.release_on_cli_abnormal_exit(&view.task_id, "cli exited", Some(11))
                .unwrap()
                .is_none()
        );
        assert_eq!(
            rt.get_task_detail(&view.task_id).unwrap().status,
            AgentTaskStatus::NeedsInput
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn stage2_m1_head_drift_and_stale_context_refs() {
        let (base, project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);

        // Create context_ref files: normal, to-be-deleted, sensitive (.env), oversized (>2 MiB).
        std::fs::write(project_dir.join("src/spec.md"), "v1 spec\n").unwrap();
        std::fs::write(project_dir.join("src/notes.md"), "original notes\n").unwrap();
        std::fs::write(project_dir.join(".env"), "SECRET=123\n").unwrap();
        std::fs::write(
            project_dir.join("src/big.bin"),
            vec![b'x'; (MAX_CONTEXT_REF_HASH_BYTES as usize) + 64],
        )
        .unwrap();

        let mut req = sample_req("m1-drift-refs", Some(WorkspaceMode::Inplace));
        req.require_plan_review = false;
        req.context_refs = vec![
            "src/spec.md".into(),
            "src/notes.md".into(),
            ".env".into(),
            "src/big.bin".into(),
            "src/nonexistent.md".into(),
        ];
        let expected_hash = req.clone().validate().unwrap().compute_hash();
        let (_, view) = rt.submit_task(&principal, req, "127.0.0.1").unwrap();
        assert_eq!(view.spec_hash, expected_hash);

        // Verify only safe <=2 MiB regular files were hashed.
        {
            let st = rt.state.lock().unwrap();
            let rec = &st.tasks[&view.task_id];
            assert!(rec.context_ref_hashes.contains_key("src/spec.md"));
            assert!(rec.context_ref_hashes.contains_key("src/notes.md"));
            assert!(!rec.context_ref_hashes.contains_key(".env"));
            assert!(!rec.context_ref_hashes.contains_key("src/big.bin"));
            assert!(!rec.context_ref_hashes.contains_key("src/nonexistent.md"));
        }

        // First claim: no stale refs, no HEAD drift.
        let mut w1 = worker();
        w1.worker_id = "w-drift-1".into();
        let claim1 = rt.claim_task(&view.task_id, w1, None).unwrap();
        assert!(claim1.stale_context_refs.is_empty());
        assert!(claim1.drift_notices.is_empty());

        // Release task (records head_commit in previous_attempt).
        rt.release_claim(&view.task_id, "w-drift-1", "handoff", Some("part 1"))
            .unwrap();

        // Advance HEAD externally, modify src/spec.md, delete src/notes.md, and modify .env (ignored).
        std::fs::write(project_dir.join("src/spec.md"), "v2 spec modified\n").unwrap();
        std::fs::remove_file(project_dir.join("src/notes.md")).unwrap();
        std::fs::write(project_dir.join(".env"), "SECRET=456\n").unwrap();
        run_git(&project_dir, &["add", "src/spec.md"]);
        run_git(&project_dir, &["commit", "-m", "external head advance"]);

        // Second claim: detects HEAD drift + stale_context_refs (excluding .env / big.bin / nonexistent).
        let mut w2 = worker();
        w2.worker_id = "w-drift-2".into();
        let claim2 = rt.claim_task(&view.task_id, w2, None).unwrap();
        assert!(!claim2.drift_notices.is_empty());
        assert!(claim2.boundary_notice.contains("HEAD DRIFT WARNING"));
        assert_eq!(
            claim2.stale_context_refs,
            vec!["src/spec.md".to_owned(), "src/notes.md".to_owned()]
        );
        assert!(claim2.boundary_notice.contains("STALE CONTEXT REFS (2)"));
        assert!(!claim2.boundary_notice.contains(".env"));

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn stage2_m1_idempotency_index_self_heal_on_load_all() {
        let (base, _project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let home = base.join("home");

        let req = sample_req("m1-self-heal-key", Some(WorkspaceMode::Inplace));
        let (_, created) = rt.submit_task(&principal, req, "127.0.0.1").unwrap();

        // Delete idempotency-index.json to simulate sudden power loss / corruption.
        let idx_path = home.join("agent-tasks").join("idempotency-index.json");
        assert!(idx_path.exists());
        std::fs::remove_file(&idx_path).unwrap();

        // Reload runtime -> load_all() must self-heal idempotency-index.json from meta.json.
        let profile = RuntimeProfile {
            kind: ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let (access2, _) = AccessRuntime::open(&profile);
        let rt2 = AgentTaskRuntime::new(
            &home,
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::NotifyDirect,
            access2,
        );
        assert!(idx_path.exists());

        // Re-submitting with the same idempotency_key must deduplicate to the existing task.
        let dup_req = sample_req("m1-self-heal-key", Some(WorkspaceMode::Inplace));
        let (_, dup_view) = rt2.submit_task(&principal, dup_req, "127.0.0.1").unwrap();
        assert_eq!(dup_view.task_id, created.task_id);

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn awaiting_muse_handoffs_and_recent_muse_results_enforce_caps_window_and_archival() {
        let (base, _project, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let now = chrono::Utc::now();

        let make_reverse = |id: &str,
                            short_code: &str,
                            space_id: &str,
                            token_id: &str,
                            token_label: &str,
                            created_at: chrono::DateTime<chrono::Utc>,
                            status: AgentTaskStatus,
                            muse_result: Option<MuseResult>,
                            archived: bool| {
            let created_iso = created_at.to_rfc3339();
            TaskRecord {
                claimed_worker_target: None,
                space_default_worker: None,
                result_ack_required: false,
                result_acked_at: None,
                auto_accepted: false,
                completed_at: None,
                routing_override: None,
                routing_override_by: None,
                routing_generation: 0,
                last_requeued_routing_gen: None,
                cli_executions: Vec::new(),
                mcp_reported_model: None,
                previous_attempt: None,
                short_code: Some(short_code.to_owned()),
                failed_attempts: Vec::new(),
                failed_attempts_dropped: 0,
                side_effects: Vec::new(),
                side_effects_dropped: 0,
                irreversible_side_effects_dropped: 0,
                handoff_count: 0,
                max_handoffs: DEFAULT_MAX_HANDOFFS,
                context_ref_hashes: Default::default(),
                host_restarted_stale: false,
                pending_events: Vec::new(),
                dependency_override: false,
                direction: TaskDirection::AgentToMuse,
                from: Some(TaskEndpoint::Agent {
                    worker_kind: Some("test".into()),
                    worker_id: Some("local-worker".into()),
                    label: Some("Local Agent".into()),
                }),
                to: Some(TaskEndpoint::Muse {
                    token_id: token_id.to_owned(),
                    label: token_label.to_owned(),
                }),
                messages: Vec::new(),
                last_change_seq: 1,
                last_decision_seq: 1,
                muse_ack_note: None,
                muse_acked_at: if status == AgentTaskStatus::MuseAcked {
                    Some(created_iso.clone())
                } else {
                    None
                },
                muse_result,
                inherited_from_task_id: None,
                task_id: id.to_owned(),
                space_id: space_id.to_owned(),
                token_id: token_id.to_owned(),
                token_label: token_label.to_owned(),
                token_rotation_epoch: 0,
                spec: super::super::model::TaskSpec {
                    target_worker: None,
                    title: format!("Title {id}"),
                    goal: "Reverse handoff body".into(),
                    root: String::new(),
                    cwd: String::new(),
                    acceptance_criteria: Vec::new(),
                    out_of_scope: Vec::new(),
                    scope_paths: Vec::new(),
                    context_refs: Vec::new(),
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: None,
                    space: None,
                    parent_task_id: None,
                    depends_on: Vec::new(),
                    timeout_sec: 1800,
                    max_revisions: 1,
                    idempotency_key: format!("idem-{id}"),
                },
                spec_hash: "hash".into(),
                status,
                workspace_mode: WorkspaceMode::Inplace,
                source_cwd: PathBuf::new(),
                effective_cwd: PathBuf::new(),
                managed_worktree: None,
                worker: None,
                revision: 1,
                event_seq: 1,
                approval_expires_at_ms: None,
                approved_by: Some("desktop:local".into()),
                plan: None,
                clarifications: Vec::new(),
                assistant_advices: Vec::new(),
                inherited_out_of_scope: Vec::new(),
                advice_eval_count: 0,
                auto_continue_count: 0,
                managed_cli_session: false,
                managed_cli_tool: None,
                managed_cli_run_seq: 0,
                managed_cli_awaiting_claim: false,
                auto_continue_pending: false,
                last_status_event_kind: None,
                last_claim_drift_notices: Vec::new(),
                last_claim_stale_context_refs: Vec::new(),
                revisions: Vec::new(),
                latest_result: None,
                terminal_reason: None,
                archived,
                archived_at: archived.then(|| created_iso.clone()),
                require_human_confirmation: false,
                active_review_seq: 0,
                queued_seq: 0,
                unclaimed_alerted_at: None,
                created_at: created_iso.clone(),
                updated_at: created_iso,
            }
        };

        let archived_space = rt.create_space("ArchivedHandoffSpace", None).unwrap();
        rt.set_space_archived(&archived_space.space_id, true)
            .unwrap();

        // 1) awaiting_muse_handoffs: cap (32), drop oldest while keeping ascending order,
        //    include short_code/token_id, exclude task-archived & space-archived & non-awaiting.
        {
            let mut st = rt.state.lock().unwrap();
            for i in 0..(MAX_AWAITING_MUSE_HANDOFFS + 5) {
                let id = format!("await-{i:02}");
                let tok_id = if i % 2 == 0 {
                    p.token_id.as_str()
                } else {
                    "tok_b"
                };
                let tok_label = if i % 2 == 0 { "Muse A" } else { "Muse B" };
                let rec = make_reverse(
                    &id,
                    &format!("#{}", i + 1),
                    DEFAULT_SPACE_ID,
                    tok_id,
                    tok_label,
                    now - chrono::Duration::minutes((40 - i) as i64),
                    AgentTaskStatus::AwaitingMuseAck,
                    None,
                    false,
                );
                st.tasks.insert(id, rec);
            }
            // Task-archived & space-archived awaiting handoffs must be excluded.
            st.tasks.insert(
                "await-archived-task".into(),
                make_reverse(
                    "await-archived-task",
                    "#900",
                    DEFAULT_SPACE_ID,
                    &p.token_id,
                    "Muse A",
                    now,
                    AgentTaskStatus::AwaitingMuseAck,
                    None,
                    true,
                ),
            );
            st.tasks.insert(
                "await-archived-space".into(),
                make_reverse(
                    "await-archived-space",
                    "#901",
                    &archived_space.space_id,
                    &p.token_id,
                    "Muse A",
                    now,
                    AgentTaskStatus::AwaitingMuseAck,
                    None,
                    false,
                ),
            );
        }

        let awaiting = rt.awaiting_muse_handoffs();
        assert_eq!(awaiting.len(), MAX_AWAITING_MUSE_HANDOFFS);
        assert_eq!(awaiting.first().unwrap().task_id, "await-05");
        assert_eq!(awaiting.first().unwrap().short_code.as_deref(), Some("#6"));
        assert_eq!(awaiting.first().unwrap().token_id, "tok_b");
        assert_eq!(
            awaiting.last().unwrap().task_id,
            format!("await-{:02}", MAX_AWAITING_MUSE_HANDOFFS + 4)
        );
        assert!(
            awaiting
                .iter()
                .all(|n| n.task_id != "await-archived-task" && n.task_id != "await-archived-space")
        );

        // 2) recent_muse_results: cap (30), drop oldest while keeping ascending order,
        //    24h window cutoff, UTF-8 600-byte truncation, completed + failed, token_id + short_code,
        //    and exclusion of task-archived & space-archived records.
        let long_cjk = "中文摘要测试😀".repeat(60); // > 600 bytes multi-byte UTF-8
        assert!(long_cjk.len() > MUSE_RESULT_NOTICE_BYTES);

        {
            let mut st = rt.state.lock().unwrap();
            // Keep one pending handoff per token for the disable and revocation checks.
            st.tasks
                .retain(|id, _| matches!(id.as_str(), "await-00" | "await-01"));

            for i in 0..(MAX_RECENT_MUSE_RESULTS + 4) {
                let id = format!("res-{i:02}");
                let submitted_at = (now - chrono::Duration::minutes((40 - i) as i64)).to_rfc3339();
                let is_last = i == MAX_RECENT_MUSE_RESULTS + 3;
                let (outcome, summary) = if is_last {
                    (MuseResultOutcome::Failed, long_cjk.clone())
                } else {
                    (MuseResultOutcome::Completed, format!("Short summary {i}"))
                };
                let tok_id = if is_last {
                    "tok_muse_b"
                } else {
                    p.token_id.as_str()
                };
                let tok_label = if is_last { "Muse B" } else { "Muse A" };
                let rec = make_reverse(
                    &id,
                    &format!("#{}", 100 + i),
                    DEFAULT_SPACE_ID,
                    tok_id,
                    tok_label,
                    now - chrono::Duration::hours(1),
                    AgentTaskStatus::MuseAcked,
                    Some(MuseResult {
                        outcome,
                        summary,
                        submitted_by: tok_label.to_owned(),
                        submitted_at,
                    }),
                    false,
                );
                st.tasks.insert(id, rec);
            }

            // Older than 24h window -> excluded.
            st.tasks.insert(
                "res-expired".into(),
                make_reverse(
                    "res-expired",
                    "#800",
                    DEFAULT_SPACE_ID,
                    &p.token_id,
                    "Muse A",
                    now - chrono::Duration::hours(26),
                    AgentTaskStatus::MuseAcked,
                    Some(MuseResult {
                        outcome: MuseResultOutcome::Completed,
                        summary: "too old".into(),
                        submitted_by: "Muse A".into(),
                        submitted_at: (now
                            - chrono::Duration::hours(24)
                            - chrono::Duration::minutes(1))
                        .to_rfc3339(),
                    }),
                    false,
                ),
            );
            // Archived task -> excluded.
            st.tasks.insert(
                "res-archived-task".into(),
                make_reverse(
                    "res-archived-task",
                    "#801",
                    DEFAULT_SPACE_ID,
                    &p.token_id,
                    "Muse A",
                    now,
                    AgentTaskStatus::MuseAcked,
                    Some(MuseResult {
                        outcome: MuseResultOutcome::Completed,
                        summary: "archived task".into(),
                        submitted_by: "Muse A".into(),
                        submitted_at: now.to_rfc3339(),
                    }),
                    true,
                ),
            );
            // Task inside archived space -> excluded.
            st.tasks.insert(
                "res-archived-space".into(),
                make_reverse(
                    "res-archived-space",
                    "#802",
                    &archived_space.space_id,
                    &p.token_id,
                    "Muse A",
                    now,
                    AgentTaskStatus::MuseAcked,
                    Some(MuseResult {
                        outcome: MuseResultOutcome::Completed,
                        summary: "archived space".into(),
                        submitted_by: "Muse A".into(),
                        submitted_at: now.to_rfc3339(),
                    }),
                    false,
                ),
            );
        }

        let results = rt.recent_muse_results();
        assert_eq!(results.len(), MAX_RECENT_MUSE_RESULTS);
        // Oldest 4 (res-00..res-03) dropped; ascending order preserved.
        assert_eq!(results.first().unwrap().task_id, "res-04");
        assert_eq!(results.first().unwrap().token_id, p.token_id);
        assert_eq!(results.first().unwrap().short_code.as_deref(), Some("#104"));
        assert!(!results.first().unwrap().summary_truncated);
        assert_eq!(
            serde_json::to_value(results.first().unwrap().outcome).unwrap(),
            "completed"
        );

        let latest = results.last().unwrap();
        assert_eq!(
            latest.task_id,
            format!("res-{:02}", MAX_RECENT_MUSE_RESULTS + 3)
        );
        assert_eq!(latest.token_id, "tok_muse_b");
        assert_eq!(latest.token_label, "Muse B");
        assert_eq!(
            latest.short_code.as_deref(),
            Some(format!("#{}", 100 + MAX_RECENT_MUSE_RESULTS + 3).as_str())
        );
        assert_eq!(serde_json::to_value(latest.outcome).unwrap(), "failed");
        assert!(latest.summary_truncated);
        assert!(latest.summary.len() <= MUSE_RESULT_NOTICE_BYTES);
        assert!(latest.summary.starts_with("中文摘要测试😀"));

        assert!(results.iter().all(|r| {
            r.task_id != "res-expired"
                && r.task_id != "res-archived-task"
                && r.task_id != "res-archived-space"
        }));

        // 3) Disabling agent tasks immediately hides both notice lists even if records exist.
        assert_eq!(rt.awaiting_muse_handoffs().len(), 2);
        rt.set_enabled(false);
        assert!(rt.awaiting_muse_handoffs().is_empty());
        assert!(rt.recent_muse_results().is_empty());
        rt.set_enabled(true);
        assert_eq!(rt.awaiting_muse_handoffs().len(), 2);
        assert_eq!(rt.recent_muse_results().len(), MAX_RECENT_MUSE_RESULTS);

        // Below the cap, eviction cannot mask a missing time-window filter.
        {
            let mut st = rt.state.lock().unwrap();
            st.tasks.retain(|id, _| {
                matches!(
                    id.as_str(),
                    "await-00" | "await-01" | "res-04" | "res-05" | "res-expired"
                )
            });
            let inside = now - chrono::Duration::hours(24) + chrono::Duration::minutes(1);
            for (id, at) in [
                ("res-04", inside.to_rfc3339()),
                ("res-05", "invalid".into()),
            ] {
                let task = st.tasks.get_mut(id).unwrap();
                task.muse_result.as_mut().unwrap().submitted_at = at;
            }
        }
        let recent = rt.recent_muse_results();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].task_id, "res-04");

        // Revocation cancels only active work for this token, preserving submitted results.
        assert_eq!(
            rt.revoke_token_tasks(&p.token_id, "token disabled")
                .unwrap(),
            1
        );
        assert_eq!(
            rt.state.lock().unwrap().tasks["await-00"].status,
            AgentTaskStatus::Cancelled
        );
        let pending = rt.awaiting_muse_handoffs();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].task_id, "await-01");
        let history = rt.recent_muse_results();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].task_id, "res-04");
        assert_eq!(history[0].token_id, p.token_id);

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn stage2_m2_claim_token_budget_envelope_and_sections_fetch() {
        let (base, _project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);

        // Create 7 completed upstream tasks, each with a 4 KiB summary (28 KiB total > 8 KiB budget).
        let mut upstream_ids = Vec::new();
        for idx in 0..7 {
            let mut req = sample_req(&format!("m2-up-{idx}"), Some(WorkspaceMode::Inplace));
            req.require_plan_review = false;
            let (_, up) = rt.submit_task(&principal, req, "127.0.0.1").unwrap();
            let mut w = worker();
            w.worker_id = format!("w-up-{idx}");
            rt.claim_task(&up.task_id, w, None).unwrap();
            let big_summary = format!("UPSTREAM-{idx}: {}", "A".repeat(4000));
            rt.submit_result(
                &up.task_id,
                &format!("w-up-{idx}"),
                ResultSubmitInput {
                    summary: big_summary,
                    ..Default::default()
                },
            )
            .unwrap();
            rt.reply_task(
                Some(&principal.token_id),
                "muse:test",
                &up.task_id,
                AgentTaskReplyRequest {
                    action: AgentTaskReplyAction::Accept,
                    message: None,
                    failed_criteria: vec![],
                    ..Default::default()
                },
            )
            .unwrap();
            upstream_ids.push(up.task_id);
        }

        // Create downstream task depending on all 7 upstreams.
        let mut req = sample_req("m2-down", Some(WorkspaceMode::Inplace));
        req.require_plan_review = false;
        req.depends_on = upstream_ids.clone();
        req.goal = "Exact hard contract goal that must never be truncated".into();
        let (_, down) = rt.submit_task(&principal, req, "127.0.0.1").unwrap();

        let mut w1 = worker();
        w1.worker_id = "w-m2-1".into();
        rt.claim_task(&down.task_id, w1, None).unwrap();

        // Generate 20 messages, 5 answered clarifications, and a 5 KiB previous result summary.
        for i in 1..=20 {
            rt.post_worker_update(
                &down.task_id,
                "w-m2-1",
                &format!("msg-{i:02}"),
                TaskMessageKind::Progress,
            )
            .unwrap();
        }
        for q_idx in 1..=5 {
            rt.ask_clarification(
                &down.task_id,
                "w-m2-1",
                &format!("question-{q_idx}"),
                vec![],
                None,
            )
            .unwrap();
            rt.reply_task(
                Some(&principal.token_id),
                "muse:test",
                &down.task_id,
                AgentTaskReplyRequest {
                    action: AgentTaskReplyAction::Answer,
                    message: Some(format!("answer-{q_idx}")),
                    failed_criteria: vec![],
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let big_prev_result = format!("PREV-RESULT: {}", "R".repeat(5000));
        rt.submit_result(
            &down.task_id,
            "w-m2-1",
            ResultSubmitInput {
                summary: big_prev_result.clone(),
                failed_attempts: vec![FailedAttempt {
                    approach: "ruled-out-approach-1".into(),
                    outcome: "failed".into(),
                    reason_ruled_out: "dead end".into(),
                    recorded_by: None,
                    recorded_at: None,
                }],
                side_effects: vec![SideEffectRecord {
                    action: "db-migration".into(),
                    target: "staging".into(),
                    reversible: Some(false),
                    recorded_by: None,
                    recorded_at: None,
                }],
                ..Default::default()
            },
        )
        .unwrap();

        // Release with rich handoff pointers/next_step/unverified.
        rt.release_claim_with_details(
            &down.task_id,
            "w-m2-1",
            "handoff to w2",
            ReleaseDetails {
                progress_summary: Some("done half".into()),
                next_step: Some("finish remaining integration tests".into()),
                unverified: vec!["windows symlink edge".into()],
                pointers: vec![ContextPointer {
                    path: "src/app.rs".into(),
                    note: "entry point".into(),
                }],
                ..Default::default()
            },
        )
        .unwrap();

        // Also test cap_claim_clarifications preserves ALL unanswered + latest 3 answered in order.
        let mixed = vec![
            ClarificationQuestion {
                id: "q1".into(),
                question: "a1".into(),
                options: vec![],
                recommended_index: None,
                asked_at: "t1".into(),
                answer: Some("ans1".into()),
                selected_option_index: None,
                answered_by: None,
                answered_at: None,
            },
            ClarificationQuestion {
                id: "q2".into(),
                question: "u1".into(),
                options: vec![],
                recommended_index: None,
                asked_at: "t2".into(),
                answer: None,
                selected_option_index: None,
                answered_by: None,
                answered_at: None,
            },
            ClarificationQuestion {
                id: "q3".into(),
                question: "a2".into(),
                options: vec![],
                recommended_index: None,
                asked_at: "t3".into(),
                answer: Some("ans2".into()),
                selected_option_index: None,
                answered_by: None,
                answered_at: None,
            },
            ClarificationQuestion {
                id: "q4".into(),
                question: "a3".into(),
                options: vec![],
                recommended_index: None,
                asked_at: "t4".into(),
                answer: Some("ans3".into()),
                selected_option_index: None,
                answered_by: None,
                answered_at: None,
            },
            ClarificationQuestion {
                id: "q5".into(),
                question: "a4".into(),
                options: vec![],
                recommended_index: None,
                asked_at: "t5".into(),
                answer: Some("ans4".into()),
                selected_option_index: None,
                answered_by: None,
                answered_at: None,
            },
        ];
        let kept_ids: Vec<String> = cap_claim_clarifications(&mixed, 3)
            .into_iter()
            .map(|q| q.id)
            .collect();
        assert_eq!(kept_ids, vec!["q2", "q3", "q4", "q5"]);

        // Second worker claims -> deterministic token budget envelope enforced.
        let mut w2 = worker();
        w2.worker_id = "w-m2-2".into();
        let claim = rt.claim_task(&down.task_id, w2, None).unwrap();

        // Hard contracts & ledger & latest handoff essentials MUST NEVER be truncated.
        assert_eq!(
            claim.spec.goal,
            "Exact hard contract goal that must never be truncated"
        );
        assert_eq!(claim.failed_attempts.len(), 1);
        assert_eq!(claim.side_effects.len(), 1);
        let prev = claim.previous_attempt.as_ref().unwrap();
        assert_eq!(
            prev.next_step.as_deref(),
            Some("finish remaining integration tests")
        );
        assert_eq!(prev.unverified, vec!["windows symlink edge".to_owned()]);
        assert_eq!(prev.pointers.len(), 1);

        // Historical fields capped deterministically with truncation flags & totals.
        assert_eq!(claim.messages.len(), CLAIM_MESSAGES_CAP);
        assert_eq!(claim.messages_total, 20);
        assert!(claim.messages_truncated);
        assert_eq!(claim.messages.first().unwrap().body, "msg-13");
        assert_eq!(claim.messages.last().unwrap().body, "msg-20");

        assert_eq!(
            claim.clarifications.len(),
            CLAIM_ANSWERED_CLARIFICATIONS_CAP
        );
        assert_eq!(claim.clarifications_total, 5);
        assert!(claim.clarifications_truncated);
        assert_eq!(claim.clarifications.first().unwrap().question, "question-3");
        assert_eq!(claim.clarifications.last().unwrap().question, "question-5");

        let prev_res = claim.previous_result_summary.as_deref().unwrap();
        assert!(prev_res.len() <= CLAIM_PREVIOUS_RESULT_SUMMARY_MAX_BYTES);
        assert!(claim.previous_result_summary_truncated);

        let total_up_bytes: usize = claim
            .upstream_contexts
            .iter()
            .filter_map(|u| u.summary.as_ref())
            .map(String::len)
            .sum();
        assert!(total_up_bytes <= CLAIM_UPSTREAM_TOTAL_SUMMARY_MAX_BYTES);
        assert!(
            claim
                .upstream_contexts
                .iter()
                .all(|u| u.summary.as_deref().map_or(0, str::len)
                    <= CLAIM_UPSTREAM_SUMMARY_MAX_BYTES)
        );
        assert!(claim.upstream_contexts.iter().all(|u| u.summary_truncated));
        assert!(claim.boundary_notice.contains("TOKEN BUDGET:"));

        // On-demand section fetch returns full un-truncated history without unrelated sections.
        let sec = rt
            .get_task_sections_for_mcp(
                &down.task_id,
                Some(&[
                    "messages".into(),
                    "clarifications".into(),
                    "result".into(),
                    "upstream_contexts".into(),
                    "events".into(),
                ]),
            )
            .unwrap();
        assert_eq!(sec["messages"].as_array().unwrap().len(), 20);
        assert_eq!(sec["messages_total"].as_u64(), Some(20));
        assert_eq!(sec["clarifications"].as_array().unwrap().len(), 5);
        assert_eq!(
            sec["latest_result"]["summary"].as_str(),
            Some(big_prev_result.as_str())
        );
        assert_eq!(
            sec["upstream_contexts"][0]["summary"]
                .as_str()
                .unwrap()
                .len(),
            format!("UPSTREAM-0: {}", "A".repeat(4000)).len()
        );
        assert!(sec.get("plan").is_none());
        assert!(sec["events_total"].as_u64().unwrap() >= 20);

        // Unknown section name is rejected cleanly.
        assert!(matches!(
            rt.get_task_sections_for_mcp(&down.task_id, Some(&["nonexistent".into()])),
            Err(TaskError::Invalid(_))
        ));

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn stage2_m2_feed_decisions_only_filters_worker_progress() {
        let (base, _project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);

        let mut req = sample_req("m2-feed-filter", Some(WorkspaceMode::Inplace));
        req.require_plan_review = false;
        let (_, view) = rt.submit_task(&principal, req, "127.0.0.1").unwrap();

        let mut w1 = worker();
        w1.worker_id = "w-feed-1".into();
        rt.claim_task(&view.task_id, w1, None).unwrap();

        let baseline_feed = rt
            .inspect_tasks(
                &principal.token_id,
                &TaskQuery {
                    decisions_only: true,
                    ..Default::default()
                },
                true,
            )
            .unwrap();
        let cursor_after_claim = baseline_feed["cursor"].as_u64().unwrap();

        // Worker posts routine progress and note updates -> decisions_only=true must NOT return them.
        rt.post_worker_update(
            &view.task_id,
            "w-feed-1",
            "step 1",
            TaskMessageKind::Progress,
        )
        .unwrap();
        rt.post_worker_update(
            &view.task_id,
            "w-feed-1",
            "internal note",
            TaskMessageKind::Note,
        )
        .unwrap();

        let filtered_feed = rt
            .inspect_tasks(
                &principal.token_id,
                &TaskQuery {
                    since_seq: cursor_after_claim,
                    decisions_only: true,
                    ..Default::default()
                },
                true,
            )
            .unwrap();
        assert_eq!(filtered_feed["has_updates"], serde_json::json!(false));
        assert!(filtered_feed["items"].as_array().unwrap().is_empty());

        // Normal feed (decisions_only=false) still sees the progress update.
        let full_feed = rt
            .inspect_tasks(
                &principal.token_id,
                &TaskQuery {
                    since_seq: cursor_after_claim,
                    decisions_only: false,
                    ..Default::default()
                },
                true,
            )
            .unwrap();
        assert_eq!(full_feed["has_updates"], serde_json::json!(true));
        assert_eq!(full_feed["items"].as_array().unwrap().len(), 1);
        let cursor_after_progress = filtered_feed["cursor"].as_u64().unwrap();

        // Worker asks clarification -> decision event MUST surface immediately on decisions_only=true.
        rt.ask_clarification(
            &view.task_id,
            "w-feed-1",
            "Use option A or B?",
            vec![],
            None,
        )
        .unwrap();
        let decision_feed = rt
            .inspect_tasks(
                &principal.token_id,
                &TaskQuery {
                    since_seq: cursor_after_progress,
                    decisions_only: true,
                    ..Default::default()
                },
                true,
            )
            .unwrap();
        assert_eq!(decision_feed["has_updates"], serde_json::json!(true));
        assert_eq!(decision_feed["items"].as_array().unwrap().len(), 1);
        assert_eq!(decision_feed["items"][0]["status"], "needs_input");

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn remote_approval_views_keep_handoff_states_disjoint_without_notifying_on_read() {
        use crate::core::agent_tokens::AgentTokenDraft;
        use serde_json::json;

        let (base, _, rt, _) = setup_test_env(AgentTaskInboxMode::StrictApproval);
        let issued = rt
            .access
            .create_agent_token(AgentTokenDraft::default(), false, |_| {})
            .unwrap();
        let token = &issued.token.id;
        let handoff = |title: &str| {
            let req = serde_json::from_value(json!({
                "worker_kind": "test", "worker_id": "local", "target_token_id": token,
                "title": title, "summary": "ready"
            }))
            .unwrap();
            rt.handoff_to_muse(req).unwrap()["task_id"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let waiting = handoff("pending approval");
        let sent = handoff("sent");
        let done = handoff("done");
        for id in [&sent, &done] {
            rt.decide_approval(id, true, "desktop", None).unwrap();
        }
        rt.submit_muse_result(token, &done, MuseResultOutcome::Completed, "first")
            .unwrap();

        let events = rt.subscribe();
        let (pending, awaiting, recent) = rt.remote_approval_views();
        assert!(!events.has_changed().unwrap());
        assert_eq!((pending.len(), awaiting.len(), recent.len()), (1, 1, 1));
        assert_eq!(pending[0].task_id, waiting);
        assert_eq!(awaiting[0].task_id, sent);
        assert_eq!(recent[0].task_id, done);
        // The approval countdown can tick between separate reads.
        assert_eq!(pending[0].task_id, rt.pending_approvals()[0].task_id);
        assert_eq!(json!(awaiting), json!(rt.awaiting_muse_handoffs()));
        assert_eq!(json!(recent), json!(rt.recent_muse_results()));

        rt.submit_muse_result(token, &sent, MuseResultOutcome::Completed, "second")
            .unwrap();
        assert!(events.has_changed().unwrap());
        let (pending, awaiting, recent) = rt.remote_approval_views();
        assert_eq!((pending.len(), awaiting.len(), recent.len()), (1, 0, 2));
        assert!(recent.iter().any(|r| r.task_id == sent));
        assert!(recent.iter().any(|r| r.task_id == done));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn decide_approval_blocks_archived_and_disabled_tasks() {
        use crate::core::agent_tokens::AgentTokenDraft;
        use serde_json::json;

        let (base, _, rt, _) = setup_test_env(AgentTaskInboxMode::StrictApproval);
        let issued = rt
            .access
            .create_agent_token(AgentTokenDraft::default(), false, |_| {})
            .unwrap();
        let token = &issued.token.id;
        let extra_space = rt.create_space("ArchiveGateSpace", None).unwrap();

        let make_handoff = |title: &str, space: Option<&str>| {
            let mut req_val = json!({
                "worker_kind": "test",
                "worker_id": "local",
                "target_token_id": token,
                "title": title,
                "summary": "ready"
            });
            if let Some(sp) = space {
                req_val["space"] = json!(sp);
            }
            rt.handoff_to_muse(serde_json::from_value(req_val).unwrap())
                .unwrap()["task_id"]
                .as_str()
                .unwrap()
                .to_owned()
        };

        let task_arch = make_handoff("single archived", None);
        let space_arch = make_handoff("space archived", Some(&extra_space.space_id));
        let normal = make_handoff("normal pending", None);

        // 1) Task-archived awaiting approval: hidden from pending list and approval blocked.
        rt.set_task_archived(&task_arch, true).unwrap();
        assert!(
            rt.pending_approvals()
                .iter()
                .all(|p| p.task_id != task_arch)
        );
        assert!(matches!(
            rt.decide_approval(&task_arch, true, "desktop", None),
            Err(TaskError::Conflict(_))
        ));

        // 2) Space-archived awaiting approval: hidden from pending list and approval blocked.
        rt.set_space_archived(&extra_space.space_id, true).unwrap();
        assert!(
            rt.pending_approvals()
                .iter()
                .all(|p| p.task_id != space_arch)
        );
        assert!(matches!(
            rt.decide_approval(&space_arch, true, "desktop", None),
            Err(TaskError::Conflict(_))
        ));

        // 3) Agent tasks disabled: pending list empties and approval is blocked.
        rt.set_enabled(false);
        assert!(rt.pending_approvals().is_empty());
        assert!(matches!(
            rt.decide_approval(&normal, true, "desktop", None),
            Err(TaskError::Conflict(_))
        ));
        // Denying a disabled/archived task remains allowed so users can still discard it.
        rt.decide_approval(&task_arch, false, "desktop", Some("discard"))
            .unwrap();
        assert_eq!(
            rt.get_task_detail(&task_arch).unwrap().status,
            AgentTaskStatus::Denied
        );

        // 4) Re-enabling and restoring unblocks approval cleanly.
        rt.set_enabled(true);
        rt.set_space_archived(&extra_space.space_id, false).unwrap();
        assert_eq!(rt.pending_approvals().len(), 2);
        let approved = rt
            .decide_approval(&space_arch, true, "desktop", None)
            .unwrap();
        assert_eq!(approved.status, AgentTaskStatus::AwaitingMuseAck);

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn stage2_m3_evidence_source_tiers_and_space_guardrails() {
        use super::super::model::{ChecklistStatus, EvidenceSource};

        // 1. Backwards compatibility: legacy JSON without source / guardrails / default_* deserializes cleanly.
        let legacy_run: VerificationRun =
            serde_json::from_str(r#"{"command":"cargo test","exit_code":0,"summary":"ok"}"#)
                .unwrap();
        assert_eq!(legacy_run.source, EvidenceSource::SelfReported);
        let serialized_run = serde_json::to_value(&legacy_run).unwrap();
        assert!(serialized_run.get("source").is_none());

        let verified_run = VerificationRun {
            command: "git diff".into(),
            exit_code: 0,
            summary: "verified".into(),
            source: EvidenceSource::SystemVerified,
        };
        assert_eq!(
            serde_json::to_value(&verified_run).unwrap()["source"],
            serde_json::json!("system_verified")
        );

        let legacy_item: ChecklistItem = serde_json::from_str(
            r#"{"criterion":"tests pass","status":"passed","evidence":"all green"}"#,
        )
        .unwrap();
        assert_eq!(legacy_item.source, EvidenceSource::SelfReported);

        let legacy_space: TaskSpace = serde_json::from_str(
            r#"{"space_id":"default","name":"Default","archived":false,"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"}"#,
        )
        .unwrap();
        assert!(legacy_space.guardrails.is_empty());
        assert!(legacy_space.default_out_of_scope.is_empty());
        assert!(legacy_space.default_max_handoffs.is_none());

        // 2. Governance validation bounds.
        let (base, project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let too_many_guardrails = SpaceGovernanceInput {
            guardrails: (0..9).map(|i| format!("rule-{i}")).collect(),
            ..Default::default()
        };
        assert!(matches!(
            rt.create_space_with_governance("BadCount", None, Some(too_many_guardrails)),
            Err(TaskError::Invalid(_))
        ));
        let too_long_guardrail = SpaceGovernanceInput {
            guardrails: vec!["x".repeat(121)],
            ..Default::default()
        };
        assert!(matches!(
            rt.create_space_with_governance("BadLen", None, Some(too_long_guardrail)),
            Err(TaskError::Invalid(_))
        ));
        let bad_handoffs = SpaceGovernanceInput {
            default_max_handoffs: Some(11),
            ..Default::default()
        };
        assert!(matches!(
            rt.create_space_with_governance("BadHandoffs", None, Some(bad_handoffs)),
            Err(TaskError::Invalid(_))
        ));

        // 3. Valid space governance applies defaults, exposes to Muse, injects into claim, and enforces drift & max_handoffs.
        let gov = SpaceGovernanceInput {
            default_out_of_scope: vec!["docs/".into()],
            default_max_handoffs: Some(2),
            default_max_revisions: Some(2),
            default_timeout_sec: Some(300),
            guardrails: vec![
                "Never modify lockfiles without approval".into(),
                "Run cargo test before submit".into(),
            ],
        };
        let sp = rt
            .create_space_with_governance("GovernedSpace", Some("Shared notes"), Some(gov))
            .unwrap();

        let spaces_json = rt.spaces_for(&principal.token_id);
        let sp_view = spaces_json["spaces"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["space_id"] == sp.space_id)
            .unwrap();
        assert_eq!(sp_view["default_max_handoffs"], 2);
        assert_eq!(sp_view["default_max_revisions"], 2);
        assert_eq!(sp_view["default_timeout_sec"], 300);
        assert_eq!(sp_view["default_out_of_scope"][0], "docs/");
        assert_eq!(sp_view["guardrails"].as_array().unwrap().len(), 2);

        let mut req = sample_req("m3-governed-task", Some(WorkspaceMode::Inplace));
        req.space = Some(sp.space_id.clone());
        req.require_plan_review = false;
        req.timeout_sec = None;
        req.max_revisions = None;
        let (_, view) = rt.submit_task(&principal, req, "127.0.0.1").unwrap();
        assert_eq!(view.max_handoffs, 2);
        assert_eq!(view.max_revisions, 2);
        let detail = rt.get_task_detail(&view.task_id).unwrap();
        assert_eq!(detail.spec.timeout_sec, 300);
        assert!(!detail.spec.out_of_scope.iter().any(|o| o == "docs/"));

        let mut w1 = worker();
        w1.worker_id = "w-m3-1".into();
        let claim = rt.claim_task(&view.task_id, w1, None).unwrap();
        assert_eq!(claim.space_guardrails.len(), 2);
        assert_eq!(claim.space_default_out_of_scope, vec!["docs/".to_owned()]);
        assert!(claim.boundary_notice.contains("SPACE GUARDRAILS:"));
        assert!(claim.boundary_notice.contains("docs/"));

        // Touching space default_out_of_scope path triggers drift warning on submit_result.
        std::fs::create_dir_all(project_dir.join("docs")).unwrap();
        std::fs::write(project_dir.join("docs/guide.md"), "unauthorized edit\n").unwrap();
        let result = rt
            .submit_result(
                &view.task_id,
                "w-m3-1",
                ResultSubmitInput {
                    summary: "Done with edits".into(),
                    checklist: vec![ChecklistItem {
                        criterion: "feature".into(),
                        status: ChecklistStatus::Passed,
                        evidence: "checked".into(),
                        source: EvidenceSource::PeerReviewed,
                    }],
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            result
                .git_evidence
                .out_of_scope_paths_touched
                .iter()
                .any(|p| p == "docs/guide.md")
        );
        assert_eq!(result.checklist[0].source, EvidenceSource::PeerReviewed);

        // Space default_max_handoffs = 2 triggers escalation on 2nd worker handoff.
        rt.release_claim(&view.task_id, "w-m3-1", "handoff 1", Some("step 1"))
            .unwrap();
        let mut w2 = worker();
        w2.worker_id = "w-m3-2".into();
        rt.claim_task(&view.task_id, w2, None).unwrap();
        let escalated = rt
            .release_claim(&view.task_id, "w-m3-2", "handoff 2", Some("step 2"))
            .unwrap();
        assert_eq!(escalated.status, AgentTaskStatus::EscalatedToUser);
        assert_eq!(escalated.handoff_count, 2);

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn stage3_m4_subtask_privilege_capping_and_limits() {
        let (base, project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let sibling_dir = base.join("workspace").join("other");
        std::fs::create_dir_all(&sibling_dir).unwrap();
        std::fs::create_dir_all(project_dir.join("src/sub")).unwrap();
        std::fs::create_dir_all(project_dir.join("docs")).unwrap();

        let sp = rt
            .create_space_with_governance(
                "ParentSpace",
                None,
                Some(SpaceGovernanceInput {
                    default_max_handoffs: Some(3),
                    ..Default::default()
                }),
            )
            .unwrap();
        let other_sp = rt.create_space("OtherSpace", None).unwrap();

        // Parent task with tight bounds.
        let mut p_req = sample_req("m4-parent", Some(WorkspaceMode::Inplace));
        p_req.space = Some(sp.space_id.clone());
        p_req.scope_paths = vec!["src".into()];
        p_req.out_of_scope = vec!["src/forbidden/".into()];
        p_req.require_plan_review = true;
        p_req.timeout_sec = Some(600);
        p_req.max_revisions = Some(2);
        let (_, parent) = rt.submit_task(&principal, p_req, "127.0.0.1").unwrap();

        // 1. Unknown parent rejected.
        let mut bad_parent = sample_req("m4-bad-p", Some(WorkspaceMode::Inplace));
        bad_parent.parent_task_id = Some("tsk_missing".into());
        assert!(matches!(
            rt.submit_task(&principal, bad_parent, "127.0.0.1"),
            Err(TaskError::Invalid(_))
        ));

        // 2. Different space rejected.
        let mut bad_space = sample_req("m4-bad-sp", Some(WorkspaceMode::Inplace));
        bad_space.parent_task_id = Some(parent.task_id.clone());
        bad_space.space = Some(other_sp.space_id.clone());
        assert!(matches!(
            rt.submit_task(&principal, bad_space, "127.0.0.1"),
            Err(TaskError::Invalid(_))
        ));

        let make_child = |idem: &str, pid: &str| {
            let mut r = sample_req(idem, Some(WorkspaceMode::Inplace));
            r.space = None;
            r.parent_task_id = Some(pid.to_owned());
            r
        };

        // 3. Escaping parent directory rejected.
        let mut bad_cwd = make_child("m4-bad-cwd", &parent.task_id);
        bad_cwd.cwd = "other".into();
        assert!(matches!(
            rt.submit_task(&principal, bad_cwd, "127.0.0.1"),
            Err(TaskError::Forbidden(_))
        ));

        // 4. Escaping parent scope_paths rejected.
        let mut bad_scope = make_child("m4-bad-scope", &parent.task_id);
        bad_scope.scope_paths = vec!["docs".into()];
        assert!(matches!(
            rt.submit_task(&principal, bad_scope, "127.0.0.1"),
            Err(TaskError::Forbidden(_))
        ));

        // 5. Disabling require_plan_review when parent requires it is rejected.
        let mut bad_gate = make_child("m4-bad-gate", &parent.task_id);
        bad_gate.require_plan_review = false;
        assert!(matches!(
            rt.submit_task(&principal, bad_gate, "127.0.0.1"),
            Err(TaskError::Forbidden(_))
        ));

        // 6. Valid child inherits space, scope_paths, clamped quotas, and parent out_of_scope drift.
        let mut c1_req = make_child("m4-child-1", &parent.task_id);
        c1_req.scope_paths = vec![]; // omitted -> inherits ["src"]
        c1_req.out_of_scope = vec!["README.md".into()];
        c1_req.require_plan_review = true;
        c1_req.timeout_sec = Some(3600); // clamped to parent's 600
        c1_req.max_revisions = Some(5); // clamped to parent's 2
        let (_, c1) = rt.submit_task(&principal, c1_req, "127.0.0.1").unwrap();
        assert_eq!(c1.space_id, sp.space_id);
        assert_eq!(c1.max_revisions, 2);
        assert_eq!(c1.max_handoffs, 3);
        let c1_detail = rt.get_task_detail(&c1.task_id).unwrap();
        assert_eq!(c1_detail.spec.timeout_sec, 600);
        assert_eq!(c1_detail.spec.scope_paths, vec!["src".to_owned()]);

        let mut w = worker();
        w.worker_id = "w-m4-1".into();
        let claim = rt.claim_task(&c1.task_id, w, None).unwrap();
        assert!(claim.boundary_notice.contains("SUBTASK PRIVILEGE CAP:"));
        assert!(claim.boundary_notice.contains("src/forbidden/"));

        // Touching parent's out_of_scope path triggers drift warning in child submit_result.
        std::fs::create_dir_all(project_dir.join("src/forbidden")).unwrap();
        std::fs::write(project_dir.join("src/forbidden/leak.rs"), "pub fn x() {}\n").unwrap();
        let res = rt
            .submit_result(
                &c1.task_id,
                "w-m4-1",
                ResultSubmitInput {
                    summary: "done".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            res.git_evidence
                .out_of_scope_paths_touched
                .iter()
                .any(|p| p == "src/forbidden/leak.rs")
        );

        // 7. Nesting depth cap: depth 1 (c1) -> depth 2 (c2) -> depth 3 (c3) ok, depth 4 rejected!
        let mut c2_req = make_child("m4-depth-2", &c1.task_id);
        c2_req.scope_paths = vec!["src/sub".into()];
        let (_, c2) = rt.submit_task(&principal, c2_req, "127.0.0.1").unwrap();

        let mut c3_req = make_child("m4-depth-3", &c2.task_id);
        c3_req.scope_paths = vec!["src/sub".into()];
        let (_, c3) = rt.submit_task(&principal, c3_req, "127.0.0.1").unwrap();

        let mut c4_req = make_child("m4-depth-4", &c3.task_id);
        c4_req.scope_paths = vec!["src/sub".into()];
        assert!(matches!(
            rt.submit_task(&principal, c4_req, "127.0.0.1"),
            Err(TaskError::Invalid(_))
        ));

        // 8. Active subtasks cap per parent (max 4): cancel c2/c3 so global max_active_tasks doesn't interfere.
        rt.cancel_task(None, "desktop:local", &c3.task_id, None)
            .unwrap();
        rt.cancel_task(None, "desktop:local", &c2.task_id, None)
            .unwrap();
        for idx in 2..=4 {
            let mut sib = make_child(&format!("m4-sib-{idx}"), &parent.task_id);
            sib.scope_paths = vec!["src".into()];
            rt.submit_task(&principal, sib, "127.0.0.1").unwrap();
        }
        let mut sib5 = make_child("m4-sib-5", &parent.task_id);
        sib5.scope_paths = vec!["src".into()];
        assert!(matches!(
            rt.submit_task(&principal, sib5, "127.0.0.1"),
            Err(TaskError::Busy(_))
        ));

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn revoke_token_tasks_reconciles_and_isolates_persistence_failures() {
        use crate::core::agent_tokens::{AgentTokenDraft, AgentTokenScopes};
        use serde_json::json;

        let (base, _, rt, _) = setup_test_env(AgentTaskInboxMode::StrictApproval);
        let draft = |note: &str| AgentTokenDraft {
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
        let tok_a = rt
            .access
            .create_agent_token(draft("Muse A"), false, |_| {})
            .unwrap();
        let tok_b = rt
            .access
            .create_agent_token(draft("Muse B"), false, |_| {})
            .unwrap();

        let make_handoff = |token_id: &str, title: &str| {
            let req = serde_json::from_value(json!({
                "worker_kind": "test",
                "worker_id": "local",
                "target_token_id": token_id,
                "title": title,
                "summary": "body"
            }))
            .unwrap();
            rt.handoff_to_muse(req).unwrap()["task_id"]
                .as_str()
                .unwrap()
                .to_owned()
        };

        let a_pending = make_handoff(&tok_a.token.id, "A pending");
        let a_awaiting = make_handoff(&tok_a.token.id, "A awaiting");
        let a_done = make_handoff(&tok_a.token.id, "A done");
        let b_awaiting = make_handoff(&tok_b.token.id, "B awaiting");

        for id in [&a_awaiting, &a_done, &b_awaiting] {
            rt.decide_approval(id, true, "desktop", None).unwrap();
        }
        rt.submit_muse_result(&tok_a.token.id, &a_done, MuseResultOutcome::Completed, "ok")
            .unwrap();

        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let locked_meta = rt.store.task_dir(&a_awaiting).join("meta.json");
            let lock = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&locked_meta)
                .unwrap();

            // Batch flush fails due to a_awaiting; sibling a_pending must still be isolated & cancelled,
            // while returning Err so callers never silently ignore the leftover active task.
            let err = rt
                .revoke_token_tasks(&tok_a.token.id, "token disabled")
                .unwrap_err();
            assert!(matches!(err, TaskError::Internal(_)));
            assert_eq!(
                rt.get_task_detail(&a_pending).unwrap().status,
                AgentTaskStatus::Cancelled
            );
            assert_eq!(
                rt.get_task_detail(&a_awaiting).unwrap().status,
                AgentTaskStatus::AwaitingMuseAck
            );
            assert_eq!(
                rt.get_task_detail(&b_awaiting).unwrap().status,
                AgentTaskStatus::AwaitingMuseAck
            );
            drop(lock);
        }

        // Disable token A in AccessRuntime and reconcile: leftover active task cancels,
        // while token B active task and token A historical MuseAcked result remain intact.
        rt.access
            .disable_agent_token_and_reconcile(&tok_a.token.id, || {})
            .unwrap();
        let cleaned = rt.reconcile_revoked_tokens().unwrap();
        assert!(cleaned >= 1);
        assert_eq!(
            rt.get_task_detail(&a_pending).unwrap().status,
            AgentTaskStatus::Cancelled
        );
        assert_eq!(
            rt.get_task_detail(&a_awaiting).unwrap().status,
            AgentTaskStatus::Cancelled
        );
        assert_eq!(
            rt.get_task_detail(&b_awaiting).unwrap().status,
            AgentTaskStatus::AwaitingMuseAck
        );
        let (_, awaiting, recent) = rt.remote_approval_views();
        assert_eq!(awaiting.len(), 1);
        assert_eq!(awaiting[0].task_id, b_awaiting);
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].task_id, a_done);

        // Idempotent second reconcile is a no-op.
        assert_eq!(rt.reconcile_revoked_tokens().unwrap(), 0);

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn stage3_m5_assistant_advice_and_structured_option_answer() {
        let (base, _, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);

        // 1. Create a task requiring plan review and claim it.
        let mut req = sample_req("idem-m5-1", Some(WorkspaceMode::Inplace));
        req.require_plan_review = true;
        let (_, submitted) = rt.submit_task(&principal, req, "127.0.0.1").unwrap();
        let mut w = worker();
        w.worker_id = "w-m5-1".into();
        rt.claim_task(&submitted.task_id, w, None).unwrap();

        // 2. Submit a plan -> AwaitingPlanReview, capture feed cursor before advising.
        rt.submit_plan(
            &submitted.task_id,
            "w-m5-1",
            PlanSubmitInput {
                summary: "Add feature flag safely".into(),
                files_to_touch: vec!["src/main.rs".into()],
                risks: vec![],
            },
        )
        .unwrap();
        let cursor_before = rt
            .inspect_tasks(
                &principal.token_id,
                &TaskQuery {
                    decisions_only: true,
                    limit: Some(20),
                    ..Default::default()
                },
                true,
            )
            .unwrap()["cursor"]
            .as_u64()
            .unwrap();

        // 3. Assistant posts structured advice (must NOT mutate status).
        let advised = rt
            .reply_task(
                Some(&principal.token_id),
                "muse:test",
                &submitted.task_id,
                AgentTaskReplyRequest {
                    action: AgentTaskReplyAction::Advise,
                    message: Some("Plan matches guardrails; confirm rollback path.".into()),
                    stance: Some(AdviceStance::Caution),
                    referenced_guardrails: vec!["Keep backwards compatibility".into(), "".into()],
                    suggested_options: vec![
                        "Approve with rollback note".into(),
                        "Request rollback test".into(),
                    ],
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(advised.status, AgentTaskStatus::AwaitingPlanReview);
        assert_eq!(advised.assistant_advices.len(), 1);
        assert_eq!(advised.assistant_advices[0].stance, AdviceStance::Caution);
        assert_eq!(
            advised.assistant_advices[0].referenced_guardrails,
            vec!["Keep backwards compatibility".to_owned()]
        );
        assert_eq!(advised.assistant_advices[0].suggested_options.len(), 2);

        // 4. Verify decisions_only feed advances past cursor_before and returns latest_advice.
        let feed = rt
            .inspect_tasks(
                &principal.token_id,
                &TaskQuery {
                    decisions_only: true,
                    since_seq: cursor_before,
                    limit: Some(20),
                    ..Default::default()
                },
                true,
            )
            .unwrap();
        let adv_item = feed["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["task_id"] == submitted.task_id.as_str())
            .expect("decisions_only feed should wake on assistant_advised");
        assert_eq!(adv_item["latest_advice"]["stance"], "caution");

        // 5. Posting 10 advices caps retained assistant_advices at MAX_ASSISTANT_ADVICES (8).
        for idx in 2..=10 {
            rt.reply_task(
                Some(&principal.token_id),
                "muse:test",
                &submitted.task_id,
                AgentTaskReplyRequest {
                    action: AgentTaskReplyAction::Advise,
                    message: Some(format!("Advice #{idx}")),
                    stance: Some(AdviceStance::Support),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let detail = rt.get_task_detail(&submitted.task_id).unwrap();
        assert_eq!(detail.assistant_advices.len(), MAX_ASSISTANT_ADVICES);
        assert_eq!(
            detail.assistant_advices.first().unwrap().summary,
            "Advice #3"
        );
        assert_eq!(
            detail.assistant_advices.last().unwrap().summary,
            "Advice #10"
        );

        // 6. Approve plan -> Running, then ask clarification with 3 options.
        rt.reply_task(
            None,
            "desktop:local",
            &submitted.task_id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::ApprovePlan,
                ..Default::default()
            },
        )
        .unwrap();
        rt.ask_clarification(
            &submitted.task_id,
            "w-m5-1",
            "Choose serialization format",
            vec!["JSON".into(), "TOML".into(), "YAML".into()],
            Some(1),
        )
        .unwrap();

        // 7. Out-of-range selected_option_index is rejected.
        assert!(matches!(
            rt.reply_task(
                None,
                "desktop:local",
                &submitted.task_id,
                AgentTaskReplyRequest {
                    action: AgentTaskReplyAction::Answer,
                    selected_option_index: Some(9),
                    ..Default::default()
                },
            ),
            Err(TaskError::Invalid(_))
        ));

        // 8. Valid selected_option_index without message auto-populates answer from normalized options[idx].
        // Note: ask_clarification promotes recommended_index=1 ("TOML") to index 0 -> ["TOML", "JSON", "YAML"].
        let answered = rt
            .reply_task(
                None,
                "desktop:local",
                &submitted.task_id,
                AgentTaskReplyRequest {
                    action: AgentTaskReplyAction::Answer,
                    selected_option_index: Some(1),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(answered.status, AgentTaskStatus::Running);
        let detail_after_answer = rt.get_task_detail(&submitted.task_id).unwrap();
        assert_eq!(
            detail_after_answer.clarifications[0].options,
            vec!["TOML", "JSON", "YAML"]
        );
        assert_eq!(
            detail_after_answer.clarifications[0].selected_option_index,
            Some(1)
        );
        assert_eq!(
            detail_after_answer.clarifications[0].answer.as_deref(),
            Some("JSON")
        );

        // 9. Advise on terminal state (Completed) is rejected; Advise on AwaitingApproval is rejected.
        rt.submit_result(
            &submitted.task_id,
            "w-m5-1",
            ResultSubmitInput {
                summary: "Completed".into(),
                ..Default::default()
            },
        )
        .unwrap();
        rt.reply_task(
            None,
            "desktop:local",
            &submitted.task_id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::Accept,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(matches!(
            rt.reply_task(
                Some(&principal.token_id),
                "muse:test",
                &submitted.task_id,
                AgentTaskReplyRequest {
                    action: AgentTaskReplyAction::Advise,
                    message: Some("Too late".into()),
                    ..Default::default()
                },
            ),
            Err(TaskError::Conflict(_))
        ));

        let (base2, _, rt_strict, principal2) = setup_test_env(AgentTaskInboxMode::StrictApproval);
        let (_, pending) = rt_strict
            .submit_task(
                &principal2,
                sample_req("idem-m5-strict", Some(WorkspaceMode::Inplace)),
                "127.0.0.1",
            )
            .unwrap();
        assert_eq!(pending.status, AgentTaskStatus::AwaitingApproval);
        assert!(matches!(
            rt_strict.reply_task(
                Some(&principal2.token_id),
                "muse:test",
                &pending.task_id,
                AgentTaskReplyRequest {
                    action: AgentTaskReplyAction::Advise,
                    message: Some("Not yet approved".into()),
                    ..Default::default()
                },
            ),
            Err(TaskError::Conflict(_))
        ));

        // 10. Legacy ClarificationQuestion JSON without selected_option_index deserializes cleanly.
        let legacy_q: ClarificationQuestion = serde_json::from_str(
            r#"{"id":"q1","question":"Pick?","options":["A"],"asked_at":"2026-01-01T00:00:00Z"}"#,
        )
        .unwrap();
        assert_eq!(legacy_q.selected_option_index, None);

        let _ = std::fs::remove_dir_all(base);
        let _ = std::fs::remove_dir_all(base2);
    }

    #[test]
    fn phase1_advice_forwarding_has_independent_budget() {
        use AgentTaskReplyAction::*;
        use AgentTaskStatus::*;
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let mut req = v075_request("p1-eval");
        req.workspace_mode = Some(WorkspaceMode::Inplace);
        req.max_revisions = Some(1);
        let id = rt.submit_task(&p, req, "local").unwrap().1.task_id;
        let forward = || AgentTaskReplyRequest {
            action: EvaluateAdvice,
            ..Default::default()
        };
        assert!(matches!(
            rt.reply_task(None, "user", &id, forward()),
            Err(TaskError::Conflict(_))
        ));
        rt.claim_task(&id, worker(), None).unwrap();
        rt.submit_plan(
            &id,
            "worker-1",
            PlanSubmitInput {
                summary: "plan".into(),
                files_to_touch: vec![],
                risks: vec![],
            },
        )
        .unwrap();
        assert!(matches!(
            rt.reply_task(Some(&p.token_id), "muse", &id, forward()),
            Err(TaskError::Forbidden(_))
        ));
        assert!(matches!(
            rt.reply_task(None, "user", &id, forward()),
            Err(TaskError::Invalid(_))
        ));
        rt.reply_task(Some(&p.token_id), "muse", &id, reply(Advise))
            .unwrap();
        let plan = rt.reply_task(None, "user", &id, forward()).unwrap();
        assert_eq!(plan.status, Planning);
        let old = plan.submitted_plan.unwrap();
        assert_eq!(old.approved, Some(false));
        assert_eq!(old.reviewed_by.as_deref(), Some("user"));
        assert!(old.reviewed_at.is_some() && old.review_note.is_some());
        assert!(plan.messages.last().unwrap().body.contains("Review note"));
        assert_eq!(MAX_ADVICE_EVALS, 6);
        for count in 2..=6 {
            rt.submit_result(&id, "worker-1", result_input()).unwrap();
            let mut req = forward();
            req.message = Some(" Custom review ".into());
            let view = rt.reply_task(None, "user", &id, req).unwrap();
            assert_eq!(view.status, Running);
            assert_eq!(view.revision, 1);
            assert!(
                view.messages
                    .last()
                    .unwrap()
                    .body
                    .ends_with("Custom review")
            );
            let detail = rt.get_task_detail(&id).unwrap();
            assert_eq!(detail.advice_eval_count, count);
            assert!(detail.revisions.is_empty());
        }
        rt.submit_result(&id, "worker-1", result_input()).unwrap();
        assert!(
            matches!(rt.reply_task(None,"user",&id,forward()),Err(TaskError::Conflict(reason)) if reason=="max advice evaluation forwards reached; decide directly or request revision")
        );
        let detail = rt.get_task_detail(&id).unwrap();
        assert_eq!(detail.status, AwaitingReview);
        assert_eq!((detail.revision, detail.advice_eval_count), (1, 6));
        assert_eq!(
            rt.reply_task(None, "user", &id, reply(Accept))
                .unwrap()
                .status,
            Completed
        );
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn phase1_claim_only_space_and_legacy_defaults() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let legacy: SpacePolicy = serde_json::from_str("{}").unwrap();
        assert!(legacy.is_empty() && legacy.disable_auto_cli.is_none());
        assert!(
            !EffectivePolicy::resolve(
                AgentTaskInboxMode::NotifyDirect,
                WorkspaceMode::Inplace,
                Some(&legacy)
            )
            .disable_auto_cli
        );
        let ev: super::super::model::GitEvidence =
            serde_json::from_str(r#"{"git_available":true,"workspace_mode":"inplace"}"#).unwrap();
        assert!(!ev.has_uncommitted_changes && !ev.server_finalized_commit);
        let id = rt
            .submit_task(&p, v075_request("p1-pool"), "local")
            .unwrap()
            .1
            .task_id;
        let json = serde_json::to_value(&rt.current_state().tasks[&id]).unwrap();
        assert!(json.get("advice_eval_count").is_none());
        assert_eq!(
            serde_json::from_value::<TaskRecord>(json)
                .unwrap()
                .advice_eval_count,
            0
        );
        let candidates = rt.list_queued_auto_dispatch_candidates();
        assert_eq!(candidates.len(), 1);
        rt.set_space_policy(
            DEFAULT_SPACE_ID,
            Some(SpacePolicy {
                disable_auto_cli: Some(true),
                ..Default::default()
            }),
        )
        .unwrap();
        assert!(rt.list_queued_auto_dispatch_candidates().is_empty());
        assert!(matches!(
            rt.prepare_cli_workspace(&id, Some(candidates[0].last_change_seq)),
            Err(TaskError::Conflict(_))
        ));
        assert_eq!(
            rt.spaces_for(&p.token_id)["spaces"][0]["effective_policy"]["disable_auto_cli"],
            true
        );
        assert_eq!(
            rt.get_task_detail(&id).unwrap().status,
            AgentTaskStatus::Queued
        );
        rt.claim_task(&id, worker(), None).unwrap();
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn phase1_worktree_finalizes_only_safe_task_changes() {
        let (base, repo, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        rt.set_space_policy(
            DEFAULT_SPACE_ID,
            Some(v075_policy(AcceptanceMode::AutoWhenClean)),
        )
        .unwrap();
        let main_head = git_ops::current_head_commit(&repo).unwrap();
        for (key, rel, safe) in [
            ("p1-safe", "src/ready.rs", true),
            ("p1-sensitive", "src/.env", false),
            ("p1-outside", "outside.txt", false),
            ("p1-locked", "src/locked.rs", false),
        ] {
            let mut req = v075_request(key);
            req.workspace_mode = Some(WorkspaceMode::ManagedWorktree);
            let id = rt.submit_task(&p, req, "local").unwrap().1.task_id;
            let claim = rt.claim_task(&id, worker(), None).unwrap();
            let dir = Path::new(&claim.effective_cwd);
            std::fs::write(dir.join(rel), "fixture\n").unwrap();
            if key == "p1-locked" {
                let linked = std::fs::read_to_string(dir.join(".git")).unwrap();
                let admin = dir.join(linked.trim().strip_prefix("gitdir: ").unwrap());
                assert!(
                    admin
                        .canonicalize()
                        .unwrap()
                        .starts_with(base.canonicalize().unwrap())
                );
                std::fs::write(admin.join("index.lock"), "fixture").unwrap();
            }
            let result = rt.submit_result(&id, "worker-1", result_input()).unwrap();
            let ev = &result.git_evidence;
            let events = rt.store.read_events(&id);
            assert_eq!(ev.server_finalized_commit, safe, "{ev:?}");
            assert_ne!(ev.has_uncommitted_changes, safe);
            assert_eq!(
                events.iter().any(|e| e.kind == "worktree_server_committed"
                    && e.actor == "system:worktree_finalize"),
                safe
            );
            assert_eq!(
                git_ops::current_head_commit(&repo).as_ref(),
                Some(&main_head)
            );
            assert!(git_ops::capture_dirty_files(&repo).unwrap().is_empty());
            assert!(!repo.join(rel).exists());
            assert_eq!(git_ops::current_head_commit(dir), ev.head_commit);
            assert_eq!(ev.branch, Some(format!("muselink/{id}")));
            assert_eq!(ev.head_commit.as_ref() != Some(&main_head), safe);
            if safe {
                assert_eq!(result.status, AgentTaskStatus::Completed);
                assert!(git_ops::capture_dirty_files(dir).unwrap().is_empty());
            } else {
                assert_eq!(result.status, AgentTaskStatus::AwaitingReview);
                assert!(
                    events
                        .last()
                        .unwrap()
                        .detail
                        .as_deref()
                        .unwrap()
                        .contains("uncommitted_changes_pending_finalization")
                );
                assert!(dir.join(rel).exists());
                match key {
                    "p1-sensitive" => assert!(!ev.sensitive_paths_touched.is_empty()),
                    "p1-outside" => assert!(!ev.out_of_scope_paths_touched.is_empty()),
                    "p1-locked" => {
                        assert!(ev.drift_warnings.is_empty() && ev.evidence_complete == Some(true))
                    }
                    _ => unreachable!(),
                }
            }
        }
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn phase1_merge_rejects_sensitive_then_commits_accepted_changes() {
        let (base, repo, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let mut req = v075_request("p1-merge");
        req.workspace_mode = Some(WorkspaceMode::ManagedWorktree);
        let id = rt.submit_task(&p, req, "local").unwrap().1.task_id;
        let claim = rt.claim_task(&id, worker(), None).unwrap();
        let dir = Path::new(&claim.effective_cwd);
        let wt = rt.current_state().tasks[&id]
            .managed_worktree
            .clone()
            .unwrap();
        let before = git_ops::current_head_commit(&repo).unwrap();
        assert!(
            !git_ops::commit_managed_worktree_changes(
                git_ops::GitDeadline::after(60),
                &wt,
                None,
                None
            )
            .unwrap()
        );
        std::fs::write(dir.join(".env"), "private").unwrap();
        assert!(
            git_ops::merge_managed_worktree_with_title(&wt, None)
                .unwrap_err()
                .contains("sensitive")
        );
        assert_eq!(git_ops::current_head_commit(dir).as_ref(), Some(&before));
        std::fs::remove_file(dir.join(".env")).unwrap();
        std::fs::write(dir.join("src/accepted.rs"), "ok").unwrap();
        let mut wrong = wt.clone();
        wrong.branch = "muselink/unrelated".into();
        assert!(
            git_ops::commit_managed_worktree_changes(
                git_ops::GitDeadline::after(60),
                &wrong,
                None,
                None
            )
            .is_err()
        );
        git_ops::merge_managed_worktree_with_title(&wt, Some("approved")).unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.join("src/accepted.rs")).unwrap(),
            "ok"
        );
        assert_ne!(git_ops::current_head_commit(&repo).unwrap(), before);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn stage3_m6_bounded_auto_continue_and_review_visibility() {
        let (base, project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);

        // Create a context ref file to test claim drift/stale visibility in TaskDetailView.
        let ref_file = project_dir.join("notes.md");
        std::fs::write(&ref_file, "v1 spec\n").unwrap();

        let mut req = sample_req("idem-m6-1", Some(WorkspaceMode::Inplace));
        req.require_plan_review = true;
        req.context_refs = vec!["notes.md".into()];
        let (_, submitted) = rt.submit_task(&principal, req, "127.0.0.1").unwrap();

        let mut w = worker();
        w.worker_id = "w-m6-1".into();
        rt.claim_task(&submitted.task_id, w.clone(), None).unwrap();
        rt.submit_plan(
            &submitted.task_id,
            "w-m6-1",
            PlanSubmitInput {
                summary: "Plan M6".into(),
                files_to_touch: vec!["notes.md".into()],
                risks: vec![],
            },
        )
        .unwrap();
        rt.reply_task(
            None,
            "desktop:local",
            &submitted.task_id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::ApprovePlan,
                ..Default::default()
            },
        )
        .unwrap();

        // 1. Without managed_cli_session, external IDE MCP tasks are NEVER auto-continued.
        assert!(rt.list_managed_auto_continue_candidates().is_empty());
        assert!(
            !rt.prepare_auto_continue_if_eligible(&submitted.task_id)
                .unwrap()
        );

        // 2. Mark as managed CLI session -> Round 1 auto-continue (plan_approved) succeeds.
        rt.mark_managed_cli_session(&submitted.task_id);
        assert_eq!(
            rt.list_managed_auto_continue_candidates(),
            vec![(submitted.task_id.clone(), Some("claude".to_owned()), false)]
        );
        assert!(
            rt.prepare_auto_continue_if_eligible(&submitted.task_id)
                .unwrap()
        );
        let queued = rt.list_queued_auto_dispatch_candidates();
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].task_id, submitted.task_id);
        assert!(queued[0].is_resume);

        // Modify context_ref before second claim so stale_context_refs gets recorded on TaskDetailView.
        std::fs::write(&ref_file, "v2 spec changed externally\n").unwrap();

        rt.begin_managed_cli_launch(&submitted.task_id, "claude", 2);
        w.worker_id = "w-m6-2".into();
        let claim2 = rt.claim_task(&submitted.task_id, w.clone(), None).unwrap();
        assert_eq!(claim2.status, AgentTaskStatus::Running);
        assert_eq!(claim2.stale_context_refs, vec!["notes.md".to_owned()]);
        let detail_after_r1 = rt.get_task_detail(&submitted.task_id).unwrap();
        assert_eq!(detail_after_r1.auto_continue_count, 1);
        assert_eq!(detail_after_r1.handoff_count, 0);
        assert_eq!(
            detail_after_r1.last_claim_stale_context_refs,
            vec!["notes.md".to_owned()]
        );

        // Immediately after claim (last status event is "claimed"), auto-continue MUST NOT re-fire.
        assert!(rt.list_managed_auto_continue_candidates().is_empty());
        assert!(
            !rt.prepare_auto_continue_if_eligible(&submitted.task_id)
                .unwrap()
        );

        // 3. Round 2 auto-continue (clarification_answered).
        rt.ask_clarification(
            &submitted.task_id,
            "w-m6-2",
            "Proceed?",
            vec!["Yes".into()],
            Some(0),
        )
        .unwrap();
        rt.reply_task(
            None,
            "desktop:local",
            &submitted.task_id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::Answer,
                selected_option_index: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            rt.prepare_auto_continue_if_eligible(&submitted.task_id)
                .unwrap()
        );
        rt.begin_managed_cli_launch(&submitted.task_id, "claude", 3);
        w.worker_id = "w-m6-3".into();
        let claim3 = rt.claim_task(&submitted.task_id, w.clone(), None).unwrap();
        // Refreshed baseline from claim2 means notes.md is NOT spuriously flagged stale again without another edit.
        assert!(claim3.stale_context_refs.is_empty());

        // 4. Round 3 auto-continue (revision_requested).
        rt.submit_result(
            &submitted.task_id,
            "w-m6-3",
            ResultSubmitInput {
                summary: "First pass".into(),
                ..Default::default()
            },
        )
        .unwrap();
        rt.reply_task(
            None,
            "desktop:local",
            &submitted.task_id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::RequestRevision,
                message: Some("Please add edge-case check".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            rt.prepare_auto_continue_if_eligible(&submitted.task_id)
                .unwrap()
        );
        rt.begin_managed_cli_launch(&submitted.task_id, "claude", 4);
        w.worker_id = "w-m6-4".into();
        rt.claim_task(&submitted.task_id, w.clone(), None).unwrap();
        assert_eq!(
            rt.get_task_detail(&submitted.task_id)
                .unwrap()
                .auto_continue_count,
            3
        );
        assert_eq!(MAX_AUTO_CONTINUES, 10);
        let id = &submitted.task_id;
        for round in 4..=10 {
            if round == 4 {
                rt.submit_result(id, &w.worker_id, result_input()).unwrap();
                rt.reply_task(
                    None,
                    "desktop",
                    id,
                    reply(AgentTaskReplyAction::EvaluateAdvice),
                )
                .unwrap();
                assert_eq!(
                    rt.current_state().tasks[id]
                        .last_status_event_kind
                        .as_deref(),
                    Some("advice_forwarded")
                );
            } else {
                rt.ask_clarification(id, &w.worker_id, "Proceed?", vec![], None)
                    .unwrap();
                rt.reply_task(None, "desktop", id, reply(AgentTaskReplyAction::Answer))
                    .unwrap();
            }
            assert!(rt.prepare_auto_continue_if_eligible(id).unwrap());
            assert!(rt.begin_managed_cli_launch(id, "claude", u64::from(round + 1)));
            w.worker_id = format!("w-m6-{}", round + 1);
            rt.claim_task(id, w.clone(), None).unwrap();
            assert_eq!(rt.get_task_detail(id).unwrap().auto_continue_count, round);
        }
        assert_eq!(
            rt.get_task_detail(&submitted.task_id)
                .unwrap()
                .auto_continue_count,
            MAX_AUTO_CONTINUES
        );

        // 5. Round 11 must still be blocked after all ten successful continuations.
        rt.ask_clarification(
            &submitted.task_id,
            &w.worker_id,
            "One more?",
            vec!["No".into()],
            Some(0),
        )
        .unwrap();
        rt.reply_task(
            None,
            "desktop:local",
            &submitted.task_id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::Answer,
                selected_option_index: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(rt.list_managed_auto_continue_candidates().is_empty());
        assert!(
            !rt.prepare_auto_continue_if_eligible(&submitted.task_id)
                .unwrap()
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn audit_stage2_stage3_edge_cases_and_security_hardening() {
        let (base, project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);

        // 1. Fail-closed validation: overlong parent_task_id and invalid clean_relative_paths must Err (never silently drop).
        let mut bad_parent_len = sample_req("idem-audit-bad-pid", Some(WorkspaceMode::Inplace));
        bad_parent_len.parent_task_id = Some("x".repeat(65));
        assert!(matches!(
            rt.submit_task(&principal, bad_parent_len, "127.0.0.1"),
            Err(TaskError::Invalid(_))
        ));

        let mut bad_scope = sample_req("idem-audit-bad-scope", Some(WorkspaceMode::Inplace));
        bad_scope.scope_paths = vec!["src//api".into()];
        assert!(matches!(
            rt.submit_task(&principal, bad_scope, "127.0.0.1"),
            Err(TaskError::Invalid(_))
        ));

        let mut bad_slash = sample_req("idem-audit-bad-slash", Some(WorkspaceMode::Inplace));
        bad_slash.scope_paths = vec!["/".into()];
        assert!(matches!(
            rt.submit_task(&principal, bad_slash, "127.0.0.1"),
            Err(TaskError::Invalid(_))
        ));

        // 2. Subtask cwd boundary + projected scope_paths + workspace_mode isolation + post-creation protection.
        std::fs::create_dir_all(project_dir.join("src/api")).unwrap();
        std::fs::create_dir_all(project_dir.join("api")).unwrap();
        let mut parent_req = sample_req("idem-audit-parent", Some(WorkspaceMode::ManagedWorktree));
        parent_req.scope_paths = vec!["src/api".into()];
        parent_req.out_of_scope = vec!["./src/api/secret".into()];
        let (_, parent) = rt.submit_task(&principal, parent_req, "127.0.0.1").unwrap();

        // 2a. Downgrading ManagedWorktree parent to Inplace child is Forbidden.
        let mut downgrade_req = sample_req("idem-audit-downgrade", Some(WorkspaceMode::Inplace));
        downgrade_req.parent_task_id = Some(parent.task_id.clone());
        downgrade_req.space = Some(parent.space_id.clone());
        downgrade_req.scope_paths = vec!["src/api".into()];
        assert!(matches!(
            rt.submit_task(&principal, downgrade_req, "127.0.0.1"),
            Err(TaskError::Forbidden(_))
        ));

        // 2b. Child in subfolder `repo/src` with omitted scope_paths inherits projected ["api"] and enforces cwd boundary.
        let mut sub_req = sample_req("idem-audit-sub-proj", None);
        sub_req.parent_task_id = Some(parent.task_id.clone());
        sub_req.space = Some(parent.space_id.clone());
        sub_req.cwd = "repo/src".into();
        sub_req.scope_paths = vec![];
        let (_, sub) = rt.submit_task(&principal, sub_req, "127.0.0.1").unwrap();
        let sub_detail = rt.get_task_detail(&sub.task_id).unwrap();
        assert_eq!(sub_detail.workspace_mode, WorkspaceMode::ManagedWorktree);
        assert_eq!(sub_detail.spec.scope_paths, vec!["api".to_owned()]);

        // Claim child worktree, edit valid `src/api/ok.rs` AND escape `api/escape.rs` (at repo root) AND `README.md`.
        let mut wc = worker();
        wc.worker_id = "w-audit-sub".into();
        let sub_claim = rt.claim_task(&sub.task_id, wc, None).unwrap();
        let sub_cwd = PathBuf::from(&sub_claim.effective_cwd);
        let wt_root = sub_cwd.parent().unwrap();
        std::fs::create_dir_all(sub_cwd.join("api")).unwrap();
        std::fs::write(sub_cwd.join("api/ok.rs"), "pub fn ok() {}\n").unwrap();
        std::fs::create_dir_all(wt_root.join("api")).unwrap();
        std::fs::write(wt_root.join("api/escape.rs"), "pub fn bad() {}\n").unwrap();
        std::fs::write(wt_root.join("README.md"), "escaped\n").unwrap();

        let sub_res = rt
            .submit_result(
                &sub.task_id,
                "w-audit-sub",
                ResultSubmitInput {
                    summary: "tested scope".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            !sub_res
                .git_evidence
                .out_of_scope_paths_touched
                .iter()
                .any(|p| p == "src/api/ok.rs"),
            "valid file under projected scope must not false-positive"
        );
        assert!(
            sub_res
                .git_evidence
                .out_of_scope_paths_touched
                .iter()
                .any(|p| p == "api/escape.rs"),
            "repo-root api/escape.rs must be flagged out-of-scope"
        );
        assert!(
            sub_res
                .git_evidence
                .out_of_scope_paths_touched
                .iter()
                .any(|p| p == "README.md"),
            "repo-root README.md must be flagged out-of-scope"
        );

        // 2c. Moving child to another space is blocked while parent is in original space; deleting cancelled parent with active child is blocked.
        let other_space = rt.create_space("OtherSpace", None).unwrap();
        assert!(matches!(
            rt.move_task_to_space(&sub.task_id, &other_space.space_id),
            Err(TaskError::Conflict(_))
        ));
        rt.cancel_task(None, "desktop:local", &parent.task_id, None)
            .unwrap();
        assert!(matches!(
            rt.delete_task_to_trash(&parent.task_id, false, true),
            Err(TaskError::Conflict(_))
        ));

        // 2d. Terminal parent cannot accept new subtasks.
        let mut dead_parent_child = sample_req("idem-audit-dead-parent", None);
        dead_parent_child.parent_task_id = Some(parent.task_id.clone());
        dead_parent_child.space = Some(parent.space_id.clone());
        assert!(matches!(
            rt.submit_task(&principal, dead_parent_child, "127.0.0.1"),
            Err(TaskError::Invalid(_))
        ));

        // 3. Managed CLI ownership anti-hijack + >300-char abnormal exit truncation + Advise timeout preservation + Answer option+note.
        let mut t3_req = sample_req("idem-audit-cli-own", Some(WorkspaceMode::Inplace));
        t3_req.require_plan_review = false;
        let (_, t3) = rt.submit_task(&principal, t3_req, "127.0.0.1").unwrap();

        // Codex CLI starts launching (run_seq=50), but Cursor IDE beats it to claim!
        rt.begin_managed_cli_launch(&t3.task_id, "codex", 50);
        let mut cursor_w = worker();
        cursor_w.worker_kind = "cursor".into();
        cursor_w.worker_id = "w-cursor-1".into();
        rt.claim_task(&t3.task_id, cursor_w, None).unwrap();
        // Codex's stale abnormal exit (run_seq=50) MUST NOT evict Cursor!
        assert!(
            rt.release_on_cli_abnormal_exit(&t3.task_id, "Codex crashed", Some(50))
                .unwrap()
                .is_none()
        );
        assert_eq!(
            rt.get_task_detail(&t3.task_id).unwrap().status,
            AgentTaskStatus::Running
        );

        // Advise on Running must NOT reset updated_at (timeout protection).
        let updated_before_advise = rt.get_task_detail(&t3.task_id).unwrap().updated_at;
        std::thread::sleep(std::time::Duration::from_millis(20));
        rt.reply_task(
            Some(&principal.token_id),
            "muse:test",
            &t3.task_id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::Advise,
                message: Some("Watch edge cases".into()),
                stance: Some(AdviceStance::Caution),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            rt.get_task_detail(&t3.task_id).unwrap().updated_at,
            updated_before_advise
        );

        // Answer with BOTH selected_option_index and custom message preserves both.
        rt.ask_clarification(
            &t3.task_id,
            "w-cursor-1",
            "Format?",
            vec!["JSON".into(), "TOML".into()],
            None,
        )
        .unwrap();
        rt.reply_task(
            None,
            "desktop:local",
            &t3.task_id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::Answer,
                selected_option_index: Some(1),
                message: Some("preserve comments".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            rt.get_task_detail(&t3.task_id).unwrap().clarifications[0]
                .answer
                .as_deref(),
            Some("TOML — preserve comments")
        );

        // Abnormal exit with >300-char diagnostic message truncates safely instead of returning Invalid.
        let mut t4_req = sample_req("idem-audit-long-err", Some(WorkspaceMode::Inplace));
        t4_req.require_plan_review = false;
        let (_, t4) = rt.submit_task(&principal, t4_req, "127.0.0.1").unwrap();
        rt.begin_managed_cli_launch(&t4.task_id, "codex", 60);
        let mut codex_w = worker();
        codex_w.worker_kind = "codex".into();
        codex_w.worker_id = "w-codex-60".into();
        rt.claim_task(&t4.task_id, codex_w, None).unwrap();
        let long_err = format!("Codex exited abnormally (code 1): {}", "E".repeat(360));
        let rel_t4 = rt
            .release_on_cli_abnormal_exit(&t4.task_id, &long_err, Some(60))
            .unwrap();
        assert!(rel_t4.is_some());
        assert_eq!(
            rt.get_task_detail(&t4.task_id).unwrap().status,
            AgentTaskStatus::Queued
        );

        // Archived task rejects Advise & Comment.
        rt.set_task_archived(&t4.task_id, true).unwrap();
        assert!(matches!(
            rt.reply_task(
                Some(&principal.token_id),
                "muse:test",
                &t4.task_id,
                AgentTaskReplyRequest {
                    action: AgentTaskReplyAction::Advise,
                    message: Some("Archived advice".into()),
                    ..Default::default()
                },
            ),
            Err(TaskError::Conflict(_))
        ));

        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(windows)]
    #[test]
    fn revoke_dependency_chain_isolates_locked_descendant_without_rolling_back_ancestors() {
        use std::os::windows::fs::OpenOptionsExt;

        use crate::core::agent_tokens::{AgentTokenDraft, AgentTokenScopes};
        use serde_json::json;

        for lock_target in ["child", "grand"] {
            let (base, _, rt, _) = setup_test_env(AgentTaskInboxMode::StrictApproval);
            let tok = rt
                .access
                .create_agent_token(
                    AgentTokenDraft {
                        note: "ChainToken".into(),
                        scopes: AgentTokenScopes {
                            search: true,
                            read: true,
                            write: true,
                            exec: false,
                            agent_tasks: true,
                        },
                        ..Default::default()
                    },
                    false,
                    |_| {},
                )
                .unwrap();

            let make_handoff = |title: &str, deps: Vec<String>| {
                let req = serde_json::from_value(json!({
                    "worker_kind": "test",
                    "worker_id": "local",
                    "target_token_id": tok.token.id,
                    "title": title,
                    "summary": "body",
                    "depends_on": deps
                }))
                .unwrap();
                rt.handoff_to_muse(req).unwrap()["task_id"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            };

            let parent = make_handoff("parent", vec![]);
            let child = make_handoff("child", vec![parent.clone()]);
            let grand = make_handoff("grand", vec![child.clone()]);
            let sibling = make_handoff("sibling", vec![]);
            for id in [&parent, &child, &grand, &sibling] {
                rt.decide_approval(id, true, "desktop", None).unwrap();
            }

            let locked_id = if lock_target == "child" {
                &child
            } else {
                &grand
            };
            let lock = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(rt.store.task_dir(locked_id).join("meta.json"))
                .unwrap();

            // Locking child or grand must NOT roll back writable ancestors (parent) or siblings.
            assert!(
                rt.revoke_token_tasks(&tok.token.id, "token revoked")
                    .is_err()
            );
            assert_eq!(
                rt.get_task_detail(&parent).unwrap().status,
                AgentTaskStatus::Cancelled,
                "parent must be cancelled even when {lock_target} is locked"
            );
            assert_eq!(
                rt.get_task_detail(&sibling).unwrap().status,
                AgentTaskStatus::Cancelled
            );
            if lock_target == "child" {
                assert_eq!(
                    rt.get_task_detail(&child).unwrap().status,
                    AgentTaskStatus::WaitingDependencies
                );
                assert_eq!(
                    rt.get_task_detail(&grand).unwrap().status,
                    AgentTaskStatus::Cancelled
                );
            } else {
                assert_eq!(
                    rt.get_task_detail(&child).unwrap().status,
                    AgentTaskStatus::Cancelled
                );
                assert_eq!(
                    rt.get_task_detail(&grand).unwrap().status,
                    AgentTaskStatus::WaitingDependencies
                );
            }
            drop(lock);

            // Retrying reconciliation after unlock cancels only the previously locked node
            // and leaves contiguous event sequences with a single revocation event per task.
            assert_eq!(rt.reconcile_revoked_token(&tok.token.id).unwrap(), 1);
            for id in [&parent, &child, &grand, &sibling] {
                let detail = rt.get_task_detail(id).unwrap();
                assert_eq!(detail.status, AgentTaskStatus::Cancelled);
                let events = rt.store.read_events(id);
                assert_eq!(events.last().unwrap().seq, detail.event_seq);
                for (idx, ev) in events.iter().enumerate() {
                    assert_eq!(ev.seq, (idx + 1) as u64);
                }
                assert_eq!(
                    events
                        .iter()
                        .filter(|e| e.kind == "revoked_by_token")
                        .count(),
                    1
                );
            }
            assert!(rt.store.load_pending_revocations().unwrap().is_empty());

            let _ = std::fs::remove_dir_all(base);
        }
    }

    #[test]
    fn prepare_managed_worktree_for_cli_reused_on_claim_and_detects_source_repo_drift() {
        let (base, project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        // Create a preexisting dirty file in the primary repo before worktree preparation;
        // it must NOT trigger a false-positive unexpected-write warning.
        std::fs::write(project_dir.join("preexisting.txt"), "before task\n").unwrap();

        let (_, created) = rt
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "Pre-prepare worktree test".into(),
                    goal: "Ensure managed CLI starts inside worktree and catches main-repo writes"
                        .into(),
                    root: "work".into(),
                    cwd: "repo".into(),
                    acceptance_criteria: vec!["write in worktree".into()],
                    out_of_scope: vec!["do not modify primary repo directly".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::ManagedWorktree),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-preprepare-1".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let task_id = created.task_id;

        let prepared1 = rt.prepare_managed_worktree_for_cli(&task_id).unwrap();
        assert_eq!(prepared1.workspace_mode, WorkspaceMode::ManagedWorktree);
        assert_ne!(prepared1.effective_cwd, project_dir);
        assert!(prepared1.effective_cwd.is_dir());
        assert_eq!(
            rt.get_task_detail(&task_id).unwrap().status,
            AgentTaskStatus::Queued
        );

        // Second call must be idempotent without bumping change_seq or recreating the worktree.
        let prepared2 = rt.prepare_managed_worktree_for_cli(&task_id).unwrap();
        assert_eq!(prepared2.effective_cwd, prepared1.effective_cwd);
        assert_eq!(prepared2.last_change_seq, prepared1.last_change_seq);

        // Claim reuses the pre-prepared worktree without falsely labeling it a previous worker handoff.
        let claim = rt
            .claim_task(
                &task_id,
                WorkerIdentity {
                    worker_kind: "claude".into(),
                    worker_id: "claude-preprepare-1".into(),
                    worker_name: Some("Claude Code".into()),
                    worker_session_id: None,
                    external_ref: None,
                    identity_verified: false,
                    identity_source: "self_reported".into(),
                },
                None,
            )
            .unwrap();
        assert_eq!(PathBuf::from(&claim.effective_cwd), prepared1.effective_cwd);
        assert!(
            !claim
                .boundary_notice
                .contains("Reusing the previous worker's managed worktree"),
            "fresh pre-prepared worktree must not emit handoff reuse wording: {}",
            claim.boundary_notice
        );

        // Write a normal file inside the worktree AND simulate an escaped write in the primary repo.
        std::fs::write(prepared1.effective_cwd.join("worktree_ok.txt"), "ok\n").unwrap();
        std::fs::write(project_dir.join("escaped.txt"), "leaked to main repo\n").unwrap();

        let result = rt
            .submit_result(
                &task_id,
                "claude-preprepare-1",
                ResultSubmitInput {
                    summary: "done".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            result
                .git_evidence
                .task_changed_files
                .iter()
                .any(|f| f == "worktree_ok.txt")
        );
        assert!(
            result.git_evidence.drift_warnings.iter().any(|w| {
                w.contains("Primary repository modified outside isolated worktree")
                    && w.contains("escaped.txt")
                    && !w.contains("preexisting.txt")
            }),
            "expected main-repo drift warning for escaped.txt only, got: {:?}",
            result.git_evidence.drift_warnings
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn cancel_unclaimed_preprepared_worktree_cleans_up_empty_copy() {
        let (base, _project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let (_, created) = rt
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "Cancel pre-prepared worktree test".into(),
                    goal: "Ensure cancelling an unclaimed pre-prepared task cleans empty worktree"
                        .into(),
                    root: "work".into(),
                    cwd: "repo".into(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::ManagedWorktree),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-preprepare-cancel-1".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let task_id = created.task_id;

        let prepared = rt.prepare_managed_worktree_for_cli(&task_id).unwrap();
        assert!(prepared.effective_cwd.is_dir());

        rt.cancel_task(None, "desktop:local", &task_id, Some("user cancelled"))
            .unwrap();
        let detail = rt.get_task_detail(&task_id).unwrap();
        assert_eq!(detail.status, AgentTaskStatus::Cancelled);
        assert!(detail.worktree_cleaned);
        assert!(
            !prepared.effective_cwd.exists(),
            "empty pre-prepared worktree should be removed on unclaimed cancel"
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn git_repo_worktree_creation_failure_fails_closed_instead_of_inplace() {
        let (base, project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let (_, created) = rt
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "Fail-closed worktree collision test".into(),
                    goal: "Ensure managed_worktree never falls back to inplace on git repo error"
                        .into(),
                    root: "work".into(),
                    cwd: "repo".into(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::ManagedWorktree),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-worktree-fail-closed-1".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let task_id = created.task_id;

        // Pre-create a regular file at the exact managed worktree path so `git worktree add` fails.
        let colliding_path = rt.store.worktree_path_for(&task_id);
        std::fs::create_dir_all(colliding_path.parent().unwrap()).unwrap();
        std::fs::write(&colliding_path, "collision blocker").unwrap();

        let prep_err = rt
            .prepare_managed_worktree_for_cli(&task_id)
            .expect_err("git worktree failure in valid git repo must fail closed");
        assert!(
            matches!(prep_err, TaskError::Conflict(_)),
            "expected Conflict error, got: {prep_err:?}"
        );
        let detail = rt.get_task_detail(&task_id).unwrap();
        assert_eq!(detail.status, AgentTaskStatus::Queued);
        assert_eq!(detail.workspace_mode, WorkspaceMode::ManagedWorktree);
        assert!(detail.worktree_branch.is_none());

        // Direct claim must also fail closed and roll back to Queued instead of falling back to Inplace.
        let claim_err = rt
            .claim_task(
                &task_id,
                WorkerIdentity {
                    worker_kind: "codex".into(),
                    worker_id: "codex-fail-closed-1".into(),
                    worker_name: Some("Codex".into()),
                    worker_session_id: None,
                    external_ref: None,
                    identity_verified: false,
                    identity_source: "self_reported".into(),
                },
                None,
            )
            .expect_err("claim must fail closed when managed worktree fails on valid git repo");
        assert!(matches!(claim_err, TaskError::Conflict(_)));
        let detail_after_claim = rt.get_task_detail(&task_id).unwrap();
        assert_eq!(detail_after_claim.status, AgentTaskStatus::Queued);
        assert_eq!(
            detail_after_claim.workspace_mode,
            WorkspaceMode::ManagedWorktree
        );
        assert!(detail_after_claim.worker.is_none());
        assert!(project_dir.is_dir());

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn legacy_result_self_reported_usage_is_sanitized_on_read() {
        let (base, _project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let (_, created) = rt
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "Legacy usage read sanitization".into(),
                    goal: "Ensure get_result_for strips model/effort from legacy stored usage"
                        .into(),
                    root: "work".into(),
                    cwd: "repo".into(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::Inplace),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-legacy-usage-read-1".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let task_id = created.task_id;

        rt.claim_task(
            &task_id,
            WorkerIdentity {
                worker_kind: "codex".into(),
                worker_id: "codex-legacy-1".into(),
                worker_name: Some("Codex".into()),
                worker_session_id: None,
                external_ref: None,
                identity_verified: false,
                identity_source: "self_reported".into(),
            },
            None,
        )
        .unwrap();
        rt.submit_result(
            &task_id,
            "codex-legacy-1",
            ResultSubmitInput {
                summary: "done".into(),
                self_reported_usage: Some(serde_json::json!({
                    "model": "secret-model-v1",
                    "effort": "xhigh",
                    "tokens": 500
                })),
                ..Default::default()
            },
        )
        .unwrap();

        // Simulate a legacy on-disk record that still had raw model/effort in latest_result.
        {
            let mut st = rt.state.lock().unwrap();
            let rec = st.tasks.get_mut(&task_id).unwrap();
            rec.latest_result.as_mut().unwrap().self_reported_usage = Some(serde_json::json!({
                "model": "legacy-leaked-model",
                "effort": "max",
                "duration_ms": 4200
            }));
        }

        let public_result = rt.get_result_for(&principal.token_id, &task_id).unwrap();
        let usage = public_result
            .self_reported_usage
            .expect("duration_ms should remain");
        let obj = usage.as_object().unwrap();
        assert_eq!(obj.get("duration_ms").and_then(|v| v.as_u64()), Some(4200));
        assert!(obj.get("model").is_none());
        assert!(obj.get("effort").is_none());

        // Local MCP detail (muselink_get_task) must also strip legacy private usage fields.
        let mcp_detail = rt.get_task_for_mcp(&task_id).unwrap();
        let mcp_usage = mcp_detail
            .latest_result
            .as_ref()
            .and_then(|r| r.self_reported_usage.as_ref())
            .and_then(|v| v.as_object())
            .expect("mcp detail keeps numeric duration_ms");
        assert_eq!(
            mcp_usage.get("duration_ms").and_then(|v| v.as_u64()),
            Some(4200)
        );
        assert!(mcp_usage.get("model").is_none());
        assert!(mcp_usage.get("effort").is_none());

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn record_execution_preserves_mcp_reported_effort_when_process_finish_has_none() {
        let (base, _project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let (_, created) = rt
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "Preserve MCP reported effort on CLI finish".into(),
                    goal: "Ensure process finish snapshot without effort preserves MCP reported effort"
                        .into(),
                    root: "work".into(),
                    cwd: "repo".into(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::Inplace),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-preserve-effort-1".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let task_id = created.task_id;
        let run_id = "run-effort-keep-1".to_owned();

        let initial_run = crate::core::cli_model::Execution {
            run_id: run_id.clone(),
            tool: crate::core::cli_runner::LocalCliTool::Codex,
            started_at: now_iso(),
            finished_at: None,
            outcome: "running".into(),
            requested: Some("gpt-6.3-astra".into()),
            source: "once".into(),
            requested_effort: None,
            effort_source: Some("cli".into()),
            configured: None,
            reported: vec![],
            reported_effort: None,
            claimed: false,
            delivered: false,
            worker_id: None,
            handoff: 0,
        };
        rt.record_execution(&task_id, initial_run.clone(), None)
            .unwrap();

        rt.claim_with_run(
            &task_id,
            WorkerIdentity {
                worker_kind: "codex".into(),
                worker_id: "codex-effort-1".into(),
                worker_name: Some("Codex".into()),
                worker_session_id: None,
                external_ref: None,
                identity_verified: false,
                identity_source: "self_reported".into(),
            },
            None,
            Some(run_id.as_str()),
        )
        .unwrap();

        rt.submit_result(
            &task_id,
            "codex-effort-1",
            ResultSubmitInput {
                summary: "done".into(),
                self_reported_usage: Some(serde_json::json!({
                    "model": "gpt-6.3-astra",
                    "reasoning_effort": "xhigh",
                    "tokens": 120
                })),
                ..Default::default()
            },
        )
        .unwrap();

        // Simulate CLI process exit writing a finished snapshot without process-side effort.
        let mut finished_run = initial_run;
        finished_run.finished_at = Some(now_iso());
        finished_run.outcome = "exited".into();
        finished_run.reported_effort = None;
        rt.record_execution(&task_id, finished_run, None).unwrap();

        let execs = rt.executions(&task_id);
        assert_eq!(execs.len(), 1);
        assert_eq!(execs[0].reported_effort.as_deref(), Some("xhigh"));
        assert!(execs[0].reported.iter().any(|m| m == "gpt-6.3-astra"));

        // Verify persisted meta.json on disk also retains reported_effort.
        let (reloaded, _) = rt
            .store
            .load_single_task(&task_id)
            .unwrap()
            .expect("persisted task record");
        assert_eq!(
            reloaded.cli_executions[0].reported_effort.as_deref(),
            Some("xhigh")
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn corrupt_head_in_git_repo_fails_closed_while_empty_repo_falls_back_inplace() {
        let (base, project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);

        // 1. Corrupt HEAD in a repo that already has commits -> must fail closed (Conflict).
        std::fs::write(
            project_dir.join(".git").join("HEAD"),
            "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef\n",
        )
        .unwrap();
        let (_, corrupt_created) = rt
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "Corrupt HEAD fail-closed".into(),
                    goal: "Ensure corrupt detached HEAD never falls back to inplace".into(),
                    root: "work".into(),
                    cwd: "repo".into(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::ManagedWorktree),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-corrupt-head-1".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let corrupt_id = corrupt_created.task_id;
        assert!(matches!(
            rt.prepare_managed_worktree_for_cli(&corrupt_id),
            Err(TaskError::Conflict(_))
        ));
        assert!(matches!(
            rt.claim_task(
                &corrupt_id,
                WorkerIdentity {
                    worker_kind: "codex".into(),
                    worker_id: "codex-corrupt-1".into(),
                    worker_name: Some("Codex".into()),
                    worker_session_id: None,
                    external_ref: None,
                    identity_verified: false,
                    identity_source: "self_reported".into(),
                },
                None,
            ),
            Err(TaskError::Conflict(_))
        ));
        let corrupt_detail = rt.get_task_detail(&corrupt_id).unwrap();
        assert_eq!(corrupt_detail.status, AgentTaskStatus::Queued);
        assert_eq!(
            corrupt_detail.workspace_mode,
            WorkspaceMode::ManagedWorktree
        );

        // 2. Genuinely empty unborn git repo -> gracefully falls back to Inplace.
        let work_root = project_dir.parent().unwrap();
        let empty_repo = work_root.join("empty_repo");
        std::fs::create_dir_all(&empty_repo).unwrap();
        let init_status = std::process::Command::new("git")
            .args(["init"])
            .current_dir(&empty_repo)
            .status()
            .unwrap();
        assert!(init_status.success());

        let (_, empty_created) = rt
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "Empty unborn git repo inplace fallback".into(),
                    goal: "Ensure genuinely empty git repo still falls back to inplace".into(),
                    root: "work".into(),
                    cwd: "empty_repo".into(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::ManagedWorktree),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-empty-repo-1".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let prepared_empty = rt
            .prepare_managed_worktree_for_cli(&empty_created.task_id)
            .unwrap();
        assert_eq!(prepared_empty.workspace_mode, WorkspaceMode::Inplace);

        // 3. Plain non-git folder -> gracefully falls back to Inplace.
        let plain_dir = work_root.join("plain_dir");
        std::fs::create_dir_all(&plain_dir).unwrap();
        let (_, plain_created) = rt
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "Plain directory inplace fallback".into(),
                    goal: "Ensure non-git directory falls back to inplace".into(),
                    root: "work".into(),
                    cwd: "plain_dir".into(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::ManagedWorktree),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-plain-dir-1".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let prepared_plain = rt
            .prepare_managed_worktree_for_cli(&plain_created.task_id)
            .unwrap();
        assert_eq!(prepared_plain.workspace_mode, WorkspaceMode::Inplace);

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn p4_concurrent_delete_and_restore_blocks_race() {
        use std::sync::mpsc;

        let (base, _project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let (_, created) = rt
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "Delete race target".into(),
                    goal: "Ensure concurrent restore/claim cannot slip past delete reservation"
                        .into(),
                    root: "work".into(),
                    cwd: "repo".into(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::Inplace),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-p4-del-race".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        rt.set_task_archived(&created.task_id, true).unwrap();

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let hook_fired = std::sync::atomic::AtomicBool::new(false);
        assert!(
            rt.before_delete_disk_usage
                .set(Box::new(move || {
                    if hook_fired.swap(true, std::sync::atomic::Ordering::SeqCst) {
                        return;
                    }
                    entered_tx.send(()).unwrap();
                    release_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(10))
                        .unwrap();
                }))
                .is_ok()
        );

        let rt_del = rt.clone();
        let tid = created.task_id.clone();
        let handle = std::thread::spawn(move || rt_del.delete_task_to_trash(&tid, false, false));

        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        // While deletion is in flight outside lock, restore / claim / override must all fail.
        assert!(matches!(
            rt.set_task_archived(&created.task_id, false),
            Err(TaskError::Conflict(_))
        ));
        assert!(matches!(
            rt.claim_with_run(
                &created.task_id,
                WorkerIdentity {
                    worker_kind: "claude-code".into(),
                    worker_id: "w-race".into(),
                    worker_name: Some("Claude Code".into()),
                    worker_session_id: None,
                    external_ref: None,
                    identity_verified: false,
                    identity_source: "self_reported".into(),
                },
                None,
                None,
            ),
            Err(TaskError::Conflict(_))
        ));

        release_tx.send(()).unwrap();
        let outcome = handle.join().unwrap().unwrap();
        assert_eq!(outcome.task_id, created.task_id);
        assert!(rt.get_task_detail(&created.task_id).is_none());

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn p4_round2_discard_guard_delete_sibling_race_readonly_mcp_and_strict_worker_kind() {
        use std::sync::mpsc;

        let (base, project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);

        // 1. A3: post-merge worktree edits block safe discard (force_unmerged=false)
        //    and require explicit force_unmerged=true + fresh expected_change_seq.
        let (_, wt_created) = rt
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "Post-merge discard guard".into(),
                    goal: "Protect post-merge worktree edits from safe cleanup".into(),
                    root: "work".into(),
                    cwd: "repo".into(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::ManagedWorktree),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-p4r2-a3".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let claimed = rt
            .claim_with_run(
                &wt_created.task_id,
                WorkerIdentity {
                    worker_kind: "codex".into(),
                    worker_id: "w-a3".into(),
                    worker_name: Some("Codex".into()),
                    worker_session_id: None,
                    external_ref: None,
                    identity_verified: false,
                    identity_source: "self_reported".into(),
                },
                None,
                None,
            )
            .unwrap();
        let wt_dir = PathBuf::from(&claimed.effective_cwd);
        assert_ne!(wt_dir, project_dir);
        std::fs::write(wt_dir.join("README.md"), "merged-v1\n").unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["add", "README.md"])
                .current_dir(&wt_dir)
                .status()
                .unwrap()
                .success()
        );
        assert!(
            std::process::Command::new("git")
                .args(["commit", "-m", "v1"])
                .current_dir(&wt_dir)
                .status()
                .unwrap()
                .success()
        );
        rt.merge_worktree(&wt_created.task_id).unwrap();
        // Now make a post-merge edit in the worktree!
        std::fs::write(wt_dir.join("post_merge_extra.txt"), "do not lose\n").unwrap();
        let detail = rt.get_task_detail(&wt_created.task_id).unwrap();
        assert!(detail.worktree_merged);
        assert!(detail.worktree_has_unmerged);
        assert!(matches!(
            rt.discard_worktree_with_options(&wt_created.task_id, false, Some(detail.last_change_seq)),
            Err(TaskError::Conflict(ref msg)) if msg == "worktree_discard_has_unmerged"
        ));
        assert!(wt_dir.exists(), "safe discard must keep unmerged worktree");
        assert!(
            !rt.worktree_unmerged_cache
                .lock()
                .unwrap()
                .contains_key(&wt_created.task_id)
        );
        assert!(matches!(
            rt.discard_worktree_with_options(&wt_created.task_id, true, Some(detail.last_change_seq + 99)),
            Err(TaskError::Conflict(ref msg)) if msg.contains("task changed")
        ));
        rt.discard_worktree_with_options(&wt_created.task_id, true, Some(detail.last_change_seq))
            .unwrap();
        assert!(
            rt.get_task_detail(&wt_created.task_id)
                .unwrap()
                .worktree_cleaned
        );

        // 2. B8: strict worker_kind parsing rejects arbitrary suffixes on claim & connected_mcp_workers.
        let (_, cursor_created) = rt
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: Some("cursor".into()),
                    title: "Strict cursor target".into(),
                    goal: "Reject cursor-other suffix".into(),
                    root: "work".into(),
                    cwd: "repo".into(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::Inplace),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-p4r2-b8".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        for bad_kind in ["cursor-other", "codex-helper", "omp-", "cline/anything"] {
            assert!(
                rt.claim_with_run(
                    &cursor_created.task_id,
                    WorkerIdentity {
                        worker_kind: bad_kind.into(),
                        worker_id: "w-bad".into(),
                        worker_name: None,
                        worker_session_id: None,
                        external_ref: None,
                        identity_verified: false,
                        identity_source: "self_reported".into(),
                    },
                    None,
                    None,
                )
                .is_err(),
                "must reject arbitrary suffix worker_kind={bad_kind}"
            );
        }
        rt.record_mcp_client_activity(Some("cursor-other"), None, Some("cursor-other"));
        rt.record_mcp_client_activity(Some("company-mcp"), None, None);
        rt.record_mcp_client_activity(Some("cursor-vscode"), None, None);
        rt.record_mcp_client_activity(Some("omp-19.8.11"), None, None);
        let workers = rt.connected_mcp_workers();
        assert!(workers.contains(&crate::core::cli_runner::TargetWorker::Cursor));
        assert!(workers.contains(&crate::core::cli_runner::TargetWorker::Omp));
        assert_eq!(workers.len(), 2);
        assert_eq!(rt.snapshot().connected_mcp_workers, workers);

        // 3. B7: connected_mcp_workers is purely read-only: does not block on metadata_busy
        //    and does not expire tasks or mutate events.
        {
            let mut st = rt.state.lock().unwrap();
            st.metadata_busy = true;
            if let Some(rec) = st.tasks.get_mut(&cursor_created.task_id) {
                rec.spec.timeout_sec = 1;
                rec.created_at = "2020-01-01T00:00:00Z".into();
                rec.updated_at = "2020-01-01T00:00:00Z".into();
            }
        }
        let ro_workers = rt.connected_mcp_workers();
        assert_eq!(ro_workers.len(), 2);
        {
            let mut st = rt.state.lock().unwrap();
            st.metadata_busy = false;
            let rec = st.tasks.get(&cursor_created.task_id).unwrap();
            assert_eq!(
                rec.status,
                AgentTaskStatus::Queued,
                "connected_mcp_workers must not trigger expire_if_needed"
            );
        }

        // 4. B3: deleting task A in an archived space blocks sibling B restore BEFORE mutating space.archived.
        let space = rt.create_space("Archive Race Space", None).unwrap();
        let make_space_task = |idem: &str, title: &str| {
            rt.submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: title.into(),
                    goal: "Sibling race check".into(),
                    root: "work".into(),
                    cwd: "repo".into(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::Inplace),
                    space: Some(space.space_id.clone()),
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: idem.into(),
                },
                "127.0.0.1",
            )
            .unwrap()
            .1
        };
        let task_a = make_space_task("idem-p4r2-sib-a", "Sibling A");
        let task_b = make_space_task("idem-p4r2-sib-b", "Sibling B");
        rt.cancel_task(None, "desktop:local", &task_a.task_id, Some("done"))
            .unwrap();
        rt.cancel_task(None, "desktop:local", &task_b.task_id, Some("done"))
            .unwrap();
        rt.set_space_archived(&space.space_id, true).unwrap();

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let hook_fired = std::sync::atomic::AtomicBool::new(false);
        assert!(
            rt.before_delete_disk_usage
                .set(Box::new(move || {
                    if hook_fired.swap(true, std::sync::atomic::Ordering::SeqCst) {
                        return;
                    }
                    entered_tx.send(()).unwrap();
                    release_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(10))
                        .unwrap();
                }))
                .is_ok()
        );
        let rt_del = rt.clone();
        let aid = task_a.task_id.clone();
        let handle = std::thread::spawn(move || rt_del.delete_task_to_trash(&aid, false, false));
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        // Restoring sibling B would auto-restore parent space (touching deleting sibling A) -> must fail atomically!
        assert!(matches!(
            rt.set_task_archived(&task_b.task_id, false),
            Err(TaskError::Conflict(ref msg)) if msg == "task is being deleted"
        ));
        // Deleting the parent space while task A is being deleted must also fail rather than moving A!
        assert!(matches!(
            rt.delete_space(&space.space_id),
            Err(TaskError::Conflict(ref msg)) if msg == "task is being deleted"
        ));
        // Parent space must still be archived (no half-mutated state).
        let sp_after = rt
            .snapshot()
            .spaces
            .into_iter()
            .find(|s| s.space.space_id == space.space_id)
            .unwrap();
        assert!(
            sp_after.space.archived,
            "rejected sibling restore must not unarchive space"
        );

        release_tx.send(()).unwrap();
        handle.join().unwrap().unwrap();

        // 5. P1-1: Verify that `delete_task_to_trash` flushes `cleaned = true` to disk (via event
        //    + bump + flush) even if the subsequent recycle-bin move fails, surviving reload.
        let (_, persist_wt) = rt
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "Worktree cleaned disk persist".into(),
                    goal: "Verify cleaned=true flushes to meta.json before trash move".into(),
                    root: "work".into(),
                    cwd: "repo".into(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::ManagedWorktree),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-p4r3-persist-clean".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let _ = rt
            .claim_with_run(
                &persist_wt.task_id,
                WorkerIdentity {
                    worker_kind: "codex".into(),
                    worker_id: "w-clean-persist".into(),
                    worker_name: Some("Codex".into()),
                    worker_session_id: None,
                    external_ref: None,
                    identity_verified: false,
                    identity_source: "self_reported".into(),
                },
                None,
                None,
            )
            .unwrap();
        rt.cancel_task(None, "desktop:local", &persist_wt.task_id, Some("done"))
            .unwrap();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let lock_path = rt.task_dir_for_test(&persist_wt.task_id).join("hold.lock");
            // Non-delete-shared handle inside task_dir forces move_task_dir_to_trash to fail
            // AFTER discard_managed_worktree + cleaned=true persistence have completed.
            let hold = std::fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .share_mode(0)
                .open(&lock_path)
                .unwrap();
            assert!(
                rt.delete_task_to_trash(&persist_wt.task_id, true, true)
                    .is_err(),
                "held non-delete-shared file inside task_dir must fail recycle move"
            );
            drop(hold);
            let _ = std::fs::remove_file(&lock_path);
            let meta_path = rt.task_dir_for_test(&persist_wt.task_id).join("meta.json");
            let meta_raw = std::fs::read_to_string(&meta_path).unwrap();
            assert!(
                meta_raw.contains("\"cleaned\": true"),
                "delete_task_to_trash must flush cleaned=true to meta.json: {meta_raw}"
            );
            let reloaded = AgentTaskRuntime::new(
                &base.join("home"),
                true,
                WorkspaceMode::Inplace,
                AgentTaskInboxMode::NotifyDirect,
                rt.access_for_test().clone(),
            );
            assert!(
                reloaded
                    .get_task_detail(&persist_wt.task_id)
                    .unwrap()
                    .worktree_cleaned,
                "cleaned=true must survive runtime reload after recycle failure"
            );
        }
        #[cfg(not(windows))]
        {
            rt.discard_worktree_with_options(&persist_wt.task_id, true, None)
                .unwrap();
            let meta_path = rt.task_dir_for_test(&persist_wt.task_id).join("meta.json");
            let meta_raw = std::fs::read_to_string(&meta_path).unwrap();
            assert!(meta_raw.contains("\"cleaned\": true"));
        }

        let _ = std::fs::remove_dir_all(base);
    }

    fn pause_at(
        hook: &OnceLock<Box<dyn Fn() + Send + Sync>>,
    ) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        use std::sync::mpsc;
        let (entered, wait) = mpsc::channel();
        let (resume, release) = mpsc::channel();
        let release = Mutex::new(release);
        assert!(
            hook.set(Box::new(move || {
                entered.send(()).unwrap();
                release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(30))
                    .unwrap();
            }))
            .is_ok()
        );
        (wait, resume)
    }

    #[test]
    fn deleting_after_requeue_capture_blocks_late_commit_and_hides_reservations() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let id = rt
            .submit_task(&p, sample_req("race-release", None), "127.0.0.1")
            .unwrap()
            .1
            .task_id;
        let wt = rt
            .prepare_managed_worktree_for_cli(&id)
            .unwrap()
            .effective_cwd;
        assert_ne!(wt, base.join("workspace/repo"));
        std::fs::write(wt.join("README.md"), "pending edit").unwrap();
        {
            let mut st = rt.write_state();
            st.tasks.get_mut(&id).unwrap().status = AgentTaskStatus::TimedOut;
            st.worktree_ops.insert(id.clone());
        }
        assert!(matches!(
            rt.cancel_task(Some("other"), "other", &id, None),
            Err(TaskError::NotFound)
        ));
        assert!(matches!(
            rt.cancel_task(Some(&p.token_id), "owner", &id, None),
            Err(TaskError::Conflict(_))
        ));
        rt.write_state().worktree_ops.remove(&id);

        let (captured, release) = pause_at(&rt.before_requeue_commit);
        let (checked, cleanup) = pause_at(&rt.before_worktree_cleanup);
        std::thread::scope(|scope| {
            let requeue =
                scope.spawn(|| rt.requeue_task_with_progress(&id, "desktop:local", "retry", None));
            captured.recv_timeout(Duration::from_secs(30)).unwrap();
            let delete = scope.spawn(|| rt.delete_task_to_trash(&id, true, true));
            checked.recv_timeout(Duration::from_secs(30)).unwrap();
            assert!(matches!(
                rt.cancel_task(Some("other"), "other", &id, None),
                Err(TaskError::NotFound)
            ));
            assert!(matches!(
                rt.reply_task(
                    Some("other"),
                    "other",
                    &id,
                    AgentTaskReplyRequest {
                        action: AgentTaskReplyAction::Comment,
                        message: Some("note".into()),
                        failed_criteria: vec![],
                        selected_option_index: None,
                        stance: None,
                        referenced_guardrails: vec![],
                        suggested_options: vec![],
                        expected_review_seq: None,
                    }
                ),
                Err(TaskError::NotFound)
            ));
            let mut other_principal = p.clone();
            other_principal.token_id = "other".into();
            let mut dep_req = sample_req("dep-probe", Some(WorkspaceMode::Inplace));
            dep_req.depends_on = vec![id.clone()];
            assert!(matches!(
                rt.submit_task(&other_principal, dep_req.clone(), "127.0.0.1"),
                Err(TaskError::Invalid(m)) if m == "unknown dependency"
            ));
            assert!(matches!(
                rt.submit_task(&p, dep_req, "127.0.0.1"),
                Err(TaskError::Conflict(m)) if m == "dependency task is being deleted"
            ));
            release.send(()).unwrap();
            assert!(
                matches!(requeue.join().unwrap(), Err(TaskError::Conflict(m)) if m == "task is being deleted")
            );
            cleanup.send(()).unwrap();
            assert!(delete.join().unwrap().unwrap().patch_saved);
        });
        assert!(!wt.exists());
        assert!(!rt.reload_missing_task_for_revocation(&id).unwrap());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn deleting_queued_worktree_defers_only_its_revocation_until_reconciliation() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let id = rt
            .submit_task(&p, sample_req("race-revoke", None), "127.0.0.1")
            .unwrap()
            .1
            .task_id;
        let other = rt
            .submit_task(&p, sample_req("race-sibling", None), "127.0.0.1")
            .unwrap()
            .1
            .task_id;
        let wt = rt
            .prepare_managed_worktree_for_cli(&id)
            .unwrap()
            .effective_cwd;
        rt.set_task_archived(&id, true).unwrap();
        let (checked, cleanup) = pause_at(&rt.before_worktree_cleanup);
        std::thread::scope(|scope| {
            let delete = scope.spawn(|| rt.delete_task_to_trash(&id, true, true));
            checked.recv_timeout(Duration::from_secs(30)).unwrap();
            assert!(rt.revoke_token_tasks(&p.token_id, "disabled").is_err());
            let ledger = rt.store.load_pending_revocations().unwrap();
            assert_eq!(ledger.len(), 1);
            assert_eq!(ledger[0].task_id, id);
            {
                let st = rt.write_state();
                assert_eq!(st.tasks[&id].status, AgentTaskStatus::Queued);
                assert_eq!(st.tasks[&other].status, AgentTaskStatus::Cancelled);
            }
            cleanup.send(()).unwrap();
            delete.join().unwrap().unwrap();
        });
        assert!(!wt.exists());
        rt.reconcile_revoked_token(&p.token_id).unwrap();
        assert!(rt.store.load_pending_revocations().unwrap().is_empty());
        assert!(rt.get_task_detail(&id).is_none());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn failed_delete_keeps_worktree_and_replays_deferred_revocation_after_restart() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let id = rt
            .submit_task(&p, sample_req("race-retry", None), "127.0.0.1")
            .unwrap()
            .1
            .task_id;
        let wt = rt
            .prepare_managed_worktree_for_cli(&id)
            .unwrap()
            .effective_cwd;
        std::fs::write(wt.join("README.md"), "pending edit").unwrap();
        rt.set_task_archived(&id, true).unwrap();
        // Force the patch write to fail after the last pre-cleanup eligibility check.
        std::fs::create_dir(rt.task_dir_for_test(&id).join("unmerged-changes.patch")).unwrap();
        let (checked, cleanup) = pause_at(&rt.before_worktree_cleanup);
        std::thread::scope(|scope| {
            let delete = scope.spawn(|| rt.delete_task_to_trash(&id, true, true));
            checked.recv_timeout(Duration::from_secs(30)).unwrap();
            assert!(rt.revoke_token_tasks(&p.token_id, "disabled").is_err());
            assert!(rt.has_pending_revocations_for(&p.token_id));
            cleanup.send(()).unwrap();
            assert!(
                matches!(delete.join().unwrap(), Err(TaskError::Internal(m)) if m.contains("unmerged-changes.patch"))
            );
        });
        let access = rt.access_for_test().clone();
        drop(rt);
        let reloaded = AgentTaskRuntime::new(
            &base.join("home"),
            true,
            WorkspaceMode::ManagedWorktree,
            AgentTaskInboxMode::NotifyDirect,
            access,
        );
        reloaded.reconcile_revoked_token(&p.token_id).unwrap();
        let detail = reloaded.get_task_detail(&id).unwrap();
        assert_eq!(detail.status, AgentTaskStatus::Cancelled);
        assert!(!detail.worktree_cleaned);
        assert_eq!(
            std::fs::read_to_string(wt.join("README.md")).unwrap(),
            "pending edit"
        );
        assert!(
            reloaded
                .store
                .load_pending_revocations()
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn recovering_old_terminal_task_notifies_once_without_rewriting_its_history() {
        let (base, _, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let id = rt
            .submit_task(
                &p,
                sample_req("reload-old", Some(WorkspaceMode::Inplace)),
                "127.0.0.1",
            )
            .unwrap()
            .1
            .task_id;
        let original = rt.cancel_task(None, "desktop:local", &id, None).unwrap();
        rt.submit_task(
            &p,
            sample_req("reload-new", Some(WorkspaceMode::Inplace)),
            "127.0.0.1",
        )
        .unwrap();
        let mut rx = rt.subscribe();
        {
            let mut st = rt.write_state();
            st.tasks.remove(&id);
            st.committed_tasks.remove(&id);
        }
        let before = rt.snapshot().change_seq;
        assert!(before > original.last_change_seq);
        assert!(rt.reload_missing_task_for_revocation(&id).unwrap());
        let after = rt.snapshot().change_seq;
        assert!(after > before && rx.has_changed().unwrap());
        assert_eq!(*rx.borrow_and_update(), after);
        assert_eq!(
            rt.get_task_detail(&id).unwrap().last_change_seq,
            original.last_change_seq
        );
        assert!(rt.reload_missing_task_for_revocation(&id).unwrap());
        assert!(!rx.has_changed().unwrap());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn p4_round5_cancel_delete_race_and_issue73_fast_list_and_notification_views() {
        use std::sync::mpsc;

        let (base, _project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);

        // 1. Codex Phase 4.4 P1: cancel_task must reject tasks currently in `st.deleting`
        //    so a concurrent cancel cannot advance seq and leave a dangling uncleaned record.
        let (_, race_task) = rt
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "Cancel vs Delete race".into(),
                    goal: "Ensure cancel_task checks st.deleting".into(),
                    root: "work".into(),
                    cwd: "repo".into(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::ManagedWorktree),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-p4r5-cancel-del".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let _ = rt
            .prepare_managed_worktree_for_cli(&race_task.task_id)
            .unwrap();
        rt.set_task_archived(&race_task.task_id, true).unwrap();

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let fired = std::sync::atomic::AtomicBool::new(false);
        assert!(
            rt.before_delete_disk_usage
                .set(Box::new(move || {
                    if fired.swap(true, std::sync::atomic::Ordering::SeqCst) {
                        return;
                    }
                    entered_tx.send(()).unwrap();
                    release_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(10))
                        .unwrap();
                }))
                .is_ok()
        );
        let rt_del = rt.clone();
        let del_id = race_task.task_id.clone();
        let handle = std::thread::spawn(move || rt_del.delete_task_to_trash(&del_id, true, true));
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        assert!(matches!(
            rt.cancel_task(None, "desktop:local", &race_task.task_id, Some("abort")),
            Err(TaskError::Conflict(ref msg)) if msg == "task is being deleted"
        ));

        release_tx.send(()).unwrap();
        let outcome = handle.join().unwrap().unwrap();
        assert_eq!(outcome.task_id, race_task.task_id);
        assert!(rt.get_task_detail(&race_task.task_id).is_none());

        // 2. Issue #73: fast list skips archived tasks & disk walks, uses worktree_unmerged cache,
        //    and notification list is pure memory (zero disk_usage / events / handoff scan).
        let (_, active_t) = rt
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "Active worktree task".into(),
                    goal: "Verify fast list vs full detail".into(),
                    root: "work".into(),
                    cwd: "repo".into(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::ManagedWorktree),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-p4r5-i73-active".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let (_, archived_t) = rt
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "Archived task".into(),
                    goal: "Should be skipped by fast list".into(),
                    root: "work".into(),
                    cwd: "repo".into(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::Inplace),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-p4r5-i73-arch".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let _ = rt
            .prepare_managed_worktree_for_cli(&active_t.task_id)
            .unwrap();
        rt.set_task_archived(&archived_t.task_id, true).unwrap();

        // Notification list: pure memory (zero disk_usage, zero events).
        let snap_seq = rt.snapshot().change_seq;
        assert!(
            snap_seq > 0,
            "AgentTasksSnapshot must expose monotonic change_seq"
        );
        let notif_views = rt.list_tasks_for_notifications();
        assert_eq!(notif_views.len(), 2);
        for v in &notif_views {
            assert_eq!(v.disk_usage.total_bytes, 0);
            assert!(v.events.is_empty());
        }

        // Fast list: excludes archived task, skips disk_usage walk, populates worktree_unmerged_cache.
        let fast_views = rt.list_space_tasks_with_options(None, false, false);
        assert_eq!(fast_views.len(), 1);
        assert_eq!(fast_views[0].task_id, active_t.task_id);
        assert_eq!(fast_views[0].disk_usage.total_bytes, 0);
        assert!(
            rt.worktree_unmerged_cache
                .lock()
                .unwrap()
                .contains_key(&active_t.task_id)
        );

        // Single-task get_task_detail computes real disk_usage (> 0).
        let full_detail = rt.get_task_detail(&active_t.task_id).unwrap();
        assert!(full_detail.disk_usage.record_bytes > 0);

        // Full list (archived-collab-dialog) includes archived tasks and real disk_usage.
        let full_views = rt.list_space_tasks_with_options(None, true, true);
        assert_eq!(full_views.len(), 2);
        assert!(
            full_views
                .iter()
                .find(|v| v.task_id == archived_t.task_id)
                .unwrap()
                .disk_usage
                .record_bytes
                > 0
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn five_dimension_unborn_first_commit_worker_aliases_fifo_rearm_and_mcp_ttl() {
        let (base, project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);

        // 1. Unborn empty Git repository -> Agent creates the very first commit (including `.env`):
        //    evidence must capture the initial commit + files + sensitive path without false incomplete warning.
        let empty_repo = project_dir.join("fresh_unborn");
        std::fs::create_dir_all(&empty_repo).unwrap();
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(&empty_repo)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        git(&["init"]);
        git(&["config", "user.email", "qa@example.com"]);
        git(&["config", "user.name", "QA"]);

        let (_, unborn_task) = rt
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: Some("Claude Code".into()),
                    title: "Initial commit in unborn repo".into(),
                    goal: "Create initial commit cleanly".into(),
                    root: "work".into(),
                    cwd: "repo/fresh_unborn".into(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::Inplace),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-5d-unborn".into(),
                },
                "127.0.0.1",
            )
            .unwrap();

        // 2. Worker alias alignment: `"claude-desktop"` matches `TargetWorker::Claude`, while `"claude-other"` fails.
        assert!(
            rt.claim_task(
                &unborn_task.task_id,
                WorkerIdentity {
                    worker_kind: "claude-other".into(),
                    worker_id: "w-bad".into(),
                    worker_name: None,
                    worker_session_id: None,
                    external_ref: None,
                    identity_verified: false,
                    identity_source: "self_reported".into(),
                },
                None,
            )
            .is_err()
        );
        rt.claim_task(
            &unborn_task.task_id,
            WorkerIdentity {
                worker_kind: "claude-desktop".into(),
                worker_id: "w-claude".into(),
                worker_name: Some("Claude Desktop".into()),
                worker_session_id: None,
                external_ref: None,
                identity_verified: false,
                identity_source: "self_reported".into(),
            },
            None,
        )
        .unwrap();

        std::fs::write(empty_repo.join("app.rs"), "fn main() {}\n").unwrap();
        std::fs::write(empty_repo.join(".env"), "SECRET=1\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "feat: initial commit"]);

        let res = rt
            .submit_result(
                &unborn_task.task_id,
                "w-claude",
                ResultSubmitInput {
                    summary: "Initialized repository".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(res.git_evidence.evidence_complete, Some(true));
        assert_eq!(res.git_evidence.new_commits.len(), 1);
        assert!(
            res.git_evidence
                .task_changed_files
                .contains(&"app.rs".to_owned())
        );
        assert_eq!(
            res.git_evidence.sensitive_paths_touched,
            vec![".env".to_owned()]
        );
        assert!(
            !res.git_evidence
                .drift_warnings
                .iter()
                .any(|w| w == super::git_ops::INCOMPLETE_EVIDENCE_WARNING),
            "unborn first commit must not trigger incomplete evidence warning"
        );

        // 3. FIFO auto-dispatch order & handoff re-arm on explicit desktop override:
        let submit_targeted = |key: &str, target: &str| {
            rt.submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: Some(target.into()),
                    title: format!("Task {key}"),
                    goal: "Verify FIFO and handoff re-arm".into(),
                    root: "work".into(),
                    cwd: "repo".into(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::Inplace),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: key.into(),
                },
                "127.0.0.1",
            )
            .unwrap()
            .1
        };
        let t_first = submit_targeted("idem-5d-1", "roo-code");
        assert_eq!(
            t_first.effective_target_worker,
            Some(crate::core::cli_runner::TargetWorker::Cline)
        );
        let t_second = submit_targeted("idem-5d-2", "codex");
        let candidates = rt.list_queued_auto_dispatch_candidates();
        assert_eq!(
            candidates
                .iter()
                .map(|c| c.task_id.as_str())
                .collect::<Vec<_>>(),
            vec![t_first.task_id.as_str(), t_second.task_id.as_str()],
            "auto-dispatch candidates must preserve FIFO arrival order"
        );

        // Claim `t_first` via `cline-vscode`, then release back to queue -> excluded until reassigned.
        rt.claim_task(
            &t_first.task_id,
            WorkerIdentity {
                worker_kind: "cline-vscode".into(),
                worker_id: "w-cline".into(),
                worker_name: None,
                worker_session_id: None,
                external_ref: None,
                identity_verified: false,
                identity_source: "self_reported".into(),
            },
            None,
        )
        .unwrap();
        let released = rt
            .release_claim(&t_first.task_id, "w-cline", "quota exhausted", Some("50%"))
            .unwrap();
        assert!(
            !rt.list_queued_auto_dispatch_candidates()
                .iter()
                .any(|c| c.task_id == t_first.task_id),
            "released task must not self-relaunch without an explicit desktop reassignment"
        );
        let reassigned = rt
            .override_task_worker(
                &t_first.task_id,
                Some(crate::core::cli_runner::TargetWorker::Codex),
                released.last_change_seq,
                "desktop:local",
            )
            .unwrap();
        assert!(
            rt.list_queued_auto_dispatch_candidates()
                .iter()
                .any(|c| c.task_id == t_first.task_id),
            "explicit desktop reassignment after handoff must re-arm auto-dispatch once"
        );
        let _ = reassigned;

        // 4. Stale MCP client TTL on `/capabilities` `connected_mcp_workers()` vs full desktop snapshot:
        rt.record_mcp_client_activity(Some("windsurf-vscode"), None, None);
        assert!(
            rt.connected_mcp_workers()
                .contains(&crate::core::cli_runner::TargetWorker::Windsurf)
        );
        {
            let mut st = rt.state.lock().unwrap();
            if let Some(entry) = st.mcp_clients.get_mut("windsurf-vscode") {
                entry.last_seen_at = "2020-01-01T00:00:00Z".into();
                for seen in entry.trusted_worker_seen_at.values_mut() {
                    *seen = "2020-01-01T00:00:00Z".into();
                }
            }
        }
        assert!(
            !rt.connected_mcp_workers()
                .contains(&crate::core::cli_runner::TargetWorker::Windsurf),
            "stale MCP client older than 30m with no active task must expire from /capabilities"
        );
        assert!(
            rt.snapshot()
                .connected_mcp_workers
                .contains(&crate::core::cli_runner::TargetWorker::Windsurf),
            "desktop snapshot retains session MCP clients for manual reassignment UI"
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn p1_06_untargeted_cli_run_id_validates_unconditionally_and_preserves_phase1_claim() {
        let (base, _project_dir, rt, principal) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let mk_task = |idem: &str| {
            let (_, created) = rt
                .submit_task(
                    &principal,
                    AgentTaskSubmitRequest {
                        target_worker: None,
                        title: "Untargeted CLI race".into(),
                        goal: "Validate cli_run_id unconditionally".into(),
                        root: "work".into(),
                        cwd: "repo".into(),
                        acceptance_criteria: vec!["ok".into()],
                        out_of_scope: vec!["none".into()],
                        scope_paths: vec![],
                        context_refs: vec![],
                        instructions: None,
                        require_plan_review: false,
                        workspace_mode: Some(WorkspaceMode::Inplace),
                        space: None,
                        parent_task_id: None,
                        depends_on: vec![],
                        timeout_sec: Some(300),
                        max_revisions: Some(1),
                        idempotency_key: idem.into(),
                    },
                    "127.0.0.1",
                )
                .unwrap();
            assert!(
                rt.get_task_detail(&created.task_id)
                    .unwrap()
                    .effective_target_worker
                    .is_none()
            );
            created.task_id
        };
        let worker = |id: &str| WorkerIdentity {
            worker_kind: "codex".into(),
            worker_id: id.into(),
            worker_name: None,
            worker_session_id: None,
            external_ref: None,
            identity_verified: false,
            identity_source: "self_reported".into(),
        };
        let cwd = _project_dir.clone();

        // Ordering A: process exits and writes finished_at BEFORE late claim_with_run(Some(run_id)).
        let t_a = mk_task("idem-p106-a");
        let run_a = crate::core::cli_model::Execution::new(
            crate::core::cli_runner::LocalCliTool::Codex,
            Default::default(),
            &cwd,
            &[],
            &[],
        );
        let run_a_id = run_a.run_id.clone();
        rt.record_execution(&t_a, run_a.clone(), None).unwrap();
        let mut run_a_finished = run_a;
        run_a_finished.finished_at = Some(now_iso());
        run_a_finished.outcome = "exited".into();
        rt.record_execution(&t_a, run_a_finished, None).unwrap();

        let err = rt
            .claim_with_run(&t_a, worker("w-late-a"), None, Some(&run_a_id))
            .unwrap_err();
        assert!(matches!(err, TaskError::Conflict(_)), "{err:?}");
        let detail_a = rt.get_task_detail(&t_a).unwrap();
        assert_eq!(detail_a.status, AgentTaskStatus::Queued);
        assert!(detail_a.worker.is_none());
        assert!(!rt.executions(&t_a)[0].claimed);

        // Claim-only worker_kind cannot claim a managed CLI cli_run_id either.
        let t_co = mk_task("idem-p106-co");
        let run_co = crate::core::cli_model::Execution::new(
            crate::core::cli_runner::LocalCliTool::Codex,
            Default::default(),
            &cwd,
            &[],
            &[],
        );
        let run_co_id = run_co.run_id.clone();
        rt.record_execution(&t_co, run_co, None).unwrap();
        let err_co = rt
            .claim_with_run(
                &t_co,
                WorkerIdentity {
                    worker_kind: "workbuddy".into(),
                    worker_id: "w-wb".into(),
                    worker_name: None,
                    worker_session_id: None,
                    external_ref: None,
                    identity_verified: false,
                    identity_source: "self_reported".into(),
                },
                None,
                Some(&run_co_id),
            )
            .unwrap_err();
        assert!(matches!(err_co, TaskError::Conflict(_)), "{err_co:?}");
        assert_eq!(
            rt.get_task_detail(&t_co).unwrap().status,
            AgentTaskStatus::Queued
        );

        // Ordering B: Phase 1 binds claimed=true, then CLI exits during Phase 2 prep before Phase 3.
        let t_b = mk_task("idem-p106-b");
        let run_b = crate::core::cli_model::Execution::new(
            crate::core::cli_runner::LocalCliTool::Codex,
            Default::default(),
            &cwd,
            &[],
            &[],
        );
        let run_b_id = run_b.run_id.clone();
        rt.record_execution(&t_b, run_b.clone(), None).unwrap();
        let rt_hook = rt.clone();
        let t_b_hook = t_b.clone();
        let run_b_hook = run_b;
        *rt.after_claim_phase1_hook.lock().unwrap() = Some(Arc::new(move || {
            let mut finished = run_b_hook.clone();
            finished.finished_at = Some(now_iso());
            finished.outcome = "exited".into();
            rt_hook.record_execution(&t_b_hook, finished, None).unwrap();
        }));
        let claimed_b = rt
            .claim_with_run(&t_b, worker("w-prep-b"), None, Some(&run_b_id))
            .unwrap();
        *rt.after_claim_phase1_hook.lock().unwrap() = None;
        assert_eq!(claimed_b.status, AgentTaskStatus::Running);
        let execs_b = rt.executions(&t_b);
        assert_eq!(execs_b.len(), 1);
        assert!(execs_b[0].claimed);
        assert!(execs_b[0].finished_at.is_some());
        assert_eq!(execs_b[0].worker_id.as_deref(), Some("w-prep-b"));
        let detail_b = rt.get_task_detail(&t_b).unwrap();
        assert!(crate::core::cli_model::interrupted(
            detail_b.status,
            detail_b.worker.as_ref(),
            detail_b.handoff_count,
            &execs_b,
        ));
        assert_eq!(
            rt.zero_exit_delivery_state(&t_b, &run_b_id),
            ZeroExitDeliveryState::ClaimedWaiting
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn phase5_p1_01_require_human_confirmation_blocks_space_auto_accept() {
        let (base, _project_dir, rt, mut p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        p.require_task_approval = true;
        let space = rt.create_space("AutoSpace", None).unwrap();
        rt.update_space_with_policy(
            &space.space_id,
            None,
            None,
            Some(SpacePolicy {
                acceptance_mode: Some(AcceptanceMode::AutoWhenClean),
                ..Default::default()
            }),
            true,
        )
        .unwrap();
        let mut req = sample_req("p5-p101-human-lock", Some(WorkspaceMode::Inplace));
        req.space = Some(space.space_id.clone());
        req.require_plan_review = false;
        let (_, view) = rt.submit_task(&p, req, "127.0.0.1").unwrap();
        assert_eq!(view.status, AgentTaskStatus::AwaitingApproval);
        rt.decide_approval(&view.task_id, true, "desktop", None)
            .unwrap();
        rt.claim_task(&view.task_id, worker(), None).unwrap();
        let res = rt
            .submit_result(
                &view.task_id,
                "worker-1",
                ResultSubmitInput {
                    summary: "clean work".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            res.status,
            AgentTaskStatus::AwaitingReview,
            "require_task_approval must prevent space AutoWhenClean from auto-accepting"
        );
        let detail = rt.get_task_detail(&view.task_id).unwrap();
        assert!(detail.events.iter().any(|e| {
            e.kind == "auto_accept_fallback"
                && e.detail.as_deref() == Some("require_human_confirmation")
        }));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn phase5_p1_08_managed_cli_session_respects_metadata_io_barrier() {
        use std::sync::Barrier;
        let (base, project_dir, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let mut req = sample_req("p5-p108-meta-barrier", Some(WorkspaceMode::Inplace));
        req.require_plan_review = false;
        let (_, view) = rt.submit_task(&p, req, "127.0.0.1").unwrap();
        assert!(rt.begin_managed_cli_launch(&view.task_id, "codex", 1));
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let entered_h = entered.clone();
        let release_h = release.clone();
        let _ = rt.before_execution_save.set(Box::new(move || {
            entered_h.wait();
            release_h.wait();
        }));
        let run = crate::core::cli_model::Execution::new(
            crate::core::cli_runner::LocalCliTool::Codex,
            Default::default(),
            &project_dir,
            &[],
            &[],
        );
        let rt_rec = rt.clone();
        let tid_rec = view.task_id.clone();
        let rec_thread = std::thread::spawn(move || {
            rt_rec.record_execution(&tid_rec, run, None).unwrap();
        });
        entered.wait();
        let rt_clr = rt.clone();
        let tid_clr = view.task_id.clone();
        let clr_thread = std::thread::spawn(move || {
            rt_clr.clear_managed_cli_session(&tid_clr, None);
        });
        // Give clear_managed_cli_session a moment to block on metadata_busy before releasing record_execution.
        std::thread::sleep(Duration::from_millis(30));
        release.wait();
        rec_thread.join().unwrap();
        clr_thread.join().unwrap();
        let st = rt.state.lock().unwrap();
        let rec = st.tasks.get(&view.task_id).unwrap();
        assert!(
            !rec.managed_cli_session,
            "clear_managed_cli_session must not be clobbered by in-flight record_execution"
        );
        assert_eq!(rec.cli_executions.len(), 1);
        drop(st);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn phase5_p1_09_restart_auto_continue_requires_persisted_clean_exit() {
        let (base, project_dir, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let req = sample_req("p5-p109-clean-exit", Some(WorkspaceMode::Inplace));
        let (_, view) = rt.submit_task(&p, req, "127.0.0.1").unwrap();
        assert!(rt.begin_managed_cli_launch(&view.task_id, "codex", 1));
        let mut run = crate::core::cli_model::Execution::new(
            crate::core::cli_runner::LocalCliTool::Codex,
            Default::default(),
            &project_dir,
            &[],
            &[],
        );
        let run_id = run.run_id.clone();
        rt.record_execution(&view.task_id, run.clone(), None)
            .unwrap();
        rt.claim_with_run(&view.task_id, worker(), None, Some(&run_id))
            .unwrap();
        rt.submit_plan(
            &view.task_id,
            "worker-1",
            PlanSubmitInput {
                summary: "plan before crash".into(),
                files_to_touch: vec!["src/a.rs".into()],
                risks: vec![],
            },
        )
        .unwrap();
        // Approve plan while persisted execution has NO finished_at (simulates host crash before clean exit).
        rt.reply_task(
            None,
            "desktop",
            &view.task_id,
            AgentTaskReplyRequest {
                action: AgentTaskReplyAction::ApprovePlan,
                ..Default::default()
            },
        )
        .unwrap();
        let candidates_before = rt.list_managed_auto_continue_candidates();
        assert_eq!(candidates_before.len(), 1);
        assert!(
            !candidates_before[0].2,
            "without persisted clean exit, restart must NOT auto-continue"
        );

        // Once clean exit is persisted for the same generation, restart auto-continue is permitted.
        run.finished_at = Some(now_iso());
        run.outcome = "exited".into();
        rt.record_execution(&view.task_id, run, None).unwrap();
        let candidates_after = rt.list_managed_auto_continue_candidates();
        assert_eq!(candidates_after.len(), 1);
        assert!(candidates_after[0].2);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn phase5_p1_11_queued_unclaimed_timeout_advances_cursor_and_wakes_feed() {
        let (base, _project_dir, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let req = sample_req("p5-p111-unclaimed-feed", Some(WorkspaceMode::Inplace));
        let (_, view) = rt.submit_task(&p, req, "127.0.0.1").unwrap();
        let feed1 = rt
            .inspect_tasks(
                &p.token_id,
                &TaskQuery {
                    decisions_only: true,
                    ..Default::default()
                },
                true,
            )
            .unwrap();
        let saved_cursor = feed1["cursor"].as_u64().unwrap();
        // Simulate task ageing past 180s without any new event.
        {
            let mut st = rt.write_state();
            let rec = st.tasks.get_mut(&view.task_id).unwrap();
            rec.updated_at = (chrono::Utc::now() - chrono::Duration::seconds(200)).to_rfc3339();
        }
        let feed2 = rt
            .inspect_tasks(
                &p.token_id,
                &TaskQuery {
                    since_seq: saved_cursor,
                    decisions_only: true,
                    ..Default::default()
                },
                true,
            )
            .unwrap();
        assert_eq!(feed2["has_updates"], serde_json::json!(true));
        let cursor2 = feed2["cursor"].as_u64().unwrap();
        assert!(cursor2 > saved_cursor);
        assert_eq!(
            feed2["items"][0]["attention_reason"],
            serde_json::json!("queued_unclaimed_timeout")
        );
        // Subsequent poll with cursor2 must NOT re-emit duplicate timeout events.
        let feed3 = rt
            .inspect_tasks(
                &p.token_id,
                &TaskQuery {
                    since_seq: cursor2,
                    decisions_only: true,
                    ..Default::default()
                },
                true,
            )
            .unwrap();
        assert_eq!(feed3["has_updates"], serde_json::json!(false));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn phase5b_n_p1_02_unclaimed_timeout_never_bumps_queued_seq_or_retriggers_hook() {
        let (base, _project_dir, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let req = sample_req("p5b-np102-queued-seq", Some(WorkspaceMode::Inplace));
        let (_, view) = rt.submit_task(&p, req, "127.0.0.1").unwrap();

        let hooks_before = rt.queued_hook_candidates();
        assert_eq!(hooks_before.len(), 1);
        let initial_queued_seq = hooks_before[0].queued_seq;
        let auto_before = rt.list_queued_auto_dispatch_candidates();
        assert_eq!(auto_before.len(), 1);
        assert_eq!(auto_before[0].queued_seq, initial_queued_seq);
        assert_eq!(auto_before[0].last_change_seq, initial_queued_seq);

        // Age the task past the 180s unclaimed threshold and trigger queued_unclaimed_timeout.
        {
            let mut st = rt.write_state();
            let rec = st.tasks.get_mut(&view.task_id).unwrap();
            rec.updated_at = (chrono::Utc::now() - chrono::Duration::seconds(200)).to_rfc3339();
        }
        let feed = rt
            .inspect_tasks(
                &p.token_id,
                &TaskQuery {
                    decisions_only: true,
                    ..Default::default()
                },
                true,
            )
            .unwrap();
        assert_eq!(
            feed["items"][0]["attention_reason"],
            serde_json::json!("queued_unclaimed_timeout")
        );

        // queued_unclaimed_timeout must NOT advance queued_seq for hooks or auto-dispatch,
        // while candidate.last_change_seq reflects the real task version so prepare_cli_workspace succeeds.
        let hooks_after_timeout = rt.queued_hook_candidates();
        assert_eq!(hooks_after_timeout.len(), 1);
        assert_eq!(hooks_after_timeout[0].queued_seq, initial_queued_seq);
        let auto_after_timeout = rt.list_queued_auto_dispatch_candidates();
        assert_eq!(auto_after_timeout.len(), 1);
        assert_eq!(auto_after_timeout[0].queued_seq, initial_queued_seq);
        assert!(auto_after_timeout[0].last_change_seq > initial_queued_seq);
        let prepared = rt
            .prepare_cli_workspace(&view.task_id, Some(auto_after_timeout[0].last_change_seq))
            .expect("aged queued task must remain dispatchable with candidate.last_change_seq");
        assert_eq!(
            prepared.last_change_seq,
            auto_after_timeout[0].last_change_seq
        );

        // An explicit routing override DOES refresh queued_seq so hooks/auto-dispatch see it.
        let current_seq = rt.get_task_detail(&view.task_id).unwrap().last_change_seq;
        rt.override_task_worker(
            &view.task_id,
            Some(TargetWorker::Codex),
            current_seq,
            "desktop:local",
        )
        .unwrap();
        let hooks_after_override = rt.queued_hook_candidates();
        assert_eq!(hooks_after_override.len(), 1);
        assert!(hooks_after_override[0].queued_seq > initial_queued_seq);
        let auto_after_override = rt.list_queued_auto_dispatch_candidates();
        assert_eq!(auto_after_override.len(), 1);
        assert_eq!(
            auto_after_override[0].queued_seq,
            hooks_after_override[0].queued_seq
        );
        assert_eq!(
            auto_after_override[0].last_change_seq,
            hooks_after_override[0].queued_seq
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn phase5c_decide_approval_rejects_expired_during_backoff() {
        let (base, _project_dir, rt, p) = setup_test_env(AgentTaskInboxMode::StrictApproval);
        let req = sample_req("p5c-expired-approval-backoff", Some(WorkspaceMode::Inplace));
        let (_, view) = rt.submit_task(&p, req, "127.0.0.1").unwrap();
        assert_eq!(view.status, AgentTaskStatus::AwaitingApproval);
        {
            let mut st = rt.write_state();
            st.expire_retry_after = Some(Instant::now() + Duration::from_secs(30));
            let rec = st.tasks.get_mut(&view.task_id).unwrap();
            rec.approval_expires_at_ms = Some(chrono::Utc::now().timestamp_millis() - 1000);
        }
        let err = rt
            .decide_approval(&view.task_id, true, "desktop:local", None)
            .unwrap_err();
        assert!(
            err.message().contains("expired"),
            "unexpected error: {err:?}"
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn phase5c_record_managed_cli_launch_is_atomic_on_reject() {
        let (base, project_dir, rt, p) = setup_test_env(AgentTaskInboxMode::NotifyDirect);
        let req = sample_req("p5c-atomic-launch", Some(WorkspaceMode::Inplace));
        let (_, view) = rt.submit_task(&p, req, "127.0.0.1").unwrap();
        // Put task into handoff state with an explicit routing generation.
        {
            let mut st = rt.write_state();
            let rec = st.tasks.get_mut(&view.task_id).unwrap();
            rec.previous_attempt = Some(PreviousAttempt {
                worker: None,
                reason: "handoff".into(),
                progress_summary: None,
                user_note: None,
                next_step: None,
                unverified: Vec::new(),
                pointers: Vec::new(),
                head_commit: None,
                auto_drafted: false,
                released_by: "worker".into(),
                released_at: now_iso(),
                changed_files: Vec::new(),
                diff_stat: String::new(),
                worktree_preserved: false,
            });
            rec.routing_generation = 2;
            rec.last_requeued_routing_gen = Some(1);
        }
        let exec = crate::core::cli_model::Execution::new(
            crate::core::cli_runner::LocalCliTool::Codex,
            crate::core::cli_model::Selection::default(),
            &project_dir,
            &[],
            &[],
        );
        // Mismatched routing generation must reject atomically with zero mutation.
        let err = rt
            .record_managed_cli_launch(&view.task_id, exec.clone(), Some(99), "codex", 7)
            .unwrap_err();
        assert!(err.contains("auto_route_changed"));
        assert!(rt.executions(&view.task_id).is_empty());
        {
            let st = rt.state.lock().unwrap();
            let rec = st.tasks.get(&view.task_id).unwrap();
            assert_eq!(rec.last_requeued_routing_gen, Some(1));
            assert!(!rec.managed_cli_session);
            assert_eq!(rec.managed_cli_run_seq, 0);
        }
        // Matching generation persists execution, routing gen, and managed markers together.
        rt.record_managed_cli_launch(&view.task_id, exec, Some(2), "codex", 8)
            .unwrap();
        assert_eq!(rt.executions(&view.task_id).len(), 1);
        {
            let st = rt.state.lock().unwrap();
            let rec = st.tasks.get(&view.task_id).unwrap();
            assert_eq!(rec.last_requeued_routing_gen, Some(2));
            assert!(rec.managed_cli_session);
            assert_eq!(rec.managed_cli_run_seq, 8);
            assert!(rec.managed_cli_awaiting_claim);
        }
        let _ = std::fs::remove_dir_all(base);
    }
}
