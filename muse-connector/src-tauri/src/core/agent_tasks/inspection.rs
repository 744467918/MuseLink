//! Build summaries in memory after resolving the caller’s directory visibility outside the state lock.
use super::*;
use serde::Serialize;
use serde_json::json;

/// 列表接口每项最多附带的逆向交接正文字节数（完整正文见 `GET /agent-tasks/{task_id}`）。
const MAX_LIST_SUMMARY_BYTES: usize = 4 * 1024;

#[derive(Default)]
pub struct TaskQuery {
    pub space_id: Option<String>,
    pub status: Option<AgentTaskStatus>,
    pub direction: Option<TaskDirection>,
    pub needs_attention: bool,
    pub decisions_only: bool,
    pub include_archived: bool,
    pub limit: Option<usize>,
    pub since_seq: u64,
    pub wait_ms: u64,
}

#[derive(Serialize)]
struct AgentTaskListItem<'a> {
    target_worker: Option<TargetWorker>,
    effective_target_worker: Option<TargetWorker>,
    routing_generation: u64,
    task_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    short_code: Option<&'a str>,
    space_id: &'a str,
    title: &'a str,
    direction: TaskDirection,
    from: TaskEndpoint,
    to: TaskEndpoint,
    status: AgentTaskStatus,
    revision: u32,
    max_revisions: u32,
    event_seq: u64,
    last_change_seq: u64,
    needs_attention: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attention_reason: Option<String>,
    result_ack_required: bool,
    result_acked_at: Option<&'a str>,
    host_restarted_stale: bool,
    available_actions: Vec<&'static str>,
    pending_question: Option<&'a ClarificationQuestion>,
    latest_message: Option<&'a TaskMessage>,
    handoff_files_count: usize,
    /// 仅逆向交接：仍待 Muse 处理时的下一步接口提示。
    #[serde(skip_serializing_if = "Option::is_none")]
    respond_hint: Option<String>,
    /// 仅逆向交接（`agent_to_muse`）：交接正文与附带文件路径。
    #[serde(skip_serializing_if = "Option::is_none")]
    summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    summary_truncated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    handoff_files: Option<Vec<&'a str>>,
    depends_on: Vec<&'a str>,
    updated_at: &'a str,
    created_at: &'a str,
}

