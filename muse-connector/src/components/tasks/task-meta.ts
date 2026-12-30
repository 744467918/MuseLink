import { targetWorkerMeta } from "@/lib/cli-tools";
import type { Language, Translate } from "@/lib/i18n";
import type {
  AdviceStance,
  AgentTaskStatus,
  AssistantAdvice,
  TaskDetailView,
  TaskEndpoint,
} from "@/lib/use-bridge";

export const TERMINAL_STATUSES: ReadonlySet<AgentTaskStatus> = new Set([
  "completed",
  "muse_acked",
  "failed",
  "timed_out",
  "cancelled",
  "denied",
  "expired",
  "escalated_to_user",
]);

/** 需要本机用户立即拍板/介入的状态（不含等待远端 Muse 签收的 awaiting_muse_ack） */
export const ATTENTION_STATUSES: ReadonlySet<AgentTaskStatus> = new Set([
  "awaiting_approval",
  "awaiting_plan_review",
  "needs_input",
  "awaiting_review",
  "escalated_to_user",
  "blocked_by_dependency",
]);

export const REQUEUEABLE_STATUSES: ReadonlySet<AgentTaskStatus> = new Set([
  "claimed",
  "planning",
  "awaiting_plan_review",
  "running",
  "needs_input",
  "awaiting_review",
  "timed_out",
  "failed",
  "escalated_to_user",
]);

export function isTerminal(status: AgentTaskStatus): boolean {
  return TERMINAL_STATUSES.has(status);
}

/** 可在列表中直接归档的状态：已结束任务 + 尚未被认领的待确认/等待接取任务 */
export function isArchivable(status: AgentTaskStatus): boolean {
  return (
    TERMINAL_STATUSES.has(status) ||
    status === "awaiting_approval" ||
    status === "queued"
  );
}

export function isReverseHandoff(task: Pick<TaskDetailView, "direction">): boolean {
  return task.direction === "agent_to_muse";
}

export function canRequeueTask(
  task: Pick<TaskDetailView, "direction" | "status" | "worktree_merged">,
): boolean {
  return (
    !isReverseHandoff(task) &&
    !task.worktree_merged &&
    REQUEUEABLE_STATUSES.has(task.status)
  );
}

export function hasPendingWorktreeMerge(
  task: Pick<TaskDetailView, "worktree_branch" | "worktree_cleaned" | "worktree_merged" | "worktree_has_unmerged">,
): boolean {
  return Boolean(
    task.worktree_branch && !task.worktree_cleaned && !task.worktree_merged && task.worktree_has_unmerged,
  );
}

export function needsUserAttention(
  status: AgentTaskStatus,
  hostRestartedStale = false,
): boolean {
  return ATTENTION_STATUSES.has(status) || (hostRestartedStale && !isTerminal(status));
}

export function formatTaskShortCode(shortCode?: string | null): string | null {
  const trimmed = shortCode?.trim();
  if (!trimmed) return null;
  const match = /^T-(\d+)$/i.exec(trimmed);
  return match ? `#${match[1]}` : trimmed;
}

/** 当前任务是否可能仍有独立窗口中运行的外部 Agent（已结束任务或 MuseLink 托管进程除外） */
export function mayHaveActiveExternalAgent(
  task: Pick<TaskDetailView, "status">,
  managedCliActive: boolean,
): boolean {
  if (managedCliActive) return false;
  return (
    task.status === "claimed" ||
    task.status === "planning" ||
    task.status === "awaiting_plan_review" ||
    task.status === "running" ||
    task.status === "needs_input" ||
    task.status === "awaiting_review"
  );
}

/** 识别可能仍在独立窗口运行的外部 Agent 名称（未上报则返回 null） */
export function getExternalAgentLabel(
  task: Pick<TaskDetailView, "worker" | "previous_attempt">,
): string | null {
  const raw =
    task.worker?.worker_name?.trim() ||
    task.worker?.worker_kind?.trim() ||
    task.previous_attempt?.worker?.worker_name?.trim() ||
    task.previous_attempt?.worker?.worker_kind?.trim() ||
    "";
  return raw || null;
}

export function formatEndpointLabel(
  t: Translate,
  endpoint: TaskEndpoint | undefined,
  fallback: string,
): string {
  if (!endpoint) return fallback;
  if (endpoint.kind === "muse") return endpoint.label || fallback;
  if (endpoint.kind === "user") return endpoint.label || t("你");
  return endpoint.label || endpoint.worker_kind || fallback;
}

export function statusMeta(
  t: Translate,
  status: AgentTaskStatus,
): {
  label: string;
  variant: "default" | "secondary" | "outline" | "warning" | "danger" | "info";
  textClass: string;
} {
  switch (status) {
    case "waiting_dependencies":
      return { label: t("等待前置"), variant: "secondary", textClass: "text-muted-foreground" };
    case "blocked_by_dependency":
      return { label: t("前置未通过"), variant: "warning", textClass: "text-status-warning" };
    case "awaiting_muse_ack":
      return { label: t("待 Muse 签收"), variant: "outline", textClass: "text-muted-foreground" };
    case "muse_acked":
      return { label: t("Muse 已签收"), variant: "secondary", textClass: "text-muted-foreground" };
    case "awaiting_approval":
      return { label: t("待确认"), variant: "warning", textClass: "text-status-warning" };
    case "queued":
      return { label: t("等待接取"), variant: "secondary", textClass: "text-muted-foreground" };
    case "claimed":
    case "planning":
      return { label: t("整理方案中"), variant: "secondary", textClass: "text-muted-foreground" };
    case "awaiting_plan_review":
      return { label: t("方案待确认"), variant: "warning", textClass: "text-status-warning" };
    case "running":
      return { label: t("执行中"), variant: "info", textClass: "text-link-accent" };
    case "needs_input":
      return { label: t("等待回答"), variant: "warning", textClass: "text-status-warning" };
    case "awaiting_review":
      return { label: t("待验收"), variant: "warning", textClass: "text-status-warning" };
    case "completed":
      return { label: t("已完成"), variant: "secondary", textClass: "text-muted-foreground" };
    case "escalated_to_user":
      return { label: t("需人工介入"), variant: "danger", textClass: "text-status-error" };
    case "failed":
      return { label: t("执行失败"), variant: "danger", textClass: "text-status-error" };
    case "timed_out":
      return { label: t("执行超时"), variant: "danger", textClass: "text-status-error" };
    case "denied":
      return { label: t("已拒绝"), variant: "danger", textClass: "text-status-error" };
    case "expired":
      return { label: t("确认已超时"), variant: "outline", textClass: "text-muted-foreground" };
    case "cancelled":
      return { label: t("已取消"), variant: "outline", textClass: "text-muted-foreground" };
  }
}

export function taskStatusMeta(t: Translate, task: TaskDetailView): ReturnType<typeof statusMeta> {
  if (task.cli_interrupted) {
    return { label: t("执行中断"), variant: "warning", textClass: "text-status-warning" };
  }
  if (task.previous_attempt && task.status === "queued") {
    return { label: t("待接手"), variant: "warning", textClass: "text-status-warning" };
  }
  return statusMeta(t, task.status);
}

export function sortActiveTasks(tasks: TaskDetailView[]): TaskDetailView[] {
  const attention: TaskDetailView[] = [];
  const others: TaskDetailView[] = [];
  for (const task of tasks) {
    if (task.cli_interrupted || needsUserAttention(task.status, task.host_restarted_stale)) attention.push(task);
    else others.push(task);
  }
  return [...attention, ...others];
}

