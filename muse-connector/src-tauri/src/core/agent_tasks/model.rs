//! Agent 任务总线核心数据模型：多任务空间、任务节点、抗带偏契约与外部 Worker 预留结构。

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::core::cli_runner::{TargetWorker, parse_target_worker};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const QUEUED_UNCLAIMED_ALERT_SECS: i64 = 180;
pub const DEFAULT_SPACE_ID: &str = "default";
pub const MAX_TITLE_CHARS: usize = 120;
pub const MAX_GOAL_CHARS: usize = 1000;
pub const MAX_INSTRUCTIONS_BYTES: usize = 16 * 1024;
pub const MAX_CRITERIA_ITEMS: usize = 12;
pub const MAX_CRITERION_CHARS: usize = 300;
pub const MAX_OUT_OF_SCOPE_ITEMS: usize = 8;
pub const MAX_SCOPE_PATHS: usize = 32;
pub const MAX_CONTEXT_REFS: usize = 24;
pub const MAX_CONTEXT_REF_HASH_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_PATH_ITEM_CHARS: usize = 260;
pub const MAX_IDEMPOTENCY_KEY_CHARS: usize = 128;
pub const MAX_SUMMARY_BYTES: usize = 16 * 1024;
pub const MAX_EXTERNAL_REF_BYTES: usize = 2 * 1024;
pub const MAX_PLAN_FILES: usize = 64;
pub const MAX_QUESTION_OPTIONS: usize = 8;
pub const DEFAULT_TIMEOUT_SEC: u64 = 1800;
pub const MIN_TIMEOUT_SEC: u64 = 60;
pub const MAX_TIMEOUT_SEC: u64 = 7200;
pub const DEFAULT_MAX_REVISIONS: u32 = 3;
pub const MAX_ALLOWED_REVISIONS: u32 = 5;
pub const DEFAULT_MAX_HANDOFFS: u32 = 4;
pub const MAX_ALLOWED_HANDOFFS: u32 = 10;
pub const MAX_SPACE_GUARDRAILS: usize = 8;
pub const MAX_SPACE_GUARDRAIL_CHARS: usize = 120;
pub const MAX_SUBTASK_DEPTH: usize = 3;
pub const MAX_ACTIVE_SUBTASKS_PER_PARENT: usize = 4;
pub const MAX_ASSISTANT_ADVICES: usize = 8;
pub const MAX_ADVICE_SUMMARY_CHARS: usize = 2000;
pub const MAX_ADVICE_OPTIONS: usize = 4;
pub const MAX_AUTO_CONTINUES: u32 = 10;
pub const MAX_ADVICE_EVALS: u32 = 6;
pub const MAX_FAILED_ATTEMPTS: usize = 10;
pub const MAX_SIDE_EFFECTS: usize = 12;
pub const MAX_UNVERIFIED_ITEMS: usize = 8;
pub const MAX_CONTEXT_POINTERS: usize = 8;
pub const CLAIM_UPSTREAM_SUMMARY_MAX_BYTES: usize = 1536;
pub const CLAIM_UPSTREAM_TOTAL_SUMMARY_MAX_BYTES: usize = 8192;
pub const CLAIM_MESSAGES_CAP: usize = 8;
pub const CLAIM_ANSWERED_CLARIFICATIONS_CAP: usize = 3;
pub const CLAIM_PREVIOUS_RESULT_SUMMARY_MAX_BYTES: usize = 2048;
pub const MCP_SECTION_EVENTS_CAP: usize = 200;
pub const DEFAULT_APPROVAL_TTL_SECS: u64 = 600;
pub const DEFAULT_MAX_ACTIVE_TASKS: usize = 8;
pub const DEFAULT_MAX_INBOX_HANDOFFS: usize = 32;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcceptanceMode {
    User,
    #[default]
    Muse,
    AutoWhenClean,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpacePolicy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_mode: Option<crate::core::agent_tokens::AgentTaskInboxMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_mode: Option<WorkspaceMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_worker: Option<TargetWorker>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance_mode: Option<AcceptanceMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force_plan_review: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disable_auto_cli: Option<bool>,
}

