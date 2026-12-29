import { useCallback, useEffect, useRef, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { toast } from "sonner";
import type { Language } from "@/lib/i18n";

export type ProviderKind = "tailscale" | "tailscale_serve" | "cloudflare_named";
export interface ProviderSettings { kind: ProviderKind; tunnel_id: string; hostname: string; https_port?: number }
export interface SavedCloudflareSettings { tunnel_id: string; hostname: string }
export interface BridgeConfig { port: number; read_only: boolean; roots: Record<string, string> }
export type FileAccessMode = "folders" | "full";
export type FileGrantScope = "off" | "folders" | "all_local";
export type SearchBackendMode = "auto" | "built_in" | "external_command";
export interface ExternalSearchConfig {
  executable: string;
  args: string[];
  fallback_to_built_in: boolean;
}
export interface SearchBackendSettings {
  mode: SearchBackendMode;
  external: ExternalSearchConfig;
}
export interface ExternalSearchTestResult {
  ok: boolean;
  duration_ms: number;
  raw_count: number;
  matched_count: number;
  complete: boolean;
  sample_paths: string[];
  error: string | null;
}
export interface FolderGrant { search: boolean; read: boolean; write: boolean }
export interface IndexStatus {
  state: "waiting" | "indexing" | "ready" | "directory_search" | "unavailable" | "clearing" | "cleared" | "clear_failed";
  bytes: number | null;
}
export interface FileAccessPolicy {
  mode: FileAccessMode;
  roots: Record<string, string>;
  network_roots?: Record<string, string>;
  search: FileGrantScope;
  read: FileGrantScope;
  write: FileGrantScope;
  folder_grants?: Record<string, FolderGrant> | null;
  disks?: string[] | null;
}

export interface TunnelStatus {
  health: "Up" | "Degraded" | "Down" | "Paused" | "Unknown" | "Starting" | "Stopping" | "Conflict";
  api_up: boolean; funnel_up: boolean; url: string | null; enabled: boolean;
  last_check: string; note: string; api_port: number;
  cloudflared_running?: boolean | null;
  cloudflare_diagnostic?: { message: string; time: string } | null;
  agent_probe_at?: string | null;
  public_verified: boolean | null; agent_public_verified: boolean | null;
  agent_probe_inconclusive?: boolean;
  agent_peer_verified_at?: string | null;
  tailscale_out_of_sync?: boolean;
  tailscale_health?: string[];
  effective_https_port?: number | null;
  relocated_from?: number | null;
}
export type DeviceNameUpdate = { id: string; pending: boolean };
export type ExecMode = "direct" | "powershell" | "cmd" | "sh" | "bash" | "zsh";
export type SandboxBackend =
  | "windows_restricted_token"
  | "linux_bubblewrap"
  | "linux_landlock"
  | "macos_seatbelt"
  | "unsupported";
export type RiskTier = "auto" | "session" | "always";
export type ApprovalDecision = "allow_once" | "allow_session" | "deny";
export type TimedGrantTier = "sandbox" | "full";
export type RemoteApprovalMode = "remote_preferred" | "remote_only" | "both";
export type AgentTaskInboxMode = "strict_approval" | "notify_direct";
export type WorkspaceMode = "inplace" | "managed_worktree" | "external_worktree";
export type AgentTaskStatus =
  | "waiting_dependencies"
  | "blocked_by_dependency"
  | "awaiting_muse_ack"
  | "muse_acked"
  | "awaiting_approval"
  | "queued"
  | "claimed"
  | "planning"
  | "awaiting_plan_review"
  | "running"
  | "needs_input"
  | "awaiting_review"
  | "completed"
  | "failed"
  | "timed_out"
  | "cancelled"
  | "denied"
  | "expired"
  | "escalated_to_user";
export type TaskDirection =
  | "muse_to_agent"
  | "agent_to_muse"
  | "agent_to_agent"
  | "user_to_agent"
  | "user_to_muse";
export type TaskEndpoint =
  | { kind: "muse"; token_id: string; label: string }
  | { kind: "agent"; worker_kind?: string | null; worker_id?: string | null; label?: string | null }
  | { kind: "user"; label?: string | null };
export type MessageSenderRole = "muse" | "agent" | "user" | "system";
export type TaskMessageKind = "note" | "steer" | "progress";
export interface TaskMessage {
  id: string;
  seq: number;
  sender_role: MessageSenderRole;
  sender_label: string;
  kind: TaskMessageKind;
  body: string;
  created_at: string;
}
export interface FailedAttempt {
  approach: string;
  outcome?: string;
  reason_ruled_out?: string;
  recorded_by?: string | null;
  recorded_at?: string | null;
}
export interface SideEffectRecord {
  action: string;
  target?: string;
  reversible?: boolean | null;
  recorded_by?: string | null;
  recorded_at?: string | null;
}
export interface ContextPointer {
  path: string;
  note?: string;
}
export interface PreviousAttempt {
  worker?: WorkerIdentity | null;
  reason: string;
  progress_summary?: string | null;
  user_note?: string | null;
  next_step?: string | null;
  unverified?: string[];
  pointers?: ContextPointer[];
  head_commit?: string | null;
  auto_drafted?: boolean;
  released_by: string;
  released_at: string;
  changed_files: string[];
  diff_stat: string;
  worktree_preserved: boolean;
}
export type AgentTaskRole = "assistant_only" | "dispatch_only" | "full_collab";

export interface AgentTokenScopes {
  search: boolean;
  read: boolean;
  write: boolean;
  exec: boolean;
  agent_tasks?: boolean;
}
export interface AgentTokenView {
  grant_version: string;
  id: string;
  muse_name: string | null;
  previous_muse_name: string | null;
  muse_name_updated_at: string | null;
  note: string;
  token_hint: string;
  enabled: boolean;
  scopes: AgentTokenScopes;
  agent_task_inbox_mode?: AgentTaskInboxMode;
  agent_task_role?: AgentTaskRole;
  require_task_approval?: boolean;
  roots: string[] | null;
  created_at: string;
  last_used_at: string | null;
  effective_search: boolean;
  effective_read: boolean;
  effective_write: boolean;
  effective_exec: boolean;
  effective_agent_tasks?: boolean;
  effective_roots: string[];
  has_effective_grant: boolean;
  has_pending_secret: boolean;
}
export type EvidenceSource = "self_reported" | "system_verified" | "peer_reviewed";
export interface SpaceGovernanceInput {
  default_out_of_scope: string[];
  default_max_handoffs: number | null;
  default_max_revisions: number | null;
  default_timeout_sec: number | null;
  guardrails: string[];
}
export type AdviceStance = "support" | "caution" | "concern";
export interface AssistantAdvice {
  id: string;
  actor: string;
  stance: AdviceStance;
  summary: string;
  referenced_guardrails?: string[];
  suggested_options?: string[];
  task_status?: AgentTaskStatus | null;
  created_at: string;
}
export type AcceptanceMode = "user" | "muse" | "auto_when_clean";
export interface SpacePolicy {
  inbox_mode?: AgentTaskInboxMode | null;
  workspace_mode?: WorkspaceMode | null;
  default_worker?: TargetWorker | null;
  acceptance_mode?: AcceptanceMode | null;
  force_plan_review?: boolean | null;
  disable_auto_cli?: boolean | null;
}
export interface EffectivePolicy {
  inbox_mode: AgentTaskInboxMode;
  workspace_mode: WorkspaceMode;
  default_worker?: TargetWorker | null;
  acceptance_mode: AcceptanceMode;
  force_plan_review: boolean;
  disable_auto_cli?: boolean;
}
export interface BatchAcceptSkipped {
  task_id: string;
  reason: string;
}
export interface BatchAcceptItem {
  task_id: string;
  expected_space_id: string;
  expected_change_seq: number;
}
export interface BatchAcceptOutcome {
  accepted_ids: string[];
  skipped: BatchAcceptSkipped[];
}
export interface TaskSpace {
  space_id: string;
  name: string;
  description?: string | null;
  default_root?: string | null;
  default_cwd_rel?: string | null;
  default_out_of_scope?: string[];
  default_max_handoffs?: number | null;
  default_max_revisions?: number | null;
  default_timeout_sec?: number | null;
  guardrails?: string[];
  policy?: SpacePolicy | null;
  archived: boolean;
  created_at: string;
  updated_at: string;
}
export interface TaskSpaceSummary extends TaskSpace {
  effective_policy?: EffectivePolicy;
  total_tasks: number;
  active_tasks: number;
  archived_tasks: number;
  awaiting_approval: number;
  needs_attention: number;
}
export interface HandoffFileEntry {
  rel_path: string;
  size_bytes: number;
  sha256: string;
}
export interface TaskFileDiff {
  path: string;
  status: "added" | "modified" | "deleted" | "binary" | string;
  additions: number;
  deletions: number;
  patch: string;
  truncated: boolean;
}
export interface HandoffFilePreview {
  rel_path: string;
  kind: "markdown" | "text" | "image" | "binary" | string;
  size_bytes: number;
  mime: string;
  text?: string | null;
  data_url?: string | null;
  truncated: boolean;
}
export interface TaskDiskUsage {
  record_bytes: number;
  handoff_bytes: number;
  worktree_bytes: number;
  total_bytes: number;
}
export interface TaskDeleteOutcome {
  task_id: string;
  recycled_name: string;
  worktree_cleaned: boolean;
  patch_saved: boolean;
  freed_bytes: number;
}
export interface PurgeArchivedOutcome {
  deleted_count: number;
  skipped_unmerged: number;
  freed_bytes: number;
  errors: string[];
}
export interface TaskApprovalView {
  target_worker?: TargetWorker | null;
  effective_target_worker?: TargetWorker | null;
  routing_generation?: number;
  direction?: TaskDirection;
  from?: TaskEndpoint;
  to?: TaskEndpoint;
  task_id: string;
  space_id: string;
  title: string;
  goal: string;
  root: string;
  cwd: string;
  token_id: string;
  token_label: string;
  spec_hash: string;
  acceptance_count: number;
  out_of_scope_count: number;
  workspace_mode: WorkspaceMode;
  require_plan_review: boolean;
  created_at: string;
  expires_in_sec: number;
}
export interface ConnectedMcpClient {
  client_id: string;
  name: string;
  version?: string | null;
  worker_kind?: string | null;
  first_seen_at: string;
  last_seen_at: string;
  request_count: number;
}
export interface DiscoveredMcpClientView {
  slug: string;
  client_name: string;
  version?: string | null;
  last_seen_at: string;
  request_count: number;
  exposed_to_muse: boolean;
}
export type MeshAuditSeverity = "ok" | "info" | "warning";
export interface MeshAuditPortFinding {
  port: number;
  service: string;
  exposed_non_loopback: boolean;
  bind_summary: string;
}
export interface MeshAuditCommandHint {
  title: string;
  description: string;
  command: string;
}
export type PortScanCoverage = "complete" | "partial" | "failed";
export interface MeshAuditReport {
  platform: string;
  checked_at: string;
  severity: MeshAuditSeverity;
  tailscale_installed: boolean;
  tailscale_running: boolean;
  exposure_mode: string;
  peer_count: number;
  port_scan_coverage?: PortScanCoverage;
  health_warnings: string[];
  risky_ports: MeshAuditPortFinding[];
  hints: MeshAuditCommandHint[];
}
export type EnqueueHookAction =
  | { kind: "loopback_webhook"; url: string }
  | { kind: "local_command"; program: string; args: string[] };
export interface EnqueueHookRule {
  id: string;
  label: string;
  enabled: boolean;
  space_ids: string[];
  target_workers: string[];
  cooldown_sec: number;
  action: EnqueueHookAction;
}
export interface EnqueueHooksConfig {
  enabled: boolean;
  rules: EnqueueHookRule[];
}
export interface EnqueueHookRunView {
  rule_id: string;
  queued_seq: number;
  rule_label: string;
  task_id: string;
  event: string;
  status: string;
  duration_ms: number;
  detail?: string | null;
  triggered_at: string;
}
export interface EnqueueHooksSnapshot {
  config: EnqueueHooksConfig;
  recent_runs: EnqueueHookRunView[];
}
export type LocalCliTool = "claude" | "codex" | "antigravity";
export type TargetWorker =
  | LocalCliTool
  | "cursor"
  | "workbuddy"
  | "codebuddy"
  | "dsh"
  | "omp"
  | "opencode"
  | "windsurf"
  | "cline";
export type CliPermissionMode = "workspace_auto" | "tool_default";
export type DetectedCliSource = "auto" | "editor_plugin" | "desktop_app" | "custom" | "none";
export interface DetectedCliTool {
  tool: LocalCliTool;
  label: string;
  available: boolean;
  source?: DetectedCliSource;
  source_detail?: string | null;
  executable?: string | null;
  custom_path?: string | null;
  custom_path_error?: string | null;
}
export interface CliRunView {
  task_id: string;
  tool: LocalCliTool;
  state: "starting" | "running" | "verifying" | "exited" | "failed" | "stopped" | string;
  started_at: string;
  finished_at?: string | null;
  exit_code?: number | null;
  output_tail?: string | null;
  error?: string | null;
}
export interface CliRunnerSnapshot {
  allowed_auto_tools?: LocalCliTool[];
  detected_tools: DetectedCliTool[];
  auto_run_enabled: boolean;
  auto_run_tool?: LocalCliTool | null;
  permission_mode: CliPermissionMode;
  runs: CliRunView[];
}
export interface AgentTasksSnapshot {
  enabled: boolean;
  mcp_running: boolean;
  mcp_port: number | null;
  mcp_endpoint: string | null;
  mcp_token_hint: string | null;
  mcp_last_client?: string | null;
  mcp_last_seen_at?: string | null;
  mcp_last_auth_error_at?: string | null;
  mcp_clients?: ConnectedMcpClient[];
  discovered_mcp_clients?: DiscoveredMcpClientView[];
  connected_mcp_workers?: TargetWorker[];
  default_workspace_mode: WorkspaceMode;
  inbox_mode?: AgentTaskInboxMode;
  spaces: TaskSpaceSummary[];
  pending_approvals: TaskApprovalView[];
  active_count: number;
  in_progress_count?: number;
  queued_count?: number;
  needs_attention_count?: number;
  stale_count?: number;
  archived_spaces_count?: number;
  archived_tasks_count?: number;
  archived_bytes?: number;
  change_seq?: number;
}
export interface LocalMcpConfigView {
  enabled: boolean;
  running: boolean;
  port: number | null;
  endpoint: string | null;
  token: string;
  token_hint: string;
  default_workspace_mode: WorkspaceMode;
}
export interface WorkerIdentity {
  worker_kind: string;
  worker_id: string;
  worker_name?: string | null;
  worker_session_id?: string | null;
  external_ref?: unknown;
  identity_verified?: boolean;
  identity_source?: string;
}
export interface TaskPlan {
  revision: number;
  summary: string;
  files_to_touch: string[];
  risks: string[];
  submitted_at: string;
  reviewed_at?: string | null;
  reviewed_by?: string | null;
  approved?: boolean | null;
  review_note?: string | null;
}
export interface ClarificationQuestion {
  id: string;
  question: string;
  options: string[];
  recommended_index?: number | null;
  asked_at: string;
  answer?: string | null;
  selected_option_index?: number | null;
  answered_by?: string | null;
  answered_at?: string | null;
}
export interface RevisionFeedback {
  revision: number;
  feedback: string;
  failed_criteria: string[];
  actor: string;
  created_at: string;
}
export interface GitEvidence {
  git_available: boolean;
  has_uncommitted_changes?: boolean;
  server_finalized_commit?: boolean;
  workspace_mode: WorkspaceMode;
  branch?: string | null;
  base_commit?: string | null;
  head_commit?: string | null;
  new_commits: Array<{ hash: string; subject: string }>;
  task_changed_files: string[];
  preexisting_dirty_files: string[];
  sensitive_paths_touched: string[];
  out_of_scope_paths_touched: string[];
  diff_stat: string;
  drift_warnings: string[];
  evidence_complete?: boolean | null;
}
export interface TaskResult {
  task_id: string;
  status: AgentTaskStatus;
  revision: number;
  worker?: WorkerIdentity | null;
  git_evidence: GitEvidence;
  handoff_files?: HandoffFileEntry[];
  verification_runs: Array<{
    command: string;
    exit_code: number;
    summary: string;
    source?: EvidenceSource;
  }>;
  checklist: Array<{
    criterion: string;
    status: "passed" | "failed" | "blocked";
    evidence: string;
    source?: EvidenceSource;
  }>;
  failed_attempts?: FailedAttempt[];
  unverified?: string[];
  side_effects?: SideEffectRecord[];
  summary: string;
  summary_truncated: boolean;
  full_log_rel_path?: string | null;
  submitted_at: string;
}
export interface TaskEvent {
  seq: number;
  ts: string;
  kind: string;
  actor: string;
  status?: AgentTaskStatus | null;
  detail?: string | null;
}
export interface TaskSpec {
  target_worker?: TargetWorker | null;
  title: string;
  goal: string;
  root: string;
  cwd: string;
  acceptance_criteria: string[];
  out_of_scope: string[];
  scope_paths: string[];
  context_refs: string[];
  instructions?: string | null;
  require_plan_review: boolean;
  workspace_mode?: WorkspaceMode | null;
  space?: string | null;
  parent_task_id?: string | null;
  depends_on: string[];
  timeout_sec: number;
  max_revisions: number;
  idempotency_key: string;
}
export interface MuseResult {
  outcome: "completed" | "failed";
  summary: string;
  submitted_by: string;
  submitted_at: string;
}

export interface CliConfigModel {
  name: string;
  source: string;
  alias: boolean;
  effort?: string | null;
}

export interface AgyModelEntry {
  id: string;
  label: string;
}

export interface CliExecution {
  run_id: string;
  tool: LocalCliTool;
  started_at: string;
  finished_at: string | null;
  outcome: string;
  requested: string | null;
  source: "default" | "once" | "cli";
  requested_effort?: string | null;
  effort_source?: "default" | "once" | "cli" | null;
  configured: CliConfigModel | null;
  reported: string[];
  reported_effort?: string | null;
  claimed: boolean;
  worker_id: string | null;
  handoff: number;
}

export interface CliModelChoices {
  configured: Partial<Record<LocalCliTool, CliConfigModel>>;
  recent: Partial<Record<LocalCliTool, string[]>>;
  available: Partial<Record<LocalCliTool, string[]>>;
  model_labels?: Partial<Record<LocalCliTool, Record<string, string>>>;
  effort_options?: Partial<Record<LocalCliTool, Record<string, string[]>>>;
}

export interface TaskDetailView {
  space_default_worker?: TargetWorker | null;
  effective_acceptance_mode?: AcceptanceMode;
  effective_require_plan_review?: boolean;
  result_ack_required?: boolean;
  result_acked_at?: string | null;
  target_worker?: TargetWorker | null;
  effective_target_worker?: TargetWorker | null;
  routing_override?: TargetWorker | null;
  routing_generation?: number;
  cli_executions?: CliExecution[];
  cli_interrupted?: boolean;
  mcp_reported_model?: string | null;
  previous_attempt?: PreviousAttempt | null;
  short_code?: string | null;
  failed_attempts?: FailedAttempt[];
  failed_attempts_dropped?: number;
  side_effects?: SideEffectRecord[];
  side_effects_dropped?: number;
  irreversible_side_effects_dropped?: number;
  handoff_count?: number;
  max_handoffs?: number;
  host_restarted_stale?: boolean;
  direction?: TaskDirection;
  from?: TaskEndpoint;
  to?: TaskEndpoint;
  messages?: TaskMessage[];
  last_change_seq?: number;
  active_review_seq?: number;
  muse_ack_note?: string | null;
  muse_acked_at?: string | null;
  muse_result?: MuseResult | null;
  inherited_from_task_id?: string | null;
  task_id: string;
  space_id: string;
  token_id: string;
  token_label: string;
  spec: TaskSpec;
  spec_hash: string;
  status: AgentTaskStatus;
  workspace_mode: WorkspaceMode;
  source_cwd: string;
  effective_cwd: string;
  handoff_dir: string;
  handoff_files: HandoffFileEntry[];
  worktree_branch?: string | null;
  worktree_merged: boolean;
  worktree_cleaned: boolean;
  worktree_has_unmerged: boolean;
  archived: boolean;
  archived_at?: string | null;
  disk_usage: TaskDiskUsage;
  worker?: WorkerIdentity | null;
  revision: number;
  event_seq: number;
  approved_by?: string | null;
  plan?: TaskPlan | null;
  clarifications: ClarificationQuestion[];
  assistant_advices?: AssistantAdvice[];
  revisions: RevisionFeedback[];
  latest_result?: TaskResult | null;
  advice_eval_count?: number;
  auto_continue_count?: number;
  auto_continue_pending?: boolean;
  last_claim_drift_notices?: string[];
  last_claim_stale_context_refs?: string[];
  terminal_reason?: string | null;
  needs_attention?: boolean;
  attention_reason?: string | null;
  events: TaskEvent[];
  created_at: string;
  updated_at: string;
}
export interface AuthorizedFolderNode {
  name: string;
  alias: string;
  relative: string;
  scope: string;
  path: string;
  has_children: boolean;
}
export interface IssuedAgentToken {
  token: AgentTokenView;
  secret: string;
}
export interface ApprovalView {
  id: string;
  job_id: string;
  kind: string;
  token_id: string;
  muse_name: string | null;
  previous_muse_name: string | null;
  token_note: string;
  token_hint: string;
  tier: RiskTier;
  allow_session: boolean;
  root: string;
  cwd: string;
  workspace_path: string;
  mode: ExecMode;
  command: string;
  sandboxed: boolean;
  risk_tags: string[];
  reason: string | null;
  created_at: string;
  expires_at_ms: number;
}
export type SwitchExposureChange = "expand_to_public" | "narrow_to_tailnet" | "same_public";
export interface ConnectionSwitchView {
  id: string;
  token_id: string;
  muse_name: string | null;
  previous_muse_name: string | null;
  token_note: string;
  token_hint: string;
  from_provider: "tailscale_funnel" | "tailscale_serve" | "cloudflare_named";
  from_exposure: "public" | "tailnet";
  from_https_port: number | null;
  to_provider: "tailscale_funnel" | "tailscale_serve" | "cloudflare_named";
  to_exposure: "public" | "tailnet";
  to_https_port: number | null;
  exposure_change: SwitchExposureChange;
  address_will_change: boolean;
  reason: string;
  created_at: string;
  expires_at_ms: number;
}
export interface SessionGrantView {
  token_id: string;
  token_label: string;
  workspace_path: string;
  expires_at_ms: number;
  expired?: boolean;
}
export interface RunningJobView {
  job_id: string;
  command: string;
  workspace_path: string;
  started_at_ms: number;
}
export interface TimedGrantView {
  schedule_rule_id?: string | null;
  grant_id: string;
  token_id: string;
  token_label: string;
  tier: TimedGrantTier;
  duration_sec: number;
  created_at: string;
  expires_at_ms: number;
  granted_by: string;
  running_jobs: number;
  running_preview?: string | null;
  running_job_items?: RunningJobView[];
  active_sessions: number;
}
export type ScheduleRuleStatus =
  | "enabled"
  | "paused_user"
  | "paused_idle"
  | "paused_grant_changed"
  | "completed_once";
export type SchedulePattern =
  | { kind: "once"; start_at_ms: number; duration_sec: number }
  | { kind: "recurring"; weekdays: number[]; start_minute_of_day: number; duration_sec: number };
export interface ScheduledGrantDraft {
  id: string | null;
  label: string | null;
  token_id: string;
  tier: TimedGrantTier;
  pattern: SchedulePattern;
  mute_pre_alert: boolean;
  expected_revision?: number | null;
  expected_updated_at_ms?: number | null;
}
export interface ScheduledGrantView {
  id: string;
  label: string | null;
  token_id: string;
  tier: TimedGrantTier;
  pattern: SchedulePattern;
  status: ScheduleRuleStatus;
  rule_revision?: number;
  skip_next_start_ms: number | null;
  mute_pre_alert: boolean;
  idle_windows_count: number;
  idle_since_ms: number | null;
  last_activated_at_ms: number | null;
  last_skipped_reason: string | null;
  created_at_ms: number;
  updated_at_ms: number;
}
export interface UpcomingAlert {
  rule_id: string;
  label: string | null;
  token_id: string;
  token_label: string;
  tier: TimedGrantTier;
  start_at_ms: number;
  duration_sec: number;
  starts_in_sec: number;
  muted: boolean;
}
export interface ScheduledGrantsSnapshot {
  rules: ScheduledGrantView[];
  upcoming_alerts: UpcomingAlert[];
  tampered_alert: string | null;
  storage_backend: string;
}
export interface RevokeTimedOutcome {
  revoked_grants: number;
  skipped_grants: number;
  aborted_jobs: number;
  cleared_sessions: number;
}
export interface RecentExecView {
  job_id: string;
  token_id: string;
  token_label: string;
  command: string;
  workspace_path: string;
  sandboxed: boolean;
  tier: RiskTier;
  status: string;
  exit_code: number | null;
  approval_source: string;
  actor: string | null;
  created_at?: string | null;
  expired_at?: string | null;
  updated_at: string;
}
export type RemoteDeviceIcon = "phone" | "computer";
export interface RemoteApprovalDeviceView {
  id: string;
  label: string;
  platform: string;
  note: string;
  icon?: RemoteDeviceIcon | null;
  created_at: string;
  last_seen_at: string | null;
  online: boolean;
}
export interface PendingPairingView {
  label: string;
  created_at: string;
  expires_at_ms: number;
}
export interface IssuedPairingCode {
  code: string;
  label: string;
  expires_at_ms: number;
}
export interface RemoteApprovalSnapshot {
  enabled: boolean;
  mode: RemoteApprovalMode;
  has_pin: boolean;
  pin_locked_until_ms: number | null;
  active_clients: number;
  devices: RemoteApprovalDeviceView[];
  pending_pairing: PendingPairingView | null;
}
export type TailscalePreflightState = "not_installed" | "logged_out" | "out_of_sync" | "https_disabled" | "ready" | "unknown";
export interface TailscalePreflight {
  state: TailscalePreflightState;
  backend_state: string | null;
  health_warnings?: string[];
  coordination_issue?: boolean;
  checked_at: string;
}
export interface Snapshot {
  revision: number; server_now_ms: number; received_at?: number; received_tick?: number;
  run_id: string; profile: "development" | "production"; initialized: boolean; fresh_setup: boolean; setup_error: string | null;
  file_access_warnings?: string[];
  file_access_network_aliases?: string[];
  file_token_version: string | null;
  file_access: FileAccessPolicy | null;
  ntfs_search_service: boolean | null;
  everything_bundled?: boolean;
  index_status: IndexStatus;
  access_configured: boolean;
  connection_configured: boolean;
  agent_enabled: boolean;
  agent_ready: boolean;
  agent_token_version?: string | null;
  token_store_state: "loaded" | "invalid" | "missing";
  agent_tokens: AgentTokenView[];
  exec_supported: boolean;
  exec_enabled: boolean;
  exec_available: boolean;
  sandbox_backend?: SandboxBackend;
  legacy_api_enabled: boolean;
  legacy_api_can_enable: boolean;
  pending_approvals: ApprovalView[];
  pending_connection_switch?: ConnectionSwitchView | null;
  exec_sessions: SessionGrantView[];
  timed_grants: TimedGrantView[];
  scheduled_grants?: ScheduledGrantsSnapshot;
  enqueue_hooks?: EnqueueHooksSnapshot;
  recent_execs: RecentExecView[];
  agent_tasks?: AgentTasksSnapshot;
  cli_runner?: CliRunnerSnapshot;
  remote_approval: RemoteApprovalSnapshot;
  home: string; config: BridgeConfig;
  desktop: { desired_enabled: boolean; provider: ProviderSettings; saved_cloudflare?: SavedCloudflareSettings | null; start_minimized: boolean; close_to_tray: boolean; update_notifications_enabled?: boolean; task_notifications_enabled?: boolean; permission_mode: string; language: Language; device_name: string; device_name_update?: DeviceNameUpdate | null; exec_enabled?: boolean; agent_tasks_enabled?: boolean; agent_task_workspace_mode?: WorkspaceMode; agent_task_inbox_mode?: AgentTaskInboxMode; agent_task_auto_run_enabled?: boolean; agent_task_allowed_auto_tools?: LocalCliTool[] | null; agent_task_auto_run_tool?: LocalCliTool | null; agent_task_cli_permission_mode?: CliPermissionMode; agent_task_cli_models?: Partial<Record<LocalCliTool, string>>; agent_task_cli_efforts?: Partial<Record<LocalCliTool, string>>; agent_task_cli_paths?: Partial<Record<LocalCliTool, string>>; remote_approval_enabled?: boolean; remote_approval_mode?: RemoteApprovalMode; legacy_api_enabled?: boolean; search_backend?: SearchBackendSettings; health_poll_interval_sec?: number | null; exposed_custom_mcp_workers?: string[]; enqueue_hooks?: EnqueueHooksConfig };
  suggested_device_name: string | null;
  status: TunnelStatus;
  stats: ActivityStats & { file_activity: ActivityStats };
  dependencies: { tailscale: boolean; cloudflared: boolean; simulated: boolean };
  capabilities: { enabled: boolean; tools: string[] }; version: string;
  autostart: boolean | null; update_configured: boolean;
  platform?: "windows" | "macos" | "linux" | string;
  in_app_update_supported?: boolean;
  auto_update_check_enabled?: boolean;
  install_kind?: string;
  log_bytes: number;
  log_errors: string[];
}
export interface LegacyState {
  tasks: Array<{ name: string; exists: boolean; enabled: boolean; running: boolean }>;
  port_occupied: boolean; needs_takeover: boolean; can_restore: boolean; migration_phase: string | null;
}
export interface ActivityStats { total: number; authed: number; auth_failures: number; completed: number; errors: number; read_bytes: number; written_bytes: number; last_request: string | null; trend: Array<{ minute: number; requests: number; errors: number }> }
export interface LogRecord { seq: number; kind: "audit" | "runtime"; text: string; persisted: boolean }
export interface LogBatch { entries: LogRecord[]; last_seq: number; gap: boolean; truncated: boolean; error: string | null }

export function useBridge() {
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [legacy, setLegacy] = useState<LegacyState | null>(null);
  const [tailscalePreflight, setTailscalePreflight] = useState<TailscalePreflight | null>(null);
  const [preflightChecking, setPreflightChecking] = useState(false);
  const [nativeVisible, setNativeVisible] = useState(false);
  const [documentVisible, setDocumentVisible] = useState(() => !document.hidden);
  const windowVisible = nativeVisible && documentVisible;
  const legacyRequest = useRef(0);
  const preflightRequest = useRef(0);
  const request = useRef(0);
  const current = useRef<Snapshot | null>(null);
  const retired = useRef(new Set<string>());
  const extrasRevision = useRef(-1);
  const accept = useCallback((next: Snapshot, pull: boolean, requestedRun?: string) => {
    const previous = current.current;
    if (retired.current.has(next.run_id)) return;
    const changed = previous && previous.run_id !== next.run_id;
    if (changed) {
      if (pull && requestedRun !== previous.run_id) return;
      retired.current.add(previous.run_id);
      extrasRevision.current = -1;
    }
    const base = changed ? null : previous;
    const newer = !base || next.revision >= base.revision;
    const extras = pull && next.revision >= extrasRevision.current;
    if (!newer && !extras) return;
    let merged = newer ? { ...base, ...next, received_at: Date.now(), received_tick: performance.now() } : base!;
    if (extras) {
      extrasRevision.current = next.revision;
      const {
        autostart,
        platform,
        update_configured,
        in_app_update_supported,
        auto_update_check_enabled,
        install_kind,
      } = next;
      merged = {
        ...merged,
        autostart,
        platform,
        update_configured,
        in_app_update_supported,
        auto_update_check_enabled,
        install_kind,
      };
    }
    current.current = merged;
    setSnapshot(merged);
  }, []);
  const operationId = useRef(0);
  const operations = useRef(new Map<number, string>());
  const legacyChecked = useRef(false);
  const refresh = useCallback(async (refreshDependencies = false) => {
    if (!isTauri()) { setError("请从 MuseLink 桌面程序打开。浏览器页面不会连接或操作本机服务。"); return; }
    const id = ++request.current;
    const requestedRun = current.current?.run_id;
    try {
      const result = await invoke<Snapshot>("get_snapshot", { refreshDependencies });
      accept(result, true, requestedRun);
      if (id === request.current) {
        setError((prev) => (prev?.startsWith("读取连接器状态失败：") ? null : prev));
      }
    } catch (e) { if (id === request.current) setError(`读取连接器状态失败：${String(e)}`); }
  }, [accept]);
  const refreshNow = useCallback(() => refresh(true), [refresh]);
  const checkTailscalePreflight = useCallback(async (force = false): Promise<TailscalePreflight | null> => {
    if (!isTauri()) return null;
    const id = ++preflightRequest.current;
    setPreflightChecking(true);
    try {
      const result = await invoke<TailscalePreflight | null>("check_tailscale_preflight", { force });
      if (id === preflightRequest.current) setTailscalePreflight(result);
      return result;
    } catch {
      return null;
    } finally {
      if (id === preflightRequest.current) setPreflightChecking(false);
    }
  }, []);
  const checkLegacy = useCallback(async () => {
    if (!isTauri()) return;
    const id = ++legacyRequest.current;
    try { const value = await invoke<LegacyState>("check_legacy"); if (id === legacyRequest.current) setLegacy(value); }
    catch { return; }
  }, []);
  useEffect(() => {
    if (!windowVisible || legacyChecked.current) return;
    legacyChecked.current = true;
    void checkLegacy();
  }, [checkLegacy, windowVisible]);

  useEffect(() => {
    if (!isTauri()) { void refresh(); return; }
    let disposed = false;
    let visibilityVersion = 0;
    const onDocumentVisibility = () => setDocumentVisible(!document.hidden);
    document.addEventListener("visibilitychange", onDocumentVisibility);
    onDocumentVisibility();
    const subscription = listen<boolean>("desktop-visibility", ({ payload }) => {
      visibilityVersion++;
      if (!disposed) setNativeVisible(payload);
    }).catch(() => undefined);
    void subscription.then(async () => {
      const version = visibilityVersion;
      const visible = await getCurrentWindow().isVisible().catch(() => !document.hidden);
      if (!disposed && version === visibilityVersion) setNativeVisible(visible);
    });
    return () => {
      disposed = true;
      document.removeEventListener("visibilitychange", onDocumentVisibility);
      void subscription.then(stop => stop?.());
    };
  }, [refresh]);
  useEffect(() => {
    let disposed = false;
    const subscriptions = isTauri() ? Promise.allSettled([
      listen<Snapshot>("bridge-snapshot", ({ payload }) => { if (!disposed) accept(payload, false); }),
    ]).then(results => {
      const stops = results.flatMap(result => result.status === "fulfilled" ? [result.value] : []);
      if (!disposed && results.some(result => result.status === "rejected")) setError("状态事件订阅失败，已使用定时刷新；请重启连接器恢复实时状态。");
      return stops;
    }) : Promise.resolve([]);
    return () => { disposed = true; void subscriptions.then(stops => stops.forEach(stop => stop())); };
  }, [accept]);
  const fastPoll = snapshot?.index_status?.state === "indexing"
    || Boolean(snapshot?.file_access && snapshot.file_access.search !== "off" && snapshot.index_status?.state === "waiting")
    || Boolean(snapshot?.pending_approvals?.length)
    || Boolean(snapshot?.scheduled_grants?.upcoming_alerts?.length)
    || Boolean(snapshot?.remote_approval?.pending_pairing);
  const toolMissing = Boolean(
    snapshot
    && snapshot.profile === "production"
    && (snapshot.desktop.provider.kind === "cloudflare_named"
      ? !snapshot.dependencies.cloudflared
      : !snapshot.dependencies.tailscale),
  );
  const preflightNeedsRecheck = Boolean(
    snapshot
    && snapshot.profile === "production"
    && snapshot.dependencies.tailscale
    && tailscalePreflight
    && tailscalePreflight.state !== "ready",
  );
  useEffect(() => {
    if (!windowVisible) return;
    void refresh(toolMissing);
    if (preflightNeedsRecheck) void checkTailscalePreflight(true);
    const timer = setInterval(() => void refresh(toolMissing), fastPoll ? 1500 : 15000);
    return () => clearInterval(timer);
  }, [refresh, windowVisible, fastPoll, toolMissing, preflightNeedsRecheck, checkTailscalePreflight]);
  const run = useCallback(async <T,>(label: string, command: string, args?: Record<string, unknown>, success?: string, reportError = true): Promise<{ ok: true; data: T } | { ok: false; error: string }> => {
    const id = ++operationId.current;
    operations.current.set(id, label); setBusy(label); setError(null);
    try {
      const data = await invoke<T>(command, args);
      if (success) toast.success(success);
      await refresh();
      if (command === "takeover_legacy" || command === "restore_legacy") await checkLegacy();
      return { ok: true, data };
    } catch (e) { const message = String(e); if (reportError) setError(message); return { ok: false, error: message }; }
    finally { operations.current.delete(id); setBusy([...operations.current.values()][operations.current.size - 1] ?? null); }
  }, [refresh, checkLegacy]);
  return {
    snapshot,
    error,
    setError,
    busy,
    run,
    refresh: refreshNow,
    legacy,
    windowVisible,
    tailscalePreflight,
    preflightChecking,
    checkTailscalePreflight,
  };
}
export type BridgeModel = ReturnType<typeof useBridge>;
export const providerLabels = {
  tailscale: "Tailscale Funnel",
  tailscale_serve: "Tailscale Serve（仅 Tailnet 内网）",
  cloudflare_named: "Cloudflare 命名隧道（自有域名）",
} as const satisfies Record<ProviderKind, string>;
export const formatTime = (value: string, language: Language) => new Date(value).toLocaleString(language, { hour12: false });
export function formatBytes(value: number) { if (value < 1024) return `${value} B`; if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KiB`; return `${(value / 1024 / 1024).toFixed(2)} MiB`; }
