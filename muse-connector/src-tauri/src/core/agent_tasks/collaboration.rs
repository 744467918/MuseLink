//! Dependency transitions and in-task messages. All graph walks are in memory.
use super::*;
use AgentTaskStatus::*;
use std::collections::{HashSet, VecDeque};

impl RuntimeState {
    pub(super) fn mcp_visible(&self, t: &TaskRecord) -> bool {
        !t.archived
            && t.status.visible_to_mcp()
            && (t.approved_by.is_some() || t.status != Cancelled)
            && !self
                .spaces
                .iter()
                .any(|s| s.space_id == t.space_id && s.archived)
    }

    // Iterative DFS also rejects cycles reachable through legacy, unchecked edges.
    pub(super) fn validate_dependencies(
        &self,
        id: &str,
        token: &str,
        dependencies: &[String],
    ) -> Result<(), TaskError> {
        let mut active = HashSet::from([id]);
        let mut done = HashSet::new();
        let mut stack: Vec<_> = dependencies.iter().map(|d| (d.as_str(), false)).collect();
        while let Some((key, leaving)) = stack.pop() {
            if leaving {
                active.remove(key);
                done.insert(key);
                continue;
            }
            if done.contains(key) {
                continue;
            }
            if !active.insert(key) {
                return Err(TaskError::Invalid("dependency cycle detected".into()));
            }
            let task = self
                .tasks
                .get(key)
                .filter(|t| t.token_id == token)
                .ok_or_else(|| TaskError::Invalid("unknown dependency".into()))?;
            stack.push((key, true));
            stack.extend(task.spec.depends_on.iter().map(|d| (d.as_str(), false)));
        }
        Ok(())
    }

    pub(super) fn gate(
        &self,
        deps: &[String],
        direction: TaskDirection,
        token: &str,
    ) -> (AgentTaskStatus, Option<String>) {
        let mut waiting = false;
        for id in deps {
            match self
                .tasks
                .get(id)
                .filter(|t| t.token_id == token)
                .map(|t| t.status)
            {
                Some(Completed | MuseAcked) => {}
                Some(status) if status.is_active() && status != BlockedByDependency => {
                    waiting = true
                }
                _ => {
                    return (
                        BlockedByDependency,
                        Some(
                            if self.tasks.get(id).is_some_and(|t| t.visible_for(token)) {
                                format!("upstream dependency {id} failed or unavailable")
                            } else {
                                "upstream dependency failed or unavailable".into()
                            },
                        ),
                    );
                }
            }
        }
        if waiting {
            (WaitingDependencies, None)
        } else if direction == TaskDirection::AgentToMuse {
            (AwaitingMuseAck, None)
        } else {
            (Queued, None)
        }
    }
}

impl AgentTaskRuntime {
    // Reconcile a partially persisted DAG after a restart. Older queued tasks
    // may predate gating; never silently release them against an invalid graph.
    pub(super) fn recover_dependencies(&self) {
        let mut st = self.state.lock().unwrap();
        let mut changed = false;
        for t in st
            .tasks
            .values_mut()
            .filter(|t| matches!(t.status, Planning | Running) && !t.host_restarted_stale)
        {
            t.host_restarted_stale = true;
            t.updated_at = now_iso();
            self.push_event(t,"host_restarted_while_active","system:recovery",Some(t.status),
                Some("host or MuseLink restarted while task was active; worker session may be disconnected".into()));
            changed = true;
        }
        let ids: Vec<_> = st
            .tasks
            .values()
            .filter(|t| {
                t.status == Claimed
                    || t.status == WaitingDependencies
                    || (t.status == Queued
                        && !t.spec.depends_on.is_empty()
                        && !t.dependency_override)
            })
            .map(|t| t.task_id.clone())
            .collect();
        for id in ids {
            let task = &st.tasks[&id];
            let (next, reason) = if task.status == Claimed {
                (Failed, Some("interrupted while preparing workspace".into()))
            } else if st
                .validate_dependencies(&id, &task.token_id, &task.spec.depends_on)
                .is_err()
            {
                (BlockedByDependency, Some("invalid dependency graph".into()))
            } else {
                st.gate(&task.spec.depends_on, task.direction, &task.token_id)
            };
            if next == task.status {
                continue;
            }
            let t = st.tasks.get_mut(&id).unwrap();
            t.status = next;
            if let Some(result) = t.latest_result.as_mut() {
                result.status = next;
            }
            t.terminal_reason = reason.clone();
            t.updated_at = now_iso();
            let kind = match next {
                BlockedByDependency => "blocked_by_dependency",
                Failed => "claim_interrupted",
                WaitingDependencies => "waiting_dependencies",
                _ => "dependencies_satisfied",
            };
            self.push_event(t, kind, "system:recovery", Some(next), reason);
            changed = true;
        }
        if changed {
            let _ = self.finish(st);
        }
    }