export function formatEventKind(t: Translate, kind: string): string {
  switch (kind) {
    case "submitted":
      return t("提交任务");
    case "handoff_submitted":
      return t("提交反向交接");
    case "approved":
      return t("已同意放行");
    case "denied":
      return t("已拒绝");
    case "claim_started":
      return t("开始准备工作区");
    case "claimed":
      return t("Agent 已认领");
    case "plan_submitted":
      return t("提交修改方案");
    case "plan_approved":
      return t("方案已批准");
    case "plan_rejected":
      return t("方案已打回");
    case "clarification_asked":
      return t("发起澄清提问");
    case "clarification_answered":
      return t("已答复澄清");
    case "assistant_advised":
      return t("提交预审意见");
    case "queued_unclaimed_timeout":
      return t("排队超时未认领");
    case "auto_continue_queued":
      return t("自动续跑已排队");
    case "result_submitted":
      return t("提交执行结果");
    case "accepted":
      return t("验收通过");
    case "auto_accepted":
      return t("自动验收通过");
    case "auto_accept_fallback":
      return t("已回退人工验收");
    case "advice_forwarded":
      return t("已转交执行 Agent 核实助理意见");
    case "worktree_server_committed":
      return t("已由 MuseLink 在独立副本分支本地提交");
    case "result_acked":
      return t("Muse 已签收结果");
    case "revision_requested":
      return t("要求返工修改");
    case "escalated_to_user":
      return t("达到返工上限，转人工处理");
    case "handoff_limit_reached":
      return t("达到交接次数上限，转人工处理");
    case "cancelled":
      return t("已取消");
    case "expired":
      return t("审批已超时");
    case "timed_out":
      return t("执行已超时");
    case "worktree_merged":
      return t("副本已合并到主目录");
    case "worktree_discarded":
      return t("已清理隔离副本");
    case "worktree_preserved":
      return t("已保留原独立副本");
    case "handoff_created":
      return t("发起反向交接");
    case "moved":
      return t("已移动任务空间");
    case "archived":
      return t("已归档任务");
    case "restored":
      return t("已还原任务");
    case "space_restored":
      return t("已恢复任务空间");
    case "worker_overridden":
      return t("已改派执行工具");
    case "worker_released":
    case "claim_released":
    case "claim_requeued":
    case "requeued":
      return t("已释放认领，重新入队");
    case "worker_update":
      return t("Agent 进度更新");
    case "message_posted":
      return t("发送往来消息");
    case "muse_acked":
      return t("Muse 已签收");
    case "muse_result_submitted":
      return t("Muse 交回处理结果");
    case "waiting_dependencies":
      return t("等待前置任务完成");
    case "dependencies_satisfied":
      return t("前置依赖已就绪");
    case "blocked_by_dependency":
      return t("前置异常触发熔断");
    case "dependency_unblocked":
      return t("已解除前置熔断");
    case "host_restarted_while_active":
      return t("主机或应用重启，原会话可能已断开");
    case "claim_interrupted":
      return t("准备工作区时中断");
    case "revoked_by_token":
    case "revoked_all":
      return t("因令牌撤销而中止");
    default:
      return kind;
  }
}

export interface EventActorContext {
  museLabel?: string | null;
  tokenId?: string | null;
  workerLabel?: string | null;
  workerId?: string | null;
  workerKind?: string | null;
}

const KNOWN_WORKER_PREFIXES: Record<string, string> = {
  codex: "Codex",
  claude: "Claude Code",
  claude_code: "Claude Code",
  antigravity: "Antigravity",
  cursor: "Cursor",
  workbuddy: "WorkBuddy",
  codebuddy: "CodeBuddy",
  dsh: "DeepSeek Harness",
  omp: "Oh My Pi",
  opencode: "OpenCode",
  windsurf: "Windsurf",
  cline: "Cline",
};

export function formatEventActor(
  t: Translate,
  actor: string,
  context?: EventActorContext,
): string {
  const trimmed = actor.trim();
  if (!trimmed) return t("系统");
  if (trimmed === "desktop:local" || trimmed.startsWith("user:")) return t("你");
  if (trimmed.startsWith("remote:") || trimmed.startsWith("remote_web:")) return t("远程审批台");
  if (trimmed === "policy:auto_accept_when_clean") return t("自动验收策略");
  if (trimmed === "system" || trimmed.startsWith("system:")) return t("系统");
  if (trimmed.startsWith("muse:")) {
    const rest = trimmed.slice(5).trim();
    if (!rest) return context?.museLabel?.trim() || "Muse";
    if (context?.tokenId && rest === context.tokenId && context.museLabel?.trim()) {
      return context.museLabel.trim();
    }
    if (rest.startsWith("tok_")) return "Muse";
    return rest;
  }
  if (trimmed.startsWith("worker:")) {
    const rest = trimmed.slice(7).trim();
    if (context?.workerId && rest === context.workerId && context.workerLabel?.trim()) {
      return context.workerLabel.trim();
    }
    return rest || context?.workerLabel?.trim() || t("本机 Agent");
  }
  const colonIdx = trimmed.indexOf(":");
  if (colonIdx > 0) {
    const prefix = trimmed.slice(0, colonIdx).toLowerCase();
    const rest = trimmed.slice(colonIdx + 1).trim();
    if (context?.workerId && rest === context.workerId && context.workerLabel?.trim()) {
      return context.workerLabel.trim();
    }
    if (prefix in KNOWN_WORKER_PREFIXES) {
      if (context?.workerKind?.toLowerCase() === prefix && context.workerLabel?.trim()) {
        return context.workerLabel.trim();
      }
      return KNOWN_WORKER_PREFIXES[prefix];
    }
  }
  return trimmed;
}

/** 将后端事件中的标准内部标识转换为四语可读文案；未知内容交由 diagnostic 兜底 */
export function formatEventDetail(
  t: Translate,
  diagnostic: (text: string) => string,
  detail: string,
): string {
  const trimmed = detail.trim();
  switch (trimmed) {
    case "original":
      return t("恢复原定工具");
    case "claude":
      return "Claude Code";
    case "codex":
      return "Codex";
    case "antigravity":
      return "Antigravity";
    case "workbuddy":
      return "WorkBuddy";
    case "codebuddy":
      return "CodeBuddy";
    case "dsh":
      return "DeepSeek Harness";
    case "completed":
      return t("已完成");
    case "failed":
      return t("未能完成");
    case "workspace_mode=ManagedWorktree":
      return t("独立副本");
    case "workspace_mode=Inplace":
    case "workspace_mode=InPlace":
      return t("原目录修改");
    case "workspace_mode=ExternalWorktree":
      return t("外部工作副本");
    case "task timed out without worker activity":
      return t("任务超时未收到 Agent 活动，已自动结束。");
    case "cancelled by user":
      return t("已由用户取消");
    case "approval timed out":
      return t("超过确认时限，已自动过期");
    case "awaiting local or remote approval before delivery to Muse":
      return t("等待本地或远程确认后送达 Muse");
    case "concern":
      return t("存在偏差");
    case "caution":
      return t("需留意");
    case "support":
      return t("建议通过");
    case "queued unclaimed > 180s":
      return t("排队超过 3 分钟未被认领");
    default: {
      const stancePrefix = /^\[(concern|caution|support)\]\s*(.*)$/i.exec(trimmed);
      if (stancePrefix) {
        const stanceKey = stancePrefix[1].toLowerCase();
        const stanceText =
          stanceKey === "concern"
            ? t("存在偏差")
            : stanceKey === "caution"
              ? t("需留意")
              : t("建议通过");
        const rest = stancePrefix[2]?.trim();
        return rest ? `${stanceText} · ${rest}` : stanceText;
      }
      const reasonMap: Record<string, string> = {
        git_unavailable: t("未检测到可用 Git 仓库"),
        evidence_incomplete: t("Git 证据采集不完整"),
        uncommitted_changes_pending_finalization: t("存在未提交改动待人工定稿"),
        preexisting_dirty_baseline: t("仓库存在原有未提交改动"),
        drift_warnings_present: t("存在代码漂移警告"),
        sensitive_paths_touched: t("触及敏感路径"),
        out_of_scope_paths_touched: t("改动超出约定范围"),
        unverified_items_present: t("存在待验证项"),
        checklist_not_passed: t("自检清单存在未通过项"),
        irreversible_side_effects: t("存在不可逆副作用"),
      };
      if (trimmed && trimmed.split(",").every((part) => part.trim() in reasonMap)) {
        return trimmed
          .split(",")
          .map((part) => reasonMap[part.trim()])
          .join(" · ");
      }
      const handoffLimit = /^max handoffs \((\d+)\) reached; escalated to user$/i.exec(trimmed);
      if (handoffLimit) {
        return t("任务已达到最大交接次数上限（{0} 次），已暂停自动转手，请确认是否继续或人工介入。", handoffLimit[1]);
      }
      return diagnostic(detail);
    }
  }
}

