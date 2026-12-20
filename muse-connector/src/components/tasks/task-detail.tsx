import { useEffect, useRef, useState, type ReactNode } from "react";
import {
  AlertTriangle,
  Archive,
  ArchiveRestore,
  ArrowLeft,
  ArrowRight,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  Copy,
  FileText,
  GitBranch,
  GitMerge,
  LayoutGrid,
  MoreHorizontal,
  Pencil,
  Play,
  RefreshCw,
  RotateCcw,
  Send,
  Settings2,
  SkipForward,
  Square,
  Trash2,
  X,
  XCircle,
} from "lucide-react";
import { toast } from "sonner";
import { useLanguage } from "@/lib/i18n";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Separator } from "@/components/ui/separator";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { AgentBrandLogo, MuseLogo } from "@/components/tasks/brand-logos";
import { DiffViewer } from "@/components/tasks/diff-viewer";
import { HandoffSection } from "@/components/tasks/handoff-section";
import { MarkdownView } from "@/components/tasks/markdown-view";
import {
  buildAgentPickupPrompt,
  buildRejectionFeedbackPrompt,
  buildTroubleshootPrompt,
  canRequeueTask,
  formatEndpointLabel,
  formatEventActor,
  formatEventDetail,
  formatEventKind,
  formatTaskShortCode,
  formatTerminalReason,
  getExternalAgentLabel,
  hasPendingWorktreeMerge,
  isArchivable,
  isReverseHandoff,
  isTerminal,
  orderClarificationOptions,
  statusMeta,
  trashCopy,
} from "@/components/tasks/task-meta";
import {
  formatBytes,
  type CliRunView,
  type DetectedCliTool,
  type LocalCliTool,
  type TaskDetailView,
} from "@/lib/use-bridge";
import { cn } from "@/lib/utils";