    pub(super) fn reconcile_dependents_locked(&self, st: &mut RuntimeState) {
        let mut queue: VecDeque<_> = st
            .tasks
            .values()
            .filter(|t| {
                t.pending_events.iter().any(|e| {
                    e.kind == "claim_requeued"
                        || e.kind == "claim_released"
                        || e.status
                            .is_some_and(|s| s.is_terminal() || s == BlockedByDependency)
                })
            })
            .map(|t| t.task_id.clone())
            .collect();
        while let Some(parent) = queue.pop_front() {
            let children: Vec<_> = st
                .tasks
                .values()
                .filter(|t| {
                    !st.deleting.contains(&t.task_id)
                        && !t.dependency_override
                        && matches!(t.status, WaitingDependencies | Queued | BlockedByDependency)
                        && t.spec.depends_on.contains(&parent)
                })
                .map(|t| t.task_id.clone())
                .collect();
            for id in children {
                let t = &st.tasks[&id];
                let (next, reason) = st.gate(&t.spec.depends_on, t.direction, &t.token_id);
                if next == t.status || (t.status == Queued && next == WaitingDependencies) {
                    continue;
                }
                let t = st.tasks.get_mut(&id).unwrap();
                t.status = next;
                t.updated_at = now_iso();
                t.terminal_reason = reason.clone();
                if let Some(result) = t.latest_result.as_mut() {
                    result.status = next;
                }
                let event = match next {
                    BlockedByDependency => {
                        queue.push_back(id);
                        "blocked_by_dependency"
                    }
                    WaitingDependencies => {
                        queue.push_back(id);
                        "waiting_dependencies"
                    }
                    _ => "dependencies_satisfied",
                };
                self.push_event(t, event, "system:dependencies", Some(next), reason);
            }
        }
    }

    pub fn unblock_task(&self, id: &str, actor_label: &str) -> Result<TaskDetailView, TaskError> {
        let mut st = self.current_state();
        if st.deleting.contains(id) {
            return Err(TaskError::Conflict("task is being deleted".to_owned()));
        }
        let t = st.tasks.get_mut(id).ok_or(TaskError::NotFound)?;
        if t.status != BlockedByDependency {
            return Err(TaskError::Conflict(
                "task is not blocked by dependency".into(),
            ));
        }
        t.status = if t.direction == TaskDirection::AgentToMuse {
            AwaitingMuseAck
        } else {
            Queued
        };
        if let Some(res) = t.latest_result.as_mut() {
            res.status = t.status;
        }
        t.updated_at = now_iso();
        t.terminal_reason = None;
        t.dependency_override = true;
        self.push_event(t, "dependency_unblocked", actor_label, Some(t.status), None);
        self.bump_locked(&mut st);
        let snapshot = st.tasks[id].clone();
        self.flush(st)?;
        Ok(self.detail_view_of(&snapshot))
    }

    pub(super) fn message(
        &self,
        t: &mut TaskRecord,
        role: MessageSenderRole,
        label: &str,
        kind: TaskMessageKind,
        body: String,
    ) -> Result<(), TaskError> {
        if body.is_empty() {
            return Err(TaskError::Invalid("message is required".into()));
        }
        let event = if role == MessageSenderRole::Agent {
            "worker_update"
        } else {
            "message_posted"
        };
        self.push_event(t, event, label, None, None);
        let now = now_iso();
        // Only worker activity refreshes updated_at during timed active/queued states;
        // controller/Muse comments must not extend execution timeout or reset queued unclaimed alerts.
        let preserve_timer = role != MessageSenderRole::Agent
            && matches!(
                t.status,
                AgentTaskStatus::Queued
                    | AgentTaskStatus::Claimed
                    | AgentTaskStatus::Planning
                    | AgentTaskStatus::Running
            );
        if !preserve_timer {
            t.updated_at = now.clone();
        }
        t.messages.push(TaskMessage {
            id: format!("msg_{}", short_id()),
            seq: t.event_seq,
            sender_role: role,
            sender_label: label.to_owned(),
            kind,
            body,
            created_at: now,
        });
        let excess = t.messages.len().saturating_sub(100);
        t.messages.drain(..excess);
        Ok(())
    }

    pub fn release_claim(
        &self,
        id: &str,
        worker_id: &str,
        reason: &str,
        progress: Option<&str>,
    ) -> Result<AgentTaskStatusView, TaskError> {
        self.release_claim_with_details(
            id,
            worker_id,
            reason,
            ReleaseDetails {
                progress_summary: progress.map(str::to_owned),
                ..Default::default()
            },
        )
    }

    pub fn release_claim_with_details(
        &self,
        id: &str,
        worker_id: &str,
        reason: &str,
        details: ReleaseDetails,
    ) -> Result<AgentTaskStatusView, TaskError> {
        self.release_to_queue(
            id,
            self.current_state(),
            Some(worker_id),
            &format!("worker:{worker_id}"),
            reason,
            details,
            None,
        )
    }