impl TaskRecord {
    fn list_item(
        &self,
        st: &RuntimeState,
        viewer: &TaskVisibility<'_>,
        now_sec: i64,
    ) -> AgentTaskListItem<'_> {
        let mut available_actions = self.status.available_actions();
        if self.status == AgentTaskStatus::AwaitingReview
            && effective_policy_for_space(st, &self.space_id).acceptance_mode
                == AcceptanceMode::User
        {
            available_actions.retain(|action| *action != "accept");
        }
        if self.needs_result_ack() {
            available_actions.push("result_ack");
        }
        if (self.host_restarted_stale && self.status.is_active())
            || (self.direction != TaskDirection::AgentToMuse
                && matches!(
                    self.status,
                    AgentTaskStatus::TimedOut
                        | AgentTaskStatus::Failed
                        | AgentTaskStatus::EscalatedToUser
                )
                && !self.managed_worktree.as_ref().is_some_and(|w| w.merged))
        {
            available_actions.push("requeue");
        }
        if self.direction == TaskDirection::AgentToMuse
            && self.status == AgentTaskStatus::MuseAcked
            && self.muse_result.is_none()
        {
            available_actions.push("submit_result");
        }
        if viewer.assistant {
            available_actions.clear();
            if self.direction == TaskDirection::MuseToAgent && !st.is_effectively_archived(self) {
                if self.status.is_active() && self.status != AgentTaskStatus::AwaitingApproval {
                    available_actions.extend(["advise", "comment"]);
                } else if self.status == AgentTaskStatus::EscalatedToUser {
                    available_actions.push("advise");
                }
            }
        }
        let handoff = self
            .latest_result
            .as_ref()
            .filter(|_| self.direction == TaskDirection::AgentToMuse);
        let summary = handoff.map(|r| (truncate_utf8_bytes(&r.summary, MAX_LIST_SUMMARY_BYTES), r));
        AgentTaskListItem {
            target_worker: self.spec.target_worker,
            effective_target_worker: self.effective_target_worker(),
            routing_generation: self.routing_generation,
            host_restarted_stale: self.host_restarted_stale,
            task_id: &self.task_id,
            short_code: self.short_code.as_deref(),
            space_id: &self.space_id,
            title: &self.spec.title,
            direction: self.direction,
            from: self.effective_from(),
            to: self.effective_to(),
            status: self.status,
            revision: self.revision,
            max_revisions: self.spec.max_revisions,
            event_seq: self.event_seq,
            last_change_seq: self.last_change_seq,
            needs_attention: self.needs_attention_at(now_sec),
            attention_reason: self.attention_reason_at(now_sec).map(str::to_owned),
            result_ack_required: self.result_ack_required,
            result_acked_at: self.result_acked_at.as_deref(),
            available_actions,
            pending_question: (self.status == AgentTaskStatus::NeedsInput)
                .then(|| {
                    self.clarifications
                        .iter()
                        .rev()
                        .find(|q| q.answer.is_none())
                })
                .flatten(),
            latest_message: self.messages.last(),
            handoff_files_count: self
                .latest_result
                .as_ref()
                .map_or(0, |r| r.handoff_files.len()),
            summary_truncated: summary
                .as_ref()
                .map(|((_, cut), r)| *cut || r.summary_truncated),
            summary: summary.map(|((text, _), _)| text),
            respond_hint: self.muse_respond_hint(),
            handoff_files: handoff.map(|r| {
                r.handoff_files
                    .iter()
                    .map(|f| f.rel_path.as_str())
                    .collect()
            }),
            // A downstream handoff can be approved before its parent.
            depends_on: self
                .spec
                .depends_on
                .iter()
                .filter(|id| st.tasks.get(*id).is_some_and(|t| viewer.allows(t)))
                .map(String::as_str)
                .collect(),
            updated_at: &self.updated_at,
            created_at: &self.created_at,
        }
    }

    fn feed_item(&self, st: &RuntimeState, viewer: &TaskVisibility<'_>, now_sec: i64) -> Value {
        let mut item = json!(self.list_item(st, viewer, now_sec));
        // Feed 已在 `result_summary` 中给出完整正文，不重复附带列表用的截断副本。
        if let Some(obj) = item.as_object_mut() {
            obj.remove("summary");
            obj.remove("summary_truncated");
        }
        if let Some(previous) = &self.previous_attempt {
            item["previous_attempt"] = json!(previous);
            if viewer.assistant {
                item["previous_attempt"]["worker"] = Value::Null;
            }
        }
        if let Some(advice) = self.assistant_advices.last() {
            item["latest_advice"] = json!(advice);
        }
        let result = self.latest_result.as_ref();
        item["plan_summary"] = json!(
            self.plan
                .as_ref()
                .filter(|_| self.status == AgentTaskStatus::AwaitingPlanReview)
                .map(|p| &p.summary)
        );
        item["pending_result_ack"] = json!(self.needs_result_ack());
        item["result_summary"] = json!(
            result
                .filter(|_| self.status == AgentTaskStatus::AwaitingReview
                    || self.needs_result_ack()
                    || self.direction == TaskDirection::AgentToMuse)
                .map(|r| &r.summary)
        );
        item["handoff_files"] = json!(
            result
                .into_iter()
                .flat_map(|r| r.handoff_files.iter().map(|f| &f.rel_path))
                .collect::<Vec<_>>()
        );
        item["drift_warnings"] = json!(
            result
                .map(|r| r.git_evidence.drift_warnings.as_slice())
                .unwrap_or_default()
        );
        item
    }
}

impl AgentTaskRuntime {
    pub fn pending_results(
        &self,
        token: &str,
        space_id: Option<&str>,
        limit: Option<usize>,
    ) -> Value {
        let limit = limit.unwrap_or(50).clamp(1, 100);
        let st = self.current_state();
        let mut pending: Vec<_> = st
            .tasks
            .values()
            .filter(|t| {
                t.visible_for(token)
                    && t.needs_result_ack()
                    && space_id.is_none_or(|id| id == t.space_id)
                    && !st.is_effectively_archived(t)
                    && !st.deleting.contains(&t.task_id)
            })
            .collect();
        pending.sort_unstable_by_key(|t| (&t.updated_at, &t.task_id));
        let total = pending.len();
        // Only project result fields intended for Muse. Do not serialize the
        // record, worker identity, execution history or local workspace paths.
        let items: Vec<_> = pending
            .into_iter()
            .take(limit)
            .map(|t| {
                let result = t.latest_result.as_ref();
                json!({
                    "task_id": t.task_id, "short_code": t.short_code, "space_id": t.space_id,
                    "title": t.spec.title, "status": t.status, "auto_accepted": t.auto_accepted,
                    "summary": result.map(|r| &r.summary),
                    "summary_truncated": result.is_some_and(|r| r.summary_truncated),
                    "git_evidence": result.map(|r| &r.git_evidence),
                    "handoff_files": result.map(|r| r.handoff_files.as_slice()).unwrap_or_default(),
                    "completed_at": t.completed_at.as_ref().unwrap_or(&t.updated_at),
                    "result_acked_at": t.result_acked_at,
                })
            })
            .collect();
        json!({"pending_results":items, "total_pending":total, "has_more":total > limit})
    }

