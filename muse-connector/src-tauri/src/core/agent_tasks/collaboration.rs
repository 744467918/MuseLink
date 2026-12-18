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
                    !t.dependency_override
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
        t.updated_at = now_iso();
        t.messages.push(TaskMessage {
            id: format!("msg_{}", short_id()),
            seq: t.event_seq,
            sender_role: role,
            sender_label: label.to_owned(),
            kind,
            body,
            created_at: t.updated_at.clone(),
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
        self.release_to_queue(
            id,
            self.current_state(),
            Some(worker_id),
            &format!("worker:{worker_id}"),
            reason,
            progress,
        )
    }

    pub fn requeue_task_with_progress(
        &self,
        id: &str,
        actor: &str,
        reason: &str,
        progress: Option<&str>,
    ) -> Result<AgentTaskStatusView, TaskError> {
        self.release_to_queue(id, self.current_state(), None, actor, reason, progress)
    }

    pub(super) fn release_to_queue(
        &self,
        id: &str,
        st: MutexGuard<'_, RuntimeState>,
        worker_id: Option<&str>,
        actor: &str,
        reason: &str,
        progress: Option<&str>,
    ) -> Result<AgentTaskStatusView, TaskError> {
        // Capture the owner's exact version before leaving the mutex for Git.
        let (version, cwd, mode, baseline, scope, excluded, worktree) = {
            let t = st.tasks.get(id).ok_or(TaskError::NotFound)?;
            if let Some(w) = worker_id {
                ensure_worker_owner(t, w)?;
            }
            let executing = matches!(
                t.status,
                Planning | AwaitingPlanReview | Running | NeedsInput | AwaitingReview
            );
            let recoverable_terminal = worker_id.is_none()
                && matches!(t.status, TimedOut | Failed | EscalatedToUser)
                && !t.managed_worktree.as_ref().is_some_and(|w| w.merged);
            if t.direction == TaskDirection::AgentToMuse
                || !(executing
                    || (worker_id.is_none() && t.status == Claimed)
                    || recoverable_terminal)
            {
                return Err(TaskError::Conflict("task has no releasable claim".into()));
            }
            (
                t.last_change_seq,
                t.effective_cwd.clone(),
                t.workspace_mode,
                st.baselines.get(id).cloned().unwrap_or_default(),
                t.spec.scope_paths.clone(),
                t.spec.out_of_scope.clone(),
                t.managed_worktree
                    .as_ref()
                    .filter(|w| !w.cleaned)
                    .map(|w| w.worktree_dir.clone()),
            )
        };
        drop(st);
        if reason.chars().count() > 300 || progress.is_some_and(|s| s.chars().count() > 4000) {
            return Err(TaskError::Invalid(
                "reason exceeds 300 characters or progress_summary exceeds 4000 characters".into(),
            ));
        }
        let reason = sanitize_single_line(reason, 300);
        if reason.is_empty() {
            return Err(TaskError::Invalid("reason is required".into()));
        }
        let progress_summary = progress
            .map(|s| sanitize_multiline(s, 4000))
            .filter(|s| !s.is_empty());
        let worktree_preserved = worktree.is_some_and(|p| p.is_dir());
        let evidence = git_ops::collect_git_evidence(&cwd, mode, &baseline, &scope, &excluded);
        let mut st = self.current_state();
        let t = st.tasks.get_mut(id).ok_or(TaskError::NotFound)?;
        if t.last_change_seq != version {
            return Err(TaskError::Conflict(
                "claim changed while collecting progress; retry".into(),
            ));
        }
        let now = now_iso();
        if t.status == EscalatedToUser && t.revision >= t.spec.max_revisions {
            t.spec.max_revisions = t.revision.saturating_add(1);
        }
        for q in t.clarifications.iter_mut().filter(|q| q.answer.is_none()) {
            q.answer = Some(format!("closed on agent handoff: {reason}"));
            q.answered_by = Some("system:handoff".to_owned());
            q.answered_at = Some(now.clone());
        }
        t.previous_attempt = Some(PreviousAttempt {
            worker: t.worker.take(),
            reason: reason.clone(),
            progress_summary,
            released_by: actor.into(),
            released_at: now.clone(),
            changed_files: evidence.task_changed_files,
            diff_stat: evidence.diff_stat,
            worktree_preserved,
        });
        t.to = Some(TaskEndpoint::agent(None));
        t.host_restarted_stale = false;
        t.terminal_reason = None;
        t.status = Queued;
        t.updated_at = now;
        let event = if worker_id.is_some() {
            "claim_released"
        } else {
            "claim_requeued"
        };
        self.push_event(t, event, actor, Some(Queued), Some(reason));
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