    pub fn requeue_task_with_progress(
        &self,
        id: &str,
        actor: &str,
        reason: &str,
        progress: Option<&str>,
    ) -> Result<AgentTaskStatusView, TaskError> {
        self.requeue_task_with_progress_checked(id, actor, reason, progress, None)
    }

    pub fn requeue_task_with_progress_checked(
        &self,
        id: &str,
        actor: &str,
        reason: &str,
        progress: Option<&str>,
        expected_change_seq: Option<u64>,
    ) -> Result<AgentTaskStatusView, TaskError> {
        self.release_to_queue(
            id,
            self.current_state(),
            None,
            actor,
            reason,
            ReleaseDetails {
                progress_summary: progress.map(str::to_owned),
                ..Default::default()
            },
            expected_change_seq,
        )
    }

    pub fn release_on_cli_abnormal_exit(
        &self,
        id: &str,
        reason: &str,
        expected_run_seq: Option<u64>,
    ) -> Result<Option<AgentTaskStatusView>, TaskError> {
        let st = self.current_state();
        let Some(t) = st.tasks.get(id) else {
            return Ok(None);
        };
        if st.is_effectively_archived(t)
            || t.direction == TaskDirection::AgentToMuse
            || !t.managed_cli_session
            || !matches!(t.status, Planning | Running)
            || expected_run_seq.is_some_and(|seq| t.managed_cli_run_seq != seq)
        {
            return Ok(None);
        }
        let safe_reason = sanitize_single_line(reason, 300);
        let final_reason = if safe_reason.is_empty() {
            "managed CLI exited abnormally".to_owned()
        } else {
            safe_reason
        };
        let view = self.release_to_queue(
            id,
            st,
            None,
            "system:cli_exit",
            &final_reason,
            ReleaseDetails::default(),
            None,
        )?;
        Ok(Some(view))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn release_to_queue(
        &self,
        id: &str,
        st: MutexGuard<'_, RuntimeState>,
        worker_id: Option<&str>,
        actor: &str,
        reason: &str,
        details: ReleaseDetails,
        expected_change_seq: Option<u64>,
    ) -> Result<AgentTaskStatusView, TaskError> {
        if reason.chars().count() > 300
            || details
                .progress_summary
                .as_deref()
                .is_some_and(|s| s.chars().count() > 4000)
        {
            return Err(TaskError::Invalid(
                "reason (<=300) or progress_summary (<=4000) exceeds limit".into(),
            ));
        }
        let reason = sanitize_single_line(reason, 300);
        if reason.is_empty() {
            return Err(TaskError::Invalid("reason is required".into()));
        }
        let is_desktop = worker_id.is_none() && actor == "desktop:local";
        // Capture the owner's exact version before leaving the mutex for Git.
        let (version, cwd, mode, baseline, scope, excluded, worktree, enforce_cwd_boundary) = {
            if st.deleting.contains(id) {
                return Err(TaskError::Conflict("task is being deleted".to_owned()));
            }
            let t = st.tasks.get(id).ok_or(TaskError::NotFound)?;
            if st.is_effectively_archived(t) {
                return Err(TaskError::Conflict(
                    "archived task cannot be requeued; restore it first".into(),
                ));
            }
            if let Some(w) = worker_id {
                ensure_worker_owner(t, w)?;
            }
            if let Some(expected) = expected_change_seq
                && t.last_change_seq != expected
            {
                return Err(TaskError::Conflict(
                    "task state or assignee changed; review the latest status and confirm again"
                        .into(),
                ));
            }
            if t.status == EscalatedToUser && !is_desktop {
                return Err(TaskError::Conflict(
                    "task escalated to user; requires manual desktop confirmation to resume".into(),
                ));
            }
            let executing = matches!(
                t.status,
                Planning | AwaitingPlanReview | Running | NeedsInput | AwaitingReview
            );
            let recoverable_terminal = worker_id.is_none()
                && !t.managed_worktree.as_ref().is_some_and(|w| w.merged)
                && (matches!(t.status, TimedOut | Failed)
                    || (t.status == EscalatedToUser && is_desktop));
            if t.direction == TaskDirection::AgentToMuse
                || !(executing
                    || (worker_id.is_none() && t.status == Claimed)
                    || recoverable_terminal)
            {
                return Err(TaskError::Conflict("task has no releasable claim".into()));
            }
            // 从终态/升级态恢复重新入队会重新占用活跃任务名额，提前校验容量避免超过 max_active_tasks。
            if !t.status.is_active() {
                st.ensure_active_capacity_for(1, 0)?;
            }
            let effective_out = st.effective_out_of_scope_for(t);
            (
                t.last_change_seq,
                t.effective_cwd.clone(),
                t.workspace_mode,
                st.baselines.get(id).cloned().unwrap_or_default(),
                t.spec.scope_paths.clone(),
                effective_out,
                t.managed_worktree
                    .as_ref()
                    .filter(|w| !w.cleaned)
                    .map(|w| w.worktree_dir.clone()),
                t.spec.parent_task_id.is_some(),
            )
        };
        drop(st);
        let progress_summary = details
            .progress_summary
            .as_deref()
            .map(|s| sanitize_multiline(s, 4000))
            .filter(|s| !s.is_empty());
        // next_step 超长时安全截断，避免临近限额的 Agent 因字数略超而被拒绝交棒。
        let next_step = details
            .next_step
            .as_deref()
            .map(|s| sanitize_single_line(s, 500))
            .filter(|s| !s.is_empty());
        let unverified = clean_unverified(details.unverified);
        let pointers = clean_context_pointers(details.pointers);
        let worktree_preserved = worktree.is_some_and(|p| p.is_dir());
        let evidence = git_ops::collect_git_evidence_with_boundary(
            &cwd,
            mode,
            &baseline,
            &scope,
            &excluded,
            enforce_cwd_boundary,
        );
        #[cfg(test)]
        if let Some(hook) = self.before_requeue_commit.get() {
            hook();
        }
        let mut st = self.current_state();
        // Deletion reserves the task without changing its version.
        if st.deleting.contains(id) {
            return Err(TaskError::Conflict("task is being deleted".to_owned()));
        }
        let (archived, inactive, current_version) = {
            let t = st.tasks.get(id).ok_or(TaskError::NotFound)?;
            (
                st.is_effectively_archived(t),
                !t.status.is_active(),
                t.last_change_seq,
            )
        };
        if current_version != version {
            return Err(TaskError::Conflict(
                "claim changed while collecting progress; retry".into(),
            ));
        }
        if archived {
            return Err(TaskError::Conflict(
                "archived task cannot be requeued; restore it first".into(),
            ));
        }
        if inactive {
            st.ensure_active_capacity_for(1, 0)?;
        }
        let t = st.tasks.get_mut(id).ok_or(TaskError::NotFound)?;
        let now = now_iso();
        let was_escalated = t.status == EscalatedToUser;
        if t.handoff_count == u32::MAX {
            return Err(TaskError::Conflict(
                "handoff counter reached maximum limit; create a follow-up task instead".into(),
            ));
        }
        let was_handoff_escalation = was_escalated
            && t.terminal_reason
                .as_deref()
                .is_some_and(|r| r.to_ascii_lowercase().starts_with("max handoffs ("));
        // 仅在返工轮次熔断转人工后放行时才放宽返工上限；交接次数熔断放行不篡改 spec.max_revisions。
        if was_escalated && !was_handoff_escalation && t.revision >= t.spec.max_revisions {
            t.spec.max_revisions = t.revision.saturating_add(1);
        }
        let incoming_failed = clean_failed_attempts(details.failed_attempts, actor, &now);
        let incoming_effects = clean_side_effects(details.side_effects, actor, &now);
        let dropped_failed = merge_failed_attempts(&mut t.failed_attempts, incoming_failed);
        t.failed_attempts_dropped = t.failed_attempts_dropped.saturating_add(dropped_failed);
        let (dropped_effects, dropped_irrev) =
            merge_side_effects(&mut t.side_effects, incoming_effects);
        t.side_effects_dropped = t.side_effects_dropped.saturating_add(dropped_effects);
        t.irreversible_side_effects_dropped = t
            .irreversible_side_effects_dropped
            .saturating_add(dropped_irrev);
        for q in t.clarifications.iter_mut().filter(|q| q.answer.is_none()) {
            q.answer = Some(format!("closed on agent handoff: {reason}"));
            q.answered_by = Some("system:handoff".to_owned());
            q.answered_at = Some(now.clone());
        }
        // 若任务已释放且无新执行者（例如第 4 次释放熔断后桌面人工放行），完整保留已封存的原交接快照：
        // - 人工补充备注写入独立字段 user_note，不与前任 progress_summary 拼接截断；
        // - 不重新推断历史 latest_result.unverified，避免把更早执行者的待验证项归到后任名下；
        // - Git 证据按本次采集是否成功整组更新，避免新提交号混搭旧文件清单。
        if t.worker.is_none() && t.previous_attempt.is_some() {
            if let Some(prev) = t.previous_attempt.as_mut() {
                if let Some(note) = progress_summary {
                    prev.user_note = Some(note);
                }
                if let Some(ns) = next_step {
                    prev.next_step = Some(ns);
                }
                if !unverified.is_empty() {
                    prev.unverified = unverified;
                }
                if !pointers.is_empty() {
                    prev.pointers = pointers;
                }
                prev.worktree_preserved = worktree_preserved;
                if evidence.git_available && evidence.collection_complete {
                    prev.head_commit = evidence.head_commit;
                    prev.changed_files = evidence.task_changed_files;
                    prev.diff_stat = evidence.diff_stat;
                }
            }
        } else {
            // 仅在释放当前正待验收（或返工上限升级态）且结果归属于当前持有人时，承接本轮 latest_result.unverified。
            let inherited_result_unverified = if unverified.is_empty()
                && (t.status == AwaitingReview || (was_escalated && !was_handoff_escalation))
            {
                t.latest_result
                    .as_ref()
                    .filter(|res| {
                        res.revision == t.revision
                            && !res.unverified.is_empty()
                            && res.worker.as_ref().map(|w| w.worker_id.as_str())
                                == t.worker.as_ref().map(|w| w.worker_id.as_str())
                    })
                    .map(|res| clean_unverified(res.unverified.clone()))
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let final_unverified = if !unverified.is_empty() {
                unverified
            } else {
                inherited_result_unverified
            };
            let (final_progress_summary, auto_drafted) = match progress_summary {
                Some(summary) => (Some(summary), false),
                None => (
                    Some(build_auto_draft_summary(
                        &evidence,
                        &t.messages,
                        t.plan.as_ref().map(|p| p.summary.as_str()),
                    )),
                    true,
                ),
            };
            t.previous_attempt = Some(PreviousAttempt {
                worker: t.worker.take(),
                reason: reason.clone(),
                progress_summary: final_progress_summary,
                user_note: None,
                next_step,
                unverified: final_unverified,
                pointers,
                head_commit: evidence.head_commit,
                auto_drafted,
                released_by: actor.into(),
                released_at: now.clone(),
                changed_files: evidence.task_changed_files,
                diff_stat: evidence.diff_stat,
                worktree_preserved,
            });
        }
        t.to = Some(TaskEndpoint::agent(None));
        t.claimed_worker_target = None;
        t.last_requeued_routing_gen = Some(t.routing_generation);
        t.mcp_reported_model = None;
        t.host_restarted_stale = false;
        t.auto_continue_pending = false;
        t.managed_cli_session = false;
        t.managed_cli_tool = None;
        t.managed_cli_run_seq = 0;
        t.managed_cli_awaiting_claim = false;
        if t.max_handoffs == 0 {
            t.max_handoffs = DEFAULT_MAX_HANDOFFS;
        }
        if was_escalated && is_desktop {
            // 仅桌面端主人显式从升级态重新放行时，放宽交接上限 1 次并直接入队。
            if t.handoff_count >= t.max_handoffs {
                t.max_handoffs = t.handoff_count.saturating_add(1);
            }
            t.terminal_reason = None;
            t.status = Queued;
            t.updated_at = now;
            self.push_event(t, "claim_requeued", actor, Some(Queued), Some(reason));
        } else {
            t.handoff_count = t.handoff_count.saturating_add(1);
            if is_desktop {
                // 桌面端主人亲自点击「更换 Agent 接手」本身即人工拍板，不反手被熔断器拦下；
                // 若触及原上限则自动放宽 1 次，保持 handoff_count < max_handoffs。
                if t.handoff_count >= t.max_handoffs {
                    t.max_handoffs = t.handoff_count.saturating_add(1);
                }
                t.terminal_reason = None;
                t.status = Queued;
                t.updated_at = now;
                self.push_event(t, "claim_requeued", actor, Some(Queued), Some(reason));
            } else if t.handoff_count >= t.max_handoffs {
                let limit_reason = format!(
                    "max handoffs ({}) reached; escalated to user",
                    t.max_handoffs
                );
                t.terminal_reason = Some(limit_reason.clone());
                t.status = EscalatedToUser;
                t.updated_at = now;
                self.push_event(
                    t,
                    "handoff_limit_reached",
                    actor,
                    Some(EscalatedToUser),
                    Some(limit_reason),
                );
            } else {
                t.terminal_reason = None;
                t.status = Queued;
                t.updated_at = now;
                let event = if worker_id.is_some() {
                    "claim_released"
                } else {
                    "claim_requeued"
                };
                self.push_event(t, event, actor, Some(Queued), Some(reason));
            }
        }
        self.finish_view(st, id)
    }

    pub fn post_worker_update(
        &self,
        task_id: &str,
        worker_id: &str,
        message: &str,
        kind: TaskMessageKind,
    ) -> Result<AgentTaskStatusView, TaskError> {
        if kind == TaskMessageKind::Steer {
            return Err(TaskError::Invalid("kind must be progress or note".into()));
        }
        let mut st = self.current_state();
        let record = st.tasks.get_mut(task_id).ok_or(TaskError::NotFound)?;
        ensure_worker_owner(record, worker_id)?;
        if !matches!(
            record.status,
            Planning | AwaitingPlanReview | Running | NeedsInput | AwaitingReview
        ) {
            return Err(TaskError::Conflict(
                "task does not accept worker updates".into(),
            ));
        }
        let label = record
            .worker
            .as_ref()
            .and_then(|w| w.worker_name.clone())
            .unwrap_or_else(|| worker_id.into());
        self.message(
            record,
            MessageSenderRole::Agent,
            &label,
            kind,
            sanitize_multiline(message, 4000),
        )?;
        record.host_restarted_stale = false;
        self.finish_view(st, task_id)
    }

    pub fn get_task_for_mcp(&self, id: &str) -> Result<TaskDetailView, TaskError> {
        const MAX_MCP_DETAIL_EVENTS: usize = 20;
        let st = self.current_state();
        let task = st
            .tasks
            .get(id)
            .filter(|t| st.mcp_visible(t))
            .ok_or(TaskError::NotFound)?
            .clone();
        drop(st);
        let mut view = self.detail_view_of(&task);
        let len = view.events.len();
        if len > MAX_MCP_DETAIL_EVENTS {
            view.events.drain(..len - MAX_MCP_DETAIL_EVENTS);
        }
        Ok(view)
    }

    /// 按需分节拉取任务全文（保持 `muselink_get_task` 向后兼容：省略 `sections` 时返回原详情视图）。
    pub fn get_task_sections_for_mcp(
        &self,
        id: &str,
        sections: Option<&[String]>,
    ) -> Result<Value, TaskError> {
        let Some(raw_sections) = sections.filter(|s| !s.is_empty()) else {
            return Ok(serde_json::json!(self.get_task_for_mcp(id)?));
        };
        const ALLOWED: &[&str] = &[
            "spec",
            "plan",
            "messages",
            "clarifications",
            "assistant_advices",
            "result",
            "events",
            "upstream_contexts",
            "previous_attempt",
            "handoff_files",
            "ledger",
        ];
        if raw_sections.len() > ALLOWED.len() {
            return Err(TaskError::Invalid(format!(
                "too many sections requested (maximum {})",
                ALLOWED.len()
            )));
        }
        let mut normalized: Vec<&str> = Vec::new();
        for raw in raw_sections {
            let name = raw.trim();
            let Some(&matched) = ALLOWED.iter().find(|&&allowed| allowed == name) else {
                return Err(TaskError::Invalid(format!(
                    "unknown section `{name}`; allowed: {}",
                    ALLOWED.join(", ")
                )));
            };
            if !normalized.contains(&matched) {
                normalized.push(matched);
            }
        }
        let need_upstreams = normalized.contains(&"upstream_contexts");
        let (task, upstreams) = {
            let st = self.current_state();
            let task = st
                .tasks
                .get(id)
                .filter(|t| st.mcp_visible(t))
                .ok_or(TaskError::NotFound)?
                .clone();
            let upstreams = if need_upstreams {
                task.spec
                    .depends_on
                    .iter()
                    .filter_map(|dep_id| st.tasks.get(dep_id))
                    .filter(|t| {
                        t.token_id == task.token_id
                            && t.status.visible_to_mcp()
                            && (t.status != AgentTaskStatus::Cancelled || t.approved_by.is_some())
                    })
                    .cloned()
                    .collect()
            } else {
                Vec::new()
            };
            (task, upstreams)
        };

        let mut obj = serde_json::Map::new();
        obj.insert("task_id".into(), serde_json::json!(task.task_id));
        if let Some(ref code) = task.short_code {
            obj.insert("short_code".into(), serde_json::json!(code));
        }
        obj.insert("space_id".into(), serde_json::json!(task.space_id));
        obj.insert("status".into(), serde_json::json!(task.status));
        obj.insert("revision".into(), serde_json::json!(task.revision));
        obj.insert("sections".into(), serde_json::json!(normalized));

        for section in normalized {
            match section {
                "spec" => {
                    obj.insert("spec".into(), serde_json::json!(task.spec));
                    obj.insert("spec_hash".into(), serde_json::json!(task.spec_hash));
                    obj.insert(
                        "effective_cwd".into(),
                        serde_json::json!(clean_display_path(&task.effective_cwd)),
                    );
                    obj.insert(
                        "workspace_mode".into(),
                        serde_json::json!(task.workspace_mode),
                    );
                }
                "plan" => {
                    obj.insert("plan".into(), serde_json::json!(task.plan));
                }
                "messages" => {
                    obj.insert(
                        "messages_total".into(),
                        serde_json::json!(task.messages.len()),
                    );
                    obj.insert("messages".into(), serde_json::json!(task.messages));
                }
                "clarifications" => {
                    obj.insert(
                        "clarifications_total".into(),
                        serde_json::json!(task.clarifications.len()),
                    );
                    obj.insert(
                        "clarifications".into(),
                        serde_json::json!(task.clarifications),
                    );
                }
                "assistant_advices" => {
                    obj.insert(
                        "assistant_advices".into(),
                        serde_json::json!(task.assistant_advices),
                    );
                }
                "result" => {
                    obj.insert(
                        "latest_result".into(),
                        serde_json::json!(task.latest_result),
                    );
                    obj.insert("revisions".into(), serde_json::json!(task.revisions));
                    if task.direction == TaskDirection::AgentToMuse {
                        obj.insert(
                            "muse_ack_note".into(),
                            serde_json::json!(task.muse_ack_note),
                        );
                        obj.insert(
                            "muse_acked_at".into(),
                            serde_json::json!(task.muse_acked_at),
                        );
                        obj.insert("muse_result".into(), serde_json::json!(task.muse_result));
                    }
                }
                "events" => {
                    let mut events = self.store.read_events(&task.task_id);
                    let total = events.len();
                    let truncated = total > MCP_SECTION_EVENTS_CAP;
                    if truncated {
                        events.drain(..total - MCP_SECTION_EVENTS_CAP);
                    }
                    obj.insert("events_total".into(), serde_json::json!(total));
                    if truncated {
                        obj.insert("events_truncated".into(), serde_json::json!(true));
                    }
                    obj.insert("events".into(), serde_json::json!(events));
                }
                "upstream_contexts" => {
                    let contexts: Vec<UpstreamTaskContext> = upstreams
                        .iter()
                        .map(|t| {
                            let result = t.latest_result.as_ref();
                            UpstreamTaskContext {
                                task_id: t.task_id.clone(),
                                title: t.spec.title.clone(),
                                status: t.status,
                                summary: result.map(|r| r.summary.clone()),
                                summary_truncated: result.is_some_and(|r| r.summary_truncated),
                                handoff_dir: clean_display_path(
                                    &self.store.handoff_dir(&t.task_id),
                                ),
                                handoff_files: result
                                    .map(|r| r.handoff_files.clone())
                                    .unwrap_or_default(),
                                worktree_branch: t
                                    .managed_worktree
                                    .as_ref()
                                    .map(|w| w.branch.clone()),
                                head_commit: result
                                    .and_then(|r| r.git_evidence.head_commit.clone()),
                                diff_stat: result
                                    .map(|r| r.git_evidence.diff_stat.clone())
                                    .unwrap_or_default(),
                            }
                        })
                        .collect();
                    obj.insert("upstream_contexts".into(), serde_json::json!(contexts));
                }
                "previous_attempt" => {
                    obj.insert(
                        "previous_attempt".into(),
                        serde_json::json!(task.previous_attempt),
                    );
                }
                "handoff_files" => {
                    obj.insert(
                        "handoff_dir".into(),
                        serde_json::json!(clean_display_path(
                            &self.store.handoff_dir(&task.task_id)
                        )),
                    );
                    obj.insert(
                        "handoff_files".into(),
                        serde_json::json!(self.store.scan_handoff_files(&task.task_id)),
                    );
                }
                "ledger" => {
                    obj.insert(
                        "failed_attempts".into(),
                        serde_json::json!(task.failed_attempts),
                    );
                    if task.failed_attempts_dropped > 0 {
                        obj.insert(
                            "failed_attempts_dropped".into(),
                            serde_json::json!(task.failed_attempts_dropped),
                        );
                    }
                    obj.insert("side_effects".into(), serde_json::json!(task.side_effects));
                    if task.side_effects_dropped > 0 {
                        obj.insert(
                            "side_effects_dropped".into(),
                            serde_json::json!(task.side_effects_dropped),
                        );
                    }
                    if task.irreversible_side_effects_dropped > 0 {
                        obj.insert(
                            "irreversible_side_effects_dropped".into(),
                            serde_json::json!(task.irreversible_side_effects_dropped),
                        );
                    }
                    obj.insert(
                        "handoff_count".into(),
                        serde_json::json!(task.handoff_count),
                    );
                    obj.insert("max_handoffs".into(), serde_json::json!(task.max_handoffs));
                }
                _ => {}
            }
        }
        Ok(Value::Object(obj))
    }

    pub fn ack_task(
        &self,
        token: &str,
        id: &str,
        note: Option<&str>,
    ) -> Result<AgentTaskStatusView, TaskError> {
        let mut st = self.current_state();
        let t = st
            .tasks
            .get_mut(id)
            .filter(|t| t.visible_for(token))
            .ok_or(TaskError::NotFound)?;
        if t.status == MuseAcked {
            return Ok(status_view_of(
                &st.tasks[id],
                &st.tasks,
                chrono::Utc::now().timestamp_millis(),
            ));
        }
        if t.status != AwaitingMuseAck || t.direction != TaskDirection::AgentToMuse {
            return Err(TaskError::Conflict(
                "task is not awaiting Muse acknowledgement".into(),
            ));
        }
        self.mark_muse_acked(t, note);
        self.finish_view(st, id)
    }

    fn mark_muse_acked(&self, t: &mut TaskRecord, note: Option<&str>) {
        t.status = MuseAcked;
        if let Some(result) = t.latest_result.as_mut() {
            result.status = MuseAcked;
        }
        t.updated_at = now_iso();
        t.muse_acked_at = Some(t.updated_at.clone());
        t.muse_ack_note = note
            .map(|n| sanitize_multiline(n, 4000))
            .filter(|n| !n.is_empty());
        self.push_event(
            t,
            "muse_acked",
            &format!("muse:{}", t.token_label),
            Some(MuseAcked),
            t.muse_ack_note.clone(),
        );
    }

    /// 逆向交接：Muse 把处理结果交回本机 Agent。尚未签收时一并签收；
    /// 结果只能提交一次，内容相同的重试按幂等返回。
    pub fn submit_muse_result(
        &self,
        token: &str,
        id: &str,
        outcome: MuseResultOutcome,
        summary: &str,
    ) -> Result<AgentTaskStatusView, TaskError> {
        let clean = sanitize_multiline(summary, MAX_SUMMARY_BYTES);
        if clean.is_empty() || summary.len() > MAX_SUMMARY_BYTES {
            return Err(TaskError::Invalid("summary (1..16 KiB) required".into()));
        }
        let mut st = self.current_state();
        let t = st
            .tasks
            .get_mut(id)
            .filter(|t| t.visible_for(token))
            .ok_or(TaskError::NotFound)?;
        if t.direction != TaskDirection::AgentToMuse
            || !matches!(t.status, AwaitingMuseAck | MuseAcked)
        {
            return Err(TaskError::Conflict(
                "task is not a reverse handoff awaiting a Muse result".into(),
            ));
        }
        if let Some(existing) = &t.muse_result {
            if existing.outcome == outcome && existing.summary == clean {
                return Ok(status_view_of(
                    &st.tasks[id],
                    &st.tasks,
                    chrono::Utc::now().timestamp_millis(),
                ));
            }
            return Err(TaskError::Conflict(
                "Muse result was already submitted".into(),
            ));
        }
        if t.status == AwaitingMuseAck {
            self.mark_muse_acked(t, None);
        }
        t.updated_at = now_iso();
        t.muse_result = Some(MuseResult {
            outcome,
            summary: clean,
            submitted_by: t.token_label.clone(),
            submitted_at: t.updated_at.clone(),
        });
        let detail = match outcome {
            MuseResultOutcome::Completed => "completed",
            MuseResultOutcome::Failed => "failed",
        };
        self.push_event(
            t,
            "muse_result_submitted",
            &format!("muse:{}", t.token_label),
            Some(MuseAcked),
            Some(detail.into()),
        );
        self.finish_view(st, id)
    }
}

/// 当交接未提供 progress_summary（如超时/异常/重启恢复或托管 CLI 异常退出）时，
/// 依据已采集的 Git 证据、最近 3 条消息与方案摘要生成结构化草稿。
fn build_auto_draft_summary(
    evidence: &super::super::model::GitEvidence,
    messages: &[TaskMessage],
    plan_summary: Option<&str>,
) -> String {
    let mut sections = vec!["[Auto-drafted by MuseLink — unconfirmed by prior agent]".to_owned()];

    if evidence.git_available {
        if let Some(head) = evidence.head_commit.as_deref() {
            sections.push(format!("HEAD: {head}"));
        }
        if !evidence.task_changed_files.is_empty() {
            const MAX_LISTED: usize = 16;
            let shown: Vec<&str> = evidence
                .task_changed_files
                .iter()
                .take(MAX_LISTED)
                .map(String::as_str)
                .collect();
            let extra = evidence.task_changed_files.len().saturating_sub(MAX_LISTED);
            let suffix = if extra > 0 {
                format!(" (+{extra} more)")
            } else {
                String::new()
            };
            sections.push(format!(
                "Changed files ({}): {}{suffix}",
                evidence.task_changed_files.len(),
                shown.join(", ")
            ));
        }
        if !evidence.new_commits.is_empty() {
            let commits: Vec<String> = evidence
                .new_commits
                .iter()
                .take(5)
                .map(|c| format!("- {} {}", c.hash, sanitize_single_line(&c.subject, 120)))
                .collect();
            sections.push(format!(
                "New commits ({}):\n{}",
                evidence.new_commits.len(),
                commits.join("\n")
            ));
        }
        let stat = evidence.diff_stat.trim();
        if !stat.is_empty() {
            let (trimmed_stat, cut) = truncate_utf8_bytes(stat, 600);
            sections.push(if cut {
                format!("Diff stat:\n{trimmed_stat}\n…")
            } else {
                format!("Diff stat:\n{trimmed_stat}")
            });
        }
    }

    if let Some(plan) = plan_summary
        .map(|s| sanitize_multiline(s, 400))
        .filter(|s| !s.is_empty())
    {
        sections.push(format!("Plan summary:\n{plan}"));
    }

    let recent_start = messages.len().saturating_sub(3);
    let recent = &messages[recent_start..];
    if !recent.is_empty() {
        let lines: Vec<String> = recent
            .iter()
            .map(|m| {
                format!(
                    "- [{}] {}",
                    sanitize_single_line(&m.sender_label, 48),
                    sanitize_single_line(&m.body, 240)
                )
            })
            .collect();
        sections.push(format!(
            "Recent messages ({}):\n{}",
            recent.len(),
            lines.join("\n")
        ));
    }

    if sections.len() == 1 {
        sections.push("No Git changes, plan summary, or recent messages were recorded.".to_owned());
    }

    sanitize_multiline(&sections.join("\n\n"), 4000)
}