/** 将后端终止/超时原因中的标准英文文案转换为四语展示 */
export function formatTerminalReason(
  t: Translate,
  diagnostic: (text: string) => string,
  reason: string,
): string {
  return formatEventDetail(t, diagnostic, reason);
}

/** 为待接取任务生成可直接粘贴到本机 Agent（Claude / Codex / Antigravity / Cursor）的精准接单指令 */
export function buildAgentPickupPrompt(
  language: Language,
  task: TaskDetailView,
  spaceLabel: string,
): string {
  const isResume = Boolean(
    task.previous_attempt ||
      task.auto_continue_pending ||
      (task.auto_continue_count ?? 0) > 0,
  );
  const worktreePreserved = Boolean(
    task.previous_attempt?.worktree_preserved ||
      (task.workspace_mode === "managed_worktree" &&
        task.worktree_branch &&
        !task.worktree_cleaned),
  );
  const hasNotes =
    Boolean(task.failed_attempts && task.failed_attempts.length > 0) ||
    Boolean(task.side_effects && task.side_effects.length > 0);
  const displayCode = formatTaskShortCode(task.short_code);
  const codePrefix = displayCode ? `${displayCode} ` : "";
  const cwdHint = task.effective_cwd || task.source_cwd;
  const targetWorker = task.effective_target_worker ?? task.spec.target_worker ?? null;
  const targetWorkerLabel = targetWorker ? targetWorkerMeta(targetWorker).label : null;
  const mustPlanFirst =
    Boolean(task.effective_require_plan_review ?? task.spec.require_plan_review) &&
    task.plan?.approved !== true;
  if (language === "en") {
    return [
      `Please claim and complete MuseLink task ${codePrefix}\`${task.task_id}\` ("${task.spec.title}") via the \`muselink\` MCP server.`,
      `- Space: ${spaceLabel}`,
      targetWorkerLabel && targetWorker
        ? `- Assigned tool: ${targetWorkerLabel} (must be claimed by a matching ${targetWorkerLabel} client with \`worker_kind: "${targetWorker}"\`; if you are not ${targetWorkerLabel}, do not call muselink_claim_task—tell the user this prompt was pasted into the wrong Agent or ask them to reassign it in MuseLink)`
        : null,
      cwdHint ? `- Working directory: ${cwdHint}` : null,
      mustPlanFirst
        ? "- PLAN-FIRST: `effective_require_plan_review` is true. Call `muselink_submit_plan` and wait for approval before editing files."
        : null,
      isResume
        ? worktreePreserved
          ? hasNotes
            ? "- Note: This task was handed off from a previous attempt with its isolated worktree preserved. After calling `muselink_claim_task`, inspect `previous_attempt`, `failed_attempts`, `side_effects`, and existing changes before continuing."
            : "- Note: This task was handed off from a previous attempt with its isolated worktree preserved. Inspect `previous_attempt` and existing changes after calling `muselink_claim_task` before continuing."
          : hasNotes
            ? "- Note: This task was handed off from a previous attempt. After calling `muselink_claim_task`, inspect `previous_attempt`, `failed_attempts`, `side_effects`, and verify the actual working directory and existing changes before continuing."
            : "- Note: This task was handed off from a previous attempt. After calling `muselink_claim_task`, inspect `previous_attempt` and verify the actual working directory and existing changes before continuing."
        : "- Call `muselink_claim_task` directly with this `task_id`, follow `effective_require_plan_review` (unless a plan is already approved) and `out_of_scope` boundaries, and report results via `muselink_submit_result`.",
      "- If a managed worktree sandbox blocks `git commit` (`index.lock`), do not release the task—keep verified edits and call `muselink_submit_result` directly.",
    ]
      .filter(Boolean)
      .join("\n");
  }
  if (language === "ja") {
    return [
      `\`muselink\` MCP サーバー経由で MuseLink タスク ${codePrefix}\`${task.task_id}\`（「${task.spec.title}」）を受注して進めてください。`,
      `- スペース: ${spaceLabel}`,
      targetWorkerLabel && targetWorker
        ? `- 指定ツール: ${targetWorkerLabel}（一致する ${targetWorkerLabel} クライアント専用です。受領時は \`worker_kind: "${targetWorker}"\` を渡してください。あなたが ${targetWorkerLabel} でない場合は muselink_claim_task を呼ばず、貼り付け先が違うこと、または MuseLink で担当ツールを変更できることをユーザーへ伝えてください）`
        : null,
      cwdHint ? `- 作業ディレクトリ: ${cwdHint}` : null,
      mustPlanFirst
        ? "- PLAN-FIRST: `effective_require_plan_review` が有効です。ファイル編集前に `muselink_submit_plan` を呼んで承認を待ってください。"
        : null,
      isResume
        ? worktreePreserved
          ? hasNotes
            ? "- 補足: 前任セッションからの引き継ぎタスクで、独立コピー（Worktree）の途中作業が保持されています。`muselink_claim_task` 後に `previous_attempt`、`failed_attempts`、`side_effects` と既存変更を確認してから続行してください。"
            : "- 補足: 前任セッションからの引き継ぎタスクで、独立コピー（Worktree）の途中作業が保持されています。`muselink_claim_task` 後に `previous_attempt` と既存変更を確認してから続行してください。"
          : hasNotes
            ? "- 補足: 前任セッションからの引き継ぎタスクです。`muselink_claim_task` 後に `previous_attempt`、`failed_attempts`、`side_effects`、および実際の作業ディレクトリと既存変更を確認してから続行してください。"
            : "- 補足: 前任セッションからの引き継ぎタスクです。`muselink_claim_task` 後に `previous_attempt` と実際の作業ディレクトリ・既存変更を確認してから続行してください。"
        : "- この `task_id` を指定して `muselink_claim_task` を呼び出し、`effective_require_plan_review`（承認済みプランがない場合）と `out_of_scope` の境界を守って完了後に `muselink_submit_result` で報告してください。",
      "- 独立コピー（Worktree）のサンドボックスで `git commit`（`index.lock`）が拒否された場合はタスクを解放せず、検証済みの変更を残してそのまま `muselink_submit_result` を呼び出してください。",
    ]
      .filter(Boolean)
      .join("\n");
  }
  if (language === "ko") {
    return [
      `\`muselink\` MCP 서버를 통해 MuseLink 작업 ${codePrefix}\`${task.task_id}\`("${task.spec.title}")을 수락하고 진행해 주세요.`,
      `- 스페이스: ${spaceLabel}`,
      targetWorkerLabel && targetWorker
        ? `- 지정 도구: ${targetWorkerLabel}(일치하는 ${targetWorkerLabel} 클라이언트 전용이며 수령 시 \`worker_kind: "${targetWorker}"\`를 전달하세요. 본인이 ${targetWorkerLabel}가 아니라면 muselink_claim_task를 호출하지 말고, 잘못된 Agent 창에 붙여넣었거나 MuseLink에서 도구를 변경해야 한다고 사용자에게 알려 주세요)`
        : null,
      cwdHint ? `- 작업 디렉터리: ${cwdHint}` : null,
      mustPlanFirst
        ? "- PLAN-FIRST: `effective_require_plan_review`가 활성화되어 있습니다. 파일 수정 전에 `muselink_submit_plan`을 호출해 승인을 기다리세요."
        : null,
      isResume
        ? worktreePreserved
          ? hasNotes
            ? "- 참고: 이전 세션에서 인계된 작업이며 독립 복사본(Worktree)의 기존 변경 사항이 유지되어 있습니다. `muselink_claim_task` 호출 후 `previous_attempt`, `failed_attempts`, `side_effects`와 현재 변경분을 확인하고 이어서 완료해 주세요."
            : "- 참고: 이전 세션에서 인계된 작업이며 독립 복사본(Worktree)의 기존 변경 사항이 유지되어 있습니다. `muselink_claim_task` 호출 후 `previous_attempt`와 현재 변경분을 확인하고 이어서 완료해 주세요."
          : hasNotes
            ? "- 참고: 이전 세션에서 인계된 작업입니다. `muselink_claim_task` 호출 후 `previous_attempt`, `failed_attempts`, `side_effects`와 실제 작업 디렉터리의 기존 변경분을 확인하고 이어서 완료해 주세요."
            : "- 참고: 이전 세션에서 인계된 작업입니다. `muselink_claim_task` 호출 후 `previous_attempt`와 실제 작업 디렉터리의 기존 변경분을 확인하고 이어서 완료해 주세요."
        : "- 이 `task_id`로 바로 `muselink_claim_task`를 호출하고 `effective_require_plan_review`(승인된 계획이 없는 경우)와 `out_of_scope` 경계를 지켜 완료 후 `muselink_submit_result`로 보고해 주세요.",
      "- 독립 복사본(Worktree) 샌드박스에서 `git commit`(`index.lock`)이 차단되면 작업을 해제하지 말고 검증된 변경 사항을 유지한 채 바로 `muselink_submit_result`를 호출하세요.",
    ]
      .filter(Boolean)
      .join("\n");
  }
  return [
    `请通过 \`muselink\` MCP 接取并完成 MuseLink 任务 ${codePrefix}\`${task.task_id}\`（「${task.spec.title}」）。`,
    `- 所属空间：${spaceLabel}`,
    targetWorkerLabel && targetWorker
      ? `- 指定执行工具：${targetWorkerLabel}（仅限 ${targetWorkerLabel} 客户端认领，认领时 \`worker_kind\` 请传 \`"${targetWorker}"\`；如果你不是 ${targetWorkerLabel}，请不要调用 muselink_claim_task，直接提醒用户发错了窗口或到 MuseLink 改派执行工具）`
      : null,
    cwdHint ? `- 目标目录：${cwdHint}` : null,
    mustPlanFirst
      ? "- PLAN-FIRST：`effective_require_plan_review` 为 true；修改文件前请先调用 `muselink_submit_plan` 并等待确认通过。"
      : null,
    isResume
      ? worktreePreserved
        ? hasNotes
          ? "- 说明：这是前任会话交接的任务，已保留原有独立副本与未完成改动；请先调用 `muselink_claim_task` 查看 `previous_attempt`、`failed_attempts`、`side_effects`、历史往来消息与现有变更再继续完成。"
          : "- 说明：这是前任会话交接的任务，已保留原有独立副本与未完成改动；请先调用 `muselink_claim_task` 查看 `previous_attempt`、历史往来消息与现有变更再继续完成。"
        : hasNotes
          ? "- 说明：这是前任会话交接的任务；请先调用 `muselink_claim_task` 查看 `previous_attempt`、`failed_attempts`、`side_effects`、历史往来消息，并核对实际工作目录与已有改动后再继续完成。"
          : "- 说明：这是前任会话交接的任务；请先调用 `muselink_claim_task` 查看 `previous_attempt`、历史往来消息，并核对实际工作目录与已有改动后再继续完成。"
      : "- 请直接传入此 `task_id` 调用 `muselink_claim_task`，遵守 `effective_require_plan_review`（若已有批准方案则无需重复提交）与 `out_of_scope` 边界，完成后调用 `muselink_submit_result` 提交结果。",
    "- 若独立副本（Worktree）中沙箱拦截 `git commit`（`index.lock`），请勿释放任务，保留已验证的修改直接调用 `muselink_submit_result`。",
  ]
    .filter(Boolean)
    .join("\n");
}