impl SpacePolicy {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EffectivePolicy {
    pub inbox_mode: crate::core::agent_tokens::AgentTaskInboxMode,
    pub workspace_mode: WorkspaceMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_worker: Option<TargetWorker>,
    pub acceptance_mode: AcceptanceMode,
    pub force_plan_review: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disable_auto_cli: bool,
}

impl EffectivePolicy {
    pub fn resolve(
        global_inbox: crate::core::agent_tokens::AgentTaskInboxMode,
        global_workspace: WorkspaceMode,
        space: Option<&SpacePolicy>,
    ) -> Self {
        let policy = space.cloned().unwrap_or_default();
        Self {
            inbox_mode: policy.inbox_mode.unwrap_or(global_inbox),
            workspace_mode: policy.workspace_mode.unwrap_or(global_workspace),
            default_worker: policy.default_worker,
            acceptance_mode: policy.acceptance_mode.unwrap_or_default(),
            force_plan_review: policy.force_plan_review.unwrap_or_default(),
            disable_auto_cli: policy.disable_auto_cli.unwrap_or(false),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct BatchAcceptItem {
    pub task_id: String,
    pub expected_space_id: String,
    pub expected_change_seq: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct BatchAcceptSkipped {
    pub task_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct BatchAcceptOutcome {
    pub accepted_ids: Vec<String>,
    pub skipped: Vec<BatchAcceptSkipped>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskSpace {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<SpacePolicy>,
    pub space_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_cwd_rel: Option<String>,
    /// 机器可执行默认边界与 Loop 边界预留：空间内任务共享的默认禁止项与上限配置。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_out_of_scope: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_max_handoffs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_max_revisions: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_timeout_sec: Option<u64>,
    /// 精简对齐条款（硬上限 ≤ 8 条、单条 ≤ 120 字），注入 claim_task 并暴露给 Muse 助理对账。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guardrails: Vec<String>,
    #[serde(default)]
    pub archived: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpaceGovernanceInput {
    #[serde(default)]
    pub default_out_of_scope: Vec<String>,
    #[serde(default)]
    pub default_max_handoffs: Option<u32>,
    #[serde(default)]
    pub default_max_revisions: Option<u32>,
    #[serde(default)]
    pub default_timeout_sec: Option<u64>,
    #[serde(default)]
    pub guardrails: Vec<String>,
}

impl SpaceGovernanceInput {
    pub fn validate(self) -> Result<Self, String> {
        let default_out_of_scope = clean_space_out_of_scope(self.default_out_of_scope)?;
        let default_max_handoffs = match self.default_max_handoffs {
            Some(v) if (1..=MAX_ALLOWED_HANDOFFS).contains(&v) => Some(v),
            Some(_) => {
                return Err(format!(
                    "default_max_handoffs must be between 1 and {MAX_ALLOWED_HANDOFFS}"
                ));
            }
            None => None,
        };
        let default_max_revisions = match self.default_max_revisions {
            Some(v) if (1..=MAX_ALLOWED_REVISIONS).contains(&v) => Some(v),
            Some(_) => {
                return Err(format!(
                    "default_max_revisions must be between 1 and {MAX_ALLOWED_REVISIONS}"
                ));
            }
            None => None,
        };
        let default_timeout_sec = match self.default_timeout_sec {
            Some(v) if (MIN_TIMEOUT_SEC..=MAX_TIMEOUT_SEC).contains(&v) => Some(v),
            Some(_) => {
                return Err(format!(
                    "default_timeout_sec must be between {MIN_TIMEOUT_SEC} and {MAX_TIMEOUT_SEC}"
                ));
            }
            None => None,
        };
        let guardrails = clean_space_guardrails(self.guardrails)?;
        Ok(Self {
            default_out_of_scope,
            default_max_handoffs,
            default_max_revisions,
            default_timeout_sec,
            guardrails,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentTaskStatus {
    WaitingDependencies,
    BlockedByDependency,
    AwaitingMuseAck,
    MuseAcked,
    AwaitingApproval,
    Queued,
    Claimed,
    Planning,
    AwaitingPlanReview,
    Running,
    NeedsInput,
    AwaitingReview,
    Completed,
    Failed,
    TimedOut,
    Cancelled,
    Denied,
    Expired,
    EscalatedToUser,
}

impl AgentTaskStatus {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed
                | Self::MuseAcked
                | Self::Failed
                | Self::TimedOut
                | Self::Cancelled
                | Self::Denied
                | Self::Expired
                | Self::EscalatedToUser
        )
    }

    pub fn is_active(self) -> bool {
        !self.is_terminal()
    }

    pub fn needs_attention(self) -> bool {
        matches!(
            self,
            Self::AwaitingApproval
                | Self::AwaitingPlanReview
                | Self::NeedsInput
                | Self::AwaitingReview
                | Self::EscalatedToUser
                | Self::BlockedByDependency
                | Self::AwaitingMuseAck
        )
    }

    pub fn available_actions(self) -> Vec<&'static str> {
        match self {
            Self::AwaitingApproval => vec!["cancel"],
            Self::AwaitingPlanReview => vec!["approve_plan", "reject_plan", "comment", "cancel"],
            Self::NeedsInput => vec!["answer", "comment", "cancel"],
            Self::AwaitingReview => vec!["accept", "request_revision", "comment"],
            Self::AwaitingMuseAck => vec!["ack", "submit_result"],
            _ if self.is_active() => vec!["comment", "cancel"],
            _ => vec![],
        }
    }

    pub fn visible_to_mcp(self) -> bool {
        !matches!(self, Self::AwaitingApproval | Self::Denied | Self::Expired)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMode {
    Inplace,
    #[default]
    ManagedWorktree,
    ExternalWorktree,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_worker: Option<TargetWorker>,
    pub title: String,
    pub goal: String,
    pub root: String,
    #[serde(default)]
    pub cwd: String,
    pub acceptance_criteria: Vec<String>,
    pub out_of_scope: Vec<String>,
    #[serde(default)]
    pub scope_paths: Vec<String>,
    #[serde(default)]
    pub context_refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    #[serde(default = "default_require_plan_review")]
    pub require_plan_review: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_mode: Option<WorkspaceMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_task_id: Option<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default = "default_timeout_sec")]
    pub timeout_sec: u64,
    #[serde(default = "default_max_revisions")]
    pub max_revisions: u32,
    pub idempotency_key: String,
}

pub fn default_max_handoffs() -> u32 {
    DEFAULT_MAX_HANDOFFS
}

pub fn parse_short_code_seq(code: &str) -> Option<u64> {
    let digits = code
        .strip_prefix('#')
        .or_else(|| code.strip_prefix("T-"))
        .or_else(|| code.strip_prefix("t-"))?;
    digits.parse::<u64>().ok()
}

fn default_require_plan_review() -> bool {
    true
}

fn default_timeout_sec() -> u64 {
    DEFAULT_TIMEOUT_SEC
}

fn default_max_revisions() -> u32 {
    DEFAULT_MAX_REVISIONS
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentTaskSubmitRequest {
    #[serde(default, alias = "target_agent")]
    pub target_worker: Option<String>,
    pub title: String,
    pub goal: String,
    pub root: String,
    #[serde(default)]
    pub cwd: String,
    pub acceptance_criteria: Vec<String>,
    pub out_of_scope: Vec<String>,
    #[serde(default)]
    pub scope_paths: Vec<String>,
    #[serde(default)]
    pub context_refs: Vec<String>,
    #[serde(default)]
    pub instructions: Option<String>,
    #[serde(default = "default_require_plan_review")]
    pub require_plan_review: bool,
    #[serde(default)]
    pub workspace_mode: Option<WorkspaceMode>,
    #[serde(default)]
    pub space: Option<String>,
    #[serde(default)]
    pub parent_task_id: Option<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub timeout_sec: Option<u64>,
    #[serde(default)]
    pub max_revisions: Option<u32>,
    pub idempotency_key: String,
}

impl AgentTaskSubmitRequest {
    pub fn validate(self) -> Result<TaskSpec, String> {
        let title = sanitize_single_line(&self.title, MAX_TITLE_CHARS);
        if title.is_empty() {
            return Err("title is required".to_owned());
        }
        let goal = sanitize_multiline(&self.goal, MAX_GOAL_CHARS);
        if goal.is_empty() {
            return Err("goal is required".to_owned());
        }
        let root = self.root.trim().to_owned();
        if root.is_empty() {
            return Err("root is required".to_owned());
        }
        let cwd = self.cwd.trim().replace('\\', "/");
        if cwd.contains('\0') {
            return Err("invalid cwd".to_owned());
        }
        let acceptance_criteria = clean_list(
            self.acceptance_criteria,
            1,
            MAX_CRITERIA_ITEMS,
            MAX_CRITERION_CHARS,
            "acceptance_criteria",
        )?;
        let out_of_scope = clean_list(
            self.out_of_scope,
            1,
            MAX_OUT_OF_SCOPE_ITEMS,
            MAX_CRITERION_CHARS,
            "out_of_scope",
        )?;
        let scope_paths = clean_relative_paths(self.scope_paths, MAX_SCOPE_PATHS, "scope_paths")?;
        let context_refs =
            clean_relative_paths(self.context_refs, MAX_CONTEXT_REFS, "context_refs")?;
        let instructions = match self.instructions {
            Some(raw) => {
                if raw.contains('\0') {
                    return Err("invalid instructions".to_owned());
                }
                if raw.len() > MAX_INSTRUCTIONS_BYTES {
                    return Err("instructions exceeds 16 KiB limit".to_owned());
                }
                let trimmed = raw.trim().to_owned();
                (!trimmed.is_empty()).then_some(trimmed)
            }
            None => None,
        };
        let space = self.space.and_then(|s| {
            let clean = sanitize_single_line(&s, 64);
            (!clean.is_empty()).then_some(clean)
        });
        let parent_task_id = match self.parent_task_id {
            Some(raw) => {
                if raw.chars().any(char::is_control) {
                    return Err("parent_task_id contains invalid control characters".to_owned());
                }
                let clean = raw.trim().to_owned();
                if clean.is_empty() {
                    None
                } else if clean.len() > 64 {
                    return Err("parent_task_id exceeds maximum length (64)".to_owned());
                } else {
                    Some(clean)
                }
            }
            None => None,
        };
        let depends_on = clean_dependencies(self.depends_on)?;
        let timeout_sec = self
            .timeout_sec
            .unwrap_or(DEFAULT_TIMEOUT_SEC)
            .clamp(MIN_TIMEOUT_SEC, MAX_TIMEOUT_SEC);
        let max_revisions = self
            .max_revisions
            .unwrap_or(DEFAULT_MAX_REVISIONS)
            .clamp(1, MAX_ALLOWED_REVISIONS);
        let idempotency_key = self.idempotency_key.trim().to_owned();
        if idempotency_key.is_empty()
            || idempotency_key.len() > MAX_IDEMPOTENCY_KEY_CHARS
            || idempotency_key.chars().any(char::is_control)
        {
            return Err("idempotency_key is required (1..=128 printable chars)".to_owned());
        }

        Ok(TaskSpec {
            target_worker: self
                .target_worker
                .as_deref()
                .map(parse_target_worker)
                .transpose()?,
            title,
            goal,
            root,
            cwd,
            acceptance_criteria,
            out_of_scope,
            scope_paths,
            context_refs,
            instructions,
            require_plan_review: self.require_plan_review,
            workspace_mode: self.workspace_mode,
            space,
            parent_task_id,
            depends_on,
            timeout_sec,
            max_revisions,
            idempotency_key,
        })
    }
}

impl TaskSpec {
    /// Deterministic SHA-256 hash of the task contract bound to approvals.
    pub fn compute_hash(&self) -> String {
        let canonical = serde_json::to_vec(self).unwrap_or_default();
        let digest = Sha256::digest(&canonical);
        format!("sha256-{digest:x}")
    }
}

fn default_identity_source() -> String {
    "self_reported".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkerIdentity {
    pub worker_kind: String,
    pub worker_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_ref: Option<Value>,
    #[serde(default)]
    pub identity_verified: bool,
    #[serde(default = "default_identity_source")]
    pub identity_source: String,
}

impl WorkerIdentity {
    pub fn validate(&mut self) -> Result<(), String> {
        if self.worker_kind.chars().any(char::is_control) {
            return Err("invalid worker_kind".to_owned());
        }
        let trimmed_kind = self.worker_kind.trim();
        if trimmed_kind.is_empty() || trimmed_kind.len() > 64 {
            return Err("worker_kind is required (max 64 bytes)".to_owned());
        }
        self.worker_kind = trimmed_kind.to_owned();
        self.worker_id = sanitize_single_line(&self.worker_id, 96);
        if self.worker_id.is_empty() {
            return Err("worker_id is required".to_owned());
        }
        self.worker_name = self.worker_name.take().and_then(|v| {
            let clean = sanitize_single_line(&v, 80);
            (!clean.is_empty()).then_some(clean)
        });
        self.worker_session_id = self.worker_session_id.take().and_then(|v| {
            let clean = sanitize_single_line(&v, 128);
            (!clean.is_empty()).then_some(clean)
        });
        if let Some(ref ext) = self.external_ref {
            let encoded = serde_json::to_vec(ext).map_err(|_| "invalid external_ref")?;
            if encoded.len() > MAX_EXTERNAL_REF_BYTES {
                return Err("external_ref exceeds 2 KiB limit".to_owned());
            }
        }
        self.identity_verified = false;
        self.identity_source = default_identity_source();
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskPlan {
    pub revision: u32,
    pub summary: String,
    pub files_to_touch: Vec<String>,
    #[serde(default)]
    pub risks: Vec<String>,
    pub submitted_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClarificationQuestion {
    pub id: String,
    pub question: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_index: Option<usize>,
    pub asked_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_option_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdviceStance {
    #[default]
    Support,
    Caution,
    Concern,
}

impl AdviceStance {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Support => "support",
            Self::Caution => "caution",
            Self::Concern => "concern",
        }
    }
}

/// 助理结构化意见：只建言不否决、不改变任务状态，供主人在决策焦点区参考拍板。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AssistantAdvice {
    pub id: String,
    pub actor: String,
    #[serde(default)]
    pub stance: AdviceStance,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub referenced_guardrails: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggested_options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_status: Option<AgentTaskStatus>,
    pub created_at: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceSource {
    #[default]
    SelfReported,
    SystemVerified,
    PeerReviewed,
}

impl EvidenceSource {
    pub fn is_self_reported(&self) -> bool {
        matches!(self, Self::SelfReported)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VerificationRun {
    pub command: String,
    pub exit_code: i32,
    #[serde(default)]
    pub summary: String,
    #[serde(default, skip_serializing_if = "EvidenceSource::is_self_reported")]
    pub source: EvidenceSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChecklistStatus {
    Passed,
    Failed,
    Blocked,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChecklistItem {
    pub criterion: String,
    pub status: ChecklistStatus,
    #[serde(default)]
    pub evidence: String,
    #[serde(default, skip_serializing_if = "EvidenceSource::is_self_reported")]
    pub source: EvidenceSource,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommitInfo {
    pub hash: String,
    pub subject: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitBaseline {
    pub git_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_commit: Option<String>,
    #[serde(default)]
    pub preexisting_dirty_files: Vec<String>,
    /// 主仓库初始脏文件快照（仅托管隔离副本模式采集），用于交付时检测主目录意外写入。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_preexisting_dirty_files: Option<Vec<String>>,
    /// 主仓库初始完整 HEAD commit SHA（仅托管隔离副本模式采集），用于检测源 HEAD 变更。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_head_commit: Option<String>,
    /// 主仓库初始工作树与暂存区双向内容指纹（仅托管隔离副本模式采集），用于检测预存脏文件被原地改写或回滚。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_dirty_fingerprint: Option<String>,
    /// 若基线采集过程中短 HEAD 或脏文件检查失败，标记为 `Some(false)`，防止后续误判为“完整、无变更”。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_complete: Option<bool>,
    /// 任务基线采集时已确认为 0 commit 空 Git 仓库（unborn HEAD），用于交付时准确采集首次提交证据而不误报残缺。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub started_unborn: bool,
    pub captured_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitEvidence {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_uncommitted_changes: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub server_finalized_commit: bool,
    pub git_available: bool,
    pub workspace_mode: WorkspaceMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_commit: Option<String>,
    #[serde(default)]
    pub new_commits: Vec<CommitInfo>,
    #[serde(default)]
    pub task_changed_files: Vec<String>,
    #[serde(default)]
    pub preexisting_dirty_files: Vec<String>,
    #[serde(default)]
    pub sensitive_paths_touched: Vec<String>,
    #[serde(default)]
    pub out_of_scope_paths_touched: Vec<String>,
    #[serde(default)]
    pub diff_stat: String,
    #[serde(default)]
    pub drift_warnings: Vec<String>,
    /// 持久化与接口输出的 Git 证据采集完整性标记（`v0.7.3` 旧记录缺省为 `None`；新采集写入 `Some(true/false)`），
    /// 供交付审阅、Muse 远端复核及后续自动验收策略区分「干净无差异」与「采集不完整」。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_complete: Option<bool>,
    /// 仅内存态标记：区分「Git 仓库可用且本次所需 status/diff 子命令全部成功（包括合法空差异）」
    /// 与「能定位仓库但索引/差异命令失败」，避免采集失败时误将已封存的历史改动清空。
    #[serde(skip)]
    pub collection_complete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HandoffFileEntry {
    pub rel_path: String,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskFileDiff {
    pub path: String,
    pub status: String,
    pub additions: usize,
    pub deletions: usize,
    pub patch: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct HandoffFilePreview {
    pub rel_path: String,
    pub kind: String,
    pub size_bytes: u64,
    pub mime: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_url: Option<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskDiskUsage {
    pub record_bytes: u64,
    pub handoff_bytes: u64,
    pub worktree_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskDeleteOutcome {
    pub task_id: String,
    pub recycled_name: String,
    pub worktree_cleaned: bool,
    pub patch_saved: bool,
    pub freed_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PurgeArchivedOutcome {
    pub deleted_count: usize,
    pub skipped_unmerged: usize,
    pub freed_bytes: u64,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FailedAttempt {
    pub approach: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub outcome: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason_ruled_out: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SideEffectRecord {
    pub action: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reversible: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContextPointer {
    pub path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskResult {
    pub task_id: String,
    pub status: AgentTaskStatus,
    pub revision: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<WorkerIdentity>,
    pub git_evidence: GitEvidence,
    #[serde(default)]
    pub handoff_files: Vec<HandoffFileEntry>,
    #[serde(default)]
    pub verification_runs: Vec<VerificationRun>,
    #[serde(default)]
    pub checklist: Vec<ChecklistItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_attempts: Vec<FailedAttempt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unverified: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub side_effects: Vec<SideEffectRecord>,
    pub summary: String,
    #[serde(default)]
    pub summary_truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_log_rel_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_reported_usage: Option<Value>,
    pub submitted_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RevisionFeedback {
    pub revision: u32,
    pub feedback: String,
    #[serde(default)]
    pub failed_criteria: Vec<String>,
    pub actor: String,
    pub created_at: String,
}

fn deserialize_opt_status_lossy<'de, D>(
    deserializer: D,
) -> Result<Option<AgentTaskStatus>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    Ok(raw.and_then(|v| serde_json::from_value::<AgentTaskStatus>(v).ok()))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskEvent {
    pub seq: u64,
    pub ts: String,
    pub kind: String,
    pub actor: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_opt_status_lossy"
    )]
    pub status: Option<AgentTaskStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManagedWorktreeState {
    pub repo_root: PathBuf,
    pub worktree_dir: PathBuf,
    pub effective_cwd: PathBuf,
    pub branch: String,
    pub base_commit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_branch: Option<String>,
    #[serde(default)]
    pub merged: bool,
    #[serde(default)]
    pub cleaned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TaskEndpoint {
    Muse {
        token_id: String,
        label: String,
    },
    Agent {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worker_kind: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worker_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    User {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
}

pub type TaskEndpointKind = TaskEndpoint;

impl TaskEndpoint {
    pub(super) fn agent(worker: Option<&WorkerIdentity>) -> Self {
        Self::Agent {
            worker_kind: worker.map(|w| w.worker_kind.clone()),
            worker_id: worker.map(|w| w.worker_id.clone()),
            label: worker.and_then(|w| w.worker_name.clone()),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskDirection {
    #[default]
    MuseToAgent,
    AgentToMuse,
    AgentToAgent,
    UserToAgent,
    UserToMuse,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MessageSenderRole {
    Muse,
    Agent,
    User,
    System,
}

/// 逆向交接中 Muse 返回给本机 Agent 的处理结果。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MuseResultOutcome {
    #[default]
    Completed,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MuseResult {
    pub outcome: MuseResultOutcome,
    pub summary: String,
    pub submitted_by: String,
    pub submitted_at: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskMessageKind {
    Note,
    Steer,
    Progress,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskMessage {
    pub id: String,
    pub seq: u64,
    pub sender_role: MessageSenderRole,
    pub sender_label: String,
    pub kind: TaskMessageKind,
    pub body: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpstreamTaskContext {
    pub task_id: String,
    pub title: String,
    pub status: AgentTaskStatus,
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub summary_truncated: bool,
    pub handoff_dir: String,
    pub handoff_files: Vec<HandoffFileEntry>,
    pub worktree_branch: Option<String>,
    pub head_commit: Option<String>,
    pub diff_stat: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PreviousAttempt {
    pub worker: Option<WorkerIdentity>,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress_summary: Option<String>,
    /// 桌面端人工放行或换人时补充的独立交接备注，避免与前任 progress_summary 拼接时触碰长度上限。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_step: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unverified: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pointers: Vec<ContextPointer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_commit: Option<String>,
    #[serde(default)]
    pub auto_drafted: bool,
    pub released_by: String,
    pub released_at: String,
    #[serde(default)]
    pub changed_files: Vec<String>,
    #[serde(default)]
    pub diff_stat: String,
    #[serde(default)]
    pub worktree_preserved: bool,
}

impl TaskRecord {
    pub(super) fn auto_dispatch_eligible(&self) -> bool {
        self.previous_attempt.is_none()
            || self.auto_continue_pending
            || self
                .last_requeued_routing_gen
                .is_some_and(|last| self.routing_generation > last)
    }

    pub fn effective_target_worker(&self) -> Option<TargetWorker> {
        self.routing_override
            .or(self.spec.target_worker)
            .or(self.space_default_worker)
    }

    pub fn visible_to_muse(&self) -> bool {
        self.direction != TaskDirection::AgentToMuse
            || (self.status != AgentTaskStatus::AwaitingApproval && self.approved_by.is_some())
    }

    /// 逆向交接仍待 Muse 处理时给出下一步要调用的接口，接入说明较旧的 Muse 也能照做。
    pub fn muse_respond_hint(&self) -> Option<String> {
        if self.direction != TaskDirection::AgentToMuse {
            return None;
        }
        let id = &self.task_id;
        let result = format!(
            "POST /agent/v1/agent-tasks/{id}/muse-result with {{\"summary\":\"<what you did or found>\",\"outcome\":\"completed\"}} (use \"failed\" if you could not finish)"
        );
        match self.status {
            AgentTaskStatus::AwaitingMuseAck => Some(format!(
                "Read summary and handoff_files (GET /agent/v1/agent-tasks/{id}/handoff?path=<rel_path>). When the work is done, {result}; this also acknowledges the handoff. If there is nothing to return, POST /agent/v1/agent-tasks/{id}/ack instead."
            )),
            AgentTaskStatus::MuseAcked if self.muse_result.is_none() => {
                Some(format!("Acknowledged. When the work is done, {result}."))
            }
            _ => None,
        }
    }

    pub(super) fn visible_for(&self, token: &str) -> bool {
        self.token_id == token && self.visible_to_muse()
    }

    pub fn queued_unclaimed_stale_at(&self, now_sec: i64) -> bool {
        self.status == AgentTaskStatus::Queued
            && self.worker.is_none()
            && chrono::DateTime::parse_from_rfc3339(&self.updated_at)
                .or_else(|_| chrono::DateTime::parse_from_rfc3339(&self.created_at))
                .is_ok_and(|at| {
                    now_sec.saturating_sub(at.timestamp()) >= QUEUED_UNCLAIMED_ALERT_SECS
                })
    }

    pub fn needs_attention_at(&self, now_sec: i64) -> bool {
        self.needs_attention() || self.queued_unclaimed_stale_at(now_sec)
    }

    pub fn attention_reason_at(&self, now_sec: i64) -> Option<&'static str> {
        use AgentTaskStatus::*;
        Some(match self.status {
            AwaitingApproval => "awaiting_approval",
            AwaitingPlanReview => "awaiting_plan_review",
            NeedsInput => "needs_input",
            AwaitingReview => "awaiting_review",
            EscalatedToUser => "escalated_to_user",
            BlockedByDependency => "blocked_by_dependency",
            AwaitingMuseAck => "awaiting_muse_ack",
            _ if self.host_restarted_stale && self.status.is_active() => "host_restarted_stale",
            _ if self.needs_result_ack() => "result_ack_required",
            _ if self.queued_unclaimed_stale_at(now_sec) => "queued_unclaimed_timeout",
            _ => return None,
        })
    }

    pub fn needs_result_ack(&self) -> bool {
        self.direction == TaskDirection::MuseToAgent
            && self.status == AgentTaskStatus::Completed
            && self.result_ack_required
            && self.result_acked_at.is_none()
    }

    pub fn needs_attention(&self) -> bool {
        self.status.needs_attention()
            || (self.host_restarted_stale && self.status.is_active())
            || self.needs_result_ack()
    }

    /// 本地桌面/托盘待处理判定：不包含 `awaiting_muse_ack`（已放行送出、等待远端 Muse 签收，无需本机再次操作）。
    pub fn needs_local_attention(&self) -> bool {
        (self.status.needs_attention() && self.status != AgentTaskStatus::AwaitingMuseAck)
            || (self.host_restarted_stale && self.status.is_active())
            || crate::core::cli_model::interrupted(
                self.status,
                self.worker.as_ref(),
                self.handoff_count,
                &self.cli_executions,
            )
    }

    pub fn effective_review_seq(&self) -> u64 {
        if self.active_review_seq > 0 {
            self.active_review_seq
        } else {
            self.last_change_seq
        }
    }

    pub fn effective_queued_seq(&self) -> u64 {
        if self.queued_seq > 0 {
            self.queued_seq
        } else {
            self.last_change_seq
        }
    }

    pub(crate) fn has_persisted_clean_exit_for_current_generation(&self) -> bool {
        let Some(run) = self
            .cli_executions
            .iter()
            .rev()
            .find(|r| r.handoff == self.handoff_count)
        else {
            return false;
        };
        if let Some(tool) = self.managed_cli_tool.as_deref()
            && run.tool.id() != tool
        {
            return false;
        }
        run.claimed && run.finished_at.is_some() && run.outcome == "exited"
    }

    pub(super) fn unclaimed_alert_due_at_ms(&self) -> Option<i64> {
        if self.status != AgentTaskStatus::Queued || self.worker.is_some() {
            return None;
        }
        if self.unclaimed_alerted_at.as_deref() == Some(self.updated_at.as_str()) {
            return None;
        }
        let at = chrono::DateTime::parse_from_rfc3339(&self.updated_at)
            .or_else(|_| chrono::DateTime::parse_from_rfc3339(&self.created_at))
            .ok()?;
        at.timestamp_millis()
            .checked_add(QUEUED_UNCLAIMED_ALERT_SECS * 1000)
    }

    pub(super) fn expires_at_ms(&self) -> Option<i64> {
        match self.status {
            AgentTaskStatus::AwaitingApproval => self.approval_expires_at_ms,
            AgentTaskStatus::Claimed | AgentTaskStatus::Planning | AgentTaskStatus::Running => {
                let activity = chrono::DateTime::parse_from_rfc3339(&self.updated_at)
                    .ok()?
                    .timestamp_millis();
                activity.checked_add(
                    i64::try_from(self.spec.timeout_sec)
                        .ok()?
                        .checked_mul(1000)?,
                )
            }
            _ => None,
        }
    }

    pub fn effective_from(&self) -> TaskEndpointKind {
        self.from.clone().unwrap_or_else(|| TaskEndpoint::Muse {
            token_id: self.token_id.clone(),
            label: self.token_label.clone(),
        })
    }
    pub fn effective_to(&self) -> TaskEndpoint {
        self.to
            .clone()
            .unwrap_or_else(|| TaskEndpoint::agent(self.worker.as_ref()))
    }
}

pub(crate) fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

pub(crate) fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

pub(crate) fn is_zero_usize(v: &usize) -> bool {
    *v == 0
}

pub(crate) fn is_decision_event(kind: &str) -> bool {
    matches!(
        kind,
        "submitted"
            | "approved"
            | "denied"
            | "expired"
            | "plan_submitted"
            | "plan_approved"
            | "plan_rejected"
            | "advice_forwarded"
            | "clarification_asked"
            | "clarification_answered"
            | "result_submitted"
            | "accepted"
            | "revision_requested"
            | "escalated_to_user"
            | "handoff_limit_reached"
            | "claim_released"
            | "claim_requeued"
            | "blocked_by_dependency"
            | "dependency_unblocked"
            | "dependencies_satisfied"
            | "host_restarted_while_active"
            | "timed_out"
            | "cancelled"
            | "revoked_by_token"
            | "revoked_all"
            | "handoff_created"
            | "muse_acked"
            | "muse_result_submitted"
            | "claim_interrupted"
            | "space_restored"
            | "restored"
            | "moved"
            | "message_posted"
            | "assistant_advised"
            | "queued_unclaimed_timeout"
    )
}
pub(crate) fn deserialize_max_handoffs<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = u32::deserialize(deserializer)?;
    Ok(if raw == 0 { DEFAULT_MAX_HANDOFFS } else { raw })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_default_worker: Option<TargetWorker>,
    // Legacy completed records must not populate the unread queue.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub result_ack_required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_acked_at: Option<String>,
    // Completion provenance must survive later CLI updates, moves and policy changes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_accepted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing_override: Option<TargetWorker>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing_override_by: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub routing_generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    // Last handoff or durably claimed automatic pickup. Missing legacy values stay disarmed.
    pub last_requeued_routing_gen: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cli_executions: Vec<crate::core::cli_model::Execution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_reported_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_attempt: Option<PreviousAttempt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_code: Option<String>,
    /// 任务级累积账本：跨多次交接保留已排除死路，不被单次 previous_attempt 覆盖。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_attempts: Vec<FailedAttempt>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub failed_attempts_dropped: u32,
    /// 任务级累积账本：跨多次交接保留已执行的外部/系统副作用，防止重复触发。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub side_effects: Vec<SideEffectRecord>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub side_effects_dropped: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub irreversible_side_effects_dropped: u32,
    #[serde(default)]
    pub handoff_count: u32,
    #[serde(
        default = "default_max_handoffs",
        deserialize_with = "deserialize_max_handoffs"
    )]
    pub max_handoffs: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub context_ref_hashes: BTreeMap<String, String>,
    #[serde(default)]
    pub host_restarted_stale: bool,
    #[serde(skip)]
    pub(super) pending_events: Vec<TaskEvent>,
    #[serde(default)]
    pub(super) dependency_override: bool,
    #[serde(default)]
    pub direction: TaskDirection,
    #[serde(default)]
    pub from: Option<TaskEndpoint>,
    #[serde(default)]
    pub to: Option<TaskEndpoint>,
    #[serde(default)]
    pub messages: Vec<TaskMessage>,
    #[serde(default)]
    pub last_change_seq: u64,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub last_decision_seq: u64,
    #[serde(default)]
    pub muse_ack_note: Option<String>,
    #[serde(default)]
    pub muse_acked_at: Option<String>,
    /// 逆向交接：Muse 签收后提交的处理结果（旧记录无此字段）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muse_result: Option<MuseResult>,
    #[serde(default)]
    pub inherited_from_task_id: Option<String>,
    pub task_id: String,
    pub space_id: String,
    pub token_id: String,
    pub token_label: String,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub token_rotation_epoch: u64,
    pub spec: TaskSpec,
    pub spec_hash: String,
    pub status: AgentTaskStatus,
    pub workspace_mode: WorkspaceMode,
    pub source_cwd: PathBuf,
    pub effective_cwd: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_worktree: Option<ManagedWorktreeState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<WorkerIdentity>,
    /// 由认领前原始 `worker_kind` / `worker_name` 推断并固化的目标工具枚举，供活跃能力集合直接读取而不再反推展示串。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_worker_target: Option<TargetWorker>,
    pub revision: u32,
    pub event_seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_expires_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<TaskPlan>,
    #[serde(default)]
    pub clarifications: Vec<ClarificationQuestion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assistant_advices: Vec<AssistantAdvice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inherited_out_of_scope: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub auto_continue_count: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub advice_eval_count: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub managed_cli_session: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_cli_tool: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub managed_cli_run_seq: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub managed_cli_awaiting_claim: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_continue_pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_status_event_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub last_claim_drift_notices: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub last_claim_stale_context_refs: Vec<String>,
    #[serde(default)]
    pub revisions: Vec<RevisionFeedback>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_result: Option<TaskResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_reason: Option<String>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub require_human_confirmation: bool,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub active_review_seq: u64,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub queued_seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unclaimed_alerted_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentTaskReplyAction {
    Requeue,
    #[default]
    Comment,
    Advise,
    EvaluateAdvice,
    Answer,
    ApprovePlan,
    RejectPlan,
    Accept,
    RequestRevision,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentTaskReplyRequest {
    pub action: AgentTaskReplyAction,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub failed_criteria: Vec<String>,
    #[serde(default)]
    pub selected_option_index: Option<usize>,
    #[serde(default)]
    pub stance: Option<AdviceStance>,
    #[serde(default)]
    pub referenced_guardrails: Vec<String>,
    #[serde(default)]
    pub suggested_options: Vec<String>,
    #[serde(default)]
    pub expected_review_seq: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskApprovalHint {
    pub task_id: String,
    pub spec_hash: String,
    pub expires_in_sec: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskRemoteReviewView {
    pub task_id: String,
    pub review_seq: u64,
    pub kind: &'static str,
    pub title: String,
    pub root: String,
    pub cwd: String,
    pub token_label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker_label: Option<String>,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    pub changed_files_count: usize,
    pub has_uncommitted_changes: bool,
    pub server_finalized_commit: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskApprovalView {
    pub target_worker: Option<TargetWorker>,
    pub effective_target_worker: Option<TargetWorker>,
    pub routing_generation: u64,
    pub direction: TaskDirection,
    pub from: TaskEndpoint,
    pub to: TaskEndpoint,
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_code: Option<String>,
    pub space_id: String,
    pub title: String,
    pub goal: String,
    pub root: String,
    pub cwd: String,
    pub token_id: String,
    pub token_label: String,
    pub spec_hash: String,
    pub acceptance_count: usize,
    pub out_of_scope_count: usize,
    pub workspace_mode: WorkspaceMode,
    pub require_plan_review: bool,
    pub created_at: String,
    pub expires_in_sec: u64,
}

/// 已确认发送、等待 Muse 签收的反向交接（供远程审批台与 MuseDisplay 提示用户提醒 Muse）。
#[derive(Debug, Clone, Serialize)]
pub struct MuseHandoffNoticeView {
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_code: Option<String>,
    pub title: String,
    pub token_id: String,
    pub token_label: String,
    pub to: TaskEndpoint,
    pub created_at: String,
}

/// 最近由 Muse 交回结果的反向交接（供远程审批台与 MuseDisplay 提示用户结果已返回）。
#[derive(Debug, Clone, Serialize)]
pub struct MuseResultNoticeView {
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_code: Option<String>,
    pub title: String,
    pub token_id: String,
    pub token_label: String,
    pub outcome: MuseResultOutcome,
    pub summary: String,
    pub summary_truncated: bool,
    pub submitted_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentTaskStatusView {
    #[serde(default)]
    pub needs_attention: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention_reason: Option<String>,
    pub result_ack_required: bool,
    pub result_acked_at: Option<String>,
    pub target_worker: Option<TargetWorker>,
    pub effective_target_worker: Option<TargetWorker>,
    pub routing_generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_attempt: Option<PreviousAttempt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_code: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_attempts: Vec<FailedAttempt>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub failed_attempts_dropped: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub side_effects: Vec<SideEffectRecord>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub side_effects_dropped: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub irreversible_side_effects_dropped: u32,
    #[serde(default)]
    pub handoff_count: u32,
    #[serde(default = "default_max_handoffs")]
    pub max_handoffs: u32,
    #[serde(default)]
    pub host_restarted_stale: bool,
    pub direction: TaskDirection,
    pub from: TaskEndpoint,
    pub to: TaskEndpoint,
    pub messages: Vec<TaskMessage>,
    pub last_change_seq: u64,
    pub muse_ack_note: Option<String>,
    pub muse_acked_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub muse_result: Option<MuseResult>,
    pub inherited_from_task_id: Option<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    pub task_id: String,
    pub space_id: String,
    pub status: AgentTaskStatus,
    pub spec_hash: String,
    pub workspace_mode: WorkspaceMode,
    pub revision: u32,
    pub max_revisions: u32,
    pub event_seq: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker: Option<WorkerIdentity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_hint: Option<TaskApprovalHint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub submitted_plan: Option<TaskPlan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_question: Option<ClarificationQuestion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assistant_advices: Vec<AssistantAdvice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_revision_feedback: Option<RevisionFeedback>,
    #[serde(default)]
    pub drift_warnings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_reason: Option<String>,
    /// 仅逆向交接：仍待 Muse 处理时的下一步接口提示。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub respond_hint: Option<String>,
    /// 仅逆向交接（`agent_to_muse`）：交接正文与附带文件，供 Muse 在 ack 前后直接阅读。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary_truncated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handoff_files: Option<Vec<HandoffFileEntry>>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskDetailView {
    #[serde(default)]
    pub needs_attention: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention_reason: Option<String>,
    pub space_default_worker: Option<TargetWorker>,
    pub effective_acceptance_mode: AcceptanceMode,
    pub effective_require_plan_review: bool,
    pub result_ack_required: bool,
    pub result_acked_at: Option<String>,
    pub target_worker: Option<TargetWorker>,
    pub effective_target_worker: Option<TargetWorker>,
    pub routing_generation: u64,
    pub routing_override: Option<TargetWorker>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_attempt: Option<PreviousAttempt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_code: Option<String>,
    #[serde(default)]
    pub failed_attempts: Vec<FailedAttempt>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub failed_attempts_dropped: u32,
    #[serde(default)]
    pub side_effects: Vec<SideEffectRecord>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub side_effects_dropped: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub irreversible_side_effects_dropped: u32,
    #[serde(default)]
    pub handoff_count: u32,
    #[serde(default = "default_max_handoffs")]
    pub max_handoffs: u32,
    #[serde(default)]
    pub host_restarted_stale: bool,
    pub direction: TaskDirection,
    pub from: TaskEndpoint,
    pub to: TaskEndpoint,
    pub messages: Vec<TaskMessage>,
    pub last_change_seq: u64,
    #[serde(default)]
    pub active_review_seq: u64,
    pub muse_ack_note: Option<String>,
    pub muse_acked_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub muse_result: Option<MuseResult>,
    pub inherited_from_task_id: Option<String>,
    pub task_id: String,
    pub space_id: String,
    pub token_id: String,
    pub token_label: String,
    pub spec: TaskSpec,
    pub spec_hash: String,
    pub status: AgentTaskStatus,
    pub workspace_mode: WorkspaceMode,
    pub source_cwd: String,
    pub effective_cwd: String,
    pub handoff_dir: String,
    pub handoff_files: Vec<HandoffFileEntry>,
    pub worktree_branch: Option<String>,
    pub worktree_merged: bool,
    pub worktree_cleaned: bool,
    pub worktree_has_unmerged: bool,
    pub archived: bool,
    pub archived_at: Option<String>,
    pub disk_usage: TaskDiskUsage,
    pub worker: Option<WorkerIdentity>,
    pub revision: u32,
    pub event_seq: u64,
    pub approved_by: Option<String>,
    pub plan: Option<TaskPlan>,
    pub clarifications: Vec<ClarificationQuestion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assistant_advices: Vec<AssistantAdvice>,
    pub revisions: Vec<RevisionFeedback>,
    pub latest_result: Option<TaskResult>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub auto_continue_count: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub advice_eval_count: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_continue_pending: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub last_claim_drift_notices: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub last_claim_stale_context_refs: Vec<String>,
    pub terminal_reason: Option<String>,
    pub events: Vec<TaskEvent>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskSpaceSummary {
    pub effective_policy: EffectivePolicy,
    #[serde(flatten)]
    pub space: TaskSpace,
    pub total_tasks: usize,
    pub active_tasks: usize,
    pub archived_tasks: usize,
    pub awaiting_approval: usize,
    pub needs_attention: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConnectedMcpClient {
    pub client_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_kind: Option<String>,
    #[serde(skip)]
    pub capability_eligible: bool,
    #[serde(skip)]
    pub custom_slug: Option<String>,
    #[serde(skip)]
    pub custom_last_seen_at: Option<String>,
    #[serde(skip)]
    pub resolved_name_worker: Option<TargetWorker>,
    #[serde(skip)]
    pub resolved_kind_worker: Option<TargetWorker>,
    #[serde(skip)]
    pub trusted_worker_seen_at: std::collections::BTreeMap<TargetWorker, String>,
    pub first_seen_at: String,
    pub last_seen_at: String,
    pub request_count: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiscoveredMcpClientView {
    pub slug: String,
    pub client_name: String,
    pub version: Option<String>,
    pub last_seen_at: String,
    pub request_count: u64,
    pub exposed_to_muse: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentTasksSnapshot {
    #[serde(default)]
    pub discovered_mcp_clients: Vec<DiscoveredMcpClientView>,
    pub enabled: bool,
    pub mcp_running: bool,
    pub mcp_port: Option<u16>,
    pub mcp_endpoint: Option<String>,
    pub mcp_token_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_last_client: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_last_seen_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_last_auth_error_at: Option<String>,
    #[serde(default)]
    pub mcp_clients: Vec<ConnectedMcpClient>,
    #[serde(default)]
    pub connected_mcp_workers: Vec<TargetWorker>,
    pub default_workspace_mode: WorkspaceMode,
    pub inbox_mode: super::super::agent_tokens::AgentTaskInboxMode,
    pub spaces: Vec<TaskSpaceSummary>,
    pub pending_approvals: Vec<TaskApprovalView>,
    pub active_count: usize,
    pub in_progress_count: usize,
    pub queued_count: usize,
    pub needs_attention_count: usize,
    pub stale_count: usize,
    pub archived_spaces_count: usize,
    pub archived_tasks_count: usize,
    pub archived_bytes: u64,
    #[serde(default)]
    pub change_seq: u64,
}

pub(crate) fn sanitize_single_line(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(max_chars)
        .collect()
}

pub(crate) fn sanitize_multiline(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
        .collect::<String>()
        .trim()
        .chars()
        .take(max_chars)
        .collect()
}

pub(crate) fn truncate_utf8_bytes(raw: &str, max_bytes: usize) -> (String, bool) {
    if raw.len() <= max_bytes {
        return (raw.to_owned(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    (raw[..end].to_owned(), true)
}

fn clean_space_out_of_scope(items: Vec<String>) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for raw in items {
        let trimmed: String = raw
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>()
            .trim()
            .to_owned();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.chars().count() > MAX_CRITERION_CHARS {
            return Err(format!(
                "default_out_of_scope item exceeds {MAX_CRITERION_CHARS} characters"
            ));
        }
        let key = trimmed.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(trimmed);
            if out.len() > MAX_OUT_OF_SCOPE_ITEMS {
                return Err(format!(
                    "default_out_of_scope exceeds maximum of {MAX_OUT_OF_SCOPE_ITEMS} items"
                ));
            }
        }
    }
    Ok(out)
}

fn clean_space_guardrails(items: Vec<String>) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for raw in items {
        let trimmed: String = raw
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>()
            .trim()
            .to_owned();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.chars().count() > MAX_SPACE_GUARDRAIL_CHARS {
            return Err(format!(
                "guardrail item exceeds {MAX_SPACE_GUARDRAIL_CHARS} characters"
            ));
        }
        let key = trimmed.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(trimmed);
            if out.len() > MAX_SPACE_GUARDRAILS {
                return Err(format!(
                    "guardrails exceeds maximum of {MAX_SPACE_GUARDRAILS} items"
                ));
            }
        }
    }
    Ok(out)
}

pub(crate) fn merge_effective_out_of_scope(
    spec_items: &[String],
    space_items: &[String],
) -> Vec<String> {
    let mut out = Vec::with_capacity(spec_items.len() + space_items.len());
    let mut seen = BTreeSet::new();
    for item in spec_items.iter().chain(space_items.iter()) {
        let key = item.trim().to_ascii_lowercase();
        if !key.is_empty() && seen.insert(key) {
            out.push(item.clone());
        }
    }
    out
}

fn clean_list(
    items: Vec<String>,
    min_items: usize,
    max_items: usize,
    max_chars: usize,
    field: &str,
) -> Result<Vec<String>, String> {
    if items.len() > max_items {
        return Err(format!("{field} exceeds maximum of {max_items} items"));
    }
    let cleaned: Vec<String> = items
        .into_iter()
        .map(|item| sanitize_single_line(&item, max_chars))
        .filter(|item| !item.is_empty())
        .collect();
    if cleaned.len() < min_items {
        return Err(format!(
            "{field} requires at least {min_items} non-empty item"
        ));
    }
    Ok(cleaned)
}

pub(super) fn clean_dependencies(ids: Vec<String>) -> Result<Vec<String>, String> {
    if ids.len() > 16
        || ids
            .iter()
            .any(|id| id.trim().is_empty() || id.len() > 64 || id.chars().any(char::is_control))
    {
        return Err("invalid depends_on (maximum 16 task IDs)".into());
    }
    Ok(ids
        .into_iter()
        .map(|id| id.trim().to_owned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect())
}

pub(super) fn clean_relative_paths(
    items: Vec<String>,
    max_items: usize,
    field: &str,
) -> Result<Vec<String>, String> {
    if items.len() > max_items {
        return Err(format!("{field} exceeds maximum of {max_items} items"));
    }
    let mut out = Vec::new();
    for raw in items {
        if raw.chars().any(char::is_control) {
            return Err(format!("{field} contains invalid relative path"));
        }
        let raw_trimmed = raw.trim();
        if raw_trimmed.is_empty() {
            continue;
        }
        let normalized = raw_trimmed.replace('\\', "/");
        if normalized.starts_with('/') {
            return Err(format!("{field} contains invalid relative path"));
        }
        let trimmed = normalized.trim_end_matches('/');
        if trimmed.is_empty()
            || trimmed.len() > MAX_PATH_ITEM_CHARS
            || trimmed.contains(':')
            || trimmed
                .split('/')
                .any(|seg| seg.is_empty() || seg == ".." || seg == ".")
        {
            return Err(format!("{field} contains invalid relative path"));
        }
        out.push(trimmed.to_owned());
    }
    Ok(out)
}

pub(crate) fn clean_failed_attempts(
    items: Vec<FailedAttempt>,
    actor: &str,
    recorded_at: &str,
) -> Vec<FailedAttempt> {
    let mut out = Vec::new();
    for item in items {
        let approach = sanitize_single_line(&item.approach, 200);
        if approach.is_empty() {
            continue;
        }
        out.push(FailedAttempt {
            approach,
            outcome: sanitize_single_line(&item.outcome, 240),
            reason_ruled_out: sanitize_single_line(&item.reason_ruled_out, 240),
            recorded_by: Some(actor.to_owned()),
            recorded_at: Some(recorded_at.to_owned()),
        });
        if out.len() >= MAX_FAILED_ATTEMPTS {
            break;
        }
    }
    out
}

pub(crate) fn merge_failed_attempts(
    existing: &mut Vec<FailedAttempt>,
    incoming: Vec<FailedAttempt>,
) -> u32 {
    for item in incoming {
        let key = item.approach.to_ascii_lowercase();
        if let Some(slot) = existing
            .iter_mut()
            .find(|e| e.approach.to_ascii_lowercase() == key)
        {
            *slot = item;
        } else {
            existing.push(item);
        }
    }
    if existing.len() > MAX_FAILED_ATTEMPTS {
        let excess = existing.len() - MAX_FAILED_ATTEMPTS;
        existing.drain(..excess);
        excess.min(u32::MAX as usize) as u32
    } else {
        0
    }
}

pub(crate) fn clean_side_effects(
    items: Vec<SideEffectRecord>,
    actor: &str,
    recorded_at: &str,
) -> Vec<SideEffectRecord> {
    let mut out = Vec::new();
    for item in items {
        let action = sanitize_single_line(&item.action, 200);
        if action.is_empty() {
            continue;
        }
        out.push(SideEffectRecord {
            action,
            target: sanitize_single_line(&item.target, 200),
            reversible: item.reversible,
            recorded_by: Some(actor.to_owned()),
            recorded_at: Some(recorded_at.to_owned()),
        });
        if out.len() >= MAX_SIDE_EFFECTS {
            break;
        }
    }
    out
}

/// 合并外部副作用账本：target 保持大小写敏感避免合并不同资源；超出上限时优先保留不可逆条目，
/// 并返回 `(总淘汰数, 被淘汰的不可逆条目数)` 供调用方显式提醒核对历史。
pub(crate) fn merge_side_effects(
    existing: &mut Vec<SideEffectRecord>,
    incoming: Vec<SideEffectRecord>,
) -> (u32, u32) {
    for item in incoming {
        let action_key = item.action.to_ascii_lowercase();
        let target_key = item.target.as_str();
        if let Some(slot) = existing
            .iter_mut()
            .find(|e| e.action.to_ascii_lowercase() == action_key && e.target == target_key)
        {
            // 若曾标为不可逆，不轻易覆盖为可逆。
            let reversible = if slot.reversible == Some(false) {
                Some(false)
            } else {
                item.reversible.or(slot.reversible)
            };
            *slot = SideEffectRecord { reversible, ..item };
        } else {
            existing.push(item);
        }
    }
    let mut dropped = 0u32;
    let mut irreversible_dropped = 0u32;
    while existing.len() > MAX_SIDE_EFFECTS {
        let removed = if let Some(idx) = existing.iter().position(|e| e.reversible != Some(false)) {
            existing.remove(idx)
        } else {
            existing.remove(0)
        };
        dropped = dropped.saturating_add(1);
        if removed.reversible == Some(false) {
            irreversible_dropped = irreversible_dropped.saturating_add(1);
        }
    }
    (dropped, irreversible_dropped)
}

pub(crate) fn clean_unverified(items: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for raw in items {
        let item = sanitize_single_line(&raw, 240);
        if item.is_empty() {
            continue;
        }
        let key = item.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(item);
            if out.len() >= MAX_UNVERIFIED_ITEMS {
                break;
            }
        }
    }
    out
}

pub(crate) fn clean_context_pointers(items: Vec<ContextPointer>) -> Vec<ContextPointer> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for item in items {
        let path = sanitize_single_line(&item.path, MAX_PATH_ITEM_CHARS).replace('\\', "/");
        if path.is_empty() {
            continue;
        }
        let key = path.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(ContextPointer {
                path,
                note: sanitize_single_line(&item.note, 200),
            });
            if out.len() >= MAX_CONTEXT_POINTERS {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod compatibility_tests {
    use super::*;
    use serde_json::json;

    const SPEC: &str = r#"{
        "title":"Demo","goal":"Review sample","root":"demo","cwd":"repo",
        "acceptance_criteria":["ok"],"out_of_scope":["docs"],"scope_paths":["src"],
        "context_refs":["src/lib.rs"],"instructions":"Read sample","require_plan_review":true,
        "workspace_mode":"managed_worktree","space":"demo","parent_task_id":"demo-parent",
        "depends_on":["demo-parent"],"timeout_sec":600,"max_revisions":2,"idempotency_key":"demo-key"
    }"#;
    const HASH: &str = "sha256-330243745ae0ba99f2acfd810066205763358b3e30ce8488a9cbce55418f06fd";

    #[test]
    fn v073_approval_hash() {
        let spec: TaskSpec = serde_json::from_str(SPEC).unwrap();
        assert_eq!(spec.compute_hash(), HASH);
        assert_eq!(
            serde_json::to_value(spec).unwrap(),
            serde_json::from_str::<Value>(SPEC).unwrap()
        );
    }

    #[test]
    fn v073_task_space_and_records_round_trip() {
        let ts = "2026-01-01T00:00:00Z";
        let space = json!({"space_id":"s1","name":"demo","description":"sample",
            "default_root":"demo","default_cwd_rel":"repo","archived":false,
            "created_at":ts,"updated_at":ts});
        let parsed: TaskSpace = serde_json::from_value(space.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), space);

        for (status, archived) in [
            ("awaiting_approval", false),
            ("queued", false),
            ("claimed", false),
            ("planning", false),
            ("running", false),
            ("awaiting_review", false),
            ("completed", false),
            ("awaiting_muse_ack", false),
            ("completed", true),
        ] {
            let mut sample = json!({
                "task_id":"demo-task","space_id":"s1","token_id":"demo-token-hash",
                "token_label":"demo","spec":serde_json::from_str::<Value>(SPEC).unwrap(),
                "spec_hash":HASH,"status":status,"archived":archived,
                "workspace_mode":"managed_worktree","source_cwd":"/demo/repo",
                "effective_cwd":"/demo/repo","revision":1,"event_seq":5,
                "last_change_seq":9,"handoff_count":0,"max_handoffs":3,
                "host_restarted_stale":false,"dependency_override":false,
                "direction":if status == "awaiting_muse_ack" {"agent_to_muse"} else {"muse_to_agent"},
                "from":null,"to":null,"messages":[],"muse_ack_note":null,"muse_acked_at":null,
                "inherited_from_task_id":null,"clarifications":[],"revisions":[],
                "created_at":ts,"updated_at":ts
            });
            if archived {
                sample["archived_at"] = json!(ts);
            }
            if status == "completed" {
                sample["effective_cwd"] = json!("/demo/worktrees/demo-task");
                sample["managed_worktree"] = json!({
                    "repo_root":"/demo/repo","worktree_dir":"/demo/worktrees/demo-task",
                    "effective_cwd":"/demo/worktrees/demo-task","branch":"muselink/demo-task",
                    "base_commit":"0123456789ab","target_branch":"main","merged":false,"cleaned":false
                });
                sample["handoff_count"] = json!(1);
                sample["previous_attempt"] = json!({
                    "worker":null,"reason":"handoff","progress_summary":"sample","auto_drafted":false,
                    "released_by":"demo","released_at":ts,"changed_files":["src/lib.rs"],
                    "diff_stat":"one file","worktree_preserved":true
                });
                sample["cli_executions"] = json!([{
                    "run_id":"demo-run","tool":"codex","started_at":ts,"finished_at":ts,
                    "outcome":"exited","requested":"demo-model","source":"once",
                    "requested_effort":"high","configured":null,"reported":["demo-model"],
                    "reported_effort":"high","claimed":true,"worker_id":"demo-worker","handoff":1
                }]);
            }
            let task: TaskRecord = serde_json::from_value(sample.clone()).unwrap();
            assert_eq!(task.spec.compute_hash(), task.spec_hash);
            let saved = serde_json::to_value(task).unwrap();
            assert_eq!(saved, sample, "{status}");
            let reloaded: TaskRecord = serde_json::from_value(saved).unwrap();
            assert_eq!(serde_json::to_value(reloaded).unwrap(), sample);
        }
    }

    #[test]
    fn task_event_preserves_row_on_future_unknown_status() {
        let future_line = json!({
            "seq": 7,
            "ts": "2026-12-25T00:00:00Z",
            "kind": "cli_exit_verifying",
            "actor": "system:cli",
            "status": "verifying",
            "detail": "awaiting result verification handshake"
        });
        let parsed: TaskEvent = serde_json::from_value(future_line).unwrap();
        assert_eq!(parsed.seq, 7);
        assert_eq!(parsed.kind, "cli_exit_verifying");
        assert_eq!(parsed.status, None);
        assert_eq!(
            parsed.detail.as_deref(),
            Some("awaiting result verification handshake")
        );
    }
}
