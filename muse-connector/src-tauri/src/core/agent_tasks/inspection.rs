//! Token-scoped summaries are built from memory only; never inspect Git or files on a poll.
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
    fn list_item(&self, st: &RuntimeState) -> AgentTaskListItem<'_> {
        let mut available_actions = self.status.available_actions();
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
        let handoff = self
            .latest_result
            .as_ref()
            .filter(|_| self.direction == TaskDirection::AgentToMuse);
        let summary = handoff.map(|r| (truncate_utf8_bytes(&r.summary, MAX_LIST_SUMMARY_BYTES), r));
        AgentTaskListItem {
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
            needs_attention: self.needs_attention(),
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
                .filter(|id| {
                    st.tasks
                        .get(*id)
                        .is_some_and(|t| t.visible_for(&self.token_id))
                })
                .map(String::as_str)
                .collect(),
            updated_at: &self.updated_at,
            created_at: &self.created_at,
        }
    }

    fn feed_item(&self, st: &RuntimeState) -> Value {
        let mut item = json!(self.list_item(st));
        // Feed 已在 `result_summary` 中给出完整正文，不重复附带列表用的截断副本。
        if let Some(obj) = item.as_object_mut() {
            obj.remove("summary");
            obj.remove("summary_truncated");
        }
        if let Some(previous) = &self.previous_attempt {
            item["previous_attempt"] = json!(previous);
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
        item["result_summary"] = json!(
            result
                .filter(|_| self.status == AgentTaskStatus::AwaitingReview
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
    pub fn spaces_for(&self, token: &str) -> Value {
        let st = self.current_state();
        let spaces: Vec<_> = st
            .spaces
            .iter()
            .filter_map(|space| {
                let mut any = false;
                let mut own = false;
                let (mut total, mut active, mut attention, mut ack) = (0, 0, 0, 0);
                for t in st.tasks.values().filter(|t| t.space_id == space.space_id) {
                    any = true;
                    if !t.visible_for(token) {
                        continue;
                    }
                    own = true;
                    if t.archived {
                        continue;
                    }
                    total += 1;
                    active += usize::from(t.status.is_active());
                    attention += usize::from(t.needs_attention());
                    ack += usize::from(t.status == AgentTaskStatus::AwaitingMuseAck);
                }
                if space.space_id != DEFAULT_SPACE_ID && !own && (space.archived || any) {
                    return None;
                }
                Some(json!({
                    "space_id": space.space_id,
                    "name": space.name,
                    "description": space.description,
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
        let mut st = self.current_state();
        loop {
            if !st.enabled {
                return Err(TaskError::Disabled);
            }
            let cursor = st.change_seq;
            let reset = feed && q.since_seq > cursor;
            let mut attention = 0usize;
            let mut matches = Vec::new();
            for t in st.tasks.values() {
                if !t.visible_for(token)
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
                let needs_attention = t.needs_attention();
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
                    .map(|t| t.list_item(&st))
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
                    .map(|t| t.feed_item(&st))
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