/** 为指定任务空间生成按空间范围接单的精准指令，避免跨空间混接无关任务 */
export function buildSpacePickupPrompt(
  language: Language,
  spaceId: string,
  spaceLabel: string,
): string {
  if (language === "en") {
    return [
      `Please check queued MuseLink tasks in space "${spaceLabel}" (\`space_id: "${spaceId}"\`) via the \`muselink\` MCP server.`,
      `- Call \`muselink_list_tasks\` with \`space_id: "${spaceId}"\` and \`status: "queued"\`.`,
      "- Pick one ready task at a time via `muselink_claim_task`, follow its `out_of_scope` and `require_plan_review` rules, and report results via `muselink_submit_result`.",
    ].join("\n");
  }
  if (language === "ja") {
    return [
      `\`muselink\` MCP サーバー経由でスペース「${spaceLabel}」（\`space_id: "${spaceId}"\`）の受注待ちタスクを確認してください。`,
      `- \`space_id: "${spaceId}"\`・\`status: "queued"\` を指定して \`muselink_list_tasks\` を呼び出してください。`,
      "- 実行可能なタスクを 1 件ずつ `muselink_claim_task` で受注し、境界と計画確認ルールを守って `muselink_submit_result` で完了報告してください。",
    ].join("\n");
  }
  if (language === "ko") {
    return [
      `\`muselink\` MCP 서버를 통해 스페이스 "${spaceLabel}"(\`space_id: "${spaceId}"\`)의 대기 작업을 확인해 주세요.`,
      `- \`space_id: "${spaceId}"\`, \`status: "queued"\` 조건으로 \`muselink_list_tasks\`를 호출하세요.`,
      "- 준비된 작업을 하나씩 `muselink_claim_task`로 수락하고 경계와 계획 검토 규칙을 지켜 `muselink_submit_result`로 제출해 주세요.",
    ].join("\n");
  }
  return [
    `请通过 \`muselink\` MCP 查看空间「${spaceLabel}」（\`space_id: "${spaceId}"\`）中已就绪的待接任务。`,
    `- 调用 \`muselink_list_tasks\` 时请传入 \`space_id: "${spaceId}"\` 与 \`status: "queued"\`，只处理此空间内的任务。`,
    "- 按顺序一次认领一条任务（`muselink_claim_task`），遵守 `require_plan_review` 与 `out_of_scope` 边界，完成后通过 `muselink_submit_result` 提交。",
  ].join("\n");
}