    pub fn spaces_for(&self, token: &str) -> Value {
        let viewer = self.visibility_for(token);
        let st = self.current_state();
        let now_sec = chrono::Utc::now().timestamp();
        let spaces: Vec<_> = st
            .spaces
            .iter()
            .filter_map(|space| {
                let mut any = false;
                let mut own = false;
                let (mut total, mut active, mut attention, mut ack) = (0, 0, 0, 0);
                for t in st.tasks.values().filter(|t| t.space_id == space.space_id) {
                    any = true;
                    if !viewer.allows(t) {
                        continue;
                    }
                    own = true;
                    if t.archived {
                        continue;
                    }
                    total += 1;
                    active += usize::from(t.status.is_active());
                    attention += usize::from(t.needs_attention_at(now_sec));
                    ack += usize::from(t.status == AgentTaskStatus::AwaitingMuseAck);
                }
                if !own
                    && (viewer.assistant
                        || (space.space_id != DEFAULT_SPACE_ID && (space.archived || any)))
                {
                    return None;
                }
                Some(json!({
                    "space_id": space.space_id,
                    "name": space.name,
                    "description": space.description,
                    "effective_policy": EffectivePolicy::resolve(
                        st.inbox_mode,
                        st.default_workspace_mode,
                        space.policy.as_ref(),
                    ),
                    "default_out_of_scope": space.default_out_of_scope,
                    "default_max_handoffs": space.default_max_handoffs,
                    "default_max_revisions": space.default_max_revisions,
                    "default_timeout_sec": space.default_timeout_sec,
                    "guardrails": space.guardrails,
                    "archived": space.archived,
                    "total_tasks": total,
                    "active_tasks": active,
                    "needs_attention": attention,
                    "awaiting_muse_ack": ack
                }))
            })
            .collect();
        json!({"spaces":spaces})
    }

    pub fn inspect_tasks(
        &self,
        token: &str,
        q: &TaskQuery,
        feed: bool,
    ) -> Result<Value, TaskError> {
        let deadline = Instant::now()
            + Duration::from_millis(if feed {
                q.wait_ms.min(MAX_TASK_WAIT_MS)
            } else {
                0
            });
        let limit = q.limit.unwrap_or(if feed { 30 } else { 50 }).clamp(1, 100);
        let viewer = self.visibility_for(token);
        let mut st = self.current_state();
        loop {
            if !st.enabled {
                return Err(TaskError::Disabled);
            }
            let cursor = st.change_seq;
            let reset = feed && q.since_seq > cursor;
            let now_sec = chrono::Utc::now().timestamp();
            let mut attention = 0usize;
            let mut matches = Vec::new();
            for t in st.tasks.values() {
                if !viewer.allows(t)
                    || q.space_id.as_ref().is_some_and(|id| *id != t.space_id)
                    || ((feed || !q.include_archived)
                        && (t.archived
                            || st
                                .spaces
                                .iter()
                                .any(|s| s.space_id == t.space_id && s.archived)))
                {
                    continue;
                }
                if !feed
                    && (q.status.is_some_and(|s| s != t.status)
                        || q.direction.is_some_and(|d| d != t.direction))
                {
                    continue;
                }
                // Count the whole visible inbox, including unchanged outstanding work.
                let needs_attention = t.needs_attention_at(now_sec);
                attention += usize::from(needs_attention);
                if q.needs_attention && !needs_attention {
                    continue;
                }
                if feed {
                    if q.decisions_only {
                        if !reset && q.since_seq != 0 {
                            if t.last_decision_seq <= q.since_seq {
                                continue;
                            }
                        } else if t.last_decision_seq == 0 && !needs_attention {
                            continue;
                        }
                    } else if !reset && q.since_seq != 0 && t.last_change_seq <= q.since_seq {
                        continue;
                    }
                }
                matches.push(t);
            }
            if !feed {
                matches.sort_unstable_by_key(|t| {
                    std::cmp::Reverse((&t.updated_at, t.last_change_seq))
                });
                let total = matches.len();
                let items: Vec<_> = matches
                    .into_iter()
                    .take(limit)
                    .map(|t| t.list_item(&st, &viewer, now_sec))
                    .collect();
                return Ok(
                    json!({"cursor":cursor,"total":total,"needs_attention_count":attention,"tasks":items}),
                );
            }
            if reset || !matches.is_empty() || Instant::now() >= deadline {
                let seq_of = |t: &TaskRecord| {
                    if q.decisions_only {
                        t.last_decision_seq
                    } else {
                        t.last_change_seq
                    }
                };
                matches.sort_unstable_by_key(|t| seq_of(t));
                let items: Vec<_> = matches
                    .iter()
                    .take(limit)
                    .map(|t| t.feed_item(&st, &viewer, now_sec))
                    .collect();
                let mut response = json!({"cursor":cursor,"has_updates":!items.is_empty(),"needs_attention_count":attention,"items":items});
                if reset {
                    response["cursor_reset"] = json!(true);
                }
                // A truncated snapshot still reports the global cursor. Resume at the last delivered item first.
                if matches.len() > limit {
                    let last = matches[limit - 1];
                    let next_seq = seq_of(last);
                    response["next_since_seq"] = json!(if next_seq > 0 {
                        next_seq
                    } else {
                        last.last_change_seq.max(1)
                    });
                }
                return Ok(response);
            }
            st = self.wait_state(st, deadline.saturating_duration_since(Instant::now()));
        }
    }
}
