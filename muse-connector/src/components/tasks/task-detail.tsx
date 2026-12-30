import {
  LaunchModelPopover,
  TaskModelBar,
  modelSummary,
  type LaunchChoice,
} from "./cli-model";
import { useEffect, useRef, useState } from "react";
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
  FolderMinus,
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
  Undo2,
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
import { AppTooltip, Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { AgentBrandLogo, MuseLogo } from "@/components/tasks/brand-logos";
import { cliToolMeta, isManagedCliTool, targetWorkerMeta } from "@/lib/cli-tools";
import { DiffViewer } from "@/components/tasks/diff-viewer";
import { HandoffSection } from "@/components/tasks/handoff-section";
import { MarkdownView } from "@/components/tasks/markdown-view";
import {
  buildAgentPickupPrompt,
  buildMuseAlignmentPrompt,
  buildMuseHandoffNotice,
  buildRejectionFeedbackPrompt,
  buildTroubleshootPrompt,
  canRequeueTask,
  formatEndpointLabel,
  formatEventActor,
  formatEventDetail,
  formatEventKind,
  formatTaskShortCode,
  formatTerminalReason,
  getActiveAdviceEvalContext,
  getExternalAgentLabel,
  hasPendingWorktreeMerge,
  isArchivable,
  isReverseHandoff,
  isTerminal,
  orderClarificationOptions,
  partitionTaskAdvices,
  taskStatusMeta,
  trashCopy,
} from "@/components/tasks/task-meta";
import {
  formatBytes,
  type CliRunView,
  type DetectedCliTool,
  type LocalCliTool,
  type TargetWorker,
  type TaskDetailView,
} from "@/lib/use-bridge";
import { cn } from "@/lib/utils";

function TaskApprovalCountdown({
  baseExpiresInSec,
  receivedTick,
}: {
  baseExpiresInSec: number;
  receivedTick?: number;
}) {
  const { t } = useLanguage();
  const [tick, setTick] = useState(() => performance.now());
  useEffect(() => {
    setTick(performance.now());
    const timer = window.setInterval(() => setTick(performance.now()), 1000);
    return () => window.clearInterval(timer);
  }, [baseExpiresInSec, receivedTick]);

  const elapsedSec = receivedTick !== undefined ? Math.max(0, (tick - receivedTick) / 1000) : 0;
  const remaining = Math.max(0, Math.ceil(baseExpiresInSec - elapsedSec));
  const urgent = remaining <= 120;
  const text =
    remaining > 0
      ? (() => {
          const s = Math.max(0, Math.floor(remaining));
          const hrs = Math.floor(s / 3600);
          const mins = Math.floor((s % 3600) / 60);
          const secs = s % 60;
          const pad = (n: number) => String(n).padStart(2, "0");
          const formatted = hrs > 0 ? `${hrs}:${pad(mins)}:${pad(secs)}` : `${pad(mins)}:${pad(secs)}`;
          return t("剩余 {0}", formatted);
        })()
      : t("即将过期");

  return (
    <>
      <span aria-hidden="true" className="opacity-55">
        ·
      </span>
      <span
        className={cn(
          "tabular-nums",
          urgent ? "font-medium text-status-warning" : "text-muted-foreground",
        )}
      >
        {text}
      </span>
    </>
  );
}

export function TaskDetail({
  task,
  allTasks = [],
  archivedSpaceIds,
  mode = "list",
  topBar,
  spaceLabel,
  spaceDescription,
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
  detectedCliTools = [],
  availableCliTools = [],
  connectedMcpWorkers = [],
  defaultCliTool = null,
  cliRun = null,
  approvalExpiresInSec = null,
  approvalReceivedTick,
  onOverrideWorker,
  onRunWithCli,
  onChangeNextRun,
  savedModels = {},
  savedEfforts = {},
  nextRun = null,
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
    action:
      | "answer"
      | "approve_plan"
      | "reject_plan"
      | "accept"
      | "request_revision"
      | "evaluate_advice",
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
  detectedCliTools?: DetectedCliTool[];
  availableCliTools?: DetectedCliTool[];
  connectedMcpWorkers?: TargetWorker[];
  defaultCliTool?: LocalCliTool | null;
  cliRun?: CliRunView | null;
  approvalExpiresInSec?: number | null;
  approvalReceivedTick?: number;
  onOverrideWorker?: (task: TaskDetailView, newTool: TargetWorker | null) => void;
  onChangeNextRun?: (choice: LaunchChoice | null) => void;
  savedModels?: Partial<Record<LocalCliTool, string>>;
  savedEfforts?: Partial<Record<LocalCliTool, string>>;
  nextRun?: LaunchChoice | null;
  onRunWithCli?: (
    task: TaskDetailView,
    tool?: LocalCliTool,
    model?: string,
    effort?: string,
  ) => void;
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
  const [noticeCopied, setNoticeCopied] = useState(false);
  const [moreOpen, setMoreOpen] = useState(false);
  const [overrideOpen, setOverrideOpen] = useState(false);
  const [troubleshootOpen, setTroubleshootOpen] = useState(false);
  const [troubleshootCopied, setTroubleshootCopied] = useState(false);
  const [rejectionCopied, setRejectionCopied] = useState(false);
  const [alignmentCopied, setAlignmentCopied] = useState(false);
  const [summaryExpanded, setSummaryExpanded] = useState(false);
  const [dismissedAdviceKey, setDismissedAdviceKey] = useState<string | null>(null);
  const [expandedAdviceGuardrails, setExpandedAdviceGuardrails] = useState<Record<string, boolean>>({});
  const [dialogOpen, setDialogOpen] = useState(false);
  const [prevAttemptOpen, setPrevAttemptOpen] = useState(false);
  const [moreDetailsTab, setMoreDetailsTab] = useState<"process" | "events">("process");
  const [copiedMetaField, setCopiedMetaField] = useState<"cwd" | "id" | null>(null);
  const replyInputRef = useRef<HTMLInputElement | null>(null);
  const [selectedClarification, setSelectedClarification] = useState<{
    questionId: string;
    optionIndex: number;
    originalIndex: number;
    label: string;
  } | null>(null);
  const prevTaskStateRef = useRef<{ taskId: string; status: string } | null>(null);
  const dialogListRef = useRef<HTMLDivElement | null>(null);
  const noticeCopiedTimerRef = useRef<number | null>(null);
  const taskIdForReset = task?.task_id ?? "";
  const activeTaskIdRef = useRef(taskIdForReset);
  activeTaskIdRef.current = taskIdForReset;
  const currentTaskStatus = task?.status ?? "";
  const unansweredClarificationKey =
    task?.clarifications
      .filter((q) => !q.answer)
      .map((q) => q.id)
      .join(",") ?? "";
  const dialogItemCount =
    (task?.clarifications.length ?? 0) + (task?.messages?.length ?? 0);

  useEffect(() => {
    setSummaryExpanded(false);
    setDismissedAdviceKey(null);
    setExpandedAdviceGuardrails({});
    setAlignmentCopied(false);
    setOverrideOpen(false);
    setMoreDetailsTab("process");
    setCopiedMetaField(null);
  }, [taskIdForReset, task?.latest_result?.revision, task?.plan?.revision]);

  useEffect(() => {
    setNoticeCopied(false);
    if (noticeCopiedTimerRef.current !== null) {
      window.clearTimeout(noticeCopiedTimerRef.current);
      noticeCopiedTimerRef.current = null;
    }
    return () => {
      if (noticeCopiedTimerRef.current !== null) {
        window.clearTimeout(noticeCopiedTimerRef.current);
        noticeCopiedTimerRef.current = null;
      }
    };
  }, [taskIdForReset]);

  useEffect(() => {
    setSelectedClarification(null);
  }, [taskIdForReset, currentTaskStatus, unansweredClarificationKey]);

  useEffect(() => {
    setPrevAttemptOpen(
      currentTaskStatus === "queued" || currentTaskStatus === "escalated_to_user",
    );
  }, [taskIdForReset, currentTaskStatus]);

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

  const meta = taskStatusMeta(t, task);
  const shortCodeLabel = formatTaskShortCode(task.short_code);
  const reverse = isReverseHandoff(task);
  const originalTarget = task.target_worker ?? task.spec.target_worker ?? null;
  const effectiveTarget =
    task.effective_target_worker ?? task.routing_override ?? originalTarget;
  const effectiveTargetMeta = effectiveTarget ? targetWorkerMeta(effectiveTarget) : null;
  const effectiveTargetManaged = isManagedCliTool(effectiveTarget);
  const effectiveTargetAvailable = Boolean(
    effectiveTargetManaged && availableCliTools.some((item) => item.tool === effectiveTarget),
  );
  const cliActiveNow =
    cliRun?.state === "starting" ||
    cliRun?.state === "running" ||
    cliRun?.state === "verifying";
  const canOverrideWorker =
    !reverse &&
    !task.archived &&
    (task.status === "awaiting_approval" || task.status === "queued") &&
    !cliActiveNow &&
    Boolean(onOverrideWorker);
  const targetWorkerTooltip =
    effectiveTarget && originalTarget && effectiveTarget !== originalTarget
      ? t(
          "已改派给 {0}（原定 {1}）",
          targetWorkerMeta(effectiveTarget).label,
          targetWorkerMeta(originalTarget).label,
        )
      : effectiveTargetMeta
        ? t("指定由 {0} 执行", effectiveTargetMeta.label)
        : "";
  const overrideOptions: Array<{ tool: LocalCliTool; label: string; available: boolean }> =
    (detectedCliTools.length > 0
      ? detectedCliTools
      : (["claude", "codex", "antigravity"] as LocalCliTool[]).map((tool) => ({
          tool,
          label: cliToolMeta(tool).label,
          available: availableCliTools.some((a) => a.tool === tool),
        })));
  const externalOverrideOptions = connectedMcpWorkers.filter(
    (w) => !isManagedCliTool(w),
  );
  const inlineTargetControl =
    !reverse && !task.worker && effectiveTargetMeta ? (
      canOverrideWorker && onOverrideWorker ? (
        <Popover open={overrideOpen} onOpenChange={setOverrideOpen}>
          <AppTooltip content={`${targetWorkerTooltip} · ${t("点击改派执行工具")}`} side="bottom" align="start">
            <PopoverTrigger asChild>
              <button
                type="button"
                disabled={busy}
                aria-label={`${t("执行工具")} · ${effectiveTargetMeta.label}`}
                className="inline-flex h-5 cursor-pointer items-center gap-1 rounded px-1 leading-none text-foreground/90 transition-colors hover:bg-accent/60 hover:text-foreground focus-visible:outline focus-visible:outline-ring disabled:pointer-events-none disabled:opacity-50"
              >
                <AgentBrandLogo brand={effectiveTargetMeta.brand} className="size-3.5 shrink-0" />
                <span>{effectiveTargetMeta.label}</span>
                <ChevronDown className="size-3 shrink-0 text-muted-foreground/80" />
              </button>
            </PopoverTrigger>
          </AppTooltip>
          <PopoverContent align="start" className="w-56 p-1.5">
            <div className="px-2 py-1 text-[11px] font-medium text-muted-foreground">
              {t("改派执行工具")}
            </div>
            <div className="flex flex-col gap-0.5">
              {overrideOptions.map((opt) => {
                const active = opt.tool === effectiveTarget;
                return (
                  <button
                    key={opt.tool}
                    type="button"
                    disabled={busy || active}
                    onClick={() => {
                      setOverrideOpen(false);
                      onOverrideWorker(task, opt.tool);
                    }}
                    className={cn(
                      "flex w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-xs transition-colors hover:bg-accent/70 disabled:pointer-events-none",
                      active ? "bg-accent font-medium text-foreground" : "text-foreground/90",
                    )}
                  >
                    <span className="inline-flex min-w-0 items-center gap-1.5">
                      <AgentBrandLogo brand={cliToolMeta(opt.tool).brand} className="size-3.5 shrink-0" />
                      <span className="truncate">{opt.label}</span>
                    </span>
                    <span className="inline-flex shrink-0 items-center gap-1">
                      {!opt.available ? (
                        <span className="text-[10px] text-muted-foreground">{t("未安装")}</span>
                      ) : null}
                      {active ? <Check className="size-3 text-foreground" /> : null}
                    </span>
                  </button>
                );
              })}
              {externalOverrideOptions.length > 0 ? (
                <>
                  <Separator className="my-1" />
                  <div className="px-2 py-0.5 text-[10px] font-medium text-muted-foreground">
                    {t("已接入的本机 MCP")}
                  </div>
                  {externalOverrideOptions.map((worker) => {
                    const wMeta = targetWorkerMeta(worker);
                    const active = worker === effectiveTarget;
                    return (
                      <button
                        key={worker}
                        type="button"
                        disabled={busy || active}
                        onClick={() => {
                          setOverrideOpen(false);
                          onOverrideWorker(task, worker);
                        }}
                        className={cn(
                          "flex w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-xs transition-colors hover:bg-accent/70 disabled:pointer-events-none",
                          active ? "bg-accent font-medium text-foreground" : "text-foreground/90",
                        )}
                      >
                        <span className="inline-flex min-w-0 items-center gap-1.5">
                          <AgentBrandLogo brand={wMeta.brand} className="size-3.5 shrink-0" />
                          <span className="truncate">{wMeta.label}</span>
                        </span>
                        {active ? <Check className="size-3 shrink-0 text-foreground" /> : null}
                      </button>
                    );
                  })}
                </>
              ) : null}
              {task.routing_override ? (
                <>
                  <Separator className="my-1" />
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => {
                      setOverrideOpen(false);
                      onOverrideWorker(task, null);
                    }}
                    className="flex w-full cursor-pointer items-center gap-1.5 rounded-md px-2 py-1.5 text-left text-xs text-muted-foreground transition-colors hover:bg-accent/70 hover:text-foreground"
                  >
                    <RotateCcw className="size-3 shrink-0" />
                    <span>
                      {originalTarget
                        ? t("恢复原定（{0}）", targetWorkerMeta(originalTarget).label)
                        : t("清除改派")}
                    </span>
                  </button>
                </>
              ) : null}
            </div>
          </PopoverContent>
        </Popover>
      ) : (
        <AppTooltip content={targetWorkerTooltip} side="bottom" align="start">
          <span className="inline-flex h-5 items-center gap-1 leading-none text-foreground/90">
            <AgentBrandLogo brand={effectiveTargetMeta.brand} className="size-3.5 shrink-0" />
            <span>{effectiveTargetMeta.label}</span>
          </span>
        </AppTooltip>
      )
    ) : null;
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
  const questionSenderLabel =
    task.worker?.worker_name ??
    task.worker?.worker_kind ??
    task.previous_attempt?.worker?.worker_name ??
    task.previous_attempt?.worker?.worker_kind ??
    t("本机 Agent");
  const isCanvas = mode === "canvas";
  const canArchive = isArchivable(task.status);
  const canRequeue = canRequeueTask(task);
  const launches = task.cli_executions ?? [];
  const lastLaunch = launches[launches.length - 1];
  const showLaunchError = task.status === "queued" &&
    (!lastLaunch || lastLaunch.handoff === (task.handoff_count ?? 0));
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

  const copyMuseNotice = async () => {
    const copiedTaskId = task.task_id;
    try {
      await navigator.clipboard.writeText(buildMuseHandoffNotice(language, task));
      toast.success(t("提醒已复制，可粘贴到 {0} 的对话中", museLabel));
      if (activeTaskIdRef.current !== copiedTaskId) {
        return;
      }
      setNoticeCopied(true);
      if (noticeCopiedTimerRef.current !== null) {
        window.clearTimeout(noticeCopiedTimerRef.current);
      }
      noticeCopiedTimerRef.current = window.setTimeout(() => {
        setNoticeCopied(false);
        noticeCopiedTimerRef.current = null;
      }, 2200);
    } catch {
      toast.error(t("复制失败，请手动选中复制。"));
    }
  };

  const copyPickupPrompt = async () => {
    try {
      const prompt = buildAgentPickupPrompt(language, task, spaceLabel || t("默认空间"));
      await navigator.clipboard.writeText(prompt);
      setPickupCopied(true);
      toast.success(
        effectiveTargetMeta
          ? task.previous_attempt
            ? t(
                "任务指令已复制，请粘贴给 {0} 客户端接续上次进度",
                effectiveTargetMeta.label,
              )
            : t(
                "任务指令已复制，请粘贴给 {0} 客户端接手执行",
                effectiveTargetMeta.label,
              )
          : task.previous_attempt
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

  const copyMuseAlignment = async () => {
    try {
      const prompt = buildMuseAlignmentPrompt(
        language,
        task,
        spaceLabel || t("默认空间"),
      );
      await navigator.clipboard.writeText(prompt);
      setAlignmentCopied(true);
      toast.success(t("对齐摘要已复制，可粘贴到 {0} 的对话中", museLabel));
      window.setTimeout(() => setAlignmentCopied(false), 2200);
    } catch {
      toast.error(t("复制失败，请手动选中复制。"));
    }
  };

  const adoptAdviceIntoReplyInput = (adviceSummary: string) => {
    onReplyTextChange(adviceSummary.trim());
    window.requestAnimationFrame(() => {
      replyInputRef.current?.focus();
    });
  };

  const copyMetaValue = async (field: "cwd" | "id", value: string) => {
    try {
      await navigator.clipboard.writeText(value);
      setCopiedMetaField(field);
      toast.success(field === "cwd" ? t("路径已复制") : t("任务 ID 已复制"));
      window.setTimeout(() => {
        setCopiedMetaField((prev) => (prev === field ? null : prev));
      }, 2000);
    } catch {
      toast.error(t("复制失败，请手动选中复制。"));
    }
  };

  const formatEventTimeShort = (iso: string) => {
    const date = new Date(iso);
    if (Number.isNaN(date.getTime())) return "";
    try {
      return new Intl.DateTimeFormat(language, {
        hour: "2-digit",
        minute: "2-digit",
        hour12: false,
      }).format(date);
    } catch {
      return "";
    }
  };

  const formatEventTimeFull = (iso: string) => {
    const date = new Date(iso);
    if (Number.isNaN(date.getTime())) return iso;
    try {
      return date.toLocaleString(language, { hour12: false });
    } catch {
      return iso;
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

  // 精简副标题：第一行展示「方向 + 工具 + 模型/档位」，第二行单独展示项目目录，超长物理路径收进悬浮提示
  const shortProject = task.spec.root
    ? task.spec.cwd && task.spec.cwd !== "."
      ? `${task.spec.root}/${task.spec.cwd}`
      : task.spec.root
    : "";
  const hasModelSummary = Boolean(
    modelSummary(task, t) || (task.cli_executions && task.cli_executions.length > 0),
  );
  const routeTip = task.worker
    ? t("执行者名称由本机 MCP 客户端自报，未做身份验签；代码改动以 MuseLink 独立采集的 Git 差集为准。")
    : undefined;
  const pathTip = [task.task_id, task.effective_cwd || task.source_cwd]
    .filter(Boolean)
    .join(" · ");

  const subtitle = (
    <div className="flex min-w-0 flex-col gap-0.5">
      <div
        className={cn(
          "flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-0.5 leading-none text-muted-foreground",
          isCanvas ? "text-[11px]" : "text-xs",
        )}
      >
        {reverse ? (
          <span className="inline-flex h-5 shrink-0 items-center gap-1.5 leading-none">
            <AppTooltip content={routeTip} side="bottom" align="start">
              <span className="inline-flex items-center gap-1 text-foreground/90">
                <AgentBrandLogo
                  workerKind={task.worker?.worker_kind}
                  workerName={task.worker?.worker_name}
                  className="size-3.5 shrink-0"
                />
                <span>{workerLabel}</span>
              </span>
            </AppTooltip>
            <ArrowRight className="size-3 shrink-0 opacity-55" />
            <span className="inline-flex items-center gap-1">
              <MuseLogo className="size-3.5 shrink-0" />
              <span>{museLabel}</span>
            </span>
          </span>
        ) : (
          <span className="inline-flex h-5 shrink-0 items-center gap-1.5 leading-none">
            <span className="inline-flex items-center gap-1">
              <MuseLogo className="size-3.5 shrink-0" />
              <span>{museLabel}</span>
            </span>
            {inlineTargetControl ? (
              <>
                <ArrowRight className="size-3 shrink-0 opacity-55" />
                {inlineTargetControl}
              </>
            ) : task.worker ? (
              <>
                <ArrowRight className="size-3 shrink-0 opacity-55" />
                <AppTooltip content={routeTip} side="bottom" align="start">
                  <span className="inline-flex items-center gap-1 text-foreground/90">
                    <AgentBrandLogo
                      workerKind={task.worker.worker_kind}
                      workerName={task.worker.worker_name}
                      className="size-3.5 shrink-0"
                    />
                    <span>{workerLabel}</span>
                  </span>
                </AppTooltip>
              </>
            ) : workerLabel ? (
              <>
                <ArrowRight className="size-3 shrink-0 opacity-55" />
                <span>{workerLabel}</span>
              </>
            ) : null}
          </span>
        )}
        {hasModelSummary ? (
          <>
            <span aria-hidden="true" className="opacity-55">
              ·
            </span>
            <TaskModelBar task={task} compact={isCanvas} />
          </>
        ) : null}
      </div>
      {(() => {
        const showInplaceNotice =
          task.status === "awaiting_approval" && !reverse && task.workspace_mode === "inplace";
        const showSkipPlanNotice =
          task.status === "awaiting_approval" && !reverse && !task.spec.require_plan_review;
        if (!shortProject && !showInplaceNotice && !showSkipPlanNotice) return null;
        return (
          <div
            className={cn(
              "flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-0.5 leading-snug",
              isCanvas ? "text-[11px]" : "text-xs",
            )}
          >
            {shortProject ? (
              <AppTooltip
                content={pathTip}
                side="bottom"
                align="start"
                className="max-w-sm break-all"
              >
                <span className="max-w-full truncate font-mono text-muted-foreground/85">
                  {shortProject}
                </span>
              </AppTooltip>
            ) : null}
            {showInplaceNotice ? (
              <>
                {shortProject ? (
                  <span aria-hidden="true" className="text-muted-foreground/55">
                    ·
                  </span>
                ) : null}
                <AppTooltip
                  content={t("不创建独立副本，Agent 将直接修改此目录中的文件")}
                  side="bottom"
                  align="start"
                  className="max-w-xs"
                >
                  <span className="cursor-help text-status-warning">
                    {t("原地修改")}
                  </span>
                </AppTooltip>
              </>
            ) : null}
            {showSkipPlanNotice ? (
              <>
                {shortProject || showInplaceNotice ? (
                  <span aria-hidden="true" className="text-muted-foreground/55">
                    ·
                  </span>
                ) : null}
                <AppTooltip
                  content={t("此任务将直接进入执行，不经过方案审阅步骤")}
                  side="bottom"
                  align="start"
                  className="max-w-xs"
                >
                  <span className="cursor-help text-status-warning">
                    {t("跳过方案审阅")}
                  </span>
                </AppTooltip>
              </>
            ) : null}
          </div>
        );
      })()}
    </div>
  );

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
      task.status === "escalated_to_user" ||
      task.status === "timed_out" ||
      task.status === "failed");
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
            const depMeta = record ? taskStatusMeta(t, record) : null;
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

  const systemFailedChecklist = (task.latest_result?.checklist ?? []).filter(
    (item) => item.source === "system_verified" && item.status !== "passed",
  );
  const reportedFailedChecklist = (task.latest_result?.checklist ?? []).filter(
    (item) => item.source !== "system_verified" && item.status !== "passed",
  );
  const systemFailedRuns = (task.latest_result?.verification_runs ?? []).filter(
    (run) => run.source === "system_verified" && run.exit_code !== 0,
  );
  const reportedFailedRuns = (task.latest_result?.verification_runs ?? []).filter(
    (run) => run.source !== "system_verified" && run.exit_code !== 0,
  );
  const claimDriftNotices = task.last_claim_drift_notices ?? [];
  const claimStaleRefs = task.last_claim_stale_context_refs ?? [];
  const hasClaimIntegrityWarnings =
    claimDriftNotices.length > 0 || claimStaleRefs.length > 0;
  const irreversibleSideEffectCount =
    (task.side_effects ?? []).filter((item) => item.reversible === false).length +
    (task.irreversible_side_effects_dropped ?? 0);
  const reportedUnverified = task.latest_result?.unverified ?? [];
  const allFailedChecklist = [...systemFailedChecklist, ...reportedFailedChecklist];
  const allFailedRuns = [...systemFailedRuns, ...reportedFailedRuns];
  const hasResultAlerts = Boolean(
    task.latest_result &&
      (task.latest_result.git_evidence.drift_warnings.length > 0 ||
        hasClaimIntegrityWarnings ||
        irreversibleSideEffectCount > 0 ||
        allFailedChecklist.length > 0 ||
        allFailedRuns.length > 0 ||
        reportedUnverified.length > 0),
  );

  const resultSection = task.latest_result ? (
    <div className="flex flex-col gap-3 rounded-[10px] border border-border bg-card/45 p-3.5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-xs font-medium text-foreground">
            {t("交付结果")}
          </span>
          {task.status === "completed" && task.result_ack_required ? (
            <AppTooltip
              content={
                task.result_acked_at
                  ? t("该任务完成验收后，结果已同步给 {0}", museLabel)
                  : t("该任务完成验收后，等待 {0} 下次拉取结果", museLabel)
              }
              side="bottom"
            >
              <Badge
                variant={task.result_acked_at ? "secondary" : "outline"}
                className="px-1.5 py-0 text-[10px]"
              >
                {task.result_acked_at
                  ? t("已同步给 {0}", museLabel)
                  : t("待同步给 {0}", museLabel)}
              </Badge>
            </AppTooltip>
          ) : null}
          {task.latest_result.git_evidence.server_finalized_commit ? (
            <AppTooltip
              content={t("已由 MuseLink 在独立副本分支安全提交，未合并到主分支")}
              side="bottom"
            >
              <Badge variant="secondary" className="px-1.5 py-0 text-[10px]">
                {t("已本地提交")}
              </Badge>
            </AppTooltip>
          ) : null}
          {task.latest_result.git_evidence.has_uncommitted_changes ? (
            <AppTooltip
              content={t("当前副本仍有未提交改动，待人工审阅或合并时定稿")}
              side="bottom"
            >
              <Badge variant="warning" className="px-1.5 py-0 text-[10px]">
                {t("含未提交改动")}
              </Badge>
            </AppTooltip>
          ) : null}
        </div>
        {resultRevLabel || (task.status === "awaiting_review" && !reverse) ? (
          <div className="flex shrink-0 items-center gap-2">
            {resultRevLabel ? (
              <span className="truncate font-mono text-[11px] text-muted-foreground">
                {resultRevLabel}
              </span>
            ) : null}
            {task.status === "awaiting_review" && !reverse ? (
              <AppTooltip
                content={t("复制精简结论与改动文件清单，方便粘贴给 {0} 对齐意见（不含大段 Diff）", museLabel)}
                side="bottom"
                align="end"
              >
                <button
                  type="button"
                  onClick={() => void copyMuseAlignment()}
                  className="inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded-md border border-border bg-background/60 px-2 text-[11px] text-muted-foreground transition-colors hover:bg-muted hover:text-foreground focus-visible:outline-none focus-visible:border-ring"
                >
                  {alignmentCopied ? (
                    <Check className="size-3 shrink-0 text-status-success" />
                  ) : (
                    <Copy className="size-3 shrink-0" />
                  )}
                  <span>{alignmentCopied ? t("已复制") : t("复制给 {0}", museLabel)}</span>
                </button>
              </AppTooltip>
            ) : null}
          </div>
        ) : null}
      </div>

      {/* 1. 交付说明（支持完整 Markdown，长文默认限高可一键展开） */}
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

      {/* 2. 仅异常时展示的统一核查提醒条（一行极简折叠，无大框堆叠与啰嗦拼词；含自报未通过/待验证项） */}
      {hasResultAlerts ? (() => {
        const driftWarnings = task.latest_result.git_evidence.drift_warnings;
        const hasErrorSeverity =
          driftWarnings.length > 0 ||
          allFailedChecklist.some((item) => item.status === "failed") ||
          allFailedRuns.length > 0;
        const alertCount =
          (driftWarnings.length > 0 ? 1 : 0) +
          (hasClaimIntegrityWarnings ? 1 : 0) +
          (irreversibleSideEffectCount > 0 ? 1 : 0) +
          allFailedChecklist.length +
          allFailedRuns.length +
          reportedUnverified.length;

        return (
          <details className="group rounded-[10px] border border-border/80 bg-background/40 px-3 py-2">
            <summary className="flex cursor-pointer list-none items-center justify-between gap-2 text-xs select-none">
              <span className="inline-flex min-w-0 items-center gap-1.5">
                <ChevronRight className="size-3.5 shrink-0 text-muted-foreground transition-transform group-open:rotate-90" />
                <AlertTriangle
                  className={cn(
                    "size-3.5 shrink-0",
                    hasErrorSeverity ? "text-status-error" : "text-status-warning",
                  )}
                />
                <span className="font-medium text-foreground">
                  {t("核查提醒")}
                </span>
              </span>
              <span className="shrink-0 text-[11px] text-muted-foreground tabular-nums">
                {alertCount}
              </span>
            </summary>

            <div className="mt-2 flex flex-col gap-1.5 border-t border-border/50 pt-2 pl-5 text-xs leading-[18px]">
              {driftWarnings.map((w, i) => (
                <div key={`dw-${i}`} className="flex items-start gap-1.5 text-status-error">
                  <span aria-hidden="true" className="mt-[7px] size-1.5 shrink-0 rounded-full bg-status-error" />
                  <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">{w}</span>
                </div>
              ))}

              {claimDriftNotices.map((notice, i) => (
                <div key={`drift-${i}`} className="flex items-start gap-1.5 text-foreground/90">
                  <span aria-hidden="true" className="mt-[7px] size-1.5 shrink-0 rounded-full bg-status-warning" />
                  <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">{notice}</span>
                </div>
              ))}

              {claimStaleRefs.length > 0 ? (
                <div className="flex items-start gap-1.5 text-foreground/90">
                  <span aria-hidden="true" className="mt-[7px] size-1.5 shrink-0 rounded-full bg-status-warning" />
                  <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">
                    {t("引用文件已变化或不可读：{0}", claimStaleRefs.join(", "))}
                  </span>
                </div>
              ) : null}

              {irreversibleSideEffectCount > 0 ? (
                <div className="flex items-start gap-1.5 text-status-warning">
                  <span aria-hidden="true" className="mt-[7px] size-1.5 shrink-0 rounded-full bg-status-warning" />
                  <span className="min-w-0 flex-1">
                    {t("包含 {0} 项不可逆外部操作，可在下方「交接备忘」核对详情。", irreversibleSideEffectCount)}
                  </span>
                </div>
              ) : null}

              {allFailedChecklist.map((item, idx) => (
                <div key={`sysc-${idx}`} className="flex items-start gap-1.5">
                  <span
                    aria-hidden="true"
                    className={cn(
                      "mt-[7px] size-1.5 shrink-0 rounded-full",
                      item.status === "failed" ? "bg-status-error" : "bg-status-warning",
                    )}
                  />
                  <div className="min-w-0 flex-1">
                    <span className="text-foreground/90">{item.criterion}</span>
                    {item.evidence ? (
                      <span className="ml-1.5 text-muted-foreground">— {item.evidence}</span>
                    ) : null}
                  </div>
                </div>
              ))}

              {allFailedRuns.map((run, idx) => (
                <div
                  key={`sysr-${idx}`}
                  className="flex items-center justify-between gap-2 rounded bg-muted/40 px-2 py-1"
                >
                  <code className="truncate font-mono text-[11px] text-foreground/90">
                    {run.command}
                  </code>
                  <Badge variant="danger" className="shrink-0 px-1.5 py-0 font-mono text-[10px] leading-4">
                    exit {run.exit_code}
                  </Badge>
                </div>
              ))}

              {reportedUnverified.map((item, idx) => (
                <div key={`unv-${idx}`} className="flex items-start gap-1.5 text-status-warning">
                  <span aria-hidden="true" className="mt-[7px] size-1.5 shrink-0 rounded-full bg-status-warning" />
                  <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">{item}</span>
                </div>
              ))}
            </div>
          </details>
        );
      })() : null}

      {/* 3. 实际代码改动（Git Diff，默认直出） */}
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
        <span className="border-t border-border/60 pt-2 text-caption text-muted-foreground">
          {t("目标目录非 Git 仓库，跳过 Git 变更比对。")}
        </span>
      ) : null}
    </div>
  ) : null;

  const planNormalizedScopes = task.spec.scope_paths
    .map((p) => p.replace(/\\/g, "/").replace(/^\.\/+/, "").replace(/\/+$/, ""))
    .filter(Boolean);
  const planSensitiveRe =
    /(^|\/)(\.env(\.|$)|\.git\/|id_rsa|id_ed25519|credentials|secrets?(\.|\/|$))/i;
  const classifyPlannedFile = (raw: string): "sensitive" | "out_of_scope" | "ok" => {
    const norm = raw.replace(/\\/g, "/").replace(/^\.\/+/, "");
    if (planSensitiveRe.test(norm)) return "sensitive";
    if (
      planNormalizedScopes.length > 0 &&
      !planNormalizedScopes.some((scope) => norm === scope || norm.startsWith(`${scope}/`))
    ) {
      return "out_of_scope";
    }
    return "ok";
  };

  const planSection = task.plan ? (
    isPlanFocus ? (
      <div className="flex flex-col gap-2.5 rounded-[10px] border border-border bg-card/45 p-3.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className="text-xs font-medium text-foreground">{t("修改方案")}</span>
          {!reverse ? (
            <AppTooltip
              content={t("复制精简结论与改动文件清单，方便粘贴给 {0} 对齐意见（不含大段 Diff）", museLabel)}
              side="bottom"
              align="end"
            >
              <button
                type="button"
                onClick={() => void copyMuseAlignment()}
                className="inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded-md border border-border bg-background/60 px-2 text-[11px] text-muted-foreground transition-colors hover:bg-muted hover:text-foreground focus-visible:outline-none focus-visible:border-ring"
              >
                {alignmentCopied ? (
                  <Check className="size-3 shrink-0 text-status-success" />
                ) : (
                  <Copy className="size-3 shrink-0" />
                )}
                <span>{alignmentCopied ? t("已复制") : t("复制给 {0}", museLabel)}</span>
              </button>
            </AppTooltip>
          ) : null}
        </div>
        <MarkdownView content={task.plan.summary} />
        {task.plan.files_to_touch.length > 0 ? (
          <div className="flex flex-wrap gap-1.5">
            {task.plan.files_to_touch.map((f) => {
              const flag = classifyPlannedFile(f);
              return (
                <span
                  key={f}
                  className={cn(
                    "inline-flex items-center gap-1 rounded px-1.5 py-0.5 font-mono text-[11px]",
                    flag === "sensitive"
                      ? "border border-status-error/45 bg-status-error/10 text-status-error"
                      : flag === "out_of_scope"
                        ? "border border-status-warning/45 bg-status-warning/10 text-status-warning"
                        : "bg-muted text-foreground/90",
                  )}
                >
                  <span>{f}</span>
                  {flag === "sensitive" ? (
                    <span className="font-sans text-[10px] font-medium">{t("敏感")}</span>
                  ) : flag === "out_of_scope" ? (
                    <span className="font-sans text-[10px] font-medium">{t("越界")}</span>
                  ) : null}
                </span>
              );
            })}
          </div>
        ) : null}
        {task.plan.risks.length > 0 ? (
          <div className="flex flex-col gap-1 border-t border-border/60 pt-2">
            <span className="text-[11px] font-medium text-muted-foreground">{t("自报风险")}</span>
            <ul className="list-disc space-y-0.5 pl-4 text-xs leading-[18px] text-muted-foreground">
              {task.plan.risks.map((risk, idx) => (
                <li key={idx}>{risk}</li>
              ))}
            </ul>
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
    <div className="flex flex-col gap-2.5 rounded-[10px] border border-status-warning/40 bg-card/60 p-3.5">
      <span className="text-xs font-medium text-foreground">
        {t("{0} 需要你确认", questionSenderLabel)}
      </span>
      <div className="divide-y divide-border/50">
        {task.clarifications.map((q) => (
          <div key={q.id} className="flex flex-col gap-2 py-2 first:pt-0 last:pb-0 text-xs">
            <span className="text-[13px] leading-[19px] font-medium text-foreground">
              {q.question}
            </span>
          {!q.answer && q.options && q.options.length > 0 ? (() => {
            const orderedOptions = orderClarificationOptions(q.options, q.recommended_index);
            const activeSelection =
              selectedClarification &&
              selectedClarification.questionId === q.id &&
              orderedOptions[selectedClarification.optionIndex]?.label ===
                selectedClarification.label
                ? selectedClarification
                : null;
            return (
              <div className="flex flex-col gap-2 pt-0.5">
                <div role="radiogroup" aria-label={q.question} className="flex flex-col gap-1.5">
                  {orderedOptions.map((opt, idx) => {
                    const isSelected = activeSelection?.optionIndex === idx;
                    return (
                      <button
                        key={idx}
                        type="button"
                        role="radio"
                        aria-checked={isSelected}
                        disabled={busy}
                        onClick={() =>
                          setSelectedClarification((prev) =>
                            prev && prev.questionId === q.id && prev.optionIndex === idx
                              ? null
                              : {
                                  questionId: q.id,
                                  optionIndex: idx,
                                  originalIndex: opt.originalIndex,
                                  label: opt.label,
                                },
                          )
                        }
                        onKeyDown={(e) => {
                          if (e.key === "Escape") {
                            setSelectedClarification(null);
                          }
                        }}
                        className={cn(
                          "flex min-h-8 w-full max-w-full cursor-pointer items-start justify-between gap-2.5 rounded-md border px-2.5 py-2 text-left text-xs leading-snug transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-50",
                          isSelected
                            ? "border-foreground/55 bg-accent/80 text-foreground"
                            : "border-border bg-background/50 text-foreground/90 hover:border-foreground/25 hover:bg-accent/40 hover:text-foreground",
                        )}
                      >
                        <span className="flex min-w-0 flex-1 items-start gap-2">
                          <span
                            aria-hidden="true"
                            className={cn(
                              "mt-[2px] flex size-3.5 shrink-0 items-center justify-center rounded-full border transition-colors",
                              isSelected
                                ? "border-foreground bg-foreground"
                                : "border-muted-foreground/45 bg-transparent",
                            )}
                          >
                            {isSelected ? (
                              <span className="size-1.5 rounded-full bg-background" />
                            ) : null}
                          </span>
                          <span className="min-w-0 flex-1 break-words [overflow-wrap:anywhere]">
                            {opt.label}
                          </span>
                        </span>
                        {opt.showRecommendedBadge ? (
                          <span className="shrink-0 rounded bg-muted px-1.5 py-px text-[10px] font-medium text-muted-foreground">
                            {t("推荐")}
                          </span>
                        ) : null}
                      </button>
                    );
                  })}
                </div>
                <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5">
                  <span className="text-[11px] leading-snug text-muted-foreground">
                    {t("选择一项后确认发送，或使用底部输入框自行回复")}
                  </span>
                  {activeSelection ? (
                    <div className="ml-auto flex shrink-0 items-center gap-1.5">
                      <Button
                        size="sm"
                        variant="ghost"
                        disabled={busy}
                        className="h-7 px-2 text-xs text-muted-foreground hover:text-foreground"
                        onClick={() => setSelectedClarification(null)}
                      >
                        {t("取消")}
                      </Button>
                      <Button
                        size="sm"
                        disabled={busy}
                        className="h-7 gap-1.5 px-2.5 text-xs"
                        onClick={() =>
                          onReply(
                            task.task_id,
                            "answer",
                            activeSelection.label,
                            activeSelection.originalIndex,
                          )
                        }
                      >
                        <Send data-icon="inline-start" className="size-3" />
                        {t("确认发送")}
                      </Button>
                    </div>
                  ) : null}
                </div>
              </div>
            );
          })() : null}
          {q.answer ? (
            <span className="text-muted-foreground">
              {formatAnswerPrefix(q.answered_by)}
              {q.answer}
            </span>
          ) : null}
        </div>
      ))}
      </div>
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
          {t("明确不做")}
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
          {(() => {
            const hasMergeAction = Boolean(
              task.worktree_branch && !task.worktree_cleaned && !task.worktree_merged && task.status !== "completed",
            );
            const hasWorktreeAction = Boolean(task.worktree_branch && !task.worktree_cleaned);
            const hasLifecycleAction = Boolean(canArchive || !isTerminal(task.status) || isTerminal(task.status));
            const safeToClean = Boolean(task.worktree_merged && !task.worktree_has_unmerged);
            return (
              <>
                {hasMergeAction ? (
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

                {hasWorktreeAction ? (
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => {
                      setMoreOpen(false);
                      onDiscardWorktree(task);
                    }}
                    className="flex w-full cursor-pointer items-center gap-2 rounded-[5px] px-2 py-1.5 text-left text-foreground transition-colors hover:bg-accent disabled:pointer-events-none disabled:opacity-50"
                  >
                    {safeToClean ? (
                      <FolderMinus className="size-3.5 shrink-0 text-muted-foreground" />
                    ) : (
                      <Undo2 className="size-3.5 shrink-0 text-muted-foreground" />
                    )}
                    <span>{safeToClean ? t("清理临时副本") : t("放弃本次副本改动")}</span>
                  </button>
                ) : null}

                {(hasMergeAction || hasWorktreeAction) && hasLifecycleAction ? (
                  <Separator className="my-0.5" />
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
                ) : null}

                {isTerminal(task.status) ? (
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
                ) : null}
              </>
            );
          })()}

          {task.disk_usage.total_bytes > 0 ? (
            <>
              <Separator className="my-0.5" />
              <div className="px-2 py-1 text-[11px] text-muted-foreground tabular-nums">
                {t("当前占用：{0}", formatBytes(task.disk_usage.total_bytes))}
              </div>
            </>
          ) : null}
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
          <span className="inline-flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-xs text-muted-foreground">
            <span>
              {reverse
                ? t("确认无误后将发送至 {0} 收件箱", museLabel)
                : t("核对信息后即可确认此任务")}
            </span>
            {typeof approvalExpiresInSec === "number" ? (
              <TaskApprovalCountdown
                baseExpiresInSec={approvalExpiresInSec}
                receivedTick={approvalReceivedTick}
              />
            ) : null}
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
      const cliActive =
        cliRun?.state === "starting" ||
        cliRun?.state === "running" ||
        cliRun?.state === "verifying";
      const activeToolLabel = cliRun ? cliToolMeta(cliRun.tool).label : "";
      const primaryCliTool = effectiveTarget
        ? effectiveTargetManaged
          ? (availableCliTools.find((item) => item.tool === effectiveTarget) ?? null)
          : null
        : (availableCliTools.find((item) => item.tool === defaultCliTool) ??
          availableCliTools[0] ??
          null);
      const assignedUnavailableBanner =
        effectiveTargetMeta && effectiveTargetManaged && !effectiveTargetAvailable ? (
          <div className="flex items-center gap-1.5 rounded-md border border-status-warning/40 bg-banner-sandbox-bg/25 px-2.5 py-1.5 text-[11px] text-status-warning">
            <AlertTriangle className="size-3.5 shrink-0" />
            <span>
              {t(
                "指定的 {0} 当前不可用，请检查安装或在上方改派其他工具",
                effectiveTargetMeta.label,
              )}
            </span>
          </div>
        ) : null;

      if (cliActive && onStopCliRun) {
        const isVerifying = cliRun?.state === "verifying";
        return (
          <div className={stickyRowClass}>
            <span className="inline-flex items-center gap-1.5 text-xs text-link-accent">
              <RefreshCw className="size-3.5 shrink-0 animate-spin" />
              {isVerifying
                ? t("{0} 已正常退出，正在核验交付结果…", activeToolLabel)
                : t("正在由 {0} 自动接手并执行…", activeToolLabel)}
            </span>
            {!isVerifying ? (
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
            ) : null}
          </div>
        );
      }

      const noMcpConnected = mcpClientsCount === 0;
      const staleMcpOnly = (mcpClientsCount ?? 0) > 0 && hasRecentMcpClient === false;
      const queuedUnclaimedBanner =
        task.attention_reason === "queued_unclaimed_timeout" ? (
          <div className="flex items-center gap-1.5 rounded-md border border-status-warning/40 bg-banner-sandbox-bg/25 px-2.5 py-1.5 text-[11px] text-status-warning">
            <AlertTriangle className="size-3.5 shrink-0" />
            <span>
              {t("任务已排队超过 3 分钟仍无人认领，请检查目标工具是否在线，或手动复制指令交由本机 Agent 认领。")}
            </span>
          </div>
        ) : null;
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

      const copyPickupTip = effectiveTargetMeta
        ? task.previous_attempt
          ? t(
              "复制含上次进度的交接指令，粘贴到已接入本机 MCP 的 {0} 会话中即可接续执行",
              effectiveTargetMeta.label,
            )
          : t(
              "复制任务交接指令，粘贴到已接入本机 MCP 的 {0} 会话中手动接手执行",
              effectiveTargetMeta.label,
            )
        : task.previous_attempt
          ? t("复制含上次进度的交接指令，粘贴到 Cursor、终端等已接入 MCP 的新 Agent 对话中即可接续执行")
          : t("复制任务交接指令，粘贴到 Cursor、终端等已接入本机 MCP 的任意 Agent 对话中手动接手执行");

      const copyPickupLabel = effectiveTargetMeta
        ? t("复制给 {0}", effectiveTargetMeta.label)
        : t("复制任务指令");

      const queuedStickyBanner =
        assignedUnavailableBanner ?? queuedUnclaimedBanner ?? mcpSetupHintBanner;

      if (
        (primaryCliTool || (availableCliTools.length > 0 && (!effectiveTarget || effectiveTargetManaged))) &&
        onRunWithCli
      ) {
        const allowBottomToolSwitch = !effectiveTargetManaged;
        const choice: LaunchChoice = effectiveTargetManaged
          ? {
              tool: effectiveTarget,
              model: nextRun?.tool === effectiveTarget ? nextRun.model : undefined,
              effort: nextRun?.tool === effectiveTarget ? nextRun.effort : undefined,
            }
          : (nextRun ?? { tool: primaryCliTool!.tool });
        const missing = !availableCliTools.some((item) => item.tool === choice.tool);
        const explicitTool =
          allowBottomToolSwitch && (nextRun || !effectiveTarget) ? choice.tool : undefined;
        return (
          <div className="flex min-w-0 flex-col gap-2">
            {queuedStickyBanner}
            <div className="flex min-w-0 flex-wrap items-center justify-between gap-2">
              <AppTooltip content={copyPickupTip} side="top" align="start">
                <Button
                  size="sm"
                  variant="outline"
                  className={stickyBtnClass}
                  onClick={() => void copyPickupPrompt()}
                >
                  {pickupCopied ? <Check className="size-3.5" /> : <Copy className="size-3.5" />}
                  {pickupCopied ? t("已复制") : copyPickupLabel}
                </Button>
              </AppTooltip>
              <div className="flex min-w-0 max-w-full flex-1 basis-64 items-center justify-end gap-2">
                {!missing || allowBottomToolSwitch ? (
                  <LaunchModelPopover
                    choice={choice}
                    assignedTool={effectiveTarget}
                    allowToolSwitch={allowBottomToolSwitch}
                    saved={savedModels}
                    savedEfforts={savedEfforts}
                    tools={availableCliTools}
                    disabled={busy}
                    buttonClassName={stickyBtnClass}
                    onApply={(next) => onChangeNextRun?.(next)}
                  />
                ) : null}
                <Button
                  size="sm"
                  disabled={busy || missing}
                  className={stickyBtnClass}
                  onClick={() => onRunWithCli(task, explicitTool, choice.model, choice.effort)}
                >
                  <Play data-icon="inline-start" className="size-3.5" />
                  {t("立即执行")}
                </Button>
              </div>
            </div>
          </div>
        );
      }

      return (
        <div className="flex flex-col gap-2">
          {queuedStickyBanner}
          <div className={stickyRowClass}>
            <span className="inline-flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
              {effectiveTargetMeta && !effectiveTargetManaged ? (
                <>
                  <AgentBrandLogo brand={effectiveTargetMeta.brand} className="size-3.5 shrink-0" />
                  <span>
                    {task.previous_attempt
                      ? t(
                          "已限定由 {0} 接续上次进度（其他 Agent 无法认领）；复制指令发给它，或在上方改派",
                          effectiveTargetMeta.label,
                        )
                      : t(
                          "已限定由 {0} 接手（其他 Agent 无法认领）；复制指令发给它，或在上方改派",
                          effectiveTargetMeta.label,
                        )}
                  </span>
                </>
              ) : task.previous_attempt ? (
                t("复制后发给新 Agent，即可接续上次进度")
              ) : (
                t("复制后发给本机 Agent，即可开始执行任务")
              )}
            </span>
            <AppTooltip content={copyPickupTip} side="top" align="end">
              <Button size="sm" className={stickyBtnClass} onClick={() => void copyPickupPrompt()}>
                {pickupCopied ? (
                  <Check data-icon="inline-start" className="size-3.5" />
                ) : (
                  <Copy data-icon="inline-start" className="size-3.5" />
                )}
                {pickupCopied ? t("已复制") : copyPickupLabel}
              </Button>
            </AppTooltip>
          </div>
        </div>
      );
    }
    if (task.status === "awaiting_plan_review" && task.plan) {
      return (
        <div className={isCanvas ? "flex flex-col gap-2" : "flex flex-col gap-2 sm:flex-row sm:items-center"}>
          <Input
            ref={replyInputRef}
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
            onChange={(e) => {
              const next = e.target.value;
              if (next.trim().length > 0 && selectedClarification) {
                setSelectedClarification(null);
              }
              onReplyTextChange(next);
            }}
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
            ref={replyInputRef}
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
    if ((task.cli_interrupted || task.host_restarted_stale) && !isTerminal(task.status) && canRequeue) {
      return (
        <div className={stickyRowClass}>
          <span role="status" className="text-xs text-status-warning">
            {task.cli_interrupted
              ? t("{0} 已退出，尚未提交结果。", workerLabel)
              : t("应用或电脑曾重启，原 Agent 会话可能已断开")}
          </span>
          <Button
            size="sm"
            variant="warning"
            className={stickyBtnClass}
            disabled={busy}
            onClick={() => onRequeue(task)}
          >
            <RotateCcw data-icon="inline-start" className="size-3.5" />
            {task.cli_interrupted ? t("重新开放接手") : t("更换 Agent 接手")}
          </Button>
        </div>
      );
    }
    if (task.status === "running" && canRequeue) {
      return (
        <div className={stickyRowClass}>
          <span className="text-xs text-muted-foreground">
            {t("{0} 执行中，如遇限额或中断可随时更换 Agent 接手", workerLabel)}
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
    (task.cli_interrupted ||
      (task.host_restarted_stale && !isTerminal(task.status)) ||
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

  const partitionedAdvices = partitionTaskAdvices(task);
  const currentAdvices = partitionedAdvices.current;
  const historicalAdvices = partitionedAdvices.historical;
  const highestAdviceStance = partitionedAdvices.highestStance;
  const canForwardAdvice =
    task.status === "awaiting_plan_review" || task.status === "awaiting_review";
  const adviceEvalCount = task.advice_eval_count ?? 0;
  const adviceEvalLimitReached = adviceEvalCount >= 6;
  const isActionableAdviceStage =
    canForwardAdvice ||
    task.status === "needs_input" ||
    task.status === "escalated_to_user";
  const hasActiveAdvice = currentAdvices.length > 0 && isActionableAdviceStage;
  const currentAdviceDismissKey = currentAdvices.map((a) => a.id).join(",");
  const isAdviceDismissed =
    Boolean(currentAdviceDismissKey) && dismissedAdviceKey === currentAdviceDismissKey;
  const hasCurrentAdviceRisk =
    highestAdviceStance === "concern" || highestAdviceStance === "caution";
  const shouldExpandAdvice =
    hasActiveAdvice && !isAdviceDismissed && hasCurrentAdviceRisk;
  const promoteAdviceBeforeFocus =
    shouldExpandAdvice && (isPlanFocus || isResultFocus);

  const adviceStanceMeta = (stance: "concern" | "caution" | "support") =>
    stance === "concern"
      ? { variant: "danger" as const, label: t("存在偏差") }
      : stance === "caution"
        ? { variant: "warning" as const, label: t("需留意") }
        : { variant: "secondary" as const, label: t("建议通过") };

  const renderFlatHistoryList = (
    entries: Array<{ advice: NonNullable<TaskDetailView["assistant_advices"]>[number]; supersededByResubmit: boolean }>,
  ) => (
    <div className="divide-y divide-border/50">
      {entries.map(({ advice: item, supersededByResubmit }) => {
        const hStance = adviceStanceMeta(item.stance);
        const shortTime = formatEventTimeShort(item.created_at);
        return (
          <div
            key={item.id}
            className="flex min-w-0 flex-col gap-1 py-2 first:pt-1 last:pb-0.5 text-xs"
          >
            <div className="flex items-center justify-between gap-2">
              <span className="inline-flex min-w-0 items-center gap-1.5 text-[11px] text-muted-foreground">
                <span className="truncate font-medium text-foreground/90">
                  {formatEventActor(t, item.actor)}
                </span>
                {shortTime ? (
                  <AppTooltip content={formatEventTimeFull(item.created_at)} side="top">
                    <span className="shrink-0 font-mono text-[10px] opacity-75 tabular-nums">
                      · {shortTime}
                    </span>
                  </AppTooltip>
                ) : null}
                {supersededByResubmit ? (
                  <span className="shrink-0 opacity-75">· {t("已重提")}</span>
                ) : null}
              </span>
              <Badge variant={hStance.variant} className="shrink-0 px-1.5 py-0 text-[10px]">
                {hStance.label}
              </Badge>
            </div>
            <MarkdownView
              content={item.summary}
              className="text-xs leading-[18px] text-muted-foreground"
            />
          </div>
        );
      })}
    </div>
  );

  const activeAdviceSection = !hasActiveAdvice
    ? null
    : (() => {
        const riskAdvices = currentAdvices.filter((a) => a.stance !== "support");
        const supportAdvices = currentAdvices.filter((a) => a.stance === "support");
        const primaryAdvices = riskAdvices.length > 0 ? riskAdvices : supportAdvices;
        const secondarySupportAdvices = riskAdvices.length > 0 ? supportAdvices : [];

        const uniquePrimarySources = Array.from(
          new Set(primaryAdvices.map((a) => formatEventActor(t, a.actor))),
        );
        const headerTitle =
          uniquePrimarySources.length > 1
            ? t("{0} 等 · 预审意见", uniquePrimarySources[0])
            : t("{0} · 预审意见", uniquePrimarySources[0]);
        const topBadge = adviceStanceMeta(highestAdviceStance ?? "support");
        const forwardTargetLabel =
          task.worker?.worker_name ??
          task.worker?.worker_kind ??
          effectiveTargetMeta?.label ??
          t("执行 Agent");

        const renderForwardPayload = (summaryText: string) => {
          const userNote = replyText.trim();
          if (!userNote || userNote === summaryText.trim()) {
            return summaryText;
          }
          return `${summaryText}\n\n${t("补充说明：")}${userNote}`;
        };

        const toggleAdviceGuardrails = (adviceId: string) => {
          setExpandedAdviceGuardrails((prev) => ({
            ...prev,
            [adviceId]: !prev[adviceId],
          }));
        };

        const itemsContent = (
          <div className="flex min-w-0 flex-col gap-3">
            {primaryAdvices.map((item, idx) => {
              const itemBadge = adviceStanceMeta(item.stance);
              const itemSource = formatEventActor(t, item.actor);
              const showDifferentStance =
                primaryAdvices.length > 1 && item.stance !== highestAdviceStance;
              const showActorName = uniquePrimarySources.length > 1;
              const showItemActions =
                canForwardAdvice && item.stance !== "support";
              const guardrails = item.referenced_guardrails ?? [];
              const guardrailsOpen = Boolean(expandedAdviceGuardrails[item.id]);

              return (
                <div
                  key={item.id}
                  className={cn(
                    "flex min-w-0 flex-col gap-2",
                    idx > 0 && "border-t border-border/60 pt-2.5",
                  )}
                >
                  {showDifferentStance || showActorName ? (
                    <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
                      {showDifferentStance ? (
                        <span
                          className={cn(
                            "font-medium",
                            item.stance === "concern"
                              ? "text-status-error"
                              : "text-status-warning",
                          )}
                        >
                          {itemBadge.label}
                        </span>
                      ) : null}
                      {showDifferentStance && showActorName ? (
                        <span className="text-muted-foreground/60">·</span>
                      ) : null}
                      {showActorName ? (
                        <span className="font-medium text-muted-foreground">
                          {itemSource}
                        </span>
                      ) : null}
                    </div>
                  ) : null}

                  <MarkdownView
                    content={item.summary}
                    className="text-[13px] leading-[19px] text-foreground/95"
                  />

                  {showItemActions || guardrails.length > 0 ? (
                    <div className="flex flex-wrap items-center gap-1.5 pt-0.5">
                      {showItemActions ? (
                        <>
                          <AppTooltip
                            content={
                              adviceEvalLimitReached
                                ? t("本任务转交核实已达上限（6/6），可直接决定或打回修改")
                                : t(
                                    "唤起 {0} 结合代码核实此疑点（不计入返工上限，已用 {1}/6 次；若底部已输入意见将一并附带）",
                                    forwardTargetLabel,
                                    adviceEvalCount,
                                  )
                            }
                            side="bottom"
                            align="start"
                          >
                            <span className="inline-flex">
                              <Button
                                type="button"
                                size="sm"
                                variant="outline"
                                disabled={busy || adviceEvalLimitReached}
                                className="h-7 gap-1.5 px-2.5 text-xs"
                                onClick={() =>
                                  onReply(
                                    task.task_id,
                                    "evaluate_advice",
                                    renderForwardPayload(item.summary),
                                  )
                                }
                              >
                                <Send data-icon="inline-start" className="size-3" />
                                <span>{t("转交 {0} 核实", forwardTargetLabel)}</span>
                              </Button>
                            </span>
                          </AppTooltip>

                          <AppTooltip
                            content={t("填入底部意见框，可微调后直接点打回")}
                            side="bottom"
                          >
                            <Button
                              type="button"
                              size="sm"
                              variant="ghost"
                              disabled={busy}
                              className="h-7 px-2 text-xs text-muted-foreground hover:text-foreground"
                              onClick={() => adoptAdviceIntoReplyInput(item.summary)}
                            >
                              {t("填入打回意见")}
                            </Button>
                          </AppTooltip>
                        </>
                      ) : null}

                      {guardrails.length > 0 ? (
                        <button
                          type="button"
                          onClick={() => toggleAdviceGuardrails(item.id)}
                          className={cn(
                            "inline-flex cursor-pointer items-center gap-1 rounded px-1.5 py-0.5 text-[11px] text-muted-foreground transition-colors hover:bg-muted/60 hover:text-foreground",
                            showItemActions && "ml-auto",
                          )}
                        >
                          <span>{t("引用条款（{0}）", guardrails.length)}</span>
                          <ChevronDown
                            className={cn(
                              "size-3 shrink-0 transition-transform",
                              guardrailsOpen && "rotate-180",
                            )}
                          />
                        </button>
                      ) : null}
                    </div>
                  ) : null}

                  {guardrails.length > 0 && guardrailsOpen ? (
                    <ul className="list-disc space-y-1 rounded-md bg-muted/35 py-2 pr-2.5 pl-6 text-[11px] leading-[17px] text-muted-foreground">
                      {guardrails.map((rule, rIdx) => (
                        <li key={rIdx} className="[overflow-wrap:anywhere]">
                          {rule}
                        </li>
                      ))}
                    </ul>
                  ) : null}
                </div>
              );
            })}

            {secondarySupportAdvices.length > 0 ? (
              <details className="group border-t border-border/60 pt-2">
                <summary className="flex cursor-pointer list-none items-center gap-1.5 text-[11px] text-muted-foreground select-none hover:text-foreground">
                  <ChevronRight className="size-3 shrink-0 transition-transform group-open:rotate-90" />
                  <span>{t("另有 {0} 条补充说明", secondarySupportAdvices.length)}</span>
                </summary>
                <div className="mt-2 divide-y divide-border/50 pl-4">
                  {secondarySupportAdvices.map((item) => {
                    const source = formatEventActor(t, item.actor);
                    const guardrails = item.referenced_guardrails ?? [];
                    return (
                      <div
                        key={item.id}
                        className="flex min-w-0 flex-col gap-1 py-1.5 first:pt-0 last:pb-0 text-xs"
                      >
                        {uniquePrimarySources.length > 1 ||
                        source !== uniquePrimarySources[0] ? (
                          <span className="text-[11px] font-medium text-muted-foreground">
                            {source}
                          </span>
                        ) : null}
                        <MarkdownView
                          content={item.summary}
                          className="text-xs leading-[18px] text-muted-foreground"
                        />
                        {guardrails.length > 0 ? (
                          <ul className="list-disc space-y-0.5 pl-4 text-[11px] text-muted-foreground/80">
                            {guardrails.map((rule, rIdx) => (
                              <li key={rIdx} className="[overflow-wrap:anywhere]">
                                {rule}
                              </li>
                            ))}
                          </ul>
                        ) : null}
                      </div>
                    );
                  })}
                </div>
              </details>
            ) : null}

            {historicalAdvices.length > 0 ? (
              <details className="group border-t border-border/60 pt-2">
                <summary className="flex cursor-pointer list-none items-center gap-1.5 text-[11px] text-muted-foreground select-none hover:text-foreground">
                  <ChevronRight className="size-3 shrink-0 transition-transform group-open:rotate-90" />
                  <span>{t("更早的预审记录（{0}）", historicalAdvices.length)}</span>
                </summary>
                <div className="mt-1.5">{renderFlatHistoryList(historicalAdvices)}</div>
              </details>
            ) : null}
          </div>
        );

        return shouldExpandAdvice ? (
          <div
            className={cn(
              "flex min-w-0 flex-col gap-2.5 rounded-[10px] border p-3.5",
              highestAdviceStance === "concern"
                ? "border-status-error/40 bg-card/70"
                : "border-status-warning/40 bg-card/70",
            )}
          >
            <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
              <div className="flex min-w-0 flex-wrap items-center gap-2">
                <MuseLogo className="size-3.5 shrink-0" />
                <span className="font-medium text-foreground">{headerTitle}</span>
                <Badge
                  variant={topBadge.variant}
                  className="px-1.5 py-0 text-[10px]"
                >
                  {topBadge.label}
                </Badge>
              </div>
              <button
                type="button"
                onClick={() => setDismissedAdviceKey(currentAdviceDismissKey)}
                className="shrink-0 cursor-pointer rounded px-1.5 py-0.5 text-[11px] text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
              >
                {t("收起")}
              </button>
            </div>
            {itemsContent}
          </div>
        ) : (
          <details className="group rounded-[10px] border border-border/80 bg-card/40 px-3 py-2">
            <summary className="flex cursor-pointer list-none items-center justify-between gap-2 text-xs font-medium text-muted-foreground select-none hover:text-foreground">
              <span className="inline-flex min-w-0 items-center gap-1.5">
                <ChevronRight className="size-3.5 shrink-0 transition-transform group-open:rotate-90" />
                <MuseLogo className="size-3.5 shrink-0" />
                <span className="truncate">{headerTitle}</span>
              </span>
              <Badge
                variant={topBadge.variant}
                className="shrink-0 px-1.5 py-0 text-[10px]"
              >
                {topBadge.label}
              </Badge>
            </summary>
            <div className="mt-2.5 border-t border-border/60 pt-2.5">
              {itemsContent}
            </div>
          </details>
        );
      })();

  const archivedAdviceEntries = !hasActiveAdvice
    ? [
        ...currentAdvices.map((advice) => ({ advice, supersededByResubmit: false })),
        ...historicalAdvices,
      ]
    : [];

  const bodyContent = (
    <div className="flex min-w-0 flex-col gap-2 text-sm">
      {/* 1. 仅在异常 / 交棒 / 签收态展示状态提示横幅 */}
      {task.spec.parent_task_id ? (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border bg-muted/30 px-3 py-2 text-xs">
          <AppTooltip
            content={t("子任务继承并受限于父任务的权限与工作区边界")}
            side="bottom"
            align="start"
          >
            <span className="min-w-0 truncate text-muted-foreground">
              {t(
                "父任务：{0}",
                parentTask
                  ? [formatTaskShortCode(parentTask.short_code), parentTask.spec.title]
                      .filter(Boolean)
                      .join(" ")
                  : task.spec.parent_task_id,
              )}
            </span>
          </AppTooltip>
          {parentTask &&
          onSelectDependencyTask &&
          !parentTask.archived &&
          !archivedSpaceIds?.has(parentTask.space_id) ? (
            <button
              type="button"
              onClick={() => onSelectDependencyTask(parentTask.task_id, parentTask.space_id)}
              className="inline-flex shrink-0 cursor-pointer items-center gap-1 font-medium text-link-accent hover:underline"
            >
              <span>{t("查看")}</span>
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
          {isHandoffLimitEscalated ? (
            <span className="text-[11px] text-muted-foreground">
              {t("确认更换 Agent 放行后，仅将交接上限 +1 并重新入队，其他约束与独立副本改动均保持不变。")}
            </span>
          ) : null}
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
        <div className="flex flex-col gap-2 rounded-lg border border-border bg-card p-3 text-xs text-muted-foreground">
          <span>{t("已送达 {0} 收件箱，等待对方拉取并签收。", museLabel)}</span>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span>{t("如 {0} 未在等待，可复制提醒发到对话中。", museLabel)}</span>
            <Button
              size="sm"
              variant="outline"
              className="shrink-0"
              onClick={() => void copyMuseNotice()}
            >
              {noticeCopied ? (
                <Check data-icon="inline-start" className="size-3.5" />
              ) : (
                <Copy data-icon="inline-start" className="size-3.5" />
              )}
              {noticeCopied ? t("已复制") : t("复制给 {0} 的提醒", museLabel)}
            </Button>
          </div>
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

      {cliRun?.state === "verifying" ? (
        <div className="flex items-center gap-2 rounded-[10px] border border-border bg-card p-3 text-xs text-muted-foreground">
          <RefreshCw className="size-3.5 shrink-0 animate-spin text-link-accent" />
          <div className="flex min-w-0 flex-col gap-0.5">
            <span className="font-medium text-foreground">{t("核验中")}</span>
            <span>{t("本地执行进程已正常退出，正在核验最终交付记录是否落盘。")}</span>
          </div>
        </div>
      ) : null}

      {cliRun?.state === "failed" && (task.cli_interrupted || showLaunchError) ? (
        <div className="flex flex-col gap-1.5 rounded-[10px] border border-status-error/40 bg-status-error/10 p-3 text-xs text-status-error">
          <span className="inline-flex items-center gap-1.5 font-medium">
            <AlertTriangle className="size-4 shrink-0" />
            <span>
              {task.cli_interrupted
                ? t("执行进程异常")
                : t("启动 {0} 执行未成功", cliToolMeta(cliRun.tool).label)}
            </span>
          </span>
          {cliRun.error ? (
            <span className="text-foreground/85">{diagnostic(cliRun.error)}</span>
          ) : null}
          {cliRun.output_tail ? (
            <details className="group">
              <summary className="inline-flex cursor-pointer list-none items-center gap-1 text-[11px] text-muted-foreground select-none hover:text-foreground">
                <ChevronRight className="size-3 shrink-0 transition-transform group-open:rotate-90" />
                <span>{t("查看工具输出日志")}</span>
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
            cliRun?.state === "verifying" ||
            cliRun?.state === "stopped";
          const previousWorker = task.previous_attempt.worker?.worker_id;
          const previousCliExited = previousWorker && launches.some(
            (run) => run.claimed && run.finished_at && run.worker_id === previousWorker &&
              run.handoff + 1 === task.handoff_count,
          );
          const showExternalStopHint =
            task.status === "queued" && !releasedByWorker && !managedCliHandled && !previousCliExited;
          const externalAgentLabel = getExternalAgentLabel(task);
          const prevSummaryText = showDistinctSummary ? prevSummary : prevReason;
          const prevMetaParts = [
            changedCount > 0 ? t("{0} 个改动文件", changedCount) : null,
            task.previous_attempt.worktree_preserved ? t("已保留副本") : null,
          ].filter(Boolean);
          return (
            <div className="min-w-0 rounded-[10px] border border-border/80 bg-card/45 px-3 py-2 text-xs">
              <button
                type="button"
                aria-expanded={prevAttemptOpen}
                onClick={() => setPrevAttemptOpen((v) => !v)}
                className="flex w-full cursor-pointer items-center justify-between gap-2 text-left select-none"
              >
                <span className="inline-flex min-w-0 items-center gap-1.5">
                  <ChevronRight
                    className={cn(
                      "size-3.5 shrink-0 text-muted-foreground transition-transform",
                      prevAttemptOpen && "rotate-90",
                    )}
                  />
                  <span className="shrink-0 font-medium text-foreground">
                    {t("上次执行进度")}
                  </span>
                  {prevMetaParts.length > 0 ? (
                    <span className="truncate text-[11px] text-muted-foreground tabular-nums">
                      · {prevMetaParts.join(" · ")}
                    </span>
                  ) : null}
                </span>
              </button>

              {prevAttemptOpen ? (
                <div className="mt-2 flex flex-col gap-2 border-t border-border/60 pt-2">
                  {task.previous_attempt.auto_drafted ? (
                    <p className="text-[11px] leading-[16px] text-status-warning/90">
                      {t("未经前序 Agent 确认，请先核实当前工作区改动。")}
                    </p>
                  ) : null}

                  {prevSummaryText ? (
                    <MarkdownView
                      content={prevSummaryText}
                      className="text-xs leading-[18px] text-foreground/95"
                    />
                  ) : null}

                  {showDistinctSummary && prevReason ? (
                    <p className="text-[11px] leading-[17px] text-muted-foreground">
                      <span>{t("交接原因：")}</span>
                      <span>{prevReason}</span>
                    </p>
                  ) : null}

                  {prevUserNote ? (
                    <div className="flex flex-col gap-1 border-t border-border/50 pt-2">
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
                    <div className="flex flex-col gap-1 border-t border-border/50 pt-2">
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
                    <div className="flex flex-col gap-1 border-t border-border/50 pt-2">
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
                    <div className="border-t border-border/50 pt-2 text-[11px] leading-[17px] text-muted-foreground">
                      {externalAgentLabel
                        ? t(
                            "如果 {0} 是在外部终端或独立应用中运行的，MuseLink 无法远程终止它。切换前请先到对应窗口停止当前任务，避免多个 Agent 同时修改同一目录引发冲突。",
                            externalAgentLabel,
                          )
                        : t(
                            "如果当前 Agent 是在外部终端或独立应用中运行的，MuseLink 无法远程终止它。切换前请先到对应窗口停止当前任务，避免多个 Agent 同时修改同一目录引发冲突。",
                          )}
                    </div>
                  ) : null}
                </div>
              ) : null}
            </div>
          );
        })()
      ) : null}

      {/* 1.8 转交执行 Agent 核实进行中提示（打破核实黑盒；外部非托管 Agent 附复制兜底） */}
      {(() => {
        const evalCtx = getActiveAdviceEvalContext(task);
        if (!evalCtx) return null;
        const evalWorkerLabel =
          task.worker?.worker_name ??
          task.worker?.worker_kind ??
          effectiveTargetMeta?.label ??
          t("执行 Agent");
        const needsExternalPickupHint = !effectiveTargetManaged && !cliActiveNow;
        return (
          <details className="group rounded-[10px] border border-border bg-card/60 px-3 py-2 text-xs">
            <summary className="flex cursor-pointer list-none items-center justify-between gap-2 font-medium text-foreground select-none">
              <span className="inline-flex min-w-0 items-center gap-1.5">
                <ChevronRight className="size-3.5 shrink-0 text-muted-foreground transition-transform group-open:rotate-90" />
                <span className="truncate">
                  {t(
                    "正在由 {0} 核实预审疑点（第 {1}/{2} 次）",
                    evalWorkerLabel,
                    evalCtx.evalCount,
                    evalCtx.maxEvals,
                  )}
                </span>
              </span>
              <Badge variant="info" className="shrink-0 px-1.5 py-0 text-[10px]">
                {t("核实中")}
              </Badge>
            </summary>
            <div className="mt-2 flex flex-col gap-2 border-t border-border/60 pt-2 text-muted-foreground">
              {evalCtx.forwardedSummary ? (
                <MarkdownView
                  content={evalCtx.forwardedSummary}
                  className="text-xs leading-[18px] text-foreground/90"
                />
              ) : null}
              {needsExternalPickupHint ? (
                <div className="flex flex-wrap items-center justify-between gap-2 rounded bg-muted/40 px-2.5 py-1.5 text-[11px]">
                  <span>{t("若外部 Agent 未保持监听，可复制最新任务指令粘贴到对应会话继续核实。")}</span>
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    className="h-6 shrink-0 px-2 text-[11px]"
                    onClick={() => void copyPickupPrompt()}
                  >
                    {pickupCopied ? <Check className="size-3" /> : <Copy className="size-3" />}
                    <span>{pickupCopied ? t("已复制") : t("复制任务指令")}</span>
                  </Button>
                </div>
              ) : null}
            </div>
          </details>
        );
      })()}

      {/* 2. 核心焦点对象与活跃预审（本轮风险前置导读；非活跃/历史预审下沉至底部档案区） */}
      {dependencyBlockedFocusSection}
      {promoteAdviceBeforeFocus ? activeAdviceSection : null}
      {isPlanFocus ? planSection : null}
      {clarificationFocusSection}
      {isResultFocus ? resultSection : null}
      {!promoteAdviceBeforeFocus ? activeAdviceSection : null}

      {/* 3. 任务目标与范围：审方案/验收/澄清焦点态下默认折叠，避免抢占首屏；入箱确认态直接展开（原地修改/跳过方案审阅已并入目录元信息行） */}
      {(() => {
        const foldGoalByDefault =
          isResultFocus || isPlanFocus || isClarificationFocus;

        if (foldGoalByDefault) {
          return (
            <details className="group min-w-0 rounded-[10px] border border-border/80 bg-card/40 px-3 py-2">
              <summary className="flex cursor-pointer list-none items-center justify-between gap-2 text-xs font-medium text-muted-foreground select-none hover:text-foreground">
                <span className="inline-flex items-center gap-1.5">
                  <ChevronRight className="size-3.5 transition-transform group-open:rotate-90" />
                  {t("任务目标与范围")}
                </span>
              </summary>
              <div className="mt-2 flex min-w-0 flex-col gap-2.5 border-t border-border/60 pt-2">
                <MarkdownView
                  content={task.spec.goal}
                  className="text-xs leading-[18px] text-foreground"
                />
                {!reverse && criteriaCount > 0 ? specCriteriaBody : null}
              </div>
            </details>
          );
        }

        return !isCanvas ? (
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
        );
      })()}

      {/* 4. 非焦点态下的代码结果（罕见态）与有文件时才显示的交接文件 */}
      {!isResultFocus ? resultSection : null}
      <HandoffSection
        taskId={task.task_id}
        files={task.handoff_files}
        onOpenFolder={onOpenHandoffFolder}
      />

      {/* 5. 任务对话：执行/整理/排队阶段直接露出便于随时插话；审方案/澄清/验收无历史消息时自动隐藏，避免空抽屉与双输入框打架 */}
      {(() => {
        const isLiveSteerStage =
          !reverse &&
          (task.status === "running" ||
            task.status === "planning" ||
            task.status === "claimed" ||
            task.status === "queued");
        const hasBottomReplyInput =
          isPlanFocus || isClarificationFocus || task.status === "awaiting_review";
        const showInlineComposer = canPostMessage && !hasBottomReplyInput;
        if (handoffDialogItems.length === 0 && !isLiveSteerStage) {
          return null;
        }
        const stripAdviceForwardBoilerplate = (raw: string) => {
          const rest = raw.slice("[Assistant Advice Review Request]\n".length);
          const firstNewline = rest.indexOf("\n");
          if (firstNewline < 0) return rest.trim();
          const firstLine = rest.slice(0, firstNewline);
          if (
            /独立核实以下远端助理参考意见|Independently check the assistant's advice|次のアシスタントの提案を独自に検証|다음 어시스턴트 의견을 독립적으로 검토/i.test(
              firstLine,
            )
          ) {
            return rest.slice(firstNewline + 1).trim();
          }
          return rest.trim();
        };

        const dialogBody = (
          <div className="flex min-w-0 flex-col gap-2">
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
                  ) : (() => {
                    const msgTime = formatEventTimeShort(item.msg.created_at);
                    const isAdviceForward = item.msg.body.startsWith(
                      "[Assistant Advice Review Request]\n",
                    );
                    const displayBody = isAdviceForward
                      ? stripAdviceForwardBoilerplate(item.msg.body)
                      : item.msg.body;
                    return (
                      <div
                        key={`msg-${item.msg.id}`}
                        className="flex flex-col gap-0.5 rounded bg-muted/40 p-2 text-xs"
                      >
                        <div className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground">
                          <span className="inline-flex min-w-0 items-center gap-1.5">
                            <span className="truncate font-medium text-foreground">
                              {formatMessageSender(item.msg.sender_role, item.msg.sender_label)}
                            </span>
                            {isAdviceForward ? (
                              <span className="shrink-0 opacity-75">· {t("转交核实")}</span>
                            ) : null}
                          </span>
                          {msgTime ? (
                            <AppTooltip content={formatEventTimeFull(item.msg.created_at)} side="left">
                              <span className="shrink-0 font-mono text-[10px] opacity-75 tabular-nums">
                                {msgTime}
                              </span>
                            </AppTooltip>
                          ) : null}
                        </div>
                        <MarkdownView content={displayBody} className="text-xs" />
                      </div>
                    );
                  })(),
                )}
              </div>
            ) : null}
            {showInlineComposer ? (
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
        );

        if (isLiveSteerStage) {
          return (
            <div className="flex min-w-0 flex-col gap-2 rounded-[10px] border border-border/80 bg-card/45 px-3 py-2.5">
              <div className="flex items-center justify-between gap-2 text-xs font-medium text-foreground">
                <span>{t("任务对话")}</span>
                {handoffDialogItems.length > 0 ? (
                  <span className="text-[11px] font-normal text-muted-foreground tabular-nums">
                    {handoffDialogItems.length}
                  </span>
                ) : null}
              </div>
              {dialogBody}
            </div>
          );
        }

        return (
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
                {t("任务对话")}
              </span>
              {handoffDialogItems.length > 0 ? (
                <span className="text-[11px] tabular-nums opacity-75">
                  {handoffDialogItems.length}
                </span>
              ) : null}
            </button>
            {dialogOpen ? (
              <div className="mt-2 border-t border-border/60 pt-2">{dialogBody}</div>
            ) : null}
          </div>
        );
      })()}

      {/* 7. 关联任务（合并前置任务、继承提交与子任务为一个抽屉，减少零散折叠条） */}
      {(() => {
        const showDeps = !isDependencyBlockedFocus && upstreamDeps.length > 0;
        const showInherited = Boolean(task.inherited_from_task_id);
        const showChildren = childTasks.length > 0;
        if (!showDeps && !showInherited && !showChildren) return null;
        const relatedCount =
          (showDeps ? upstreamDeps.length : 0) +
          (showInherited ? 1 : 0) +
          (showChildren ? childTasks.length : 0);
        return (
          <details className="group rounded-[10px] border border-border/80 bg-card/40 px-3 py-2">
            <summary className="flex cursor-pointer list-none items-center justify-between gap-2 text-xs font-medium text-muted-foreground select-none hover:text-foreground">
              <span className="inline-flex items-center gap-1.5">
                <ChevronRight className="size-3.5 transition-transform group-open:rotate-90" />
                {t("关联任务")}
              </span>
              <span className="text-[11px] tabular-nums opacity-75">{relatedCount}</span>
            </summary>
            <div className="mt-2 flex flex-col gap-2.5 border-t border-border/60 pt-2 text-xs">
              {showDeps ? (
                <div className="flex flex-col gap-1.5">
                  <span className="text-[11px] font-medium text-muted-foreground">
                    {t("前置任务")}
                  </span>
                  <div className="flex flex-col gap-1.5">
                    {upstreamDeps.map(({ id, record }) => {
                      const depMeta = record ? taskStatusMeta(t, record) : null;
                      const depCode = record ? formatTaskShortCode(record.short_code) : null;
                      return record && onSelectDependencyTask ? (
                        <button
                          key={id}
                          type="button"
                          onClick={() => onSelectDependencyTask(record.task_id, record.space_id)}
                          className="group/rel flex w-full cursor-pointer items-center justify-between gap-3 rounded-md border border-border/75 bg-background/55 px-3 py-2 text-left text-xs transition-colors hover:border-foreground/30 hover:bg-muted/45"
                        >
                          <span className="inline-flex min-w-0 flex-1 items-center gap-1.5">
                            {depCode ? (
                              <span className="shrink-0 font-mono text-[11px] text-muted-foreground tabular-nums">
                                {depCode}
                              </span>
                            ) : null}
                            <span className="truncate font-medium text-foreground">
                              {record.spec.title}
                            </span>
                          </span>
                          <span className="inline-flex shrink-0 items-center gap-2">
                            {depMeta ? (
                              <Badge variant={depMeta.variant} className="shrink-0 px-1.5 py-0 text-[10px] leading-4">
                                {depMeta.label}
                              </Badge>
                            ) : null}
                            <ArrowRight className="size-3.5 shrink-0 text-muted-foreground transition-transform group-hover/rel:translate-x-0.5 group-hover/rel:text-foreground" />
                          </span>
                        </button>
                      ) : (
                        <div
                          key={id}
                          className="flex w-full items-center rounded-md border border-border/70 bg-muted/25 px-3 py-2 font-mono text-[11px] text-muted-foreground"
                        >
                          <span className="truncate">{id}</span>
                        </div>
                      );
                    })}
                  </div>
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
              {showChildren ? (
                <div className="flex flex-col gap-1.5">
                  <span className="text-[11px] font-medium text-muted-foreground">
                    {t("子任务")}
                  </span>
                  <div className="flex flex-col gap-1.5">
                    {childTasks.map((child) => {
                      const childMeta = taskStatusMeta(t, child);
                      const childCode = formatTaskShortCode(child.short_code);
                      const childArchived = child.archived || Boolean(archivedSpaceIds?.has(child.space_id));
                      return onSelectDependencyTask && !childArchived ? (
                        <button
                          key={child.task_id}
                          type="button"
                          onClick={() => onSelectDependencyTask(child.task_id, child.space_id)}
                          className="group/rel flex w-full cursor-pointer items-center justify-between gap-3 rounded-md border border-border/75 bg-background/55 px-3 py-2 text-left text-xs transition-colors hover:border-foreground/30 hover:bg-muted/45"
                        >
                          <span className="inline-flex min-w-0 flex-1 items-center gap-1.5">
                            {childCode ? (
                              <span className="shrink-0 font-mono text-[11px] text-muted-foreground tabular-nums">
                                {childCode}
                              </span>
                            ) : null}
                            <span className="truncate font-medium text-foreground">
                              {child.spec.title}
                            </span>
                          </span>
                          <span className="inline-flex shrink-0 items-center gap-2">
                            <Badge variant={childMeta.variant} className="shrink-0 px-1.5 py-0 text-[10px] leading-4">
                              {childMeta.label}
                            </Badge>
                            <ArrowRight className="size-3.5 shrink-0 text-muted-foreground transition-transform group-hover/rel:translate-x-0.5 group-hover/rel:text-foreground" />
                          </span>
                        </button>
                      ) : (
                        <div
                          key={child.task_id}
                          className="flex w-full items-center justify-between gap-3 rounded-md border border-border/70 bg-muted/25 px-3 py-2 text-xs text-muted-foreground"
                        >
                          <span className="inline-flex min-w-0 flex-1 items-center gap-1.5">
                            {childCode ? (
                              <span className="shrink-0 font-mono text-[11px] tabular-nums">
                                {childCode}
                              </span>
                            ) : null}
                            <span className="truncate">{child.spec.title}</span>
                          </span>
                          <Badge variant="outline" className="shrink-0 px-1.5 py-0 text-[10px] leading-4">
                            {childArchived ? t("已归档") : childMeta.label}
                          </Badge>
                        </div>
                      );
                    })}
                  </div>
                </div>
              ) : null}
            </div>
          </details>
        );
      })()}

      {/* 7.5 接手时仓库/引用变更提醒（尚无交付结果时的独立异常提示） */}
      {!task.latest_result && hasClaimIntegrityWarnings ? (
        <div className="flex min-w-0 flex-col gap-1 rounded-[10px] border border-status-warning/40 bg-status-warning/10 px-3 py-2.5 text-xs text-status-warning">
          <span className="font-medium">{t("接手后仓库或引用文件有变更")}</span>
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

      {/* 8. 更多记录与详情：收起态展示内容导览，展开态按「过程记录 / 事件与目录」双页签切换防长瀑布 */}
      {(() => {
        const hasHistoryPlan = Boolean(task.plan && !isPlanFocus);
        const hasHistoryAdvices = archivedAdviceEntries.length > 0;
        const hasRevisions = (task.revisions?.length ?? 0) > 0;
        const failedList = task.failed_attempts ?? [];
        const effectsList = task.side_effects ?? [];
        const hasHandoffNotes = failedList.length > 0 || effectsList.length > 0;
        const hasProcessContent =
          hasHistoryPlan || hasHistoryAdvices || hasRevisions || hasHandoffNotes;
        const hasTechEvents = task.events.length > 0 || Boolean(task.effective_cwd);
        if (!hasProcessContent && !hasTechEvents) {
          return null;
        }
        const activeTab: "process" | "events" =
          hasProcessContent && hasTechEvents
            ? moreDetailsTab
            : hasProcessContent
              ? "process"
              : "events";
        const eventActorContext = {
          museLabel,
          tokenId: task.token_id,
          workerLabel,
          workerId: task.worker?.worker_id,
          workerKind: task.worker?.worker_kind,
        };

        return (
          <details className="group min-w-0 rounded-[10px] border border-border/80 bg-card/40 px-3 py-2 text-xs">
            <summary className="flex cursor-pointer list-none items-center justify-between gap-2 font-medium text-muted-foreground select-none hover:text-foreground">
              <span className="inline-flex shrink-0 items-center gap-1.5">
                <ChevronRight className="size-3.5 transition-transform group-open:rotate-90" />
                <span>{t("更多记录与详情")}</span>
              </span>
            </summary>

            <div className="mt-2 flex min-w-0 flex-col gap-3 border-t border-border/60 pt-2.5 text-xs">
              {hasProcessContent && hasTechEvents ? (
                <div
                  role="tablist"
                  className="inline-flex w-fit items-center gap-1 rounded-md border border-border/70 bg-muted/30 p-0.5"
                >
                  <button
                    type="button"
                    role="tab"
                    aria-selected={activeTab === "process"}
                    onClick={() => setMoreDetailsTab("process")}
                    className={cn(
                      "cursor-pointer rounded px-2.5 py-1 text-[11px] font-medium transition-colors",
                      activeTab === "process"
                        ? "bg-background text-foreground shadow-xs"
                        : "text-muted-foreground hover:text-foreground",
                    )}
                  >
                    {t("过程记录")}
                  </button>
                  <button
                    type="button"
                    role="tab"
                    aria-selected={activeTab === "events"}
                    onClick={() => setMoreDetailsTab("events")}
                    className={cn(
                      "cursor-pointer rounded px-2.5 py-1 text-[11px] font-medium transition-colors",
                      activeTab === "events"
                        ? "bg-background text-foreground shadow-xs"
                        : "text-muted-foreground hover:text-foreground",
                    )}
                  >
                    {t("事件与目录")}
                  </button>
                </div>
              ) : null}

              {activeTab === "process" ? (
                <div className="flex min-w-0 flex-col gap-3">
                  {hasHistoryPlan && task.plan ? (
                    <div className="flex min-w-0 flex-col gap-1.5">
                      <div className="flex items-center justify-between gap-2">
                        <span className="text-[11px] font-medium text-muted-foreground">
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
                      </div>
                      <MarkdownView
                        content={task.plan.summary}
                        className="text-xs leading-[18px] text-foreground/90"
                      />
                    </div>
                  ) : null}

                  {hasHistoryAdvices ? (
                    <div
                      className={cn(
                        "flex min-w-0 flex-col gap-1",
                        hasHistoryPlan && "border-t border-border/60 pt-2.5",
                      )}
                    >
                      <span className="text-[11px] font-medium text-muted-foreground">
                        {t("预审记录")}
                      </span>
                      {renderFlatHistoryList(archivedAdviceEntries)}
                    </div>
                  ) : null}

                  {hasRevisions ? (
                    <div
                      className={cn(
                        "flex min-w-0 flex-col gap-1.5",
                        (hasHistoryPlan || hasHistoryAdvices) &&
                          "border-t border-border/60 pt-2.5",
                      )}
                    >
                      <span className="text-[11px] font-medium text-muted-foreground">
                        {t("往轮返工记录")}
                      </span>
                      <div className="divide-y divide-border/50">
                        {[...task.revisions].reverse().map((rev, idx) => (
                          <div
                            key={`${rev.revision}-${idx}`}
                            className="flex min-w-0 flex-col gap-1 py-1.5 first:pt-0 last:pb-0"
                          >
                            <span className="text-[11px] font-medium text-foreground/90">
                              {t("第 {0} 轮", rev.revision)} ·{" "}
                              {formatEventActor(t, rev.actor, eventActorContext)}
                            </span>
                            <MarkdownView
                              content={rev.feedback}
                              className="text-xs leading-[18px] text-muted-foreground"
                            />
                            {rev.failed_criteria.length > 0 ? (
                              <ul className="list-disc space-y-0.5 pl-4 text-[11px] text-muted-foreground">
                                {rev.failed_criteria.map((c, cIdx) => (
                                  <li key={cIdx}>{c}</li>
                                ))}
                              </ul>
                            ) : null}
                          </div>
                        ))}
                      </div>
                    </div>
                  ) : null}

                  {hasHandoffNotes ? (
                    <div
                      className={cn(
                        "flex min-w-0 flex-col gap-2",
                        (hasHistoryPlan || hasHistoryAdvices || hasRevisions) &&
                          "border-t border-border/60 pt-2.5",
                      )}
                    >
                      <span className="text-[11px] font-medium text-muted-foreground">
                        {t("交接备忘")}
                      </span>
                      {failedList.length > 0 ? (
                        <div className="flex min-w-0 flex-col gap-1">
                          <span className="text-[11px] text-muted-foreground/85">
                            {t("已验证的无效方案")}
                          </span>
                          {failedList.map((item, idx) => (
                            <div
                              key={idx}
                              className="flex min-w-0 flex-col gap-0.5 rounded bg-muted/35 px-2.5 py-1.5"
                            >
                              <span className="min-w-0 break-words [overflow-wrap:anywhere] font-medium text-foreground/90">
                                {item.approach}
                              </span>
                              {item.outcome || item.reason_ruled_out ? (
                                <span className="min-w-0 break-words [overflow-wrap:anywhere] text-muted-foreground">
                                  {[item.outcome, item.reason_ruled_out]
                                    .filter(Boolean)
                                    .join(" · ")}
                                </span>
                              ) : null}
                            </div>
                          ))}
                          {(task.failed_attempts_dropped ?? 0) > 0 ? (
                            <span className="text-[11px] text-muted-foreground">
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
                          <span className="text-[11px] text-muted-foreground/85">
                            {t("代码库外的操作记录")}
                          </span>
                          {effectsList.map((item, idx) => (
                            <div
                              key={idx}
                              className="flex min-w-0 flex-col gap-0.5 rounded bg-muted/35 px-2.5 py-1.5"
                            >
                              <div className="flex min-w-0 items-start justify-between gap-2">
                                <span className="min-w-0 flex-1 break-words [overflow-wrap:anywhere] font-medium text-foreground/90">
                                  {item.action}
                                </span>
                                {item.reversible === false ? (
                                  <AppTooltip
                                    content={t("由 Agent 自报，MuseLink 无法自动回滚或验证仓库外操作")}
                                  >
                                    <Badge
                                      variant="warning"
                                      className="shrink-0 px-1.5 py-0 text-[10px]"
                                    >
                                      {t("不可逆")}
                                    </Badge>
                                  </AppTooltip>
                                ) : null}
                              </div>
                              {item.target ? (
                                <code className="w-fit max-w-full break-all font-mono text-[11px] text-muted-foreground">
                                  {item.target}
                                </code>
                              ) : null}
                            </div>
                          ))}
                          {(task.side_effects_dropped ?? 0) > 0 ? (
                            <span className="text-[11px] text-status-warning">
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
                  ) : null}
                </div>
              ) : (
                <div className="flex min-w-0 flex-col gap-2 text-muted-foreground">
                  {task.events.length > 0 ? (
                    <div className="flex max-h-48 flex-col gap-1.5 overflow-auto pr-1">
                      {task.events.map((ev) => {
                        const shortTime = formatEventTimeShort(ev.ts);
                        const actorText = formatEventActor(t, ev.actor, eventActorContext);
                        const detailText = ev.detail
                          ? formatEventDetail(t, diagnostic, ev.detail)
                          : null;
                        return (
                          <div
                            key={ev.seq}
                            className="flex min-w-0 items-baseline gap-2 text-[11px] leading-snug"
                          >
                            {shortTime ? (
                              <AppTooltip content={formatEventTimeFull(ev.ts)} side="left">
                                <span className="shrink-0 font-mono text-[10px] text-muted-foreground/75 tabular-nums">
                                  {shortTime}
                                </span>
                              </AppTooltip>
                            ) : null}
                            <div className="min-w-0 flex-1 break-words">
                              <span className="font-medium text-foreground/90">
                                {formatEventKind(t, ev.kind)}
                              </span>
                              <span className="text-muted-foreground"> · {actorText}</span>
                              {detailText ? (
                                <span className="text-muted-foreground/80"> — {detailText}</span>
                              ) : null}
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  ) : null}

                  {task.effective_cwd ? (
                    <div
                      className={cn(
                        "flex min-w-0 flex-wrap items-center justify-between gap-x-3 gap-y-1 font-mono text-[11px] text-muted-foreground/80",
                        task.events.length > 0 && "border-t border-border/50 pt-2",
                      )}
                    >
                      <AppTooltip content={`${task.effective_cwd} · ${t("复制路径")}`} side="top" align="start" className="max-w-md break-all">
                        <button
                          type="button"
                          aria-label={t("复制路径")}
                          onClick={() => void copyMetaValue("cwd", task.effective_cwd)}
                          className="group/meta inline-flex min-w-0 max-w-full flex-1 cursor-pointer items-center gap-1.5 text-left transition-colors hover:text-foreground"
                        >
                          <span className="min-w-0 truncate">{task.effective_cwd}</span>
                          {copiedMetaField === "cwd" ? (
                            <Check className="size-3 shrink-0 text-status-success" />
                          ) : (
                            <Copy className="size-3 shrink-0 opacity-0 transition-opacity group-hover/meta:opacity-80" />
                          )}
                        </button>
                      </AppTooltip>

                      <div className="inline-flex shrink-0 items-center gap-2 text-[10px] tabular-nums">
                        <AppTooltip content={t("复制任务 ID")} side="top" align="end">
                          <button
                            type="button"
                            aria-label={t("复制任务 ID")}
                            onClick={() => void copyMetaValue("id", task.task_id)}
                            className="group/meta inline-flex cursor-pointer items-center gap-1 transition-colors hover:text-foreground"
                          >
                            <span>{task.task_id}</span>
                            {copiedMetaField === "id" ? (
                              <Check className="size-2.5 shrink-0 text-status-success" />
                            ) : (
                              <Copy className="size-2.5 shrink-0 opacity-0 transition-opacity group-hover/meta:opacity-80" />
                            )}
                          </button>
                        </AppTooltip>
                        {task.disk_usage.total_bytes > 0 ? (
                          <span className="opacity-75">
                            · {formatBytes(task.disk_usage.total_bytes)}
                          </span>
                        ) : null}
                      </div>
                    </div>
                  ) : null}
                </div>
              )}
            </div>
          </details>
        );
      })()}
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
                {(task.handoff_count ?? 0) >= Math.max(1, (task.max_handoffs ?? 4) - 1) ? (
                  <Badge
                    variant="warning"
                    className="px-1.5 py-0.5 text-[10px] leading-4 tabular-nums"
                  >
                    {t("交接 {0}/{1}", task.handoff_count ?? 0, task.max_handoffs ?? 4)}
                  </Badge>
                ) : null}
              </div>
              <h3 className="break-words text-sm leading-5 font-bold text-foreground [overflow-wrap:anywhere]">
                {shortCodeLabel ? (
                  <AppTooltip content={t("任务编号 {0}", shortCodeLabel)}>
                    <span className="mr-1.5 font-mono font-medium text-muted-foreground tabular-nums">
                      {shortCodeLabel}
                    </span>
                  </AppTooltip>
                ) : null}
                {task.spec.title}
              </h3>
              {subtitle}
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
              <AppTooltip content={spaceDescription || t("编辑空间")}>
                <button
                  type="button"
                  onClick={onEditSpaceContext}
                  className="hidden shrink-0 cursor-pointer items-center gap-1 rounded px-1.5 py-0.5 text-[11px] text-muted-foreground transition-colors hover:bg-muted hover:text-foreground md:inline-flex"
                >
                  <Pencil className="size-3" />
                  {spaceDescription ? t("空间说明") : t("添加空间说明")}
                </button>
              </AppTooltip>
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
              <h2 className="min-w-0 break-words text-[15px] leading-6 font-semibold text-foreground [overflow-wrap:anywhere]">
                {shortCodeLabel ? (
                  <AppTooltip content={t("任务编号 {0}", shortCodeLabel)}>
                    <span className="mr-1.5 font-mono font-medium text-muted-foreground tabular-nums">
                      {shortCodeLabel}
                    </span>
                  </AppTooltip>
                ) : null}
                {task.spec.title}
              </h2>
              <Badge variant={meta.variant} className="px-2 py-0.5 text-[10px] leading-4">
                {meta.label}
              </Badge>
              {(task.handoff_count ?? 0) >= Math.max(1, (task.max_handoffs ?? 4) - 1) ? (
                <Badge
                  variant="warning"
                  className="px-1.5 py-0.5 text-[10px] leading-4 tabular-nums"
                >
                  {t("交接 {0}/{1}", task.handoff_count ?? 0, task.max_handoffs ?? 4)}
                </Badge>
              ) : null}
            </div>
            {subtitle}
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