/** 为失败 / 超时 / 需人工介入的任务生成结构化排障提示词（分别面向 Muse 或本机 Agent） */
export function buildTroubleshootPrompt(
  language: Language,
  task: TaskDetailView,
  spaceLabel: string,
  target: "muse" | "agent",
  statusLabel: string,
  reasonText: string,
): string {
  const cwdHint = task.effective_cwd || task.source_cwd;
  const workerLabel =
    task.worker?.worker_name ?? task.worker?.worker_kind ?? null;
  const failedRuns = (task.latest_result?.verification_runs ?? [])
    .filter((run) => run.exit_code !== 0)
    .slice(0, 3)
    .map((run) => `\`${run.command}\` (exit ${run.exit_code})`);
  const recentEvents = task.events
    .slice(-5)
    .map((ev) => `#${ev.seq} ${ev.kind}${ev.detail ? `: ${ev.detail}` : ""}`);

  if (language === "en") {
    const intro =
      target === "muse"
        ? `MuseLink task \`${task.task_id}\` ("${task.spec.title}") ended in status "${statusLabel}". Please help diagnose the root cause and decide whether to adjust the requirements/plan or dispatch a follow-up task.`
        : `MuseLink task \`${task.task_id}\` ("${task.spec.title}") ended in status "${statusLabel}". Please inspect the local workspace, diagnose the root cause, and propose or prepare a fix.`;
    return [
      intro,
      `- Space: ${spaceLabel} (\`${task.space_id}\`)`,
      `- Status: ${statusLabel} (\`${task.status}\`)`,
      workerLabel ? `- Last worker: ${workerLabel}` : null,
      cwdHint ? `- Working directory: ${cwdHint}` : null,
      task.worktree_branch && !task.worktree_cleaned
        ? `- Preserved worktree branch: \`${task.worktree_branch}\``
        : null,
      reasonText ? `- Failure / stop reason: ${reasonText}` : null,
      failedRuns.length > 0 ? `- Failed checks: ${failedRuns.join("; ")}` : null,
      recentEvents.length > 0
        ? `- Recent events:\n${recentEvents.map((e) => `  - ${e}`).join("\n")}`
        : null,
    ]
      .filter(Boolean)
      .join("\n");
  }

  if (language === "ja") {
    const intro =
      target === "muse"
        ? `MuseLink タスク \`${task.task_id}\`（「${task.spec.title}」）が「${statusLabel}」になりました。原因の切り分けと、要件の見直し・再割り当てが必要か判断を手伝ってください。`
        : `MuseLink タスク \`${task.task_id}\`（「${task.spec.title}」）が「${statusLabel}」になりました。ローカル環境と作業ディレクトリを確認して原因を特定し、修正方針を提示してください。`;
    return [
      intro,
      `- スペース: ${spaceLabel}（\`${task.space_id}\`）`,
      `- 状態: ${statusLabel}（\`${task.status}\`）`,
      workerLabel ? `- 担当 Agent: ${workerLabel}` : null,
      cwdHint ? `- 作業ディレクトリ: ${cwdHint}` : null,
      task.worktree_branch && !task.worktree_cleaned
        ? `- 保持中の独立ブランチ: \`${task.worktree_branch}\``
        : null,
      reasonText ? `- エラー / 停止理由: ${reasonText}` : null,
      failedRuns.length > 0 ? `- 失敗した検証コマンド: ${failedRuns.join("; ")}` : null,
      recentEvents.length > 0
        ? `- 直近イベント:\n${recentEvents.map((e) => `  - ${e}`).join("\n")}`
        : null,
    ]
      .filter(Boolean)
      .join("\n");
  }

  if (language === "ko") {
    const intro =
      target === "muse"
        ? `MuseLink 작업 \`${task.task_id}\`("${task.spec.title}")가 "${statusLabel}" 상태로 종료되었습니다. 원인을 진단하고 요구사항 조정이나 재할당이 필요한지 판단해 주세요.`
        : `MuseLink 작업 \`${task.task_id}\`("${task.spec.title}")가 "${statusLabel}" 상태로 종료되었습니다. 로컬 작업 디렉터리와 오류 내용을 확인해 근본 원인을 진단하고 해결 방안을 제시해 주세요.`;
    return [
      intro,
      `- 스페이스: ${spaceLabel}(\`${task.space_id}\`)`,
      `- 상태: ${statusLabel}(\`${task.status}\`)`,
      workerLabel ? `- 실행 Agent: ${workerLabel}` : null,
      cwdHint ? `- 작업 디렉터리: ${cwdHint}` : null,
      task.worktree_branch && !task.worktree_cleaned
        ? `- 유지 중인 독립 브랜치: \`${task.worktree_branch}\``
        : null,
      reasonText ? `- 실패 / 중단 사유: ${reasonText}` : null,
      failedRuns.length > 0 ? `- 실패한 검증 명령: ${failedRuns.join("; ")}` : null,
      recentEvents.length > 0
        ? `- 최근 이벤트:\n${recentEvents.map((e) => `  - ${e}`).join("\n")}`
        : null,
    ]
      .filter(Boolean)
      .join("\n");
  }

  const intro =
    target === "muse"
      ? `MuseLink 任务 \`${task.task_id}\`（「${task.spec.title}」）当前状态为「${statusLabel}」。请帮我排查根因，并判断是否需要调整任务要求、补充条件或重新派发。`
      : `MuseLink 任务 \`${task.task_id}\`（「${task.spec.title}」）当前状态为「${statusLabel}」。请结合本机目录与报错现场排查根因，并给出修复方案或继续处理建议。`;
  return [
    intro,
    `- 所属空间：${spaceLabel}（\`${task.space_id}\`）`,
    `- 当前状态：${statusLabel}（\`${task.status}\`）`,
    workerLabel ? `- 执行 Agent：${workerLabel}` : null,
    cwdHint ? `- 目标目录：${cwdHint}` : null,
    task.worktree_branch && !task.worktree_cleaned
      ? `- 保留的独立副本分支：\`${task.worktree_branch}\``
      : null,
    reasonText ? `- 失败 / 终止原因：${reasonText}` : null,
    failedRuns.length > 0 ? `- 失败的验证命令：${failedRuns.join("；")}` : null,
    recentEvents.length > 0
      ? `- 最近事件记录：\n${recentEvents.map((e) => `  - ${e}`).join("\n")}`
      : null,
  ]
    .filter(Boolean)
    .join("\n");
}