export function TaskDetail({
  task,
  allTasks = [],
  archivedSpaceIds,
  mode = "list",
  topBar,
  spaceLabel,
  spaceDescription,
  spaceGuardrails = [],
  platform,
  busy = false,
  refreshing = false,
  replyText,
  onReplyTextChange,
  messageText,
  onMessageTextChange,
  onApproval,
  onReply,
  onPostMessage,
  onUnblock,
  onRequeue,
  onCancel,
  onToggleArchive,
  onOpenTrash,
  onOpenHandoffFolder,
  onMergeWorktree,
  onDiscardWorktree,
  onSelectDependencyTask,
  availableCliTools = [],
  defaultCliTool = null,
  cliRun = null,
  onRunWithCli,
  onStopCliRun,
  mcpClientsCount,
  hasRecentMcpClient,
  onEditSpaceContext,
  onSwitchToCanvas,
  onRefresh,
  onOpenMcpModal,
  onBackToList,
  onClose,
  className,
}: {
  task: TaskDetailView | null;
  allTasks?: TaskDetailView[];
  archivedSpaceIds?: ReadonlySet<string>;
  mode?: "list" | "canvas";
  topBar?: React.ReactNode;
  spaceLabel?: string;
  spaceDescription?: string | null;
  spaceGuardrails?: string[];
  platform?: string | null;
  busy?: boolean;
  refreshing?: boolean;
  replyText: string;
  onReplyTextChange: (value: string) => void;
  messageText: string;
  onMessageTextChange: (value: string) => void;
  onApproval: (task: TaskDetailView, approve: boolean) => void;
  onReply: (
    taskId: string,
    action: "answer" | "approve_plan" | "reject_plan" | "accept" | "request_revision",
    message?: string,
    selectedOptionIndex?: number,
  ) => void;
  onPostMessage: (taskId: string, message: string) => void;
  onUnblock: (task: TaskDetailView) => void;
  onRequeue: (task: TaskDetailView) => void;
  onCancel: (task: TaskDetailView) => void;
  onToggleArchive: (task: TaskDetailView, archived: boolean) => void;
  onOpenTrash: (task: TaskDetailView) => void;
  onOpenHandoffFolder: (taskId: string) => void;
  onMergeWorktree: (task: TaskDetailView) => void;
  onDiscardWorktree: (task: TaskDetailView) => void;
  onSelectDependencyTask?: (taskId: string, spaceId: string) => void;
  availableCliTools?: DetectedCliTool[];
  defaultCliTool?: LocalCliTool | null;
  cliRun?: CliRunView | null;
  onRunWithCli?: (task: TaskDetailView, tool: LocalCliTool) => void;
  onStopCliRun?: (task: TaskDetailView) => void;
  mcpClientsCount?: number;
  hasRecentMcpClient?: boolean;
  onEditSpaceContext?: () => void;
  onSwitchToCanvas?: () => void;
  onRefresh?: () => void;
  onOpenMcpModal?: () => void;
  onBackToList?: () => void;
  onClose?: () => void;
  className?: string;
}) {
  const { language, t, diagnostic } = useLanguage();
  const trash = trashCopy(t, platform);
  const [pickupCopied, setPickupCopied] = useState(false);
  const [moreOpen, setMoreOpen] = useState(false);
  const [troubleshootOpen, setTroubleshootOpen] = useState(false);
  const [troubleshootCopied, setTroubleshootCopied] = useState(false);
  const [rejectionCopied, setRejectionCopied] = useState(false);
  const [cliMenuOpen, setCliMenuOpen] = useState(false);
  const [summaryExpanded, setSummaryExpanded] = useState(false);
  const [dialogOpen, setDialogOpen] = useState(false);
  const prevTaskStateRef = useRef<{ taskId: string; status: string } | null>(null);
  const dialogListRef = useRef<HTMLDivElement | null>(null);
  const taskIdForReset = task?.task_id ?? "";
  const currentTaskStatus = task?.status ?? "";
  const dialogItemCount =
    (task?.clarifications.length ?? 0) + (task?.messages?.length ?? 0);

  useEffect(() => {
    setSummaryExpanded(false);
  }, [taskIdForReset, task?.latest_result?.revision]);

  useEffect(() => {
    const prev = prevTaskStateRef.current;
    if (!taskIdForReset || prev?.taskId !== taskIdForReset) {
      setDialogOpen(false);
    } else if (prev.status === "needs_input" && currentTaskStatus === "running") {
      setDialogOpen(true);
    }
    prevTaskStateRef.current = taskIdForReset
      ? { taskId: taskIdForReset, status: currentTaskStatus }
      : null;
  }, [taskIdForReset, currentTaskStatus]);

  useEffect(() => {
    if (dialogOpen && dialogListRef.current) {
      dialogListRef.current.scrollTop = dialogListRef.current.scrollHeight;
    }
  }, [dialogOpen, dialogItemCount]);

  if (!task) {
    return (
      <div
        className={cn(
          "flex h-full min-h-0 flex-col overflow-hidden bg-background",
          className,
        )}
      >
        {topBar ? (
          topBar
        ) : spaceLabel || onSwitchToCanvas || onRefresh ? (
          <div className="flex h-11 shrink-0 items-center justify-between gap-2 border-b border-border bg-surface-rail px-4">
            <div className="flex min-w-0 items-center gap-2">
              <span className="truncate text-xs font-medium text-foreground">
                {spaceLabel ?? ""}
              </span>
              {onEditSpaceContext ? (
                <button
                  type="button"
                  onClick={onEditSpaceContext}
                  className="inline-flex shrink-0 cursor-pointer items-center gap-1 rounded px-1.5 py-0.5 text-[11px] text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                >
                  <Pencil className="size-3" />
                  {spaceDescription ? t("空间说明") : t("添加空间说明")}
                </button>
              ) : null}
            </div>
            <div className="flex shrink-0 items-center gap-1">
              {onSwitchToCanvas ? (
                <Button
                  size="sm"
                  variant="ghost"
                  className="h-7 gap-1.5 rounded-md px-2 text-xs font-normal text-foreground hover:bg-muted/60"
                  onClick={onSwitchToCanvas}
                >
                  <LayoutGrid className="size-3.5 shrink-0" />
                  {t("画布视图")}
                </Button>
              ) : null}
              {onRefresh ? (
                <Button
                  size="sm"
                  variant="ghost"
                  className="h-7 gap-1.5 rounded-md px-2 text-xs font-normal text-foreground hover:bg-muted/60"
                  disabled={refreshing}
                  onClick={onRefresh}
                >
                  <RefreshCw className={cn("size-3.5 shrink-0", refreshing && "animate-spin")} />
                  {t("刷新")}
                </Button>
              ) : null}
            </div>
          </div>
        ) : null}

        <div className="flex flex-1 flex-col items-center justify-center gap-3 p-6 text-center">
          <div className="flex flex-col items-center gap-2">
            <FileText className="size-5 text-muted-foreground" />
            <span className="text-sm font-medium text-foreground">{t("任务详情")}</span>
            <p className="max-w-[360px] text-[13px] leading-[20px] text-muted-foreground">
              {t("从左侧列表选择一条任务，查看目标、修改方案、交接文件与实际代码改动。也可给任务空间添加上下文说明。")}
            </p>
          </div>
          {onOpenMcpModal ? (
            <Button
              size="sm"
              variant="secondary"
              className="rounded-md border border-border px-3 py-2 text-xs font-medium text-foreground"
              onClick={onOpenMcpModal}
            >
              <Settings2 data-icon="inline-start" className="size-3.5" />
              {t("配置 Agent 协作")}
            </Button>
          ) : null}
        </div>
      </div>
    );
  }

  const rawMeta = statusMeta(t, task.status);
  const shortCodeLabel = formatTaskShortCode(task.short_code);
  const isPendingHandoff = Boolean(task.previous_attempt && task.status === "queued");
  const meta = isPendingHandoff
    ? { label: t("待接手"), variant: "warning" as const, textClass: "text-status-warning" }
    : rawMeta;
  const reverse = isReverseHandoff(task);
  const museLabel = formatEndpointLabel(t, reverse ? task.to : task.from, task.token_label);
  const showWaitingPickup =
    !reverse &&
    !task.worker &&
    !isTerminal(task.status) &&
    task.status !== "blocked_by_dependency";
  const workerLabel =
    task.worker?.worker_name ??
    task.worker?.worker_kind ??
    (reverse ? t("本机 Agent") : showWaitingPickup ? t("等待接取") : "");
  const isUnverifiedWorker = Boolean(task.worker && !task.worker.identity_verified);
  const questionSenderLabel =
    task.worker?.worker_name ??
    task.worker?.worker_kind ??
    task.previous_attempt?.worker?.worker_name ??
    task.previous_attempt?.worker?.worker_kind ??
    t("本机 Agent");
  const isCanvas = mode === "canvas";
  const canArchive = isArchivable(task.status);
  const canRequeue = canRequeueTask(task);
  const canPostMessage = !isTerminal(task.status) && task.status !== "awaiting_approval";
  const messages = task.messages ?? [];
  const approvalAcceptLabel = reverse ? t("确认发送") : t("确认任务");
  const pendingMerge = hasPendingWorktreeMerge(task);
  const isDangerTerminal =
    task.status === "failed" || task.status === "timed_out" || task.status === "denied";
  const isMutedTerminal = task.status === "cancelled" || task.status === "expired";

  const taskById = new Map(allTasks.map((item) => [item.task_id, item]));
  const upstreamDeps = (task.spec.depends_on ?? []).map((id) => ({
    id,
    record: taskById.get(id) ?? null,
  }));
  const inheritedTask = task.inherited_from_task_id
    ? taskById.get(task.inherited_from_task_id) ?? null
    : null;
  const parentTask = task.spec.parent_task_id
    ? taskById.get(task.spec.parent_task_id) ?? null
    : null;
  const childTasks = allTasks.filter((item) => item.spec.parent_task_id === task.task_id);

  const copyPickupPrompt = async () => {
    try {
      const prompt = buildAgentPickupPrompt(language, task, spaceLabel || t("默认空间"));
      await navigator.clipboard.writeText(prompt);
      setPickupCopied(true);
      toast.success(
        task.previous_attempt
          ? t("任务指令已复制，新 Agent 领单后将自动获取独立副本与历史上下文")
          : t("任务指令已复制，可直接粘贴给本机 Agent"),
      );
      window.setTimeout(() => setPickupCopied(false), 2200);
    } catch {
      toast.error(t("复制失败，请手动选中复制。"));
    }
  };

  const agentTroubleshootTarget = task.worker ? workerLabel : t("本机 Agent");
  const rejectionSenderTarget = reverse ? agentTroubleshootTarget : museLabel;

  const copyRejectionFeedback = async () => {
    try {
      const prompt = buildRejectionFeedbackPrompt(
        language,
        task,
        spaceLabel || t("默认空间"),
      );
      await navigator.clipboard.writeText(prompt);
      setRejectionCopied(true);
      toast.success(t("反馈模板已复制，可粘贴给 {0} 补充原因", rejectionSenderTarget));
      window.setTimeout(() => setRejectionCopied(false), 2200);
    } catch {
      toast.error(t("复制失败，请手动选中复制。"));
    }
  };

  const copyTroubleshootPrompt = async (target: "muse" | "agent", reasonText: string) => {
    setTroubleshootOpen(false);
    try {
      const prompt = buildTroubleshootPrompt(
        language,
        task,
        spaceLabel || t("默认空间"),
        target,
        meta.label,
        reasonText,
      );
      await navigator.clipboard.writeText(prompt);
      setTroubleshootCopied(true);
      toast.success(
        target === "muse"
          ? t("排障信息已复制，可直接粘贴给 {0}", museLabel)
          : t("排障信息已复制，可直接粘贴给 {0}", agentTroubleshootTarget),
      );
      window.setTimeout(() => setTroubleshootCopied(false), 2200);
    } catch {
      toast.error(t("复制失败，请手动选中复制。"));
    }
  };

  const renderTroubleshootMenu = (reasonText: string) => (
    <Popover open={troubleshootOpen} onOpenChange={setTroubleshootOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          className="inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded-md border border-status-error/35 bg-background/55 px-2 text-[11px] font-medium text-status-error transition-colors hover:bg-status-error/15 focus-visible:outline focus-visible:outline-ring"
        >
          {troubleshootCopied ? (
            <Check className="size-3 shrink-0 text-status-success" />
          ) : (
            <Copy className="size-3 shrink-0" />
          )}
          <span>{troubleshootCopied ? t("已复制") : t("复制排障")}</span>
          <ChevronDown className="size-3 shrink-0 opacity-75" />
        </button>
      </PopoverTrigger>
      <PopoverContent
        align="end"
        sideOffset={6}
        className="w-[228px] rounded-lg border-border bg-popover p-1.5"
      >
        <div className="flex flex-col gap-0.5 text-xs">
          <button
            type="button"
            onClick={() => void copyTroubleshootPrompt("muse", reasonText)}
            className="flex w-full cursor-pointer items-center gap-2 rounded-[5px] px-2 py-1.5 text-left text-foreground transition-colors hover:bg-accent"
          >
            <MuseLogo className="size-3.5 shrink-0" />
            <span className="truncate">{t("复制给 {0} 排障", museLabel)}</span>
          </button>
          <button
            type="button"
            onClick={() => void copyTroubleshootPrompt("agent", reasonText)}
            className="flex w-full cursor-pointer items-center gap-2 rounded-[5px] px-2 py-1.5 text-left text-foreground transition-colors hover:bg-accent"
          >
            <AgentBrandLogo
              workerKind={task.worker?.worker_kind}
              workerName={task.worker?.worker_name}
              className="size-3.5 shrink-0 text-foreground/90"
            />
            <span className="truncate">{t("复制给 {0} 排障", agentTroubleshootTarget)}</span>
          </button>
        </div>
      </PopoverContent>
    </Popover>
  );

  const formatAnswerPrefix = (answeredBy?: string | null) => {
    if (!answeredBy) return t("回复：");
    if (
      answeredBy.startsWith("desktop:") ||
      answeredBy.startsWith("remote:") ||
      answeredBy.startsWith("user:")
    ) {
      return t("你回复：");
    }
    if (answeredBy.startsWith("muse:")) {
      return t("{0} 回复：", answeredBy.slice(5) || "Muse");
    }
    if (answeredBy.startsWith("system:")) {
      return t("{0} 回复：", t("系统"));
    }
    return t("{0} 回复：", answeredBy);
  };

  // 精简副标题：仅展示方向与项目根目录名，超长物理路径收进悬浮提示与底部折叠技术详情
  const shortProject = task.spec.root
    ? task.spec.cwd && task.spec.cwd !== "."
      ? `${task.spec.root}/${task.spec.cwd}`
      : task.spec.root
    : "";
  const routeText = reverse
    ? `${workerLabel} → ${museLabel}`
    : workerLabel
      ? `${museLabel} → ${workerLabel}`
      : museLabel;
  const subtitleText = shortProject ? `${routeText} · ${shortProject}` : routeText;
  const subtitleTitle = [
    task.task_id,
    task.effective_cwd || task.source_cwd,
    task.worker
      ? t("执行者名称由本机 MCP 客户端自报，未做身份验签；代码改动以 MuseLink 独立采集的 Git 差集为准。")
      : "",
  ]
    .filter(Boolean)
    .join(" · ");

  const formatMessageSender = (role: string, label: string) => {
    if (role === "user") return t("你");
    if (role === "system") return t("系统");
    return label;
  };

  // 焦点优先级：决定首屏先放哪块、哪些历史背景默认折叠
  const isResultFocus =
    Boolean(task.latest_result) &&
    (task.status === "awaiting_review" ||
      task.status === "completed" ||
      task.status === "escalated_to_user");
  const isPlanFocus = Boolean(task.plan) && task.status === "awaiting_plan_review";
  const isClarificationFocus = task.clarifications.length > 0 && task.status === "needs_input";
  const isDependencyBlockedFocus = task.status === "blocked_by_dependency";
  const isSpecFocus = task.status === "awaiting_approval";
  const criteriaCount =
    task.spec.acceptance_criteria.length + task.spec.out_of_scope.length;

  const dependencyBlockedFocusSection = isDependencyBlockedFocus ? (
    <div className="flex flex-col gap-2.5 rounded-[10px] border border-status-warning/40 bg-status-warning/[0.06] p-3.5 text-xs">
      <div className="flex flex-col gap-1">
        <span className="inline-flex items-center gap-1.5 font-medium text-status-warning">
          <AlertTriangle className="size-4 shrink-0" />
          <span>{t("前置任务未通过，当前任务已暂停")}</span>
        </span>
        <span className="text-muted-foreground">
          {t("可先前往处理未通过的前置任务，完成后此任务会自动恢复；或直接跳过前置继续。")}
        </span>
      </div>
      {upstreamDeps.length > 0 ? (
        <div className="flex flex-col gap-1.5">
          {upstreamDeps.map(({ id, record }) => {
            const depMeta = record ? statusMeta(t, record.status) : null;
            return record && onSelectDependencyTask ? (
              <div
                key={id}
                className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border/80 bg-background/75 px-3 py-2"
              >
                <div className="flex min-w-0 flex-1 items-center gap-2">
                  <span className="truncate font-medium text-foreground">
                    {record.spec.title}
                  </span>
                  {depMeta ? (
                    <Badge
                      variant={depMeta.variant}
                      className="shrink-0 px-1.5 py-0 text-[10px] leading-4"
                    >
                      {depMeta.label}
                    </Badge>
                  ) : null}
                </div>
                <Button
                  size="sm"
                  variant="outline"
                  className="h-7 shrink-0 gap-1 px-2.5 text-xs"
                  onClick={() => onSelectDependencyTask(record.task_id, record.space_id)}
                >
                  <span>{t("查看并处理")}</span>
                  <ArrowRight className="size-3.5" />
                </Button>
              </div>
            ) : (
              <div
                key={id}
                className="flex items-center justify-between gap-2 rounded-md border border-border/80 bg-background/75 px-3 py-2"
              >
                <code className="truncate font-mono text-[11px] text-muted-foreground">
                  {id}
                </code>
              </div>
            );
          })}
        </div>
      ) : null}
    </div>
  ) : null;

  // --- 可复用区块片段 ---
  const resultSummary = task.latest_result?.summary ?? "";
  const summaryMayClamp =
    resultSummary.trim().length > 260 || resultSummary.split("\n").length > 6;
  const resultRevision = task.latest_result?.revision ?? 1;
  const resultRevLabel = resultRevision > 1 ? t("第 {0} 轮", resultRevision) : "";
  const resultGitHeader = task.latest_result?.git_evidence.git_available
    ? [
        task.latest_result.git_evidence.branch ?? "HEAD",
        `${task.latest_result.git_evidence.base_commit ?? "?"} → ${task.latest_result.git_evidence.head_commit ?? "?"}`,
        resultRevLabel,
      ]
        .filter(Boolean)
        .join(" · ")
    : resultRevLabel;

  const systemChecklist = (task.latest_result?.checklist ?? []).filter(
    (item) => item.source === "system_verified",
  );
  const reportedChecklist = (task.latest_result?.checklist ?? []).filter(
    (item) => item.source !== "system_verified",
  );
  const systemRuns = (task.latest_result?.verification_runs ?? []).filter(
    (run) => run.source === "system_verified",
  );
  const reportedRuns = (task.latest_result?.verification_runs ?? []).filter(
    (run) => run.source !== "system_verified",
  );
  const claimDriftNotices = task.last_claim_drift_notices ?? [];
  const claimStaleRefs = task.last_claim_stale_context_refs ?? [];
  const hasClaimIntegrityWarnings =
    claimDriftNotices.length > 0 || claimStaleRefs.length > 0;
  const hasSystemVerifiedBlock = Boolean(
    task.latest_result &&
      (task.latest_result.git_evidence.git_available ||
        !reverse ||
        task.latest_result.git_evidence.drift_warnings.length > 0 ||
        hasClaimIntegrityWarnings ||
        systemChecklist.length > 0 ||
        systemRuns.length > 0),
  );
  const hasAgentReportedBlock = Boolean(
    task.latest_result &&
      (reportedChecklist.length > 0 ||
        reportedRuns.length > 0 ||
        (task.latest_result.unverified && task.latest_result.unverified.length > 0)),
  );

  const resultSection = task.latest_result ? (
    <div className="flex flex-col gap-3 rounded-[10px] border border-border bg-card/45 p-3.5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="text-xs font-medium text-foreground">
          {t("交付结果")}
        </span>
        {resultGitHeader ? (
          <span className="truncate font-mono text-[11px] text-muted-foreground">
            {resultGitHeader}
          </span>
        ) : null}
      </div>

      {/* 1. 交付说明置顶（支持完整 Markdown，长文默认限高可一键展开） */}
      {resultSummary.trim() ? (
        <div className="flex flex-col gap-1.5">
          <div className="relative">
            <div
              className={cn(
                summaryMayClamp && !summaryExpanded && "max-h-36 overflow-hidden",
              )}
            >
              <MarkdownView
                content={resultSummary}
                className="text-[13px] leading-[20px] text-foreground/95"
              />
            </div>
            {summaryMayClamp && !summaryExpanded ? (
              <div className="pointer-events-none absolute inset-x-0 bottom-0 h-10 bg-gradient-to-t from-card via-card/85 to-transparent" />
            ) : null}
          </div>
          {summaryMayClamp ? (
            <button
              type="button"
              onClick={() => setSummaryExpanded((prev) => !prev)}
              className="inline-flex w-fit cursor-pointer items-center gap-1 text-xs font-medium text-muted-foreground transition-colors hover:text-foreground"
            >
              <span>{summaryExpanded ? t("收起") : t("展开全文")}</span>
              {summaryExpanded ? (
                <ChevronUp className="size-3.5" />
              ) : (
                <ChevronDown className="size-3.5" />
              )}
            </button>
          ) : null}
          {task.latest_result.summary_truncated ? (
            <span className="text-[11px] text-muted-foreground">
              {t("完整输出已保存至交接文件")}
            </span>
          ) : null}
        </div>
      ) : null}

      {/* 2. MuseLink 独立核验（Git diff / 漂移 / 敏感路径 / 系统级核验条目） */}
      {hasSystemVerifiedBlock ? (
        <div className="flex flex-col gap-2 border-t border-border/60 pt-2.5">
          <div className="flex items-center justify-between gap-2">
            <span className="text-[11px] font-medium text-foreground/85">
              {t("MuseLink 独立核验")}
            </span>
            <Badge variant="secondary" className="px-1.5 py-0 text-[10px]">
              {t("系统核验")}
            </Badge>
          </div>

          {task.latest_result.git_evidence.drift_warnings.length > 0 ? (
            <div className="flex flex-col gap-1 rounded-md border border-status-error/45 bg-status-error/10 p-2.5 text-xs text-status-error">
              <span className="font-medium">{t("检测到超出约定范围或敏感路径改动")}</span>
              {task.latest_result.git_evidence.drift_warnings.map((w, i) => (
                <span key={i}>{w}</span>
              ))}
            </div>
          ) : null}

          {hasClaimIntegrityWarnings ? (
            <div className="flex min-w-0 flex-col gap-1 rounded-md border border-status-warning/40 bg-status-warning/10 p-2.5 text-xs text-status-warning">
              <span className="font-medium">{t("最近接手时的仓库或引用变更提醒")}</span>
              {claimDriftNotices.map((notice, i) => (
                <span key={`drift-${i}`} className="min-w-0 [overflow-wrap:anywhere] text-foreground/90">
                  {notice}
                </span>
              ))}
              {claimStaleRefs.length > 0 ? (
                <span className="min-w-0 [overflow-wrap:anywhere] text-foreground/90">
                  {t("引用文件已变化或不可读：{0}", claimStaleRefs.join(", "))}
                </span>
              ) : null}
            </div>
          ) : null}

          {systemChecklist.length > 0 ? (
            <div className="flex flex-col gap-1">
              {systemChecklist.map((item, idx) => (
                <div
                  key={idx}
                  className="flex items-start gap-1.5 text-xs leading-[18px]"
                >
                  {item.status === "passed" ? (
                    <CheckCircle2 className="mt-0.5 size-3.5 shrink-0 text-status-success" />
                  ) : item.status === "failed" ? (
                    <XCircle className="mt-0.5 size-3.5 shrink-0 text-status-error" />
                  ) : (
                    <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-status-warning" />
                  )}
                  <div className="min-w-0 flex-1">
                    <span className="text-foreground/90">{item.criterion}</span>
                    {item.evidence ? (
                      <span className="ml-1.5 text-muted-foreground">— {item.evidence}</span>
                    ) : null}
                  </div>
                </div>
              ))}
            </div>
          ) : null}

          {systemRuns.length > 0 ? (
            <div className="flex flex-col gap-1">
              {systemRuns.map((run, idx) => (
                <div
                  key={idx}
                  className="flex items-center justify-between gap-2 rounded-md border border-border/60 bg-background/50 px-2.5 py-1.5 text-xs"
                >
                  <code className="truncate font-mono text-[11px] text-foreground/90">
                    {run.command}
                  </code>
                  <Badge
                    variant={run.exit_code === 0 ? "secondary" : "danger"}
                    className="shrink-0 px-1.5 py-0 font-mono text-[10px] leading-4"
                  >
                    exit {run.exit_code}
                  </Badge>
                </div>
              ))}
            </div>
          ) : null}

          {task.latest_result.git_evidence.git_available ? (
            <DiffViewer
              taskId={task.task_id}
              revision={task.latest_result.revision}
              changedFiles={task.latest_result.git_evidence.task_changed_files}
              sensitivePaths={task.latest_result.git_evidence.sensitive_paths_touched}
              outOfScopePaths={task.latest_result.git_evidence.out_of_scope_paths_touched}
              diffStat={task.latest_result.git_evidence.diff_stat}
              worktreeCleaned={task.worktree_cleaned}
              branch={task.latest_result.git_evidence.branch}
              baseCommit={task.latest_result.git_evidence.base_commit}
              headCommit={task.latest_result.git_evidence.head_commit}
            />
          ) : !reverse ? (
            <span className="text-caption text-muted-foreground">
              {t("目标目录非 Git 仓库，跳过 Git 变更比对。")}
            </span>
          ) : null}
        </div>
      ) : null}

      {/* 3. Agent 自报（验收自检 / 验证命令结果 / 待验证项） */}
      {hasAgentReportedBlock ? (
        <div className="flex flex-col gap-2.5 border-t border-border/60 pt-2.5">
          <div className="flex items-center justify-between gap-2">
            <span className="text-[11px] font-medium text-muted-foreground">
              {t("Agent 自报")}
            </span>
          </div>

          {reportedChecklist.length > 0 ? (
            <div className="flex flex-col gap-1">
              <span className="text-[11px] font-medium text-muted-foreground">
                {t("验收自检")}
              </span>
              <div className="flex flex-col gap-1">
                {reportedChecklist.map((item, idx) => (
                  <div
                    key={idx}
                    className="flex items-start gap-1.5 text-xs leading-[18px]"
                  >
                    {item.status === "passed" ? (
                      <CheckCircle2 className="mt-0.5 size-3.5 shrink-0 text-status-success" />
                    ) : item.status === "failed" ? (
                      <XCircle className="mt-0.5 size-3.5 shrink-0 text-status-error" />
                    ) : (
                      <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-status-warning" />
                    )}
                    <div className="min-w-0 flex-1">
                      <span className="text-foreground/90">{item.criterion}</span>
                      {item.source === "peer_reviewed" ? (
                        <Badge variant="outline" className="ml-1.5 px-1.5 py-0 text-[10px]">
                          {t("他方复核")}
                        </Badge>
                      ) : null}
                      {item.evidence ? (
                        <span className="ml-1.5 text-muted-foreground">— {item.evidence}</span>
                      ) : null}
                    </div>
                  </div>
                ))}
              </div>
            </div>
          ) : null}

          {reportedRuns.length > 0 ? (
            <div className="flex flex-col gap-1.5">
              <span className="text-[11px] font-medium text-muted-foreground">
                {t("验证命令结果")}
              </span>
              <div className="flex flex-col gap-1">
                {reportedRuns.map((run, idx) => (
                  <div
                    key={idx}
                    className="flex items-center justify-between gap-2 rounded-md border border-border/60 bg-background/50 px-2.5 py-1.5 text-xs"
                  >
                    <code className="truncate font-mono text-[11px] text-foreground/90">
                      {run.command}
                    </code>
                    <div className="flex shrink-0 items-center gap-1.5">
                      {run.source === "peer_reviewed" ? (
                        <Badge variant="outline" className="px-1.5 py-0 text-[10px]">
                          {t("他方复核")}
                        </Badge>
                      ) : null}
                      <Badge
                        variant={run.exit_code === 0 ? "secondary" : "danger"}
                        className="shrink-0 px-1.5 py-0 font-mono text-[10px] leading-4"
                      >
                        exit {run.exit_code}
                      </Badge>
                    </div>
                  </div>
                ))}
              </div>
            </div>
          ) : null}

          {task.latest_result.unverified && task.latest_result.unverified.length > 0 ? (
            <div className="flex flex-col gap-1">
              <span className="text-[11px] font-medium text-muted-foreground">
                {t("待验证项")}
              </span>
              <ul className="list-disc space-y-0.5 pl-4 text-xs leading-[18px] text-status-warning">
                {task.latest_result.unverified.map((item, idx) => (
                  <li key={idx}>{item}</li>
                ))}
              </ul>
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  ) : null;

  const planSection = task.plan ? (
    isPlanFocus ? (
      <div className="flex flex-col gap-2 rounded-lg border border-status-warning/40 bg-card/60 p-3">
        <div className="flex items-center justify-between gap-2">
          <span className="text-xs font-medium text-foreground">{t("修改方案确认")}</span>
          <Badge variant="warning">{t("待确认")}</Badge>
        </div>
        <MarkdownView content={task.plan.summary} />
        {task.plan.files_to_touch.length > 0 ? (
          <div className="flex flex-wrap gap-1">
            {task.plan.files_to_touch.map((f) => (
              <code key={f} className="rounded bg-muted px-1.5 py-0.5 font-mono text-[11px]">
                {f}
              </code>
            ))}
          </div>
        ) : null}
      </div>
    ) : (
      <details className="group rounded-[10px] border border-border/80 bg-card/40 px-3 py-2">
        <summary className="flex cursor-pointer list-none items-center justify-between gap-2 text-xs font-medium text-muted-foreground select-none hover:text-foreground">
          <span className="inline-flex items-center gap-1.5">
            <ChevronRight className="size-3.5 transition-transform group-open:rotate-90" />
            {t("修改方案")}
          </span>
          {task.plan.approved === true ? (
            <Badge variant="secondary" className="px-1.5 py-0 text-[10px]">
              {t("已批准")}
            </Badge>
          ) : task.plan.approved === false ? (
            <Badge variant="danger" className="px-1.5 py-0 text-[10px]">
              {t("已打回")}
            </Badge>
          ) : null}
        </summary>
        <div className="mt-2 flex flex-col gap-2 border-t border-border/60 pt-2">
          <MarkdownView content={task.plan.summary} className="text-xs" />
          {task.plan.files_to_touch.length > 0 ? (
            <div className="flex flex-wrap gap-1">
              {task.plan.files_to_touch.map((f) => (
                <code key={f} className="rounded bg-muted px-1.5 py-0.5 font-mono text-[11px]">
                  {f}
                </code>
              ))}
            </div>
          ) : null}
        </div>
      </details>
    )
  ) : null;

  const clarificationFocusSection = isClarificationFocus ? (
    <div className="flex flex-col gap-2 rounded-lg border border-status-warning/40 bg-card/60 p-3">
      <span className="text-xs font-medium text-foreground">
        {t("{0} 需要你确认", questionSenderLabel)}
      </span>
      {task.clarifications.map((q) => (
        <div key={q.id} className="flex flex-col gap-1.5 rounded bg-muted/40 p-2.5 text-xs">
          <span className="font-medium text-foreground">
            {t("{0} 提问：", questionSenderLabel)}
            {q.question}
          </span>
          {!q.answer && q.options && q.options.length > 0 ? (
            <div className="flex flex-col gap-1.5 pt-0.5">
              {orderClarificationOptions(q.options, q.recommended_index).map((opt, idx) => (
                <Button
                  key={idx}
                  size="sm"
                  variant="outline"
                  disabled={busy}
                  className="h-auto min-h-7 w-full max-w-full justify-between gap-2 whitespace-normal px-2.5 py-1.5 text-left text-xs leading-snug"
                  onClick={() => onReply(task.task_id, "answer", opt.label, opt.originalIndex)}
                >
                  <span className="min-w-0 flex-1 break-words">{opt.label}</span>
                  {opt.showRecommendedBadge ? (
                    <span className="shrink-0 rounded bg-muted px-1.5 py-px text-[10px] font-medium text-muted-foreground">
                      {t("推荐")}
                    </span>
                  ) : null}
                </Button>
              ))}
            </div>
          ) : null}
          {q.answer ? (
            <span className="text-muted-foreground">
              {formatAnswerPrefix(q.answered_by)}
              {q.answer}
            </span>
          ) : null}
        </div>
      ))}
    </div>
  ) : null;

  const historicalClarifications = isClarificationFocus ? [] : task.clarifications;
  const handoffDialogItems = [
    ...historicalClarifications.map((q, index) => ({
      kind: "clarification" as const,
      sortTime: Date.parse(q.asked_at) || 0,
      order: index,
      q,
    })),
    ...messages.map((msg, index) => ({
      kind: "message" as const,
      sortTime: Date.parse(msg.created_at) || 0,
      order: historicalClarifications.length + index,
      msg,
    })),
  ].sort((a, b) => a.sortTime - b.sortTime || a.order - b.order);

  const specCriteriaBody = (
    <div className={cn("grid gap-2", !isCanvas && "md:grid-cols-2")}>
      <div className="rounded-[10px] border border-border px-3 py-2.5">
        <span className="text-[11px] font-medium text-muted-foreground">{t("验收标准")}</span>
        {task.spec.acceptance_criteria.length > 0 ? (
          <ul className="mt-1.5 list-disc space-y-1 pl-4 text-xs leading-[17px] text-foreground">
            {task.spec.acceptance_criteria.map((c, i) => (
              <li key={i}>{c}</li>
            ))}
          </ul>
        ) : (
          <p className="mt-1.5 text-xs text-muted-foreground">{t("未指定")}</p>
        )}
      </div>
      <div className="rounded-[10px] border border-border px-3 py-2.5">
        <span className="text-[11px] font-medium text-muted-foreground">
          {t("明确不做（边界）")}
        </span>
        {task.spec.out_of_scope.length > 0 ? (
          <ul className="mt-1.5 list-disc space-y-1 pl-4 text-xs leading-[17px] text-muted-foreground">
            {task.spec.out_of_scope.map((c, i) => (
              <li key={i}>{c}</li>
            ))}
          </ul>
        ) : (
          <p className="mt-1.5 text-xs text-muted-foreground">{t("未指定")}</p>
        )}
      </div>
    </div>
  );

  // 右上角「⋯ 更多」低频操作菜单（收纳清理/归档/取消/回收站与磁盘占用，减少底部按钮轰炸）
  const hasMoreActions = Boolean(
    (task.worktree_branch && !task.worktree_cleaned) ||
      !isTerminal(task.status) ||
      canArchive ||
      isTerminal(task.status),
  );
  const moreMenuButton = hasMoreActions ? (
    <Popover open={moreOpen} onOpenChange={setMoreOpen}>
      <PopoverTrigger asChild>
        <Button
          size="sm"
          variant="ghost"
          aria-label={t("更多任务操作")}
          className="size-7 shrink-0 rounded-md p-0 text-muted-foreground hover:text-foreground"
        >
          <MoreHorizontal className="size-4" />
        </Button>
      </PopoverTrigger>
      <PopoverContent align="end" sideOffset={6} className="w-[220px] rounded-lg border-border bg-popover p-1.5">
        <div className="flex flex-col gap-0.5 text-xs">
          {task.worktree_branch && !task.worktree_cleaned && !task.worktree_merged && task.status !== "completed" ? (
            <button
              type="button"
              disabled={busy}
              onClick={() => {
                setMoreOpen(false);
                onMergeWorktree(task);
              }}
              className="flex w-full cursor-pointer items-center gap-2 rounded-[5px] px-2 py-1.5 text-left text-foreground transition-colors hover:bg-accent disabled:pointer-events-none disabled:opacity-50"
            >
              <GitMerge className="size-3.5 shrink-0 text-muted-foreground" />
              <span>{t("合并改动到主目录")}</span>
            </button>
          ) : null}

          {task.worktree_branch && !task.worktree_cleaned ? (
            <button
              type="button"
              disabled={busy}
              onClick={() => {
                setMoreOpen(false);
                onDiscardWorktree(task);
              }}
              className={cn(
                "flex w-full cursor-pointer items-center gap-2 rounded-[5px] px-2 py-1.5 text-left transition-colors disabled:pointer-events-none disabled:opacity-50",
                task.worktree_merged
                  ? "text-foreground hover:bg-accent"
                  : "text-status-error hover:bg-status-error/10",
              )}
            >
              <Trash2 className="size-3.5 shrink-0" />
              <span>{task.worktree_merged ? t("清理临时副本") : t("放弃本次副本改动")}</span>
            </button>
          ) : null}

          {canArchive ? (
            <button
              type="button"
              disabled={busy}
              onClick={() => {
                setMoreOpen(false);
                onToggleArchive(task, !task.archived);
              }}
              className="flex w-full cursor-pointer items-center gap-2 rounded-[5px] px-2 py-1.5 text-left text-foreground transition-colors hover:bg-accent disabled:pointer-events-none disabled:opacity-50"
            >
              {task.archived ? (
                <>
                  <ArchiveRestore className="size-3.5 shrink-0 text-muted-foreground" />
                  <span>{t("还原任务")}</span>
                </>
              ) : (
                <>
                  <Archive className="size-3.5 shrink-0 text-muted-foreground" />
                  <span>{t("归档")}</span>
                </>
              )}
            </button>
          ) : null}

          {!isTerminal(task.status) ? (
            <>
              <Separator className="my-0.5" />
              <button
                type="button"
                disabled={busy}
                onClick={() => {
                  setMoreOpen(false);
                  onCancel(task);
                }}
                className="flex w-full cursor-pointer items-center gap-2 rounded-[5px] px-2 py-1.5 text-left text-status-error transition-colors hover:bg-status-error/10 disabled:pointer-events-none disabled:opacity-50"
              >
                <XCircle className="size-3.5 shrink-0" />
                <span>{t("取消任务")}</span>
              </button>
            </>
          ) : null}

          {isTerminal(task.status) ? (
            <>
              <Separator className="my-0.5" />
              <button
                type="button"
                disabled={busy}
                onClick={() => {
                  setMoreOpen(false);
                  onOpenTrash(task);
                }}
                className="flex w-full cursor-pointer items-center gap-2 rounded-[5px] px-2 py-1.5 text-left text-status-error transition-colors hover:bg-status-error/10 disabled:pointer-events-none disabled:opacity-50"
              >
                <Trash2 className="size-3.5 shrink-0" />
                <span>{trash.moveSystem}</span>
              </button>
            </>
          ) : null}

          <Separator className="my-0.5" />
          <div className="px-2 py-1 text-[11px] text-muted-foreground tabular-nums">
            {t("当前占用：{0}", formatBytes(task.disk_usage.total_bytes))}
          </div>
        </div>
      </PopoverContent>
    </Popover>
  ) : null;

  // --- 固定底部决策操作栏（审批 / 验收 / 合并 / 接单永不被滚动遮挡）---
  const stickyRowClass = isCanvas
    ? "flex flex-col items-start gap-3"
    : "flex flex-wrap items-center justify-between gap-2";
  const stickyBtnClass = isCanvas ? "h-7 px-2.5 text-xs" : undefined;

  const stickyActionBar = (() => {
    if (task.status === "awaiting_approval") {
      return (
        <div className={stickyRowClass}>
          <span className="text-xs text-muted-foreground">
            {reverse
              ? t("确认无误后将发送至 {0} 收件箱", museLabel)
              : t("核对信息后即可确认此任务")}
          </span>
          <div className="flex items-center gap-2">
            <Button
              size="sm"
              variant="danger"
              className={stickyBtnClass}
              disabled={busy}
              onClick={() => onApproval(task, false)}
            >
              <XCircle data-icon="inline-start" className="size-3.5" />
              {t("拒绝")}
            </Button>
            <Button
              size="sm"
              className={stickyBtnClass}
              disabled={busy}
              onClick={() => onApproval(task, true)}
            >
              <CheckCircle2 data-icon="inline-start" className="size-3.5" />
              {approvalAcceptLabel}
            </Button>
          </div>
        </div>
      );
    }
    if (task.status === "queued" && !reverse) {
      const cliActive = cliRun?.state === "starting" || cliRun?.state === "running";
      const activeToolLabel = cliRun
        ? cliRun.tool === "claude"
          ? "Claude Code"
          : "Codex"
        : "";
      const primaryCliTool =
        availableCliTools.find((item) => item.tool === defaultCliTool) ??
        availableCliTools[0] ??
        null;

      if (cliActive && onStopCliRun) {
        return (
          <div className={stickyRowClass}>
            <span className="inline-flex items-center gap-1.5 text-xs text-link-accent">
              <RefreshCw className="size-3.5 shrink-0 animate-spin" />
              {t("正在由 {0} 自动接手并执行…", activeToolLabel)}
            </span>
            <Button
              size="sm"
              variant="outline"
              className={stickyBtnClass}
              disabled={busy}
              onClick={() => onStopCliRun(task)}
            >
              <Square data-icon="inline-start" className="size-3" />
              {t("停止执行")}
            </Button>
          </div>
        );
      }

      const noMcpConnected = mcpClientsCount === 0;
      const staleMcpOnly = (mcpClientsCount ?? 0) > 0 && hasRecentMcpClient === false;
      const mcpSetupHintBanner =
        onOpenMcpModal && (noMcpConnected || staleMcpOnly) ? (
          <div
            className={cn(
              "flex flex-wrap items-center justify-between gap-2 rounded-md border px-2.5 py-1.5 text-[11px]",
              noMcpConnected
                ? "border-status-warning/40 bg-banner-sandbox-bg/25 text-status-warning"
                : "border-border/80 bg-muted/35 text-muted-foreground",
            )}
          >
            <span className="min-w-0 flex-1 leading-snug">
              {noMcpConnected
                ? t("尚未检测到已接入的本机 Agent，请先至少配置一个 Agent 的 MCP 连接")
                : t("近期未检测到本机 Agent 活跃连接，若已移除配置请先重新接入")}
            </span>
            <Button
              size="sm"
              variant="outline"
              className="h-6 shrink-0 px-2 text-[11px]"
              onClick={onOpenMcpModal}
            >
              <Settings2 data-icon="inline-start" className="size-3" />
              {noMcpConnected ? t("去配置接入") : t("检查连接")}
            </Button>
          </div>
        ) : null;

      if (primaryCliTool && onRunWithCli) {
        return (
          <div className="flex flex-col gap-2">
            {mcpSetupHintBanner}
            <div className={stickyRowClass}>
              <span className="min-w-0 text-xs text-muted-foreground">
                {task.previous_attempt
                  ? t("可直接启动本机工具接续上次进度，或复制指令给其他 Agent")
                  : t("可直接启动本机工具开始执行，或复制指令给其他 Agent")}
              </span>
              <div className={cn("flex flex-wrap items-center gap-2", !isCanvas && "shrink-0")}>
                <Button
                  size="sm"
                  variant="outline"
                  className={stickyBtnClass}
                  onClick={() => void copyPickupPrompt()}
                >
                  {pickupCopied ? (
                    <Check data-icon="inline-start" className="size-3.5" />
                  ) : (
                    <Copy data-icon="inline-start" className="size-3.5" />
                  )}
                  {pickupCopied ? t("已复制") : t("复制任务指令")}
                </Button>
                {availableCliTools.length > 1 ? (
                  <div className="inline-flex items-center">
                    <Button
                      size="sm"
                      disabled={busy}
                      className={cn(stickyBtnClass, "rounded-r-none")}
                      onClick={() => onRunWithCli(task, primaryCliTool.tool)}
                    >
                      <Play data-icon="inline-start" className="size-3.5" />
                      {t("立即执行（{0}）", primaryCliTool.label)}
                    </Button>
                    <Popover open={cliMenuOpen} onOpenChange={setCliMenuOpen}>
                      <PopoverTrigger asChild>
                        <Button
                          size="sm"
                          disabled={busy}
                          aria-label={t("选择执行工具")}
                          className={cn(
                            stickyBtnClass,
                            "rounded-l-none border-l border-primary-foreground/20 px-1.5",
                          )}
                        >
                          <ChevronDown className="size-3.5" />
                        </Button>
                      </PopoverTrigger>
                      <PopoverContent
                        align="end"
                        sideOffset={6}
                        className="w-[180px] rounded-lg border-border bg-popover p-1.5"
                      >
                        <div className="flex flex-col gap-0.5 text-xs">
                          {availableCliTools.map((item) => (
                            <button
                              key={item.tool}
                              type="button"
                              onClick={() => {
                                setCliMenuOpen(false);
                                onRunWithCli(task, item.tool);
                              }}
                              className="flex w-full cursor-pointer items-center gap-2 rounded-[5px] px-2 py-1.5 text-left text-foreground transition-colors hover:bg-accent"
                            >
                              <AgentBrandLogo
                                brand={item.tool === "claude" ? "claude" : "openai"}
                                className="size-3.5 shrink-0"
                              />
                              <span>{t("用 {0} 执行", item.label)}</span>
                            </button>
                          ))}
                        </div>
                      </PopoverContent>
                    </Popover>
                  </div>
                ) : (
                  <Button
                    size="sm"
                    disabled={busy}
                    className={stickyBtnClass}
                    onClick={() => onRunWithCli(task, primaryCliTool.tool)}
                  >
                    <Play data-icon="inline-start" className="size-3.5" />
                    {t("立即执行（{0}）", primaryCliTool.label)}
                  </Button>
                )}
              </div>
            </div>
          </div>
        );
      }

      return (
        <div className="flex flex-col gap-2">
          {mcpSetupHintBanner}
          <div className={stickyRowClass}>
            <span className="text-xs text-muted-foreground">
              {task.previous_attempt
                ? t("复制后发给新 Agent，即可接续上次进度")
                : t("复制后发给本机 Agent，即可开始执行任务")}
            </span>
            <Button size="sm" className={stickyBtnClass} onClick={() => void copyPickupPrompt()}>
              {pickupCopied ? (
                <Check data-icon="inline-start" className="size-3.5" />
              ) : (
                <Copy data-icon="inline-start" className="size-3.5" />
              )}
              {pickupCopied ? t("已复制") : t("复制任务指令")}
            </Button>
          </div>
        </div>
      );
    }
    if (task.status === "awaiting_plan_review" && task.plan) {
      return (
        <div className={isCanvas ? "flex flex-col gap-2" : "flex flex-col gap-2 sm:flex-row sm:items-center"}>
          <Input
            value={replyText}
            onChange={(e) => onReplyTextChange(e.target.value)}
            placeholder={t("选填：方案意见（打回时必填）")}
            className={cn("flex-1 text-xs", isCanvas ? "h-7" : "h-8")}
          />
          <div className="flex shrink-0 items-center gap-2">
            <Button
              size="sm"
              variant="danger"
              className={stickyBtnClass}
              disabled={busy || !replyText.trim()}
              onClick={() => onReply(task.task_id, "reject_plan", replyText)}
            >
              {t("打回方案")}
            </Button>
            <Button
              size="sm"
              className={stickyBtnClass}
              disabled={busy}
              onClick={() => onReply(task.task_id, "approve_plan", replyText)}
            >
              <CheckCircle2 data-icon="inline-start" className="size-3.5" />
              {t("批准方案")}
            </Button>
          </div>
        </div>
      );
    }
    if (task.status === "needs_input") {
      return (
        <div className="flex items-center gap-2">
          <Input
            value={replyText}
            onChange={(e) => onReplyTextChange(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey && replyText.trim() && !busy) {
                e.preventDefault();
                onReply(task.task_id, "answer", replyText);
              }
            }}
            placeholder={t("回复 {0}，发送后它将继续执行…", questionSenderLabel)}
            className={cn("flex-1 text-xs", isCanvas ? "h-7" : "h-8")}
          />
          <Button
            size="sm"
            className={stickyBtnClass}
            disabled={busy || !replyText.trim()}
            onClick={() => onReply(task.task_id, "answer", replyText)}
          >
            <Send data-icon="inline-start" className="size-3.5" />
            {t("回复")}
          </Button>
        </div>
      );
    }
    if (task.status === "awaiting_review") {
      return (
        <div className={isCanvas ? "flex flex-col gap-2" : "flex flex-col gap-2 sm:flex-row sm:items-center"}>
          <Input
            value={replyText}
            onChange={(e) => onReplyTextChange(e.target.value)}
            placeholder={t("验收意见（打回返工时必填）")}
            className={cn("flex-1 text-xs", isCanvas ? "h-7" : "h-8")}
          />
          <div className="flex shrink-0 items-center gap-2">
            <Button
              size="sm"
              variant="warning"
              className={stickyBtnClass}
              disabled={busy || !replyText.trim()}
              onClick={() => onReply(task.task_id, "request_revision", replyText)}
            >
              {t("打回返工")}
            </Button>
            <Button
              size="sm"
              className={stickyBtnClass}
              disabled={busy}
              onClick={() => onReply(task.task_id, "accept", replyText)}
            >
              <CheckCircle2 data-icon="inline-start" className="size-3.5" />
              {t("验收通过")}
            </Button>
          </div>
        </div>
      );
    }
    if (task.status === "completed" && pendingMerge) {
      return (
        <div className={stickyRowClass}>
          <span className="inline-flex items-center gap-1.5 text-xs font-medium text-link-accent">
            <GitMerge className="size-3.5 shrink-0" />
            {t("已验收通过，代码尚在隔离副本中")}
          </span>
          <Button
            size="sm"
            className={stickyBtnClass}
            disabled={busy}
            onClick={() => onMergeWorktree(task)}
          >
            <GitMerge data-icon="inline-start" className="size-3.5" />
            {t("合并改动到主目录")}
          </Button>
        </div>
      );
    }
    if (task.status === "blocked_by_dependency") {
      return (
        <div className={stickyRowClass}>
          <span className="text-xs text-status-warning">
            {t("确认后可以跳过前置任务并继续执行当前任务")}
          </span>
          <Button
            size="sm"
            variant="warning"
            className={stickyBtnClass}
            disabled={busy}
            onClick={() => onUnblock(task)}
          >
            <SkipForward data-icon="inline-start" className="size-3.5" />
            {t("确认继续")}
          </Button>
        </div>
      );
    }
    if (task.host_restarted_stale && !isTerminal(task.status) && canRequeue) {
      return (
        <div className={stickyRowClass}>
          <span className="text-xs text-status-warning">{t("应用或电脑曾重启，原 Agent 会话可能已断开")}</span>
          <Button
            size="sm"
            variant="warning"
            className={stickyBtnClass}
            disabled={busy}
            onClick={() => onRequeue(task)}
          >
            <RotateCcw data-icon="inline-start" className="size-3.5" />
            {t("更换 Agent 接手")}
          </Button>
        </div>
      );
    }
    if (task.status === "running" && canRequeue) {
      return (
        <div className={stickyRowClass}>
          <span className="text-xs text-muted-foreground">
            {t("{0} 执行中，如遇限额或中断可随时换人接手", workerLabel)}
          </span>
          <Button
            size="sm"
            variant="outline"
            className={stickyBtnClass}
            disabled={busy}
            onClick={() => onRequeue(task)}
          >
            <RotateCcw data-icon="inline-start" className="size-3.5" />
            {t("更换 Agent 接手")}
          </Button>
        </div>
      );
    }
    if (
      (task.status === "timed_out" ||
        task.status === "failed" ||
        task.status === "escalated_to_user") &&
      canRequeue
    ) {
      const hasWorktree = Boolean(task.worktree_branch && !task.worktree_cleaned);
      return (
        <div className={stickyRowClass}>
          <span className="text-xs text-status-warning">
            {hasWorktree
              ? t("已保留独立副本改动，可交由新 Agent 接手继续")
              : t("可重新交由其他 Agent 接手执行")}
          </span>
          <Button
            size="sm"
            variant="warning"
            className={stickyBtnClass}
            disabled={busy}
            onClick={() => onRequeue(task)}
          >
            <RotateCcw data-icon="inline-start" className="size-3.5" />
            {t("更换 Agent 接手")}
          </Button>
        </div>
      );
    }
    return null;
  })();

  const stickyHasRequeue =
    canRequeue &&
    ((task.host_restarted_stale && !isTerminal(task.status)) ||
      task.status === "running" ||
      task.status === "timed_out" ||
      task.status === "failed" ||
      task.status === "escalated_to_user");

  const isHandoffLimitEscalated = Boolean(
    task.terminal_reason && /^max handoffs \(\d+\) reached/i.test(task.terminal_reason.trim()),
  );
  const escalatedTitleText = isHandoffLimitEscalated
    ? t("此任务已暂停自动交接，需要你人工介入确认")
    : t("此任务已暂停自动返工，需要你人工介入确认");
  const escalatedReasonText = task.terminal_reason
    ? formatTerminalReason(t, diagnostic, task.terminal_reason)
    : t("任务已达到最大返工轮次上限。你可以检查下方的代码差异与交接文件，决定合并副本、放弃副本，或归档后重新派发。");
  const dangerTerminalReasonText = task.terminal_reason
    ? formatTerminalReason(t, diagnostic, task.terminal_reason)
    : task.status === "timed_out"
      ? t("任务在约定时间内未完成，已自动超时结束。")
      : task.status === "denied"
        ? t("该任务已在确认阶段被拒绝。")
        : t("任务执行异常终止，请检查下方事件记录或副本状态。");

  const bodyContent = (
    <div className="flex min-w-0 flex-col gap-2 text-sm">
      {/* 1. 仅在异常 / 交棒 / 签收态展示状态提示横幅 */}
      {task.spec.parent_task_id ? (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border bg-muted/30 px-3 py-2 text-xs">
          <span className="text-muted-foreground">
            {t(
              "子任务 · 受父任务 {0} 权限与边界约束",
              parentTask
                ? [formatTaskShortCode(parentTask.short_code), parentTask.spec.title]
                    .filter(Boolean)
                    .join(" ")
                : task.spec.parent_task_id,
            )}
          </span>
          {parentTask &&
          onSelectDependencyTask &&
          !parentTask.archived &&
          !archivedSpaceIds?.has(parentTask.space_id) ? (
            <button
              type="button"
              onClick={() => onSelectDependencyTask(parentTask.task_id, parentTask.space_id)}
              className="inline-flex shrink-0 cursor-pointer items-center gap-1 font-medium text-link-accent hover:underline"
            >
              <span>{t("查看父任务")}</span>
              <ArrowRight className="size-3" />
            </button>
          ) : parentTask && (parentTask.archived || archivedSpaceIds?.has(parentTask.space_id)) ? (
            <Badge variant="outline" className="shrink-0 px-1.5 py-0 text-[10px]">
              {t("已归档")}
            </Badge>
          ) : null}
        </div>
      ) : null}

      {task.status === "escalated_to_user" ? (
        <div className="flex flex-col gap-1.5 rounded-lg border border-status-error/45 bg-status-error/10 p-3 text-xs text-status-error">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="inline-flex min-w-0 items-center gap-1.5 font-medium">
              <AlertTriangle className="size-4 shrink-0" />
              <span>{escalatedTitleText}</span>
            </span>
            {renderTroubleshootMenu(escalatedReasonText)}
          </div>
          <span className="text-foreground/85">{escalatedReasonText}</span>
        </div>
      ) : null}

      {isDangerTerminal ? (
        <div className="flex flex-col gap-1.5 rounded-lg border border-status-error/40 bg-status-error/10 p-3 text-xs text-status-error">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="inline-flex min-w-0 items-center gap-1.5 font-medium">
              <XCircle className="size-4 shrink-0" />
              <span>{meta.label}</span>
            </span>
            {task.status === "denied" ? (
              <Tooltip>
                <TooltipTrigger asChild>
                  <button
                    type="button"
                    onClick={() => void copyRejectionFeedback()}
                    className="inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded-md border border-status-error/35 bg-background/55 px-2 text-[11px] font-medium text-status-error transition-colors hover:bg-status-error/15 focus-visible:outline focus-visible:outline-ring"
                  >
                    {rejectionCopied ? (
                      <Check className="size-3 shrink-0 text-status-success" />
                    ) : (
                      <Copy className="size-3 shrink-0" />
                    )}
                    <span>{rejectionCopied ? t("已复制") : t("复制反馈")}</span>
                  </button>
                </TooltipTrigger>
                <TooltipContent side="bottom">
                  {t("复制任务摘要，粘贴给 {0} 说明拒绝原因", rejectionSenderTarget)}
                </TooltipContent>
              </Tooltip>
            ) : (
              renderTroubleshootMenu(dangerTerminalReasonText)
            )}
          </div>
          <span className="text-foreground/85">{dangerTerminalReasonText}</span>
        </div>
      ) : null}

      {isMutedTerminal && task.terminal_reason ? (
        <div className="flex flex-col gap-1 rounded-lg border border-border bg-muted/35 p-3 text-xs">
          <span className="font-medium text-foreground">{meta.label}</span>
          <span className="text-muted-foreground">
            {formatTerminalReason(t, diagnostic, task.terminal_reason)}
          </span>
        </div>
      ) : null}

      {task.status === "awaiting_muse_ack" ? (
        <div className="rounded-lg border border-border bg-card p-3 text-xs text-muted-foreground">
          {t("已送达 {0} 收件箱，等待对方拉取并签收。", museLabel)}
        </div>
      ) : null}

      {task.status === "muse_acked" ? (
        <div className="flex flex-col gap-1 rounded-lg border bg-muted/35 p-3 text-xs">
          <span className="font-medium text-foreground">
            {t("{0} 已签收此交接", museLabel)}
          </span>
          {task.muse_ack_note ? (
            <span className="text-muted-foreground">{task.muse_ack_note}</span>
          ) : null}
          {task.muse_result ? (
            <div className="mt-1.5 flex flex-col gap-1 border-t border-border pt-1.5">
              <span className="font-medium text-foreground">
                {task.muse_result.outcome === "failed"
                  ? t("{0} 报告未能完成", museLabel)
                  : t("{0} 交回了处理结果", museLabel)}
              </span>
              <span className="whitespace-pre-wrap break-words text-muted-foreground">
                {task.muse_result.summary}
              </span>
            </div>
          ) : null}
        </div>
      ) : null}

      {cliRun?.state === "failed" && task.status === "queued" ? (
        <div className="flex flex-col gap-1.5 rounded-[10px] border border-status-error/40 bg-status-error/10 p-3 text-xs text-status-error">
          <span className="inline-flex items-center gap-1.5 font-medium">
            <AlertTriangle className="size-4 shrink-0" />
            <span>
              {t(
                "启动 {0} 执行未成功",
                cliRun.tool === "claude" ? "Claude Code" : "Codex",
              )}
            </span>
          </span>
          {cliRun.error ? (
            <span className="text-foreground/85">{diagnostic(cliRun.error)}</span>
          ) : null}
          {cliRun.output_tail ? (
            <details className="group">
              <summary className="cursor-pointer text-[11px] text-muted-foreground hover:text-foreground">
                {t("查看工具输出日志")}
              </summary>
              <pre className="mt-1.5 max-h-36 overflow-auto rounded bg-background/70 p-2 font-mono text-[11px] whitespace-pre-wrap break-words text-foreground/85">
                {cliRun.output_tail}
              </pre>
            </details>
          ) : null}
        </div>
      ) : null}

      {task.previous_attempt ? (
        (() => {
          const prevReason = task.previous_attempt.reason.trim();
          const prevSummary = (task.previous_attempt.progress_summary ?? "").trim();
          const prevUserNote = (task.previous_attempt.user_note ?? "").trim();
          const prevNextStep = (task.previous_attempt.next_step ?? "").trim();
          const prevUnverified = task.previous_attempt.unverified ?? [];
          const changedCount = task.previous_attempt.changed_files.length;
          const showDistinctSummary = Boolean(prevSummary && prevSummary !== prevReason);
          const releasedByWorker = task.previous_attempt.released_by.startsWith("worker:");
          const managedCliHandled =
            cliRun?.state === "starting" ||
            cliRun?.state === "running" ||
            cliRun?.state === "stopped";
          const showExternalStopHint =
            task.status === "queued" && !releasedByWorker && !managedCliHandled;
          const externalAgentLabel = getExternalAgentLabel(task);
          return (
            <div className="flex flex-col gap-2.5 rounded-[10px] border border-border bg-card/60 p-3 text-xs">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex min-w-0 items-center gap-1.5">
                  <span className="font-medium text-foreground">{t("上次执行进度")}</span>
                  {changedCount > 0 ? (
                    <span className="text-[11px] text-muted-foreground tabular-nums">
                      · {t("{0} 个改动文件", changedCount)}
                    </span>
                  ) : null}
                </div>
                <div className="flex flex-wrap items-center gap-1.5">
                  {task.previous_attempt.auto_drafted ? (
                    <Badge
                      variant="warning"
                      title={t("系统自动草拟，未经前序 Agent 确认")}
                      className="px-1.5 py-0 text-[10px]"
                    >
                      {t("系统自动草拟")}
                    </Badge>
                  ) : null}
                  {task.previous_attempt.worktree_preserved ? (
                    <Badge variant="outline" className="px-1.5 py-0 text-[10px]">
                      {t("已保留原独立副本")}
                    </Badge>
                  ) : null}
                </div>
              </div>

              {task.previous_attempt.auto_drafted ? (
                <p className="rounded-md border border-status-warning/35 bg-status-warning/10 px-2.5 py-1.5 text-[11px] leading-[16px] text-status-warning">
                  {t("系统自动草拟，未经前序 Agent 确认，请先核实当前工作区改动。")}
                </p>
              ) : null}

              {(prevReason || showDistinctSummary) ? (
                <div className="flex flex-col gap-1.5">
                  {prevReason ? (
                    <p className="leading-[18px] text-muted-foreground">{prevReason}</p>
                  ) : null}
                  {showDistinctSummary ? (
                    <MarkdownView
                      content={prevSummary}
                      className="text-xs leading-[18px] text-foreground/95"
                    />
                  ) : null}
                </div>
              ) : null}

              {prevUserNote ? (
                <div className="flex flex-col gap-1 border-t border-border/60 pt-2">
                  <span className="text-[11px] font-medium text-muted-foreground">
                    {t("人工交接备注")}
                  </span>
                  <MarkdownView
                    content={prevUserNote}
                    className="text-xs leading-[18px] text-foreground/95"
                  />
                </div>
              ) : null}

              {prevNextStep ? (
                <div className="flex flex-col gap-1 border-t border-border/60 pt-2">
                  <span className="text-[11px] font-medium text-muted-foreground">
                    {t("下一步")}
                  </span>
                  <MarkdownView
                    content={prevNextStep}
                    className="text-xs leading-[18px] text-foreground/95"
                  />
                </div>
              ) : null}

              {prevUnverified.length > 0 ? (
                <div className="flex flex-col gap-1 border-t border-border/60 pt-2">
                  <span className="text-[11px] font-medium text-muted-foreground">
                    {t("待验证项")}
                  </span>
                  <ul className="space-y-1">
                    {prevUnverified.map((item, idx) => (
                      <li
                        key={idx}
                        className="flex items-start gap-1.5 leading-[18px] text-foreground/85"
                      >
                        <span className="mt-[7px] size-1.5 shrink-0 rounded-full bg-status-warning" />
                        <span className="min-w-0 flex-1">{item}</span>
                      </li>
                    ))}
                  </ul>
                </div>
              ) : null}

              {showExternalStopHint ? (
                <div className="border-t border-border/60 pt-2 text-[11px] leading-[17px] text-muted-foreground">
                  {externalAgentLabel
                    ? t(
                        "如果你是在独立窗口手动启动的 {0}，MuseLink 不能远程终止任务。切换前请先到对应的窗口停止任务，避免多个 Agent 同时操作同一份目录，引发冲突。",
                        externalAgentLabel,
                      )
                    : t(
                        "如果你是在独立窗口手动启动的 Agent，MuseLink 不能远程终止任务。切换前请先到对应的窗口停止任务，避免多个 Agent 同时操作同一份目录，引发冲突。",
                      )}
                </div>
              ) : null}
            </div>
          );
        })()
      ) : null}

      {/* 2. 焦点区置顶：结构化决策摘要卡 + 当前最需要决策或审阅的内容 */}
      {(() => {
        const isDecisionStage =
          task.status === "awaiting_approval" ||
          (task.status === "awaiting_plan_review" && Boolean(task.plan)) ||
          (task.status === "awaiting_review" && Boolean(task.latest_result)) ||
          task.status === "escalated_to_user";
        if (!isDecisionStage) return null;

        type DecisionRow = {
          label: string;
          value: ReactNode;
          fullWidth?: boolean;
        };

        let cardTitle = "";
        let rows: DecisionRow[] = [];

        if (task.status === "awaiting_approval") {
          cardTitle = t("入箱决策摘要");
          if (reverse) {
            rows = [
              { label: t("接收方"), value: museLabel },
              { label: t("附带交接文件"), value: t("{0} 个文件", task.handoff_files.length) },
            ];
          } else {
            rows = [
              {
                label: t("发起方"),
                value: (
                  <span className="inline-flex flex-wrap items-center gap-1.5">
                    <span>{museLabel}</span>
                    {task.spec.parent_task_id ? (
                      <Badge variant="outline" className="px-1.5 py-0 text-[10px]">
                        {t("子任务")}
                      </Badge>
                    ) : null}
                  </span>
                ),
              },
              {
                label: t("工作区模式"),
                value:
                  task.workspace_mode === "inplace" ? (
                    <Badge variant="warning" className="px-1.5 py-0 text-[10px]">
                      {t("原地修改")}
                    </Badge>
                  ) : (
                    t("隔离副本")
                  ),
              },
              {
                label: t("方案闸门"),
                value: task.spec.require_plan_review ? (
                  t("先审方案")
                ) : (
                  <Badge variant="warning" className="px-1.5 py-0 text-[10px]">
                    {t("直接施工")}
                  </Badge>
                ),
              },
              {
                label: t("范围约束"),
                value:
                  task.spec.scope_paths.length > 0
                    ? t(
                        "{0} 条允许路径 · {1} 条禁止项",
                        task.spec.scope_paths.length,
                        task.spec.out_of_scope.length,
                      )
                    : t("项目目录 · {0} 条禁止项", task.spec.out_of_scope.length),
              },
            ];
          }
        } else if (task.status === "awaiting_plan_review" && task.plan) {
          cardTitle = t("方案决策摘要");
          const normScopes = task.spec.scope_paths
            .map((p) => p.replace(/\\/g, "/").replace(/^\.\/+/, "").replace(/\/+$/, ""))
            .filter(Boolean);
          const sensitiveRe = /(^|\/)(\.env(\.|$)|\.git\/|id_rsa|id_ed25519|credentials|secrets?(\.|\/|$))/i;
          const flaggedPlanFiles = task.plan.files_to_touch.filter((raw) => {
            const p = raw.replace(/\\/g, "/").replace(/^\.\/+/, "");
            if (sensitiveRe.test(p)) return true;
            if (normScopes.length > 0) {
              return !normScopes.some((scope) => p === scope || p.startsWith(`${scope}/`));
            }
            return false;
          }).length;
          rows = [
            { label: t("计划改动"), value: t("{0} 个文件", task.plan.files_to_touch.length) },
            {
              label: t("范围预检"),
              value:
                flaggedPlanFiles > 0 ? (
                  <Badge variant="warning" className="px-1.5 py-0 text-[10px]">
                    {t("{0} 处需复核", flaggedPlanFiles)}
                  </Badge>
                ) : (
                  t("未见明显越界")
                ),
            },
            {
              label: t("自报风险"),
              value:
                task.plan.risks.length > 0 ? (
                  <Badge variant="warning" className="px-1.5 py-0 text-[10px]">
                    {t("{0} 项", task.plan.risks.length)}
                  </Badge>
                ) : (
                  t("无")
                ),
            },
            {
              label: t("工作区模式"),
              value:
                task.workspace_mode === "inplace" ? (
                  <Badge variant="warning" className="px-1.5 py-0 text-[10px]">
                    {t("原地修改")}
                  </Badge>
                ) : (
                  t("隔离副本")
                ),
            },
          ];
        } else if (task.status === "awaiting_review" && task.latest_result) {
          cardTitle = t("验收决策摘要");
          const gitEv = task.latest_result.git_evidence;
          const driftAlertCount =
            gitEv.drift_warnings.length > 0
              ? gitEv.drift_warnings.length
              : gitEv.sensitive_paths_touched.length + gitEv.out_of_scope_paths_touched.length;
          const irreversibleCount =
            (task.side_effects ?? []).filter((item) => !item.reversible).length +
            (task.irreversible_side_effects_dropped ?? 0);
          const claimWarnCount = claimDriftNotices.length + claimStaleRefs.length;
          rows = [
            {
              label: t("核验改动"),
              value: gitEv.git_available
                ? t("{0} 个文件", gitEv.task_changed_files.length)
                : t("非 Git 目录"),
            },
            {
              label: t("越界与敏感路径"),
              value:
                driftAlertCount > 0 ? (
                  <Badge variant="danger" className="px-1.5 py-0 text-[10px]">
                    {t("{0} 处告警", driftAlertCount)}
                  </Badge>
                ) : (
                  t("无告警")
                ),
            },
            {
              label: t("副作用与漂移"),
              value:
                irreversibleCount > 0 || claimWarnCount > 0 ? (
                  <span className="inline-flex flex-wrap items-center justify-end gap-1">
                    {irreversibleCount > 0 ? (
                      <Badge variant="warning" className="px-1.5 py-0 text-[10px]">
                        {t("{0} 项不可逆副作用", irreversibleCount)}
                      </Badge>
                    ) : null}
                    {claimWarnCount > 0 ? (
                      <Badge variant="warning" className="px-1.5 py-0 text-[10px]">
                        {t("{0} 处上下文漂移", claimWarnCount)}
                      </Badge>
                    ) : null}
                  </span>
                ) : (
                  t("无异常")
                ),
            },
            {
              label: t("修订轮次"),
              value: t("第 {0} / {1} 轮", task.revision, task.spec.max_revisions),
            },
          ];
        } else if (task.status === "escalated_to_user") {
          cardTitle = t("熔断放行摘要");
          rows = [
            {
              label: t("触发原因"),
              value: isHandoffLimitEscalated
                ? t("交接达上限（{0}/{1}）", task.handoff_count ?? 0, task.max_handoffs ?? 4)
                : t("返工达上限（{0}/{1}）", task.revision, task.spec.max_revisions),
            },
            {
              label: t("副本状态"),
              value:
                task.worktree_branch && !task.worktree_cleaned
                  ? t("已保留独立副本")
                  : t("原地工作区"),
            },
            {
              label: t("放行影响"),
              value: t("放行后对应上限 +1 并重新入队，其他边界不变"),
              fullWidth: true,
            },
          ];
        }

        return (
          <div className="flex flex-col gap-2 rounded-[10px] border border-border bg-muted/25 px-3 py-2.5 text-xs">
            <span className="text-[11px] font-medium text-muted-foreground">{cardTitle}</span>
            <div
              className={cn(
                "grid gap-x-3 gap-y-1.5",
                isCanvas ? "grid-cols-1" : "grid-cols-1 sm:grid-cols-2",
              )}
            >
              {rows.map((row) => (
                <div
                  key={row.label}
                  className={cn(
                    "flex min-w-0 items-center justify-between gap-2",
                    row.fullWidth && !isCanvas && "sm:col-span-2",
                  )}
                >
                  <span className="shrink-0 text-[11px] text-muted-foreground">{row.label}</span>
                  <span className="min-w-0 truncate text-right font-medium text-foreground">
                    {row.value}
                  </span>
                </div>
              ))}
            </div>
          </div>
        );
      })()}

      {(() => {
        const advices = task.assistant_advices ?? [];
        if (advices.length === 0) return null;
        const latestAdvice = advices[advices.length - 1];
        const earlierAdvices = advices.slice(0, -1).reverse();
        const adviceMatchesCurrentStage =
          !latestAdvice.task_status || latestAdvice.task_status === task.status;
        const adviceStageLabel = latestAdvice.task_status
          ? statusMeta(t, latestAdvice.task_status).label
          : null;
        const hasReplyInput =
          task.status === "awaiting_plan_review" ||
          task.status === "needs_input" ||
          task.status === "awaiting_review";
        const isDecisionFocus =
          adviceMatchesCurrentStage &&
          (hasReplyInput || task.status === "escalated_to_user");
        const stanceBadge =
          latestAdvice.stance === "concern"
            ? { variant: "danger" as const, label: t("存在偏差") }
            : latestAdvice.stance === "caution"
              ? { variant: "warning" as const, label: t("需留意") }
              : { variant: "secondary" as const, label: t("建议通过") };

        const adviceBody = (
          <div className="flex min-w-0 flex-col gap-2 text-xs">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                <MuseLogo className="size-3.5 shrink-0" />
                <span className="font-medium text-foreground">{t("Muse 助理意见")}</span>
                <Badge variant={stanceBadge.variant} className="px-1.5 py-0 text-[10px]">
                  {stanceBadge.label}
                </Badge>
                {!adviceMatchesCurrentStage && adviceStageLabel ? (
                  <Badge variant="outline" className="px-1.5 py-0 text-[10px]">
                    {adviceStageLabel}
                  </Badge>
                ) : null}
              </div>
              <span className="text-[11px] text-muted-foreground">{t("最终决策归你")}</span>
            </div>

            <MarkdownView
              content={latestAdvice.summary}
              className="text-xs leading-[18px] text-foreground/95"
            />

            {latestAdvice.referenced_guardrails && latestAdvice.referenced_guardrails.length > 0 ? (
              <div className="flex flex-wrap items-center gap-1">
                {latestAdvice.referenced_guardrails.map((rule, idx) => (
                  <span
                    key={idx}
                    className="rounded border border-border/80 bg-muted/45 px-1.5 py-0.5 text-[11px] text-muted-foreground [overflow-wrap:anywhere]"
                  >
                    {rule}
                  </span>
                ))}
              </div>
            ) : null}

            {latestAdvice.suggested_options && latestAdvice.suggested_options.length > 0 ? (
              <div className="flex flex-col gap-1 border-t border-border/60 pt-2">
                <span className="text-[11px] font-medium text-muted-foreground">
                  {hasReplyInput ? t("助理建议选项（点击填入回复框）") : t("助理建议选项")}
                </span>
                <div className="flex flex-wrap gap-1.5">
                  {latestAdvice.suggested_options.map((opt, idx) =>
                    hasReplyInput ? (
                      <button
                        key={idx}
                        type="button"
                        disabled={busy}
                        onClick={() => onReplyTextChange(opt)}
                        className="cursor-pointer rounded-md border border-border bg-background/80 px-2 py-1 text-left text-[11px] text-foreground transition-colors hover:bg-muted disabled:pointer-events-none disabled:opacity-50"
                      >
                        {opt}
                      </button>
                    ) : (
                      <span
                        key={idx}
                        className="rounded-md border border-border/70 bg-muted/35 px-2 py-1 text-[11px] text-muted-foreground"
                      >
                        {opt}
                      </span>
                    ),
                  )}
                </div>
              </div>
            ) : null}

            {earlierAdvices.length > 0 ? (
              <details className="border-t border-border/60 pt-1.5">
                <summary className="cursor-pointer text-[11px] text-muted-foreground hover:text-foreground">
                  {t("查看更早的 {0} 条助理意见", earlierAdvices.length)}
                </summary>
                <div className="mt-1.5 flex flex-col gap-1.5">
                  {earlierAdvices.map((item) => (
                    <div key={item.id} className="rounded bg-muted/35 p-2 text-[11px]">
                      <div className="mb-1 flex items-center justify-between gap-2 text-muted-foreground">
                        <span>{formatEventActor(t, item.actor)}</span>
                        <span>
                          {item.stance === "concern"
                            ? t("存在偏差")
                            : item.stance === "caution"
                              ? t("需留意")
                              : t("建议通过")}
                        </span>
                      </div>
                      <MarkdownView content={item.summary} className="text-[11px]" />
                    </div>
                  ))}
                </div>
              </details>
            ) : null}
          </div>
        );

        return isDecisionFocus ? (
          <div className="rounded-[10px] border border-border bg-card/65 p-3">{adviceBody}</div>
        ) : (
          <details className="group rounded-[10px] border border-border/80 bg-card/40 px-3 py-2">
            <summary className="flex cursor-pointer list-none items-center justify-between gap-2 text-xs font-medium text-muted-foreground select-none hover:text-foreground">
              <span className="inline-flex items-center gap-1.5">
                <ChevronRight className="size-3.5 transition-transform group-open:rotate-90" />
                {t("Muse 助理意见")}
              </span>
              <span className="inline-flex items-center gap-1.5">
                <Badge variant={stanceBadge.variant} className="px-1.5 py-0 text-[10px]">
                  {stanceBadge.label}
                </Badge>
                <span className="text-[11px] tabular-nums opacity-75">{advices.length}</span>
              </span>
            </summary>
            <div className="mt-2 border-t border-border/60 pt-2">{adviceBody}</div>
          </details>
        );
      })()}

      {dependencyBlockedFocusSection}
      {isPlanFocus ? planSection : null}
      {clarificationFocusSection}
      {isResultFocus ? resultSection : null}

      {/* 3. 任务目标与验收标准：列表视图直出双列卡片；画布窄抽屉中将验收标准折叠收纳 */}
      {!isCanvas ? (
        <div className="flex flex-col gap-2">
          <div className="flex flex-col gap-1">
            <span className="text-[11px] font-medium text-muted-foreground">
              {t("任务目标")}
            </span>
            <MarkdownView
              content={task.spec.goal}
              className="text-[13px] leading-[19px] text-foreground"
            />
          </div>
          {!reverse && (isSpecFocus || criteriaCount > 0) ? specCriteriaBody : null}
        </div>
      ) : (
        <div className="flex flex-col gap-2.5">
          <div className="flex flex-col gap-1">
            <span className="text-[11px] font-medium text-muted-foreground">
              {t("任务目标")}
            </span>
            <MarkdownView
              content={task.spec.goal}
              className="text-xs leading-[18px] text-foreground"
            />
          </div>
          {!reverse && criteriaCount > 0 ? (
            <details
              open={isSpecFocus || undefined}
              className="group min-w-0 rounded-[10px] border border-border/80 bg-card/40 px-3 py-2"
            >
              <summary className="flex cursor-pointer list-none items-center justify-between gap-2 text-xs font-medium text-muted-foreground select-none hover:text-foreground">
                <span className="inline-flex items-center gap-1.5">
                  <ChevronRight className="size-3.5 transition-transform group-open:rotate-90" />
                  {t("验收标准")}
                </span>
                <span className="text-[11px] tabular-nums opacity-75">
                  {task.spec.acceptance_criteria.length}
                </span>
              </summary>
              <div className="mt-2.5 flex min-w-0 flex-col gap-2.5 border-t border-border/60 pt-2.5">
                {specCriteriaBody}
              </div>
            </details>
          ) : null}
        </div>
      )}

      {/* 3.5 交接备忘（放在任务目标之后，默认折叠不挤占首屏；不可逆操作在标题行徽标警示） */}
      {(() => {
        const failedList = task.failed_attempts ?? [];
        const effectsList = task.side_effects ?? [];
        const totalNotes = failedList.length + effectsList.length;
        if (totalNotes === 0) return null;
        const hasIrreversible = effectsList.some((item) => item.reversible === false);
        return (
          <details
            key={`notes-${task.task_id}`}
            className="group min-w-0 rounded-[10px] border border-border/80 bg-card/40 px-3 py-2 text-xs"
          >
            <summary className="flex cursor-pointer list-none items-center justify-between gap-2 font-medium text-muted-foreground select-none hover:text-foreground">
              <span className="inline-flex items-center gap-1.5">
                <ChevronRight className="size-3.5 transition-transform group-open:rotate-90" />
                <span>{t("交接备忘")}</span>
              </span>
              <span className="inline-flex items-center gap-1.5">
                {hasIrreversible ? (
                  <Badge variant="warning" className="px-1.5 py-0 text-[10px]">
                    {t("含不可逆操作")}
                  </Badge>
                ) : null}
                <span className="text-[11px] tabular-nums opacity-75">{totalNotes}</span>
              </span>
            </summary>
            <div className="mt-2 flex min-w-0 flex-col gap-2.5 border-t border-border/60 pt-2">
              {failedList.length > 0 ? (
                <div className="flex min-w-0 flex-col gap-1">
                  <span className="text-[11px] font-medium text-muted-foreground">
                    {t("已验证的无效方案")}
                  </span>
                  <div className="flex min-w-0 flex-col gap-1">
                    {failedList.map((item, idx) => (
                      <div
                        key={idx}
                        className="flex min-w-0 flex-col gap-0.5 rounded-md bg-muted/40 px-2.5 py-1.5"
                      >
                        <span className="min-w-0 break-words [overflow-wrap:anywhere] font-medium text-foreground/90">
                          {item.approach}
                        </span>
                        {item.outcome || item.reason_ruled_out ? (
                          <span className="min-w-0 break-words [overflow-wrap:anywhere] text-muted-foreground">
                            {[item.outcome, item.reason_ruled_out].filter(Boolean).join(" · ")}
                          </span>
                        ) : null}
                      </div>
                    ))}
                  </div>
                  {(task.failed_attempts_dropped ?? 0) > 0 ? (
                    <span className="text-[11px] leading-[16px] text-muted-foreground">
                      {t(
                        "另有 {0} 条更早的无效方案因超过上限未展示。",
                        task.failed_attempts_dropped ?? 0,
                      )}
                    </span>
                  ) : null}
                </div>
              ) : null}
              {effectsList.length > 0 ? (
                <div className="flex min-w-0 flex-col gap-1">
                  <span className="text-[11px] font-medium text-muted-foreground">
                    {t("代码库外的操作记录")}
                    <span className="ml-1 font-normal opacity-75">· {t("由 Agent 自报")}</span>
                  </span>
                  <div className="flex min-w-0 flex-col gap-1">
                    {effectsList.map((item, idx) => (
                      <div
                        key={idx}
                        className="flex min-w-0 flex-col gap-1 rounded-md bg-muted/40 px-2.5 py-1.5"
                      >
                        <div className="flex min-w-0 items-start justify-between gap-2">
                          <span className="min-w-0 flex-1 break-words [overflow-wrap:anywhere] font-medium leading-[17px] text-foreground/90">
                            {item.action}
                          </span>
                          {item.reversible === false ? (
                            <Badge
                              variant="warning"
                              title={t("由 Agent 自报，MuseLink 无法自动回滚或验证仓库外操作")}
                              className="shrink-0 px-1.5 py-0 text-[10px]"
                            >
                              {t("不可逆")}
                            </Badge>
                          ) : null}
                        </div>
                        {item.target ? (
                          <code className="w-fit max-w-full break-all font-mono text-[11px] leading-[15px] text-muted-foreground">
                            {item.target}
                          </code>
                        ) : null}
                      </div>
                    ))}
                  </div>
                  {(task.side_effects_dropped ?? 0) > 0 ? (
                    <span className="text-[11px] leading-[16px] text-status-warning">
                      {(task.irreversible_side_effects_dropped ?? 0) > 0
                        ? t(
                            "另有 {0} 条外部操作记录因超过上限未展示（其中 {1} 条标为不可逆），请结合上下文与执行方核对。",
                            task.side_effects_dropped ?? 0,
                            task.irreversible_side_effects_dropped ?? 0,
                          )
                        : t(
                            "另有 {0} 条外部操作记录因超过上限未展示，请结合上下文与执行方核对。",
                            task.side_effects_dropped ?? 0,
                          )}
                    </span>
                  ) : null}
                </div>
              ) : null}
            </div>
          </details>
        );
      })()}

      {/* 4. 非焦点态下的代码结果与历史方案（自动折叠收纳） */}
      {!isResultFocus ? resultSection : null}
      {!isPlanFocus ? planSection : null}

      {/* 5. 交接文件（折叠收纳） */}
      <HandoffSection
        taskId={task.task_id}
        files={task.handoff_files}
        onOpenFolder={onOpenHandoffFolder}
      />

      {/* 6. 交接对话：合并历史确认提问与往来消息 / 追加指示（默认折叠，回复追问后自动展开） */}
      {handoffDialogItems.length > 0 || canPostMessage ? (
        <div className="min-w-0 rounded-[10px] border border-border/80 bg-card/40 px-3 py-2">
          <button
            type="button"
            aria-expanded={dialogOpen}
            onClick={() => setDialogOpen((v) => !v)}
            className="flex w-full cursor-pointer items-center justify-between gap-2 text-xs font-medium text-muted-foreground select-none hover:text-foreground"
          >
            <span className="inline-flex items-center gap-1.5">
              <ChevronRight
                className={cn("size-3.5 transition-transform", dialogOpen && "rotate-90")}
              />
              {t("交接对话")}
            </span>
            {handoffDialogItems.length > 0 ? (
              <span className="text-[11px] tabular-nums opacity-75">
                {handoffDialogItems.length}
              </span>
            ) : null}
          </button>
          {dialogOpen ? (
            <div className="mt-2 flex min-w-0 flex-col gap-2 border-t border-border/60 pt-2">
              {handoffDialogItems.length > 0 ? (
                <div
                  ref={dialogListRef}
                  className="flex max-h-56 flex-col gap-1.5 overflow-y-auto"
                >
                  {handoffDialogItems.map((item) =>
                    item.kind === "clarification" ? (
                      <div
                        key={`clar-${item.q.id}`}
                        className="flex flex-col gap-1 rounded bg-muted/40 p-2 text-xs"
                      >
                        <div className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground">
                          <span className="font-medium text-foreground">{questionSenderLabel}</span>
                          <span>{t("确认提问")}</span>
                        </div>
                        <span className="text-foreground/90">{item.q.question}</span>
                        {item.q.answer ? (
                          <span className="border-t border-border/50 pt-1 text-muted-foreground">
                            {formatAnswerPrefix(item.q.answered_by)}
                            {item.q.answer}
                          </span>
                        ) : null}
                      </div>
                    ) : (
                      <div
                        key={`msg-${item.msg.id}`}
                        className="flex flex-col gap-0.5 rounded bg-muted/40 p-2 text-xs"
                      >
                        <div className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground">
                          <span className="font-medium text-foreground">
                            {formatMessageSender(item.msg.sender_role, item.msg.sender_label)}
                          </span>
                          <span className="font-mono">#{item.msg.seq}</span>
                        </div>
                        <MarkdownView content={item.msg.body} className="text-xs" />
                      </div>
                    ),
                  )}
                </div>
              ) : null}
              {canPostMessage ? (
                <div className="flex gap-2">
                  <Input
                    value={messageText}
                    onChange={(e) => onMessageTextChange(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && !e.shiftKey && messageText.trim() && !busy) {
                        e.preventDefault();
                        onPostMessage(task.task_id, messageText);
                      }
                    }}
                    placeholder={t("向当前任务发送补充说明或追加指示…")}
                    className="h-8 text-xs"
                  />
                  <Button
                    size="sm"
                    variant="outline"
                    className="h-8"
                    disabled={busy || !messageText.trim()}
                    onClick={() => onPostMessage(task.task_id, messageText)}
                  >
                    <Send data-icon="inline-start" className="size-3.5" />
                    {t("发送")}
                  </Button>
                </div>
              ) : null}
            </div>
          ) : null}
        </div>
      ) : null}

      {/* 7. 前置依赖与继承关系（非阻断焦点态下折叠收纳） */}
      {(!isDependencyBlockedFocus && upstreamDeps.length > 0) || task.inherited_from_task_id ? (
        <details className="group rounded-[10px] border border-border/80 bg-card/40 px-3 py-2">
          <summary className="flex cursor-pointer list-none items-center justify-between gap-2 text-xs font-medium text-muted-foreground select-none hover:text-foreground">
            <span className="inline-flex items-center gap-1.5">
              <ChevronRight className="size-3.5 transition-transform group-open:rotate-90" />
              {t("前置任务")}
            </span>
            <span className="text-[11px] tabular-nums opacity-75">
              {(!isDependencyBlockedFocus ? upstreamDeps.length : 0) || 1}
            </span>
          </summary>
          <div className="mt-2 flex flex-col gap-2 border-t border-border/60 pt-2 text-xs">
            {!isDependencyBlockedFocus && upstreamDeps.length > 0 ? (
              <div className="flex flex-wrap items-center gap-1.5">
                {upstreamDeps.map(({ id, record }) => {
                  const depMeta = record ? statusMeta(t, record.status) : null;
                  return record && onSelectDependencyTask ? (
                    <button
                      key={id}
                      type="button"
                      onClick={() => onSelectDependencyTask(record.task_id, record.space_id)}
                      className="inline-flex max-w-full cursor-pointer items-center gap-1.5 rounded-md border border-border bg-background px-2 py-0.5 text-left transition-colors hover:border-foreground/35 hover:bg-muted/50"
                    >
                      <span className="truncate font-medium text-foreground">{record.spec.title}</span>
                      {depMeta ? (
                        <Badge variant={depMeta.variant} className="shrink-0 px-1.5 py-0 text-[10px] leading-4">
                          {depMeta.label}
                        </Badge>
                      ) : null}
                      <ArrowRight className="size-3 shrink-0 text-muted-foreground" />
                    </button>
                  ) : (
                    <code key={id} className="rounded border border-border bg-background px-2 py-0.5 font-mono text-[11px] text-muted-foreground">
                      {id}
                    </code>
                  );
                })}
              </div>
            ) : null}
            {task.inherited_from_task_id ? (
              <div className="flex flex-wrap items-center gap-1.5 text-[11px] text-muted-foreground">
                <GitBranch className="size-3.5 shrink-0 text-link-accent" />
                <span>
                  {t(
                    "独立副本已继承上游提交：{0}",
                    inheritedTask ? inheritedTask.spec.title : task.inherited_from_task_id,
                  )}
                </span>
              </div>
            ) : null}
          </div>
        </details>
      ) : null}

      {/* 7.5 子任务列表（当该任务拆分了子任务时展示） */}
      {childTasks.length > 0 ? (
        <details className="group rounded-[10px] border border-border/80 bg-card/40 px-3 py-2">
          <summary className="flex cursor-pointer list-none items-center justify-between gap-2 text-xs font-medium text-muted-foreground select-none hover:text-foreground">
            <span className="inline-flex items-center gap-1.5">
              <ChevronRight className="size-3.5 transition-transform group-open:rotate-90" />
              {t("子任务")}
            </span>
            <span className="text-[11px] tabular-nums opacity-75">{childTasks.length}</span>
          </summary>
          <div className="mt-2 flex flex-wrap items-center gap-1.5 border-t border-border/60 pt-2 text-xs">
            {childTasks.map((child) => {
              const childMeta = statusMeta(t, child.status);
              const childCode = formatTaskShortCode(child.short_code);
              const childArchived = child.archived || Boolean(archivedSpaceIds?.has(child.space_id));
              return onSelectDependencyTask && !childArchived ? (
                <button
                  key={child.task_id}
                  type="button"
                  onClick={() => onSelectDependencyTask(child.task_id, child.space_id)}
                  className="inline-flex max-w-full cursor-pointer items-center gap-1.5 rounded-md border border-border bg-background px-2 py-0.5 text-left transition-colors hover:border-foreground/35 hover:bg-muted/50"
                >
                  {childCode ? (
                    <span className="shrink-0 font-mono text-[11px] text-muted-foreground">
                      {childCode}
                    </span>
                  ) : null}
                  <span className="truncate font-medium text-foreground">{child.spec.title}</span>
                  <Badge variant={childMeta.variant} className="shrink-0 px-1.5 py-0 text-[10px] leading-4">
                    {childMeta.label}
                  </Badge>
                  <ArrowRight className="size-3 shrink-0 text-muted-foreground" />
                </button>
              ) : (
                <span
                  key={child.task_id}
                  className="inline-flex max-w-full items-center gap-1.5 rounded-md border border-border/70 bg-muted/30 px-2 py-0.5 text-muted-foreground"
                >
                  {childCode ? (
                    <span className="shrink-0 font-mono text-[11px]">{childCode}</span>
                  ) : null}
                  <span className="truncate">{child.spec.title}</span>
                  <Badge variant="outline" className="shrink-0 px-1.5 py-0 text-[10px] leading-4">
                    {childArchived ? t("已归档") : childMeta.label}
                  </Badge>
                </span>
              );
            })}
          </div>
        </details>
      ) : null}

      {/* 7.6 接手时仓库/引用变更提醒（尚无交付结果时的独立提示） */}
      {!task.latest_result && hasClaimIntegrityWarnings ? (
        <div className="flex min-w-0 flex-col gap-1 rounded-[10px] border border-status-warning/40 bg-status-warning/10 px-3 py-2.5 text-xs text-status-warning">
          <div className="flex items-center justify-between gap-2">
            <span className="font-medium">{t("最近接手时的仓库或引用变更提醒")}</span>
            <Badge variant="warning" className="px-1.5 py-0 text-[10px]">
              {t("系统核验")}
            </Badge>
          </div>
          {claimDriftNotices.map((notice, i) => (
            <span key={`pre-drift-${i}`} className="min-w-0 [overflow-wrap:anywhere] text-foreground/90">
              {notice}
            </span>
          ))}
          {claimStaleRefs.length > 0 ? (
            <span className="min-w-0 [overflow-wrap:anywhere] text-foreground/90">
              {t("引用文件已变化或不可读：{0}", claimStaleRefs.join(", "))}
            </span>
          ) : null}
        </div>
      ) : null}

      {/* 7.8 空间对齐条款（有条款时默认折叠收纳，核验时一键展开对照） */}
      {spaceGuardrails.length > 0 ? (
        <details className="group rounded-[10px] border border-border/80 bg-card/40 px-3 py-2">
          <summary className="flex cursor-pointer list-none items-center justify-between gap-2 text-xs font-medium text-muted-foreground select-none hover:text-foreground">
            <span className="inline-flex items-center gap-1.5">
              <ChevronRight className="size-3.5 transition-transform group-open:rotate-90" />
              {t("空间对齐条款")}
            </span>
            <span className="text-[11px] tabular-nums opacity-75">{spaceGuardrails.length}</span>
          </summary>
          <ul className="mt-2 flex min-w-0 flex-col gap-1 border-t border-border/60 pt-2 text-xs text-foreground/90">
            {spaceGuardrails.map((rule, idx) => (
              <li key={idx} className="flex min-w-0 items-start gap-1.5 leading-[18px]">
                <span className="mt-1.5 size-1 shrink-0 rounded-full bg-muted-foreground/70" />
                <span className="min-w-0 [overflow-wrap:anywhere]">{rule}</span>
              </li>
            ))}
          </ul>
        </details>
      ) : null}

      {/* 8. 事件时间线与工作区技术详情（默认折叠收纳） */}
      {task.events.length > 0 || task.effective_cwd ? (
        <details className="group rounded-[10px] border border-border/80 bg-card/40 px-3 py-2">
          <summary className="flex cursor-pointer list-none items-center justify-between gap-2 text-xs font-medium text-muted-foreground select-none hover:text-foreground">
            <span className="inline-flex items-center gap-1.5">
              <ChevronRight className="size-3.5 transition-transform group-open:rotate-90" />
              {t("执行记录与目录")}
            </span>
            <span className="text-[11px] tabular-nums opacity-75">{task.events.length}</span>
          </summary>
          <div className="mt-2 flex flex-col gap-2 border-t border-border/60 pt-2 text-xs text-muted-foreground">
            {task.effective_cwd ? (
              <div className="flex flex-col gap-0.5 rounded bg-muted/35 px-2 py-1.5 font-mono text-[11px]">
                <span className="select-text break-all text-foreground/85">{task.effective_cwd}</span>
                <span className="text-[10px] text-muted-foreground tabular-nums">
                  {task.task_id} · {t("当前占用：{0}", formatBytes(task.disk_usage.total_bytes))}
                </span>
              </div>
            ) : null}
            {task.events.length > 0 ? (
              <div className="flex max-h-40 flex-col gap-1 overflow-auto">
                {task.events.map((ev) => (
                  <div key={ev.seq} className="flex flex-wrap items-center gap-1.5">
                    <span className="font-mono text-[11px] opacity-70">#{ev.seq}</span>
                    <span className="font-medium text-foreground">{formatEventKind(t, ev.kind)}</span>
                    <span className="text-[11px]">· {formatEventActor(t, ev.actor)}</span>
                    {ev.detail ? (
                      <span className="truncate text-[11px] text-muted-foreground/85">
                        — {formatEventDetail(t, diagnostic, ev.detail)}
                      </span>
                    ) : null}
                  </div>
                ))}
              </div>
            ) : null}
          </div>
        </details>
      ) : null}
    </div>
  );

  // 画布右侧检视栏模式（顶栏精简仅放操作按钮，正文置顶状态徽标与标题，吸底操作栏纵向排布）
  if (isCanvas) {
    return (
      <div className={cn("flex h-full min-h-0 flex-1 flex-col bg-card", className)}>
        <div className="flex h-11 shrink-0 items-center justify-end gap-1 border-b border-border px-4">
          {canRequeue && !stickyHasRequeue ? (
            <Tooltip>
              <TooltipTrigger asChild>
                <Button
                  size="sm"
                  variant="ghost"
                  aria-label={t("更换 Agent 接手")}
                  disabled={busy}
                  onClick={() => onRequeue(task)}
                  className="h-6 gap-1 whitespace-nowrap rounded-md px-1.5 text-[11px] text-muted-foreground hover:text-foreground"
                >
                  <RotateCcw className="size-3" />
                  {t("更换 Agent 接手")}
                </Button>
              </TooltipTrigger>
              <TooltipContent side="bottom">{t("保留独立副本改动与上下文，切换其他 Agent 继续完成")}</TooltipContent>
            </Tooltip>
          ) : null}
          {moreMenuButton}
          {onClose ? (
            <Button
              size="sm"
              variant="ghost"
              aria-label={t("关闭详情")}
              onClick={onClose}
              className="size-6 shrink-0 p-0 text-muted-foreground hover:text-foreground"
            >
              <X className="size-3.5" />
            </Button>
          ) : null}
        </div>
        <ScrollArea className="min-h-0 flex-1 [&>[data-slot=scroll-area-viewport]>div]:!block">
          <div className="flex min-w-0 flex-col gap-3 p-4">
            <div className="flex min-w-0 flex-col gap-2">
              <div className="flex flex-wrap items-center gap-1.5">
                <Badge variant={meta.variant} className="w-fit px-2 py-0.5 text-[10px] leading-4">
                  {meta.label}
                </Badge>
                {shortCodeLabel ? (
                  <Badge
                    variant="outline"
                    title={t("任务编号 {0}", shortCodeLabel)}
                    className="px-1.5 py-0.5 font-mono text-[11px] leading-4 tabular-nums"
                  >
                    {shortCodeLabel}
                  </Badge>
                ) : null}
                {(task.handoff_count ?? 0) > 0 ? (
                  <Badge
                    variant={
                      (task.handoff_count ?? 0) >= (task.max_handoffs ?? 4) ? "warning" : "outline"
                    }
                    className="px-1.5 py-0.5 text-[10px] leading-4 tabular-nums"
                  >
                    {t("交接 {0}/{1}", task.handoff_count ?? 0, task.max_handoffs ?? 4)}
                  </Badge>
                ) : null}
                {task.worktree_branch && !task.worktree_cleaned ? (
                  <Badge variant="outline" className="gap-1 px-2 py-0.5 text-[10px] leading-4">
                    <GitBranch className="size-2.5" />
                    {t("独立副本")}
                  </Badge>
                ) : null}
              </div>
              <h3 className="text-sm leading-5 font-bold text-foreground">{task.spec.title}</h3>
              <p title={subtitleTitle} className="flex items-center gap-1.5 font-mono text-[11px] leading-snug text-muted-foreground">
                <span className="min-w-0 truncate">{subtitleText}</span>
                {isUnverifiedWorker ? (
                  <span className="shrink-0 font-sans text-[10px] opacity-75">
                    · {t("自报，未验证")}
                  </span>
                ) : null}
              </p>
            </div>
            {bodyContent}
          </div>
        </ScrollArea>
        {stickyActionBar ? (
          <div className="shrink-0 border-t border-border bg-card px-4 py-2.5">
            {stickyActionBar}
          </div>
        ) : null}
      </div>
    );
  }

  // 列表视图右侧边到边主详情工作区（顶部空间栏 + 固定标题与换 Agent + 独立滚动正文 + 固定底部决策栏）
  return (
    <div
      className={cn(
        "flex h-full min-h-0 flex-col overflow-hidden bg-background",
        className,
      )}
    >
      {/* 顶部空间上下文与视图切换栏 */}
      {topBar ? (
        topBar
      ) : (
        <div className="flex h-11 shrink-0 items-center justify-between gap-2 border-b border-border bg-surface-rail px-4">
          <div className="flex min-w-0 items-center gap-2">
            {onBackToList ? (
              <Button
                size="sm"
                variant="ghost"
                className="h-7 gap-1 rounded-md px-1.5 text-xs text-muted-foreground hover:text-foreground sm:hidden"
                onClick={onBackToList}
              >
                <ArrowLeft className="size-3.5" />
                {t("列表")}
              </Button>
            ) : null}
            <span className="truncate text-xs font-medium text-foreground">
              {spaceLabel ?? ""}
            </span>
            {onEditSpaceContext ? (
              <button
                type="button"
                onClick={onEditSpaceContext}
                className="hidden shrink-0 cursor-pointer items-center gap-1 rounded px-1.5 py-0.5 text-[11px] text-muted-foreground transition-colors hover:bg-muted hover:text-foreground md:inline-flex"
                title={spaceDescription || t("编辑空间")}
              >
                <Pencil className="size-3" />
                {spaceDescription ? t("空间说明") : t("添加空间说明")}
              </button>
            ) : null}
          </div>
          <div className="flex shrink-0 items-center gap-1">
            {onSwitchToCanvas ? (
              <Button
                size="sm"
                variant="ghost"
                className="h-7 gap-1.5 rounded-md px-2 text-xs font-normal text-foreground hover:bg-muted/60"
                onClick={onSwitchToCanvas}
              >
                <LayoutGrid className="size-3.5 shrink-0" />
                {t("画布视图")}
              </Button>
            ) : null}
            {onRefresh ? (
              <Button
                size="sm"
                variant="ghost"
                className="h-7 gap-1.5 rounded-md px-2 text-xs font-normal text-foreground hover:bg-muted/60"
                disabled={refreshing}
                onClick={onRefresh}
              >
                <RefreshCw className={cn("size-3.5 shrink-0", refreshing && "animate-spin")} />
                {t("刷新")}
              </Button>
            ) : null}
          </div>
        </div>
      )}

      {/* 固定任务头部：标题 + 状态 + 常驻「换 Agent」与「⋯ 更多」 */}
      <div className="shrink-0 border-b border-border/70 bg-background px-5 py-3.5">
        <div className="mx-auto flex w-full max-w-[636px] items-start justify-between gap-3">
          <div className="flex min-w-0 flex-1 flex-col gap-1">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="min-w-0 text-[15px] leading-6 font-semibold text-foreground">
                {task.spec.title}
              </h2>
              <Badge variant={meta.variant} className="px-2 py-0.5 text-[10px] leading-4">
                {meta.label}
              </Badge>
              {shortCodeLabel ? (
                <Badge
                  variant="outline"
                  title={t("任务编号 {0}", shortCodeLabel)}
                  className="px-1.5 py-0.5 font-mono text-[11px] leading-4 tabular-nums"
                >
                  {shortCodeLabel}
                </Badge>
              ) : null}
              {(task.handoff_count ?? 0) > 0 ? (
                <Badge
                  variant={
                    (task.handoff_count ?? 0) >= (task.max_handoffs ?? 4) ? "warning" : "outline"
                  }
                  className="px-1.5 py-0.5 text-[10px] leading-4 tabular-nums"
                >
                  {t("交接 {0}/{1}", task.handoff_count ?? 0, task.max_handoffs ?? 4)}
                </Badge>
              ) : null}
              {task.worktree_branch && !task.worktree_cleaned ? (
                <Badge variant="outline" className="gap-1 px-2 py-0.5 text-[10px] leading-4">
                  <GitBranch className="size-2.5" />
                  {t("独立副本")}
                </Badge>
              ) : null}
            </div>
            <p title={subtitleTitle} className="flex items-center gap-1.5 font-mono text-xs leading-snug text-muted-foreground">
              <span className="min-w-0 truncate">{subtitleText}</span>
              {isUnverifiedWorker ? (
                <span className="shrink-0 font-sans text-[11px] opacity-75">
                  · {t("自报，未验证")}
                </span>
              ) : null}
            </p>
          </div>
          <div className="flex shrink-0 items-center gap-1.5">
            {canRequeue && !stickyHasRequeue ? (
              <Tooltip>
                <TooltipTrigger asChild>
                  <Button
                    size="sm"
                    variant="ghost"
                    className="h-7 gap-1.5 px-2 text-xs text-muted-foreground hover:text-foreground"
                    disabled={busy}
                    onClick={() => onRequeue(task)}
                  >
                    <RotateCcw className="size-3.5" />
                    {t("更换 Agent 接手")}
                  </Button>
                </TooltipTrigger>
                <TooltipContent side="bottom">
                  {t("保留当前独立副本改动与上下文，切换其他 Agent 继续完成")}
                </TooltipContent>
              </Tooltip>
            ) : null}
            {moreMenuButton}
          </div>
        </div>
      </div>

      {/* 任务详情独立滚动区（使用悬浮滚动条，避免展开折叠项时挤占内容宽度导致重排） */}
      <ScrollArea className="min-h-0 flex-1 [&>[data-slot=scroll-area-viewport]>div]:!block">
        <div className="mx-auto flex w-full max-w-[676px] min-w-0 flex-col gap-2 px-5 py-4">
          {bodyContent}
        </div>
      </ScrollArea>

      {/* 固定底部决策操作栏（与顶部工具栏同宽左右对齐，审批 / 验收 / 合并 / 回复 / 接单永不被滚动遮挡） */}
      {stickyActionBar ? (
        <div className="shrink-0 border-t border-border bg-surface-rail/75 px-4 py-3">
          {stickyActionBar}
        </div>
      ) : null}
    </div>
  );
}
