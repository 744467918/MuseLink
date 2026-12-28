//! Local MCP to Muse. Never serialize the underlying token view.
use super::super::model::{self, GitEvidence, TaskSpec};
use super::*;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Serialize)]
pub struct MuseTarget {
    token_id: String,
    label: String,
    note: String,
    last_used_at: Option<String>,
    eligible: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Artifact {
    rel_path: String,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    source_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffRequest {
    worker_kind: String,
    worker_id: String,
    worker_name: Option<String>,
    target_token_id: Option<String>,
    title: String,
    summary: String,
    space: Option<String>,
    parent_task_id: Option<String>,
    #[serde(default)]
    depends_on: Vec<String>,
    #[serde(default)]
    artifacts: Vec<Artifact>,
    idempotency_key: Option<String>,
}

const MAX_BINARY_ARTIFACT_BYTES: usize = 10 * 1024 * 1024;

fn clean_artifacts(
    access: &crate::core::access_runtime::AccessRuntime,
    artifacts: Vec<Artifact>,
) -> Result<Vec<(String, Vec<u8>)>, TaskError> {
    use std::io::Read as _;
    if artifacts.len() > 8 {
        return Err(TaskError::Invalid("at most 8 artifacts".into()));
    }
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for item in artifacts {
        let path = item.rel_path.replace('\\', "/");
        if path.trim() != path
            || path
                .split('/')
                .any(|p| p.is_empty() || p.ends_with([' ', '.']))
            || path.chars().any(char::is_control)
        {
            return Err(TaskError::Invalid("invalid artifact rel_path".into()));
        }
        let bytes = match (item.content, item.source_path) {
            (Some(text), None) => {
                if text.len() > 64 * 1024 || text.contains('\0') {
                    return Err(TaskError::Invalid(
                        "invalid artifact path or text (64 KiB maximum)".into(),
                    ));
                }
                text.into_bytes()
            }
            (None, Some(src)) => {
                let resolved =
                    access
                        .resolve_local_handoff_source(&src)
                        .map_err(|err| match err {
                            crate::core::access::ERR_NOT_AUTHORIZED
                            | crate::core::access::ERR_PROTECTED
                            | crate::core::access::ERR_REPARSE => {
                                TaskError::Forbidden(err.to_owned())
                            }
                            _ => TaskError::Invalid(format!("invalid source_path: {err}")),
                        })?;
                let file = crate::core::handle::read(&resolved).map_err(|e| match e {
                    crate::core::handle::Error::Changed => {
                        TaskError::Conflict("path changed; retry".into())
                    }
                    _ => TaskError::Invalid("source_path file not readable".into()),
                })?;
                let meta = file
                    .metadata()
                    .map_err(|_| TaskError::Invalid("source_path metadata unavailable".into()))?;
                if !meta.is_file() {
                    return Err(TaskError::Invalid(
                        "source_path must be a regular file".into(),
                    ));
                }
                if meta.len() > MAX_BINARY_ARTIFACT_BYTES as u64 {
                    return Err(TaskError::Invalid(
                        "source_path exceeds 10 MiB handoff limit".into(),
                    ));
                }
                let mut buf =
                    Vec::with_capacity(meta.len().min(MAX_BINARY_ARTIFACT_BYTES as u64) as usize);
                file.take((MAX_BINARY_ARTIFACT_BYTES as u64) + 1)
                    .read_to_end(&mut buf)
                    .map_err(|_| TaskError::Invalid("failed to read source_path".into()))?;
                if buf.len() > MAX_BINARY_ARTIFACT_BYTES {
                    return Err(TaskError::Invalid(
                        "source_path exceeds 10 MiB handoff limit".into(),
                    ));
                }
                buf
            }
            _ => {
                return Err(TaskError::Invalid(
                    "each artifact must specify exactly one of content or source_path".into(),
                ));
            }
        };
        let path = model::clean_relative_paths(vec![path], 1, "artifacts")
            .map_err(TaskError::Invalid)?
            .pop()
            .ok_or_else(|| TaskError::Invalid("empty artifact path".into()))?;
        let lower = path.to_lowercase();
        if files.iter().any(|(p, _)| {
            let prev = p.to_lowercase();
            prev == lower
                || prev.starts_with(&format!("{lower}/"))
                || lower.starts_with(&format!("{prev}/"))
        }) {
            return Err(TaskError::Invalid("conflicting artifact paths".into()));
        }
        files.push((path, bytes));
    }
    Ok(files)
}

impl AgentTaskRuntime {
    pub fn list_muses(&self) -> Vec<MuseTarget> {
        self.access
            .agent_token_views(false)
            .into_iter()
            .filter(|v| v.enabled && v.effective_agent_tasks)
            .map(|v| MuseTarget {
                label: crate::core::agent_tokens::format_token_label(
                    v.muse_name.as_deref(),
                    &v.note,
                    &v.id,
                ),
                token_id: v.id,
                note: v.note,
                last_used_at: v.last_used_at,
                eligible: true,
            })
            .collect()
    }

    fn handoff_receipt(&self, t: &TaskRecord) -> Value {
        json!({"task_id":t.task_id,"short_code":t.short_code,"space_id":t.space_id,"status":t.status,
            "target_token_id":t.token_id,"target_label":t.token_label,
            "handoff_dir":self.store.handoff_dir(&t.task_id),
            "handoff_files":t.latest_result.as_ref().map(|r|&r.handoff_files),"created_at":t.created_at})
    }

    pub fn handoff_to_muse(&self, req: HandoffRequest) -> Result<Value, TaskError> {
        let mut worker = WorkerIdentity {
            worker_kind: req.worker_kind,
            worker_id: req.worker_id,
            worker_name: req.worker_name,
            worker_session_id: None,
            external_ref: None,
            identity_verified: false,
            identity_source: "self_reported".into(),
        };
        worker.validate().map_err(TaskError::Invalid)?;
        let title = sanitize_single_line(&req.title, model::MAX_TITLE_CHARS);
        let summary = sanitize_multiline(&req.summary, MAX_SUMMARY_BYTES);
        if title.is_empty()
            || req.title.chars().count() > model::MAX_TITLE_CHARS
            || summary.is_empty()
            || req.summary.len() > MAX_SUMMARY_BYTES
        {
            return Err(TaskError::Invalid(
                "title (1..120 characters) and summary (1..16 KiB) required".into(),
            ));
        }
        let files = clean_artifacts(&self.access, req.artifacts)?;
        let deps = model::clean_dependencies(req.depends_on).map_err(TaskError::Invalid)?;
        let key = req
            .idempotency_key
            .map(|key| {
                if key.trim().is_empty()
                    || key.len() > model::MAX_IDEMPOTENCY_KEY_CHARS
                    || key.chars().any(char::is_control)
                {
                    return Err(TaskError::Invalid("invalid idempotency_key".into()));
                }
                // Escape separators so worker:key pairs cannot collide.
                let escape = |s: &str| s.replace('%', "%25").replace(':', "%3A");
                Ok(format!(
                    "handoff:{}:{}",
                    escape(&worker.worker_id),
                    escape(key.trim())
                ))
            })
            .transpose()?;
        let _serial = self.handoff_writer.lock().unwrap();
        let _access = self.access.legacy_requests.read().unwrap();
        let targets = self.list_muses();
        let target = match req.target_token_id {
            Some(id) => targets.iter().find(|t| t.token_id == id),
            None if targets.len() == 1 => targets.first(),
            None => None,
        }
        .ok_or_else(|| TaskError::Invalid("specify an eligible target_token_id".into()))?;
        let id = format!("tsk_{}", short_id());
        let spec = TaskSpec {
            target_worker: None,
            title,
            goal: sanitize_multiline(&summary, model::MAX_GOAL_CHARS),
            root: String::new(),
            cwd: String::new(),
            acceptance_criteria: vec![],
            out_of_scope: vec![],
            scope_paths: vec![],
            context_refs: vec![],
            instructions: None,
            require_plan_review: false,
            workspace_mode: Some(WorkspaceMode::Inplace),
            space: Some(
                req.space
                    .map(|s| sanitize_single_line(&s, 64))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| DEFAULT_SPACE_ID.into()),
            ),
            parent_task_id: req.parent_task_id,
            depends_on: deps,
            timeout_sec: model::DEFAULT_TIMEOUT_SEC,
            max_revisions: 1,
            idempotency_key: key.clone().unwrap_or_default(),
        };
        let validate = |st: &RuntimeState| -> Result<(), TaskError> {
            if !st.enabled {
                return Err(TaskError::Disabled);
            }
            st.ensure_active_capacity_for(0, 1)?;
            st.validate_dependencies(&id, &target.token_id, &spec.depends_on)?;
            if spec.parent_task_id.as_ref().is_some_and(|p| {
                !st.tasks
                    .get(p)
                    .is_some_and(|t| t.token_id == target.token_id && st.mcp_visible(t))
            }) {
                return Err(TaskError::Invalid("unknown parent task".into()));
            }
            if spec.space.as_ref().is_some_and(|name| {
                let lower = name.to_lowercase();
                st.spaces
                    .iter()
                    .any(|s| s.archived && (s.space_id == *name || s.name.to_lowercase() == lower))
            }) {
                return Err(TaskError::Conflict("space is archived".into()));
            }
            Ok(())
        };
        {
            let st = self.current_state();
            if let Some(t) = key
                .as_ref()
                .and_then(|k| st.idempotency.get(k))
                .and_then(|e| st.tasks.get(&e.task_id))
            {
                if t.token_id != target.token_id
                    || t.direction != TaskDirection::AgentToMuse
                    || !(st.mcp_visible(t)
                        || (t.status == AgentTaskStatus::AwaitingApproval
                            && !t.archived
                            && t.worker
                                .as_ref()
                                .is_some_and(|w| w.worker_id == worker.worker_id)))
                {
                    return Err(TaskError::Conflict("idempotency key already used".into()));
                }
                return Ok(self.handoff_receipt(t));
            }
            validate(&st)?;
        }
        let handoff_files = self.store.write_artifacts(&id, &files).map_err(|e| {
            if e == "path changed; retry" {
                TaskError::Conflict(e)
            } else {
                TaskError::Internal(e)
            }
        })?;
        let target_rotation_epoch = self.access.token_rotation_epoch(&target.token_id);
        let mut st = self.current_state();
        validate(&st)?;
        let direction = TaskDirection::AgentToMuse;
        let direct = st.inbox_mode == AgentTaskInboxMode::NotifyDirect;
        let now_ms = chrono::Utc::now().timestamp_millis();
        let (status, terminal_reason) = if direct {
            st.gate(&spec.depends_on, direction, &target.token_id)
        } else {
            (AgentTaskStatus::AwaitingApproval, None)
        };
        let space_id = self.resolve_or_create_space_locked(&mut st, &spec)?;
        let now = now_iso();
        let result = TaskResult {
            task_id: id.clone(),
            status,
            revision: 1,
            worker: Some(worker.clone()),
            git_evidence: GitEvidence {
                workspace_mode: WorkspaceMode::Inplace,
                ..Default::default()
            },
            handoff_files,
            verification_runs: vec![],
            checklist: vec![],
            failed_attempts: vec![],
            unverified: vec![],
            side_effects: vec![],
            summary,
            summary_truncated: false,
            full_log_rel_path: None,
            self_reported_usage: None,
            submitted_at: now.clone(),
        };
        let actor = format!("worker:{}", worker.worker_id);
        let short_code = st.allocate_short_code();
        let mut task = TaskRecord {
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
            short_code,
            failed_attempts: vec![],
            failed_attempts_dropped: 0,
            side_effects: vec![],
            side_effects_dropped: 0,
            irreversible_side_effects_dropped: 0,
            handoff_count: 0,
            max_handoffs: DEFAULT_MAX_HANDOFFS,
            context_ref_hashes: std::collections::BTreeMap::new(),
            host_restarted_stale: false,
            task_id: id.clone(),
            space_id,
            token_id: target.token_id.clone(),
            token_label: target.label.clone(),
            token_rotation_epoch: target_rotation_epoch,
            direction,
            from: Some(TaskEndpoint::agent(Some(&worker))),
            to: Some(TaskEndpoint::Muse {
                token_id: target.token_id.clone(),
                label: target.label.clone(),
            }),
            messages: vec![],
            last_change_seq: 0,
            last_decision_seq: 0,
            muse_ack_note: None,
            muse_acked_at: None,
            muse_result: None,
            inherited_from_task_id: None,
            spec_hash: spec.compute_hash(),
            spec,
            status,
            workspace_mode: WorkspaceMode::Inplace,
            source_cwd: PathBuf::new(),
            effective_cwd: PathBuf::new(),
            managed_worktree: None,
            worker: Some(worker),
            revision: 1,
            event_seq: 0,
            dependency_override: false,
            pending_events: vec![],
            approval_expires_at_ms: (!direct)
                .then_some(now_ms + DEFAULT_APPROVAL_TTL_SECS as i64 * 1000),
            approved_by: direct.then(|| "inbox:notify_direct".into()),
            plan: None,
            clarifications: vec![],
            assistant_advices: vec![],
            inherited_out_of_scope: vec![],
            advice_eval_count: 0,
            auto_continue_count: 0,
            managed_cli_session: false,
            managed_cli_tool: None,
            managed_cli_run_seq: 0,
            managed_cli_awaiting_claim: false,
            auto_continue_pending: false,
            last_status_event_kind: None,
            last_claim_drift_notices: vec![],
            last_claim_stale_context_refs: vec![],
            revisions: vec![],
            latest_result: Some(result),
            terminal_reason,
            archived: false,
            archived_at: None,
            require_human_confirmation: false,
            active_review_seq: 0,
            queued_seq: 0,
            unclaimed_alerted_at: None,
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        self.push_event(
            &mut task,
            "handoff_created",
            &actor,
            Some(status),
            (!direct).then(|| "awaiting local or remote approval before delivery to Muse".into()),
        );
        self.record_initial_block(&mut task);
        if let Some(key) = key {
            st.idempotency.insert(
                key,
                IdempotencyEntry {
                    task_id: id.clone(),
                    created_at: now,
                },
            );
            st.pending.index = true;
        }
        let approval = (!direct).then(|| approval_view_of(&task, now_ms));
        let receipt = self.handoff_receipt(&task);
        st.tasks.insert(id, task);
        self.finish(st)?;
        drop(_access);
        drop(_serial);
        if let Some(view) = approval
            && let Some(cb) = self.on_approval_created.get()
        {
            cb(&view);
        }
        Ok(receipt)
    }
}