/** 为已拒绝的任务生成反馈模板，方便用户粘贴给派发方说明拒绝原因与调整建议 */
export function buildRejectionFeedbackPrompt(
  language: Language,
  task: TaskDetailView,
  spaceLabel: string,
): string {
  const cwdHint = task.spec.root
    ? task.spec.cwd && task.spec.cwd !== "."
      ? `${task.spec.root}/${task.spec.cwd}`
      : task.spec.root
    : task.effective_cwd || task.source_cwd;
  const rawGoal = task.spec.goal.trim().replace(/\s+/g, " ");
  const goalPreview = rawGoal.length > 260 ? `${rawGoal.slice(0, 260)}…` : rawGoal;

  if (language === "en") {
    return [
      `I rejected MuseLink task \`${task.task_id}\` ("${task.spec.title}").`,
      `- Space: ${spaceLabel} (\`${task.space_id}\`)`,
      cwdHint ? `- Target directory: ${cwdHint}` : null,
      goalPreview ? `- Original goal: ${goalPreview}` : null,
      "- Rejection reason / requested adjustments: ",
    ]
      .filter(Boolean)
      .join("\n");
  }

  if (language === "ja") {
    return [
      `MuseLink タスク \`${task.task_id}\`（「${task.spec.title}」）を却下しました。`,
      `- スペース: ${spaceLabel}（\`${task.space_id}\`）`,
      cwdHint ? `- 対象ディレクトリ: ${cwdHint}` : null,
      goalPreview ? `- 元のタスク目標: ${goalPreview}` : null,
      "- 却下理由 / 修正してほしい点: ",
    ]
      .filter(Boolean)
      .join("\n");
  }

  if (language === "ko") {
    return [
      `MuseLink 작업 \`${task.task_id}\`("${task.spec.title}")을 거절했습니다.`,
      `- 스페이스: ${spaceLabel}(\`${task.space_id}\`)`,
      cwdHint ? `- 대상 디렉터리: ${cwdHint}` : null,
      goalPreview ? `- 원래 작업 목표: ${goalPreview}` : null,
      "- 거절 사유 / 수정 요청 사항: ",
    ]
      .filter(Boolean)
      .join("\n");
  }

  return [
    `我刚刚拒绝了 MuseLink 任务 \`${task.task_id}\`（「${task.spec.title}」）。`,
    `- 所属空间：${spaceLabel}（\`${task.space_id}\`）`,
    cwdHint ? `- 目标目录：${cwdHint}` : null,
    goalPreview ? `- 原任务目标：${goalPreview}` : null,
    "- 拒绝原因 / 调整建议：",
  ]
    .filter(Boolean)
    .join("\n");
}

/** 合并独立副本回主目录失败（脏工作区或 Git 冲突）时，生成可直接粘贴给本机 Agent 的排障/合入指令 */
export function buildMergeConflictPrompt(
  language: Language,
  task: TaskDetailView,
  spaceLabel: string,
  errorDetail: string,
): string {
  const sourceDir = task.source_cwd || task.effective_cwd;
  const branch = task.worktree_branch ?? "";
  if (language === "en") {
    return [
      `Merging MuseLink task \`${task.task_id}\` ("${task.spec.title}") back into the main project directory failed.`,
      `- Space: ${spaceLabel}`,
      sourceDir ? `- Main project directory: ${sourceDir}` : null,
      branch ? `- Isolated worktree branch: \`${branch}\`` : null,
      errorDetail ? `- Git error: ${errorDetail}` : null,
      "- Please inspect the working tree status and branch diff safely without discarding unrelated local edits, resolve the conflict cleanly, verify tests pass, and report back. After merging manually, click Merge once more in MuseLink to sync the merged status.",
    ]
      .filter(Boolean)
      .join("\n");
  }
  if (language === "ja") {
    return [
      `MuseLink タスク \`${task.task_id}\`（「${task.spec.title}」）の独立コピーをメインディレクトリへ統合しようとして失敗しました。`,
      `- スペース: ${spaceLabel}`,
      sourceDir ? `- メインプロジェクト: ${sourceDir}` : null,
      branch ? `- 独立コピーのブランチ: \`${branch}\`` : null,
      errorDetail ? `- Git エラー: ${errorDetail}` : null,
      "- 既存の未コミット変更を失わないよう作業ツリーと差分を確認し、競合を安全に解消してテスト通過を確認してください。手動で統合した後は、MuseLink でもう一度統合ボタンを押すと状態が同期されます。",
    ]
      .filter(Boolean)
      .join("\n");
  }
  if (language === "ko") {
    return [
      `MuseLink 작업 \`${task.task_id}\`("${task.spec.title}")의 독립 복사본을 메인 디렉터리에 병합하는 중 실패했습니다.`,
      `- 스페이스: ${spaceLabel}`,
      sourceDir ? `- 메인 프로젝트 디렉터리: ${sourceDir}` : null,
      branch ? `- 독립 복사본 브랜치: \`${branch}\`` : null,
      errorDetail ? `- Git 오류: ${errorDetail}` : null,
      "- 관련 없는 로컬 수정 사항을 유실하지 않도록 작업 트리 상태와 차이를 확인한 뒤 충돌을 안전하게 해결하고 테스트를 검증해 주세요. 수동 병합이 끝나면 MuseLink에서 병합 버튼을 한 번 더 눌러 상태를 동기화할 수 있습니다.",
    ]
      .filter(Boolean)
      .join("\n");
  }
  return [
    `将 MuseLink 任务 \`${task.task_id}\`（「${task.spec.title}」）的独立副本合并回原项目主目录时遇到冲突或未提交改动，合并未完成。`,
    `- 所属空间：${spaceLabel}`,
    sourceDir ? `- 原项目主目录：${sourceDir}` : null,
    branch ? `- 独立副本分支：\`${branch}\`` : null,
    errorDetail ? `- 实际报错：${errorDetail}` : null,
    "- 请在不丢失我原有本地修改的前提下，先检查主目录 git 状态与分支差异，安全解决合并冲突并验证通过；手工合并完成后，回到 MuseLink 再点一次合并即可同步状态。",
  ]
    .filter(Boolean)
    .join("\n");
}

const RECOMMENDATION_TEXT_RE = /\brecommended\b|推荐|おすすめ|추천/i;

export interface OrderedClarificationOption {
  label: string;
  originalIndex: number;
  recommended: boolean;
  showRecommendedBadge: boolean;
}

/** 按推荐优先顺序排列追问选项；若未指定 recommended_index 则保持 Agent 传入顺序 */
export function orderClarificationOptions(
  options: string[],
  recommendedIndex?: number | null,
): OrderedClarificationOption[] {
  const validRec =
    typeof recommendedIndex === "number" &&
    Number.isInteger(recommendedIndex) &&
    recommendedIndex >= 0 &&
    recommendedIndex < options.length
      ? recommendedIndex
      : null;
  const ordered =
    validRec !== null && validRec > 0
      ? [
          { label: options[validRec], originalIndex: validRec, recommended: true },
          ...options
            .map((label, i) => ({ label, originalIndex: i, recommended: false }))
            .filter((item) => item.originalIndex !== validRec),
        ]
      : options.map((label, i) => ({
          label,
          originalIndex: i,
          recommended: validRec === i,
        }));
  return ordered.map((item) => ({
    ...item,
    showRecommendedBadge: item.recommended && !RECOMMENDATION_TEXT_RE.test(item.label),
  }));
}

/** 平台感知的回收站 / 废纸篓称谓（macOS 使用废纸篓，Windows/Linux 使用回收站） */
export function trashCopy(t: Translate, platform?: string | null) {
  const isMac = platform === "macos";
  return {
    isMac,
    moveShort: isMac ? t("移至废纸篓") : t("移至回收站"),
    moveSystem: isMac ? t("移至系统废纸篓") : t("移至系统回收站"),
    moveAllShort: isMac ? t("全部移至废纸篓") : t("全部移至回收站"),
    movingStatus: isMac ? t("正在移至系统废纸篓") : t("正在移至系统回收站"),
    movedWithBytes: (size: string) =>
      isMac ? t("已移至系统废纸篓（释放 {0}）", size) : t("已移至系统回收站（释放 {0}）", size),
    movedWithPatch: (size: string) =>
      isMac
        ? t("已移至系统废纸篓（含未合并代码补丁，释放 {0}）", size)
        : t("已移至系统回收站（含未合并代码补丁，释放 {0}）", size),
    confirmTaskTitle: isMac ? t("将此任务移至系统废纸篓？") : t("将此任务移至系统回收站？"),
    confirmTaskDesc: isMac
      ? t("任务记录与交接文件将移入系统废纸篓（可随时找回），审计日志不受影响。")
      : t("任务记录与交接文件将移入系统回收站（可随时找回），审计日志不受影响。"),
    unmergedPatchNote: isMac
      ? t("该副本还有未合并的代码改动。清理前会先将改动备份为补丁文件，一并放进系统废纸篓；如果包含新建文件、图片或其他无法打包的内容，会自动停止清理并保留副本，不会丢失文件。")
      : t("该副本还有未合并的代码改动。清理前会先将改动备份为补丁文件，一并放进系统回收站；如果包含新建文件、图片或其他无法打包的内容，会自动停止清理并保留副本，不会丢失文件。"),
    confirmSpaceTitle: isMac
      ? t("将此已归档空间移至系统废纸篓？")
      : t("将此已归档空间移至系统回收站？"),
    confirmSpaceDesc: isMac
      ? t("此空间下的已归档任务记录与交接文件将移入系统废纸篓（可随时找回）。含未合并代码副本的任务会自动跳过保护。")
      : t("此空间下的已归档任务记录与交接文件将移入系统回收站（可随时找回）。含未合并代码副本的任务会自动跳过保护。"),
    confirmPurgeTitle: t("清空全部已归档协作？"),
    confirmPurgeDesc: isMac
      ? t("所有已归档空间与任务的记录及交接文件将移入系统废纸篓（可随时找回）。含未合并代码副本的任务会自动跳过保护。")
      : t("所有已归档空间与任务的记录及交接文件将移入系统回收站（可随时找回）。含未合并代码副本的任务会自动跳过保护。"),
    purgedSuccess: (count: number, size: string) =>
      isMac
        ? t("已将 {0} 条归档任务移至系统废纸篓（释放 {1}）", count, size)
        : t("已将 {0} 条归档任务移至系统回收站（释放 {1}）", count, size),
    archiveFooterHint: isMac
      ? t("移至系统废纸篓可随时找回；批量清空会自动跳过含未合并改动的任务。")
      : t("移至系统回收站可随时找回；批量清空会自动跳过含未合并改动的任务。"),
  };
}

/** 逆向交接确认发送后，生成可粘贴到 Muse 对话中的提醒，让 Muse 去读取并交回结果 */
export function buildMuseHandoffNotice(language: Language, task: TaskDetailView): string {
  const id = task.task_id;
  const title = task.spec.title.replace(/\s+/g, " ").trim() || id;
  const displayCode = formatTaskShortCode(task.short_code);
  const codeSegment = displayCode ? ` ${displayCode}` : "";
  if (language === "en") {
    return `A reverse handoff${codeSegment} "${title}" (task_id: ${id}) has arrived in MuseLink. Read it with GET /agent/v1/agent-tasks/${id}, do the work, and return the result with POST /agent/v1/agent-tasks/${id}/muse-result.`;
  }
  if (language === "ja") {
    return `MuseLink に逆引き継ぎ${codeSegment}「${title}」（task_id: ${id}）が届いています。GET /agent/v1/agent-tasks/${id} で本文を読んで対応し、終わったら POST /agent/v1/agent-tasks/${id}/muse-result で結果を返してください。`;
  }
  if (language === "ko") {
    return `MuseLink에 역방향 인계${codeSegment} 「${title}」(task_id: ${id})가 도착했습니다. GET /agent/v1/agent-tasks/${id}로 본문을 읽고 처리한 뒤, POST /agent/v1/agent-tasks/${id}/muse-result로 결과를 돌려주세요.`;
  }
  return `MuseLink 收到了反向交接${codeSegment}「${title}」（task_id: ${id}）。请用 GET /agent/v1/agent-tasks/${id} 读取正文并处理，完成后用 POST /agent/v1/agent-tasks/${id}/muse-result 交回结果。`;
}

const STANCE_PRIORITY: Record<AdviceStance, number> = {
  concern: 3,
  caution: 2,
  support: 1,
};

export interface PartitionedTaskAdvices {
  /** 针对当前阶段最新一轮提交的有效预审意见（按风险等级 concern > caution > support 降序排列） */
  current: AssistantAdvice[];
  /** 跨阶段历史意见，或执行方在该意见之后已重新提交新一轮方案/结果的往轮意见（按时间倒序排列） */
  historical: Array<{ advice: AssistantAdvice; supersededByResubmit: boolean }>;
  /** 当前有效意见中的最高风险立场 */
  highestStance: AdviceStance | null;
}

/**
 * 将任务的预审意见切分为「本轮有效意见」与「往轮/跨阶段历史意见」：
 * - 若意见的 `task_status` 与当前状态不同，归入历史；
 * - 若当前处于 `awaiting_plan_review` 或 `awaiting_review`，且意见创建时间严格早于最新方案/结果的 `submitted_at`，
 *   说明执行 Agent 已提交新一轮版本回应，旧意见自动降级归入往轮历史（避免旧红灯持续误导）。
 */
export function partitionTaskAdvices(
  task: Pick<TaskDetailView, "status" | "assistant_advices" | "plan" | "latest_result">,
): PartitionedTaskAdvices {
  const advices = task.assistant_advices ?? [];
  if (advices.length === 0) {
    return { current: [], historical: [], highestStance: null };
  }

  const activeSubmissionIso =
    task.status === "awaiting_plan_review"
      ? task.plan?.submitted_at
      : task.status === "awaiting_review"
        ? task.latest_result?.submitted_at
        : null;
  const submissionMs = activeSubmissionIso ? Date.parse(activeSubmissionIso) : Number.NaN;

  const currentWithIdx: Array<{ advice: AssistantAdvice; idx: number }> = [];
  const historical: Array<{ advice: AssistantAdvice; supersededByResubmit: boolean }> = [];

  advices.forEach((advice, idx) => {
    const matchesStage = !advice.task_status || advice.task_status === task.status;
    if (!matchesStage) {
      historical.push({ advice, supersededByResubmit: false });
      return;
    }
    const adviceMs = Date.parse(advice.created_at);
    const supersededByResubmit =
      Number.isFinite(submissionMs) &&
      Number.isFinite(adviceMs) &&
      adviceMs < submissionMs;
    if (supersededByResubmit) {
      historical.push({ advice, supersededByResubmit: true });
      return;
    }
    currentWithIdx.push({ advice, idx });
  });

  currentWithIdx.sort((a, b) => {
    const diff = STANCE_PRIORITY[b.advice.stance] - STANCE_PRIORITY[a.advice.stance];
    if (diff !== 0) return diff;
    return b.idx - a.idx;
  });

  historical.sort((a, b) => {
    const stageSame = (a.advice.task_status ?? "") === (b.advice.task_status ?? "");
    if (stageSame && a.supersededByResubmit === b.supersededByResubmit) {
      const stanceDiff =
        STANCE_PRIORITY[b.advice.stance] - STANCE_PRIORITY[a.advice.stance];
      if (stanceDiff !== 0) return stanceDiff;
    }
    return Date.parse(b.advice.created_at) - Date.parse(a.advice.created_at);
  });
  const current = currentWithIdx.map((item) => item.advice);
  const highestStance = current.length > 0 ? current[0].stance : null;
  return { current, historical, highestStance };
}

export interface ActiveAdviceEvalContext {
  evalCount: number;
  maxEvals: number;
  forwardedSummary: string;
}

/**
 * 检测当前任务是否正处于「转交执行 Agent 核实预审疑点」的运行轮次中：
 * 当状态为 `planning` 或 `running`，且最近一次 `advice_forwarded` 事件晚于最近一次 `plan_submitted`/`result_submitted` 时返回。
 */
export function getActiveAdviceEvalContext(
  task: Pick<TaskDetailView, "status" | "advice_eval_count" | "events" | "assistant_advices">,
): ActiveAdviceEvalContext | null {
  if (task.status !== "planning" && task.status !== "running") return null;
  const events = task.events ?? [];
  let lastForwardSeq = -1;
  let lastForwardDetail = "";
  let lastSubmitSeq = -1;
  for (const ev of events) {
    if (ev.kind === "advice_forwarded" && ev.seq > lastForwardSeq) {
      lastForwardSeq = ev.seq;
      lastForwardDetail = (ev.detail ?? "").trim();
    } else if (
      (ev.kind === "plan_submitted" || ev.kind === "result_submitted") &&
      ev.seq > lastSubmitSeq
    ) {
      lastSubmitSeq = ev.seq;
    }
  }
  if (lastForwardSeq <= 0 || lastForwardSeq < lastSubmitSeq) return null;
  const latestAdviceSummary =
    (task.assistant_advices ?? [])[Math.max(0, (task.assistant_advices?.length ?? 1) - 1)]?.summary?.trim() ?? "";
  return {
    evalCount: Math.max(1, task.advice_eval_count ?? 1),
    maxEvals: 6,
    forwardedSummary: lastForwardDetail || latestAdviceSummary,
  };
}

/**
 * 生成面向云端 Muse 的极简、低 Token 增量对齐提示词（不塞整份 Diff，仅传任务锚点、当前轮次结论与改动文件清单），
 * 用于「主人让 Muse 看看本机 Agent 的最新方案/解释并对齐意见」场景。
 */
export function buildMuseAlignmentPrompt(
  language: Language,
  task: TaskDetailView,
  spaceLabel: string,
): string {
  const code = formatTaskShortCode(task.short_code);
  const codePrefix = code ? `${code} ` : "";
  const workerName =
    task.worker?.worker_name ??
    task.worker?.worker_kind ??
    (task.effective_target_worker ? targetWorkerMeta(task.effective_target_worker).label : null) ??
    "Agent";
  const isPlan = task.status === "awaiting_plan_review" && Boolean(task.plan);
  const round = isPlan ? (task.plan?.revision ?? 1) : (task.latest_result?.revision ?? Math.max(1, task.revision));
  const rawSummary = ((isPlan ? task.plan?.summary : task.latest_result?.summary) ?? "")
    .trim()
    .replace(/\s+/g, " ");
  const summarySnippet = rawSummary.length > 320 ? `${rawSummary.slice(0, 320)}…` : rawSummary;
  const files = isPlan
    ? (task.plan?.files_to_touch ?? []).slice(0, 8)
    : (task.latest_result?.git_evidence.task_changed_files ?? []).slice(0, 8);
  const sensitive = task.latest_result?.git_evidence.sensitive_paths_touched ?? [];
  const outOfScope = task.latest_result?.git_evidence.out_of_scope_paths_touched ?? [];
  const endpoint = isPlan
    ? `GET /agent/v1/agent-tasks/${task.task_id}`
    : `GET /agent/v1/agent-tasks/${task.task_id}/result`;

  if (language === "en") {
    return [
      `Please review ${workerName}'s latest ${isPlan ? "plan" : "delivery"} on MuseLink task ${codePrefix}\`${task.task_id}\` ("${task.spec.title}", space: ${spaceLabel}, round ${round}).`,
      summarySnippet ? `- ${workerName} summary: ${summarySnippet}` : null,
      files.length > 0 ? `- Files (${files.length}): ${files.join(", ")}` : null,
      sensitive.length > 0 ? `- Sensitive paths touched: ${sensitive.join(", ")}` : null,
      outOfScope.length > 0 ? `- Out-of-scope paths touched: ${outOfScope.join(", ")}` : null,
      `- Inspect via \`${endpoint}\` if needed, and share your updated assessment or next action.`,
    ]
      .filter(Boolean)
      .join("\n");
  }
  if (language === "ja") {
    return [
      `MuseLink タスク ${codePrefix}\`${task.task_id}\`（「${task.spec.title}」、スペース: ${spaceLabel}、第 ${round} 回）に対する ${workerName} の最新${isPlan ? "計画" : "提出結果"}を確認してください。`,
      summarySnippet ? `- ${workerName} の要約: ${summarySnippet}` : null,
      files.length > 0 ? `- 対象ファイル (${files.length}): ${files.join(", ")}` : null,
      sensitive.length > 0 ? `- 機密パス変更: ${sensitive.join(", ")}` : null,
      outOfScope.length > 0 ? `- 範囲外パス変更: ${outOfScope.join(", ")}` : null,
      `- 必要に応じて \`${endpoint}\` を参照し、見解の更新または次の対応を教えてください。`,
    ]
      .filter(Boolean)
      .join("\n");
  }
  if (language === "ko") {
    return [
      `MuseLink 작업 ${codePrefix}\`${task.task_id}\`("${task.spec.title}", 스페이스: ${spaceLabel}, ${round}차)에 대한 ${workerName}의 최신 ${isPlan ? "계획" : "제출 결과"}를 확인해 주세요.`,
      summarySnippet ? `- ${workerName} 요약: ${summarySnippet}` : null,
      files.length > 0 ? `- 변경 파일 (${files.length}): ${files.join(", ")}` : null,
      sensitive.length > 0 ? `- 민감 경로 포함: ${sensitive.join(", ")}` : null,
      outOfScope.length > 0 ? `- 범위 외 경로 포함: ${outOfScope.join(", ")}` : null,
      `- 필요 시 \`${endpoint}\`로 세부 정보를 확인하고 업데이트된 검토 의견이나 다음 조치를 알려 주세요.`,
    ]
      .filter(Boolean)
      .join("\n");
  }
  return [
    `请查看 MuseLink 任务 ${codePrefix}\`${task.task_id}\`（「${task.spec.title}」，空间：${spaceLabel}，第 ${round} 轮）中 ${workerName} 的最新${isPlan ? "方案" : "交付说明"}并帮我核对意见：`,
    summarySnippet ? `- ${workerName} 说明摘要：${summarySnippet}` : null,
    files.length > 0 ? `- 涉及文件（${files.length}）：${files.join(", ")}` : null,
    sensitive.length > 0 ? `- 触及敏感路径：${sensitive.join(", ")}` : null,
    outOfScope.length > 0 ? `- 触及越界路径：${outOfScope.join(", ")}` : null,
    `- 如需核对详情可读取 \`${endpoint}\`，请告诉我你的最新判断或下一步处理建议。`,
  ]
    .filter(Boolean)
    .join("\n");
}
