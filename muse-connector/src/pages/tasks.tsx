import type { LaunchChoice } from "@/components/tasks/cli-model";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type PointerEvent,
} from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { ArrowRight, CheckCircle2, Copy, Info, KeyRound, RotateCcw, Settings2, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { cliToolMeta, isManagedCliTool, targetWorkerMeta } from "@/lib/cli-tools";
import { useLanguage } from "@/lib/i18n";
import { isCollabBriefSynced, markCollabBriefSynced } from "@/lib/agent-setup";
import type { Confirmation } from "@/components/feedback";
import { TaskCanvas } from "@/components/tasks/task-canvas";
import { TaskDetail } from "@/components/tasks/task-detail";
import { TaskTopToolbar } from "@/components/tasks/space-switcher-bar";
import {
  buildMergeConflictPrompt,
  canRequeueTask,
  getExternalAgentLabel,
  isReverseHandoff,
  isTerminal,
  mayHaveActiveExternalAgent,
  taskStatusMeta,
  trashCopy,
} from "@/components/tasks/task-meta";
import { TaskSidebar } from "@/components/tasks/task-sidebar";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Field, FieldDescription, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import {
  formatBytes,
  type AcceptanceMode,
  type AgentTaskInboxMode,
  type BatchAcceptOutcome,
  type BridgeModel,
  type LocalCliTool,
  type SpacePolicy,
  type TargetWorker,
  type TaskDeleteOutcome,
  type TaskDetailView,
  type TaskSpaceSummary,
  type WorkspaceMode,
} from "@/lib/use-bridge";

type ApprovalResult = Pick<TaskDetailView, "status" | "last_change_seq" | "terminal_reason" | "updated_at">;

function isOlder(next: { last_change_seq?: number }, current: TaskDetailView) {
  return (next.last_change_seq ?? 0) < (current.last_change_seq ?? 0);
}

function formatCountdown(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  const hrs = Math.floor(s / 3600);
  const mins = Math.floor((s % 3600) / 60);
  const secs = s % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  return hrs > 0 ? `${hrs}:${pad(mins)}:${pad(secs)}` : `${pad(mins)}:${pad(secs)}`;
}

const EXTERNAL_MCP_WORKERS: TargetWorker[] = [
  "cursor",
  "workbuddy",
  "codebuddy",
  "dsh",
  "omp",
  "opencode",
  "windsurf",
  "cline",
];
const ALL_SPACE_POLICY_WORKERS: TargetWorker[] = [
  "claude",
  "codex",
  "antigravity",
  "cursor",
  "workbuddy",
  "codebuddy",
  "dsh",
  "omp",
  "opencode",
  "windsurf",
  "cline",
];
const INHERIT_VALUE = "__inherit__";
const CLAIM_ONLY_VALUE = "__claim_only__";

function normalizeSpacePolicy(policy: SpacePolicy | null | undefined): SpacePolicy | null {
  if (!policy) return null;
  const next: SpacePolicy = {};
  if (policy.inbox_mode) next.inbox_mode = policy.inbox_mode;
  if (policy.workspace_mode) next.workspace_mode = policy.workspace_mode;
  if (policy.default_worker) next.default_worker = policy.default_worker;
  if (policy.acceptance_mode) next.acceptance_mode = policy.acceptance_mode;
  if (policy.force_plan_review === true) next.force_plan_review = true;
  if (policy.disable_auto_cli === true) next.disable_auto_cli = true;
  return Object.keys(next).length > 0 ? next : null;
}

function spacePolicyKey(policy: SpacePolicy | null | undefined): string {
  const n = normalizeSpacePolicy(policy);
  return JSON.stringify([
    n?.inbox_mode ?? null,
    n?.workspace_mode ?? null,
    n?.default_worker ?? null,
    n?.acceptance_mode ?? null,
    n?.force_plan_review ?? null,
    n?.disable_auto_cli ?? null,
  ]);
}

function computeRemainingSec(baseSec: number, receivedTick?: number, nowTick = performance.now()): number {
  const elapsedSec = receivedTick !== undefined ? Math.max(0, (nowTick - receivedTick) / 1000) : 0;
  return Math.max(0, Math.ceil(baseSec - elapsedSec));
}

function SpacePendingApprovalBanner({
  count,
  earliestBaseSec,
  receivedTick,
  disabled,
  onApproveAll,
}: {
  count: number;
  earliestBaseSec: number | null;
  receivedTick?: number;
  disabled: boolean;
  onApproveAll: () => void;
}) {
  const { t } = useLanguage();
  const [tick, setTick] = useState(() => performance.now());
  useEffect(() => {
    if (earliestBaseSec === null) return;
    setTick(performance.now());
    const timer = window.setInterval(() => setTick(performance.now()), 1000);
    return () => window.clearInterval(timer);
  }, [earliestBaseSec, receivedTick]);

  const earliestExpiry =
    earliestBaseSec !== null ? computeRemainingSec(earliestBaseSec, receivedTick, tick) : null;

  return (
    <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-status-warning/40 bg-banner-sandbox-bg/25 px-3 py-2 text-xs">
      <span className="text-status-warning tabular-nums">
        {earliestExpiry !== null
          ? earliestExpiry > 0
            ? t("当前空间有 {0} 条待确认任务，最早 {1} 后自动过期。", count, formatCountdown(earliestExpiry))
            : t("当前空间有 {0} 条待确认任务，部分任务即将过期。", count)
          : t("当前空间有 {0} 条待确认任务，超时未确认会自动过期。", count)}
      </span>
      <Button
        size="sm"
        variant="outline"
        disabled={disabled}
        className="h-7 px-2.5 text-xs"
        onClick={onApproveAll}
      >
        <CheckCircle2 data-icon="inline-start" className="size-3.5" />
        {t("全部确认（{0}）", count)}
      </Button>
    </div>
  );
}
const EXTERNAL_MCP_WORKER_SET = new Set<string>(EXTERNAL_MCP_WORKERS);

function resolveExternalMcpWorkers(
  connectedWorkers: TargetWorker[] | undefined,
  clients: Array<{ worker_kind?: string | null }>,
): TargetWorker[] {
  if (Array.isArray(connectedWorkers)) {
    const set = new Set<string>(connectedWorkers);
    return EXTERNAL_MCP_WORKERS.filter((id) => set.has(id));
  }
  const found = new Set<string>();
  for (const client of clients) {
    const kind = (client.worker_kind ?? "").trim().toLowerCase();
    if (EXTERNAL_MCP_WORKER_SET.has(kind)) found.add(kind);
  }
  return EXTERNAL_MCP_WORKERS.filter((id) => found.has(id));
}

function mergeTaskList(previous: TaskDetailView[], incoming: TaskDetailView[]) {
  const byId = new Map(previous.map((task) => [task.task_id, task]));
  // The list owns membership. A late row cannot undo a newer detail or approval.
  return incoming.map((item) => {
    const current = byId.get(item.task_id);
    if (!current) return item;
    if (isOlder(item, current)) return current;
    if (current.last_change_seq === item.last_change_seq && current.disk_usage.total_bytes > 0) {
      return { ...item, disk_usage: current.disk_usage };
    }
    return item;
  });
}

export default function TasksPage({
  bridge,
  confirm,
  focusTaskRequest,
  onConsumeFocusTask,
  onManageTokens,
  onOpenMcpModal,
}: {
  bridge: BridgeModel;
  confirm: (value: Confirmation) => void;
  focusTaskRequest?: { taskId: string | null; nonce: number } | null;
  onConsumeFocusTask?: () => void;
  onManageTokens?: () => void;
  onOpenMcpModal?: () => void;
}) {
  const { language, t, diagnostic } = useLanguage();
  const snap = bridge.snapshot;
  const tasksSnap = snap?.agent_tasks;
  const enabled = Boolean(tasksSnap?.enabled);
  const spaces = tasksSnap?.spaces ?? [];
  const trash = trashCopy(t, snap?.platform);
  const eligibleMuseCount = (snap?.agent_tokens ?? []).filter(
    (tok) => tok.enabled && tok.effective_agent_tasks,
  ).length;
  const hasPreviouslyConnectedMuse = (snap?.agent_tokens ?? []).some(
    (tok) => tok.enabled && tok.effective_agent_tasks && Boolean(tok.last_used_at),
  );
  const profileKey = snap?.profile ?? "production";

  const [selectedSpaceId, setSelectedSpaceId] = useState<string>("default");
  const [viewMode, setViewMode] = useState<"list" | "canvas">("list");
  const [taskSidebarOpen, setTaskSidebarOpen] = useState(true);
  const [sidebarWidth, setSidebarWidth] = useState<number>(() => {
    try {
      const stored = window.localStorage.getItem("muselink:task-sidebar-width");
      if (stored !== null && stored.trim() !== "") {
        const raw = Number(stored);
        if (Number.isFinite(raw)) {
          return Math.max(180, Math.min(380, Math.round(raw)));
        }
      }
    } catch {
      // ignore storage errors
    }
    return 252;
  });
  const [resizingSidebar, setResizingSidebar] = useState(false);
  const sidebarResizeRef = useRef<{ startX: number; startWidth: number } | null>(null);
  const updateSidebarWidth = useCallback((nextW: number) => {
    const clamped = Math.max(180, Math.min(380, Math.round(nextW)));
    setSidebarWidth(clamped);
    try {
      window.localStorage.setItem("muselink:task-sidebar-width", String(clamped));
    } catch {
      // ignore storage errors
    }
  }, []);
  const handleListSidebarResizeDown = (e: PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    e.stopPropagation();
    e.currentTarget.setPointerCapture(e.pointerId);
    sidebarResizeRef.current = { startX: e.clientX, startWidth: sidebarWidth };
    setResizingSidebar(true);
  };
  const handleListSidebarResizeMove = (e: PointerEvent<HTMLDivElement>) => {
    const drag = sidebarResizeRef.current;
    if (!drag) return;
    updateSidebarWidth(drag.startWidth + (e.clientX - drag.startX));
  };
  const handleListSidebarResizeUp = (e: PointerEvent<HTMLDivElement>) => {
    const drag = sidebarResizeRef.current;
    if (!drag) return;
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
    sidebarResizeRef.current = null;
    setResizingSidebar(false);
  };
  const [canvasFocusRequest, setCanvasFocusRequest] = useState<{
    taskId: string;
    nonce: number;
  } | null>(null);
  const [allTasks, setAllTasks] = useState<TaskDetailView[]>([]);
  const latestTasks = useRef(allTasks);
  useLayoutEffect(() => { latestTasks.current = allTasks; }, [allTasks]);
  const [nextRun, setNextRun] = useState<LaunchChoice | null>(null);
  const [selectedTaskId, setSelectedTaskId] = useState<string | null>(null);
  const [mobileShowDetail, setMobileShowDetail] = useState(false);
  const [loading, setLoading] = useState(false);
  const [briefNoticeDismissed, setBriefNoticeDismissed] = useState(() =>
    isCollabBriefSynced(profileKey),
  );
  const openMcp = () => onOpenMcpModal?.();

  // 新建空间 / 编辑空间上下文与策略弹窗状态
  const [spaceDialog, setSpaceDialog] = useState<{
    mode: "create" | "edit";
    spaceId: string | null;
    isDefault: boolean;
    name: string;
    description: string;
    guardrailsText: string;
    defaultOutOfScopeText: string;
    defaultMaxHandoffs: string;
    defaultMaxRevisions: string;
    defaultTimeoutSec: string;
    governanceOpen: boolean;
    policy: SpacePolicy;
    initialPolicy: SpacePolicy | null;
  } | null>(null);
  const [batchAcceptDialog, setBatchAcceptDialog] = useState<{
    spaceId: string;
    selected: Record<string, { spaceId: string; lastChangeSeq: number }>;
    changedNotice: boolean;
    submitting: boolean;
    resultSummary: {
      acceptedCount: number;
      skipped: Array<{ taskId: string; title: string; reason: string }>;
      uncertain: Array<{ taskId: string; title: string }>;
      unsent: Array<{ taskId: string; title: string }>;
      errorMessage?: string;
    } | null;
  } | null>(null);

  const [replyText, setReplyText] = useState("");
  const [messageText, setMessageText] = useState("");
  const [trashTarget, setTrashTarget] = useState<TaskDetailView | null>(null);
  const [trashIncludeWorktree, setTrashIncludeWorktree] = useState(true);
  const [trashError, setTrashError] = useState<string | null>(null);
  const [trashLoading, setTrashLoading] = useState(false);
  const [trashFetchFailed, setTrashFetchFailed] = useState(false);
  const [decidingTaskIds, setDecidingTaskIds] = useState<string[]>([]);
  const decisions = useRef(new Set<string>());
  const trashFetchSeqRef = useRef(0);
  const detailFetchSeqRef = useRef(0);
  const focusReloadRef = useRef<number | null>(null);
  const [checkedFocus, setCheckedFocus] = useState<number | null>(null);
  const [requeueDialog, setRequeueDialog] = useState<{
    task: TaskDetailView;
    note: string;
  } | null>(null);
  const [mergeConflictDialog, setMergeConflictDialog] = useState<{
    task: TaskDetailView;
    error: string;
    kind: "dirty_main" | "sensitive_worktree" | "conflict";
  } | null>(null);
  const inFlightLoadRef = useRef<Promise<void> | null>(null);
  const pendingReloadRef = useRef(false);
  const hasLoadedOnceRef = useRef(false);
  const mountedRef = useRef(true);
  const hasInitializedSelectionRef = useRef(false);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const selectedReviewOrClarificationKey = useMemo(() => {
    const task = allTasks.find((item) => item.task_id === selectedTaskId);
    if (!task) return "";
    if (task.status === "awaiting_plan_review" || task.status === "awaiting_review") {
      return `review:${task.status}:${task.active_review_seq ?? 0}`;
    }
    if (task.status === "needs_input") {
      const pending = task.clarifications.find((c) => !c.answer);
      return `clarify:${pending?.id ?? task.clarifications.length}`;
    }
    return `other:${task.status}`;
  }, [allTasks, selectedTaskId]);

  useEffect(() => {
    setReplyText("");
    setMessageText("");
  }, [selectedTaskId]);

  useEffect(() => {
    setReplyText("");
  }, [selectedReviewOrClarificationKey]);

  useEffect(() => {
    setBriefNoticeDismissed(isCollabBriefSynced(profileKey));
  }, [profileKey, snap?.revision]);

  const pendingApprovals = tasksSnap?.pending_approvals ?? [];
  const approvalBaseExpiryMap = useMemo(() => {
    const map = new Map<string, number>();
    for (const item of pendingApprovals) {
      if (typeof item.expires_in_sec === "number" && Number.isFinite(item.expires_in_sec)) {
        map.set(item.task_id, Math.max(0, item.expires_in_sec));
      }
    }
    return map;
  }, [pendingApprovals]);

  const connectedExternalMcpWorkers = useMemo(
    () => resolveExternalMcpWorkers(tasksSnap?.connected_mcp_workers, tasksSnap?.mcp_clients ?? []),
    [tasksSnap?.connected_mcp_workers, tasksSnap?.mcp_clients],
  );

  const visibleSpaces = useMemo(() => {
    const list = spaces.filter((s) => !s.archived);
    if (list.length <= 1) return list;
    const defaultSpace = list.find((s) => s.space_id === "default");
    if (!defaultSpace) return list;
    const defaultHasTasks =
      allTasks.some((item) => !item.archived && item.space_id === "default") ||
      (defaultSpace.active_tasks ?? 0) > 0;
    if (defaultHasTasks) return list;
    return [...list.filter((s) => s.space_id !== "default"), defaultSpace];
  }, [spaces, allTasks]);
  const visibleSpaceIdSet = useMemo(
    () => new Set(visibleSpaces.map((s) => s.space_id)),
    [visibleSpaces],
  );

  useEffect(() => {
    if (visibleSpaces.length > 0 && !visibleSpaces.some((s) => s.space_id === selectedSpaceId)) {
      setSelectedSpaceId(visibleSpaces[0].space_id);
    }
  }, [visibleSpaces, selectedSpaceId]);

  // 单飞合并（single-flight + trailing dirty）：在途请求绝不因高频轮询而被丢弃，
  // 返回即立刻渲染最新状态；若在途期间收到新事件，完成后自动补拉 1 次。
  const loadTasks = useCallback(() => {
    if (!isTauri()) {
      setAllTasks([]);
      setLoading(false);
      hasLoadedOnceRef.current = true;
      return Promise.resolve();
    }
    if (inFlightLoadRef.current) {
      pendingReloadRef.current = true;
      return inFlightLoadRef.current;
    }
    const runLoop = (async () => {
      if (!hasLoadedOnceRef.current) setLoading(true);
      let failedOnce = false;
      try {
        do {
          pendingReloadRef.current = false;
          try {
            const list = await invoke<TaskDetailView[]>("list_agent_tasks", { spaceId: null });
            if (!mountedRef.current) return;
            setAllTasks((prev) => mergeTaskList(prev, list));
            hasLoadedOnceRef.current = true;
            setLoading(false);
            failedOnce = false;
          } catch (err) {
            if (!mountedRef.current) return;
            // Honour an event received during a failed read, but bound retries.
            if (failedOnce || !pendingReloadRef.current) {
              toast.error(diagnostic(err instanceof Error ? err.message : String(err)));
              break;
            }
            failedOnce = true;
          }
        } while (pendingReloadRef.current && mountedRef.current);
      } finally {
        inFlightLoadRef.current = null;
        if (mountedRef.current) setLoading(false);
      }
    })();
    inFlightLoadRef.current = runLoop;
    return runLoop;
  }, [diagnostic]);

  const runRevision = snap?.cli_runner?.runs
    .map((run) => [run.task_id, run.state, run.finished_at].join("/"))
    .join("|");
  const taskChangeSeq = snap?.agent_tasks?.change_seq;
  const taskSummaryKey =
    taskChangeSeq !== undefined
      ? [
          snap?.agent_tasks?.enabled ? 1 : 0,
          taskChangeSeq,
          runRevision ?? "",
        ].join("#")
      : [snap?.revision ?? 0, runRevision ?? ""].join("#");
  useEffect(() => {
    void loadTasks();
  }, [loadTasks, taskSummaryKey]);

  useEffect(() => {
    if (!isTauri()) return;
    let active = true;
    const unlistenPromise = listen("agent-tasks-changed", () => {
      if (active) void loadTasks();
    });
    return () => {
      active = false;
      void unlistenPromise.then((fn) => fn());
    };
  }, [loadTasks]);

  const activeSpaceIdSet = useMemo(() => {
    const set = new Set<string>();
    for (const item of allTasks) {
      if (!isTerminal(item.status)) set.add(item.space_id);
    }
    return set;
  }, [allTasks]);

  const visibleActiveTasks = useMemo(
    () =>
      allTasks.filter(
        (item) => !item.archived && visibleSpaceIdSet.has(item.space_id),
      ),
    [allTasks, visibleSpaceIdSet],
  );

  const canvasTasks = useMemo(
    () => visibleActiveTasks.filter((item) => item.space_id === selectedSpaceId),
    [visibleActiveTasks, selectedSpaceId],
  );

  useEffect(() => {
    if (viewMode === "canvas") {
      if (selectedTaskId && !canvasTasks.some((item) => item.task_id === selectedTaskId)) {
        setSelectedTaskId(null);
      }
      return;
    }
    if (visibleActiveTasks.length === 0) {
      setSelectedTaskId(null);
      return;
    }
    if (selectedTaskId && visibleActiveTasks.some((item) => item.task_id === selectedTaskId)) {
      hasInitializedSelectionRef.current = true;
      return;
    }
    const inCurrentSpace = visibleActiveTasks.find((item) => item.space_id === selectedSpaceId);
    if (inCurrentSpace) {
      setSelectedTaskId(inCurrentSpace.task_id);
      hasInitializedSelectionRef.current = true;
      return;
    }
    if (!hasInitializedSelectionRef.current) {
      const nextTask = visibleActiveTasks[0];
      setSelectedTaskId(nextTask.task_id);
      if (nextTask.space_id !== selectedSpaceId) {
        setSelectedSpaceId(nextTask.space_id);
      }
      hasInitializedSelectionRef.current = true;
    } else {
      setSelectedTaskId(null);
    }
  }, [visibleActiveTasks, canvasTasks, selectedTaskId, selectedSpaceId, viewMode]);

  const selectedTask = useMemo(() => {
    const pool = viewMode === "canvas" ? canvasTasks : visibleActiveTasks;
    return pool.find((item) => item.task_id === selectedTaskId) ?? null;
  }, [viewMode, canvasTasks, visibleActiveTasks, selectedTaskId]);

  const launchKey = selectedTask?.status === "queued"
    ? [
        selectedTask.task_id,
        selectedTask.handoff_count,
        selectedTask.cli_executions?.length,
        selectedTask.routing_generation ?? 0,
        selectedTask.effective_target_worker ?? "",
      ].join("/")
    : null;
  useEffect(() => {
    setNextRun(null);
  }, [launchKey]);

  // 选中已完成且尚未标记合并的受管工作副本任务时，主动同步单条详情，确保外部手动解冲突提交后立即反映到列表与详情页。
  const selectedNeedsWorktreeSync = Boolean(
    selectedTask &&
      selectedTask.status === "completed" &&
      selectedTask.worktree_branch &&
      !selectedTask.worktree_merged &&
      !selectedTask.worktree_cleaned,
  );
  const selectedSyncTaskId = selectedNeedsWorktreeSync ? selectedTask?.task_id ?? null : null;

  const applyDetail = useCallback((fresh: TaskDetailView) => {
    setAllTasks((prev) => prev.map((item) =>
      item.task_id === fresh.task_id && !isOlder(fresh, item) ? fresh : item,
    ));
  }, []);

  const refreshDetail = useCallback(async (taskId: string) => {
    const seq = ++detailFetchSeqRef.current;
    try {
      const fresh = await invoke<TaskDetailView | null>("get_agent_task", { taskId });
      if (mountedRef.current && seq === detailFetchSeqRef.current && fresh?.task_id === taskId) {
        applyDetail(fresh);
      }
    } catch (err) {
      if (mountedRef.current && seq === detailFetchSeqRef.current) {
        toast.error(diagnostic(err instanceof Error ? err.message : String(err)));
      }
    }
  }, [applyDetail, diagnostic]);

  useEffect(() => {
    if (!isTauri() || !selectedSyncTaskId) return;
    void refreshDetail(selectedSyncTaskId);
    return () => { detailFetchSeqRef.current += 1; };
  }, [selectedSyncTaskId, refreshDetail]);

  const refreshTasks = async () => {
    if (isTauri() && selectedTask) await refreshDetail(selectedTask.task_id);
    await loadTasks();
  };

  useEffect(() => {
    if (!focusTaskRequest) return;
    if (focusTaskRequest.taskId) {
      const target = allTasks.find((item) => item.task_id === focusTaskRequest.taskId);
      if (target) {
        setViewMode("list");
        setSelectedSpaceId(target.space_id);
        setSelectedTaskId(target.task_id);
        setMobileShowDetail(true);
        onConsumeFocusTask?.();
      } else if (checkedFocus === focusTaskRequest.nonce) {
        toast.info(t("任务已归档或不可用"));
        onConsumeFocusTask?.();
      } else if (!loading && focusReloadRef.current !== focusTaskRequest.nonce) {
        const nonce = focusTaskRequest.nonce;
        focusReloadRef.current = nonce;
        void loadTasks().then(() => {
          if (mountedRef.current && focusReloadRef.current === nonce) setCheckedFocus(nonce);
        });
      }
    } else {
      onConsumeFocusTask?.();
    }
  }, [focusTaskRequest, allTasks, loading, loadTasks, checkedFocus, onConsumeFocusTask, t]);

  if (!snap) return null;

  const currentSpace =
    visibleSpaces.find((s) => s.space_id === selectedSpaceId) ??
    visibleSpaces[0] ??
    null;
  const currentSpaceLabel = currentSpace
    ? currentSpace.space_id === "default"
      ? t("默认空间")
      : currentSpace.name
    : t("默认空间");

  const handleSelectSpace = (spaceId: string) => {
    hasInitializedSelectionRef.current = true;
    setSelectedSpaceId(spaceId);
    setCanvasFocusRequest(null);
    if (viewMode === "list") {
      const firstInSpace = visibleActiveTasks.find((item) => item.space_id === spaceId);
      setSelectedTaskId(firstInSpace ? firstInSpace.task_id : null);
    } else {
      setSelectedTaskId(null);
    }
  };

  const handleSelectTaskFromTree = (taskId: string, spaceId: string) => {
    hasInitializedSelectionRef.current = true;
    setSelectedSpaceId(spaceId);
    setSelectedTaskId(taskId);
    setMobileShowDetail(true);
    if (viewMode === "canvas") {
      setCanvasFocusRequest({ taskId, nonce: Date.now() });
    }
  };

  const handleSwitchToCanvas = () => {
    const targetSpaceId = selectedTask?.space_id ?? currentSpace?.space_id ?? selectedSpaceId;
    if (targetSpaceId !== selectedSpaceId) {
      setSelectedSpaceId(targetSpaceId);
    }
    if (selectedTask) {
      setSelectedTaskId(selectedTask.task_id);
      setCanvasFocusRequest({ taskId: selectedTask.task_id, nonce: Date.now() });
    } else {
      setCanvasFocusRequest(null);
    }
    // 从列表模式切换到画布模式时，默认折叠任务空间侧栏
    setTaskSidebarOpen(false);
    setViewMode("canvas");
  };

  const handleSwitchToList = () => {
    setCanvasFocusRequest(null);
    setTaskSidebarOpen(true);
    setViewMode("list");
  };

  const openCreateSpace = () => {
    setSpaceDialog({
      mode: "create",
      spaceId: null,
      isDefault: false,
      name: "",
      description: "",
      guardrailsText: "",
      defaultOutOfScopeText: "",
      defaultMaxHandoffs: "",
      defaultMaxRevisions: "",
      defaultTimeoutSec: "",
      governanceOpen: false,
      policy: {},
      initialPolicy: null,
    });
  };

  const openEditSpaceContext = (space: TaskSpaceSummary) => {
    const hasGovernance = Boolean(
      (space.guardrails && space.guardrails.length > 0) ||
        (space.default_out_of_scope && space.default_out_of_scope.length > 0) ||
        space.default_max_handoffs != null ||
        space.default_max_revisions != null ||
        space.default_timeout_sec != null,
    );
    const initial = normalizeSpacePolicy(space.policy);
    setSpaceDialog({
      mode: "edit",
      spaceId: space.space_id,
      isDefault: space.space_id === "default",
      name: space.space_id === "default" ? t("默认空间") : space.name,
      description: space.description ?? "",
      guardrailsText: (space.guardrails ?? []).join("\n"),
      defaultOutOfScopeText: (space.default_out_of_scope ?? []).join("\n"),
      defaultMaxHandoffs:
        space.default_max_handoffs != null ? String(space.default_max_handoffs) : "",
      defaultMaxRevisions:
        space.default_max_revisions != null ? String(space.default_max_revisions) : "",
      defaultTimeoutSec:
        space.default_timeout_sec != null ? String(space.default_timeout_sec) : "",
      governanceOpen: hasGovernance,
      policy: initial ? { ...initial } : {},
      initialPolicy: initial,
    });
  };

  const parseSpaceLines = (raw: string) =>
    raw
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter(Boolean);

  const parseOptionalInt = (raw: string, min: number, max: number): { value: number | null; valid: boolean } => {
    const trimmed = raw.trim();
    if (!trimmed) return { value: null, valid: true };
    if (!/^\d+$/.test(trimmed)) return { value: null, valid: false };
    const parsed = Number.parseInt(trimmed, 10);
    if (!Number.isFinite(parsed) || parsed < min || parsed > max) {
      return { value: null, valid: false };
    }
    return { value: parsed, valid: true };
  };

  const spaceDialogValidation = (() => {
    if (!spaceDialog) return { valid: false, error: null as string | null, guardrails: [] as string[], outOfScope: [] as string[], maxHandoffs: null as number | null, maxRevisions: null as number | null, timeoutSec: null as number | null };
    const guardrails = parseSpaceLines(spaceDialog.guardrailsText);
    const outOfScope = parseSpaceLines(spaceDialog.defaultOutOfScopeText);
    if (guardrails.length > 8) {
      return { valid: false, error: t("空间对齐条款最多填写 8 条。"), guardrails, outOfScope, maxHandoffs: null, maxRevisions: null, timeoutSec: null };
    }
    if (guardrails.some((line) => line.length > 120)) {
      return { valid: false, error: t("单条空间对齐条款不能超过 120 字。"), guardrails, outOfScope, maxHandoffs: null, maxRevisions: null, timeoutSec: null };
    }
    if (outOfScope.length > 8) {
      return { valid: false, error: t("默认不做项最多填写 8 条。"), guardrails, outOfScope, maxHandoffs: null, maxRevisions: null, timeoutSec: null };
    }
    if (outOfScope.some((line) => line.length > 300)) {
      return { valid: false, error: t("单条默认不做项不能超过 300 字。"), guardrails, outOfScope, maxHandoffs: null, maxRevisions: null, timeoutSec: null };
    }
    const maxHandoffs = parseOptionalInt(spaceDialog.defaultMaxHandoffs, 1, 10);
    if (!maxHandoffs.valid) {
      return { valid: false, error: t("默认交接上限需为 1–10 的整数。"), guardrails, outOfScope, maxHandoffs: null, maxRevisions: null, timeoutSec: null };
    }
    const maxRevisions = parseOptionalInt(spaceDialog.defaultMaxRevisions, 1, 5);
    if (!maxRevisions.valid) {
      return { valid: false, error: t("默认返工上限需为 1–5 的整数。"), guardrails, outOfScope, maxHandoffs: null, maxRevisions: null, timeoutSec: null };
    }
    const timeoutSec = parseOptionalInt(spaceDialog.defaultTimeoutSec, 60, 7200);
    if (!timeoutSec.valid) {
      return { valid: false, error: t("默认超时需为 60–7200 秒之间的整数。"), guardrails, outOfScope, maxHandoffs: null, maxRevisions: null, timeoutSec: null };
    }
    return {
      valid: true,
      error: null,
      guardrails,
      outOfScope,
      maxHandoffs: maxHandoffs.value,
      maxRevisions: maxRevisions.value,
      timeoutSec: timeoutSec.value,
    };
  })();

  const handleSaveSpaceDialog = async () => {
    if (!spaceDialog || !spaceDialogValidation.valid) return;
    const trimmedName = spaceDialog.name.trim();
    const trimmedDesc = spaceDialog.description.trim();
    const governance = {
      default_out_of_scope: spaceDialogValidation.outOfScope,
      default_max_handoffs: spaceDialogValidation.maxHandoffs,
      default_max_revisions: spaceDialogValidation.maxRevisions,
      default_timeout_sec: spaceDialogValidation.timeoutSec,
      guardrails: spaceDialogValidation.guardrails,
    };
    if (spaceDialog.mode === "create") {
      if (!trimmedName) return;
      const res = await bridge.run(
        t("正在新建任务空间"),
        "create_task_space",
        { name: trimmedName, description: trimmedDesc || null, governance },
        t("任务空间已创建"),
      );
      if (res.ok) {
        setSpaceDialog(null);
        const created = res.data as { space_id?: string };
        if (created?.space_id) {
          hasInitializedSelectionRef.current = true;
          setSelectedSpaceId(created.space_id);
          setSelectedTaskId(null);
          setCanvasFocusRequest(null);
        }
      }
      return;
    }
    if (!spaceDialog.spaceId) return;
    if (!spaceDialog.isDefault && !trimmedName) return;
    const nextPolicy = normalizeSpacePolicy(spaceDialog.policy);
    const policyChanged =
      spacePolicyKey(nextPolicy) !== spacePolicyKey(spaceDialog.initialPolicy);
    const res = await bridge.run(
      t("正在保存空间设置"),
      "update_task_space",
      {
        spaceId: spaceDialog.spaceId,
        name: spaceDialog.isDefault ? null : trimmedName,
        description: trimmedDesc,
        governance,
        policy: policyChanged ? nextPolicy : null,
        updatePolicy: policyChanged,
      },
      t("空间设置已保存"),
    );
    if (!res.ok) return;
    if (policyChanged) {
      void loadTasks();
    }
    setSpaceDialog(null);
  };

  const handleArchiveSpace = (space: TaskSpaceSummary, spaceName: string) => {
    void bridge
      .run(
        t("正在归档空间"),
        "set_task_space_archived",
        { spaceId: space.space_id, archived: true },
        undefined,
      )
      .then((res) => {
        if (!res.ok) return;
        if (selectedSpaceId === space.space_id) {
          setSelectedSpaceId("default");
        }
        toast(t("已归档空间「{0}」", spaceName), {
          description: t("可随时在「设置 → 已归档的协作」中恢复。"),
          action: {
            label: t("撤销"),
            onClick: () => {
              void bridge
                .run(
                  t("正在恢复空间"),
                  "set_task_space_archived",
                  { spaceId: space.space_id, archived: false },
                  t("已恢复空间「{0}」", spaceName),
                )
                .then(() => void loadTasks());
            },
          },
        });
        void loadTasks();
      });
  };

  const handleDeleteSpace = (spaceId: string) => {
    confirm({
      title: t("删除此任务空间？"),
      description: t("仅删除该空间分组；空间内已结束的历史任务与文件都会保留，并自动移回「默认空间」。"),
      action: t("删除空间"),
      variant: "danger",
      execute: async () => {
        const res = await bridge.run(
          t("正在删除任务空间"),
          "delete_task_space",
          { spaceId },
          t("任务空间已删除"),
        );
        if (res.ok && selectedSpaceId === spaceId) {
          setSelectedSpaceId("default");
        }
        return res.ok;
      },
    });
  };

  const decideTask = async (
    task: TaskDetailView, approve: boolean, label: string, success?: string,
  ) => {
    const id = task.task_id;
    const current = latestTasks.current.find((item) => item.task_id === id);
    if (decisions.current.has(id) || current?.status !== "awaiting_approval") return false;
    decisions.current.add(id);
    setDecidingTaskIds([...decisions.current]);
    try {
      const res = await bridge.run<ApprovalResult>(
        label, "decide_agent_task_approval", { taskId: id, approve, reason: null }, success,
      );
      if (res.ok && res.data?.status && mountedRef.current) {
        const view = res.data;
        setAllTasks((prev) => prev.map((item) =>
          item.task_id === id && !isOlder(view, item)
            ? {
                ...item,
                status: view.status,
                last_change_seq: view.last_change_seq ?? item.last_change_seq,
                terminal_reason: view.terminal_reason === undefined ? item.terminal_reason : view.terminal_reason,
                updated_at: view.updated_at ?? item.updated_at,
              }
            : item,
        ));
      }
      return res.ok;
    } finally {
      decisions.current.delete(id);
      if (mountedRef.current) setDecidingTaskIds([...decisions.current]);
    }
  };

  const handleApproval = (task: TaskDetailView, approve: boolean) => {
    if (decisions.current.has(task.task_id)) return;
    const reverse = isReverseHandoff(task);
    void decideTask(
      task, approve,
      approve
        ? reverse ? t("正在同意发送给 Muse") : t("正在同意接收任务")
        : t("正在拒绝任务"),
      approve
        ? reverse ? t("已同意发送，等待 Muse 签收") : t("已同意接收，等待本机 Agent 接取")
        : t("已拒绝该任务"),
    ).finally(() => { if (mountedRef.current) void loadTasks(); });
  };

  const handlePostMessage = (taskId: string, message: string) => {
    const clean = message.trim();
    if (!clean) return;
    void bridge
      .run(
        t("正在发送补充说明"),
        "post_agent_task_message",
        { taskId, message: clean },
        t("补充说明已发送"),
      )
      .then((res) => {
        if (res.ok) setMessageText("");
        void loadTasks();
      });
  };

  const handleUnblock = (task: TaskDetailView) => {
    confirm({
      title: t("跳过前置失败，仅恢复当前任务？"),
      description: t(
        "失败的前置任务不会被修改。确认后仅解除当前任务的暂停状态并恢复到待接取，其下游任务仍需等待当前任务完成后才会解锁。",
      ),
      action: t("确认继续"),
      variant: "warning",
      execute: async () => {
        const res = await bridge.run(
          t("正在跳过前置等待"),
          "unblock_agent_task",
          { taskId: task.task_id },
          t("已跳过前置等待，任务进入待接取"),
        );
        await loadTasks();
        return res.ok;
      },
    });
  };

  const handleRequeue = (task: TaskDetailView) => {
    setRequeueDialog({ task, note: "" });
  };

  const liveRequeueTask = useMemo(
    () =>
      requeueDialog
        ? allTasks.find((item) => item.task_id === requeueDialog.task.task_id) ?? null
        : null,
    [allTasks, requeueDialog],
  );

  const requeueTaskChanged = Boolean(
    requeueDialog &&
      (!liveRequeueTask ||
        liveRequeueTask.last_change_seq !== requeueDialog.task.last_change_seq ||
        liveRequeueTask.status !== requeueDialog.task.status ||
        liveRequeueTask.worker?.worker_id !== requeueDialog.task.worker?.worker_id),
  );

  const requeueLiveStillAllowed = Boolean(liveRequeueTask && canRequeueTask(liveRequeueTask));

  const confirmRequeueDialog = async () => {
    if (!requeueDialog || requeueTaskChanged) return;
    const { task, note } = requeueDialog;
    const trimmed = note.trim();
    const res = await bridge.run(
      t("正在准备更换 Agent"),
      "requeue_agent_task",
      {
        taskId: task.task_id,
        reason: t("由用户切换给其他 Agent 继续处理"),
        progressSummary: trimmed || null,
        expectedChangeSeq: task.last_change_seq ?? null,
      },
      t("已开放接手，可复制任务指令给新 Agent"),
    );
    if (res.ok) {
      setRequeueDialog(null);
      await loadTasks();
    } else {
      await loadTasks();
    }
  };

  const handleReply = (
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
  ) => {
    const isReviewAction =
      action === "approve_plan" ||
      action === "reject_plan" ||
      action === "accept" ||
      action === "request_revision";
    const expectedReviewSeq = isReviewAction
      ? (allTasks.find((item) => item.task_id === taskId)?.active_review_seq ?? null)
      : null;
    if (isReviewAction && (expectedReviewSeq === null || expectedReviewSeq <= 0)) {
      toast.warning(t("方案或结果版本未就绪，正在刷新最新状态…"));
      void loadTasks();
      return;
    }
    void bridge
      .run(
        t("正在提交任务操作"),
        "reply_agent_task",
        {
          taskId,
          req: {
            action,
            message: message?.trim() || null,
            failed_criteria: [],
            selected_option_index:
              typeof selectedOptionIndex === "number" ? selectedOptionIndex : null,
            expected_review_seq: expectedReviewSeq,
          },
        },
        action === "evaluate_advice" ? t("已转交执行 Agent 核实") : t("已更新任务状态"),
      )
      .then((res) => {
        if (res.ok && action !== "evaluate_advice") setReplyText("");
        void loadTasks();
      });
  };

  const handleCancel = (task: TaskDetailView) => {
    confirm({
      title: t("取消此任务？"),
      description: t("取消后本机 Agent 将停止处理此任务；已产生的记录和副本文件会保留，可后续清理。"),
      action: t("取消任务"),
      variant: "danger",
      execute: async () => {
        const res = await bridge.run(
          t("正在取消任务"),
          "cancel_agent_task",
          { taskId: task.task_id, reason: "cancelled by user" },
          t("任务已取消"),
        );
        await loadTasks();
        return res.ok;
      },
    });
  };

  const handleToggleArchive = (task: TaskDetailView, archived: boolean) => {
    void bridge
      .run(
        archived ? t("正在归档任务") : t("正在还原任务"),
        "set_agent_task_archived",
        { taskId: task.task_id, archived },
        archived ? undefined : t("已还原到任务列表"),
      )
      .then((res) => {
        if (!res.ok) return;
        if (archived) {
          toast(t("已归档「{0}」", task.spec.title), {
            description: t("可随时在「设置 → 已归档的协作」中查看或恢复。"),
            action: {
              label: t("撤销"),
              onClick: () => {
                void bridge
                  .run(
                    t("正在撤销归档"),
                    "set_agent_task_archived",
                    { taskId: task.task_id, archived: false },
                    t("已撤销归档"),
                  )
                  .then(() => void loadTasks());
              },
            },
          });
        }
        void loadTasks();
      });
  };

  const fetchTrashDetail = async (task: TaskDetailView) => {
    const seq = ++trashFetchSeqRef.current;
    setTrashLoading(true);
    setTrashFetchFailed(false);
    setTrashError(null);
    try {
      const fresh = await invoke<TaskDetailView | null>("get_agent_task", { taskId: task.task_id });
      if (!mountedRef.current || seq !== trashFetchSeqRef.current) return;
      if (!fresh || fresh.task_id !== task.task_id || isOlder(fresh, task)) {
        setTrashFetchFailed(true);
        return;
      }
      setTrashTarget(fresh);
      // Hydration can narrow cleanup, never opt the user back in.
      setTrashIncludeWorktree((prev) =>
        prev && fresh.worktree_branch === task.worktree_branch && !fresh.worktree_cleaned,
      );
      applyDetail(fresh);
    } catch {
      if (mountedRef.current && seq === trashFetchSeqRef.current) setTrashFetchFailed(true);
    } finally {
      if (mountedRef.current && seq === trashFetchSeqRef.current) setTrashLoading(false);
    }
  };

  const openTrashDialog = (task: TaskDetailView) => {
    setTrashTarget(task);
    setTrashIncludeWorktree(Boolean(task.worktree_branch && !task.worktree_cleaned));
    void fetchTrashDetail(task);
  };

  const closeTrashDialog = () => {
    trashFetchSeqRef.current += 1;
    setTrashTarget(null);
    setTrashError(null);
    setTrashLoading(false);
  };

  const currentTrashRow = trashTarget && allTasks.find((item) => item.task_id === trashTarget.task_id);
  const trashNeedsRetry = trashFetchFailed || Boolean(
    trashTarget && !trashLoading && (!currentTrashRow || isOlder(trashTarget, currentTrashRow)),
  );

  const confirmMoveToTrash = async () => {
    if (!trashTarget || trashLoading || trashNeedsRetry) return;
    const seq = trashFetchSeqRef.current;
    setTrashError(null);
    const task = trashTarget;
    const hasManagedWt = Boolean(task.worktree_branch && !task.worktree_cleaned);
    const includeWt = hasManagedWt && trashIncludeWorktree;
    const forceUnmerged = includeWt && task.worktree_has_unmerged;
    const res = await bridge.run<TaskDeleteOutcome>(
      trash.movingStatus,
      "delete_agent_task_to_trash",
      {
        taskId: task.task_id,
        includeWorktree: includeWt,
        forceUnmergedWorktree: forceUnmerged,
      },
      undefined,
    );
    if (!mountedRef.current || seq !== trashFetchSeqRef.current) return;
    if (res.ok) {
      closeTrashDialog();
      const savedNote = res.data.patch_saved
        ? trash.movedWithPatch(formatBytes(res.data.freed_bytes))
        : trash.movedWithBytes(formatBytes(res.data.freed_bytes));
      toast.success(savedNote);
      await loadTasks();
    } else {
      setTrashError(diagnostic(res.error ?? t("移至回收站失败，请稍后重试")));
    }
  };

  const handleOpenHandoffFolder = (taskId: string) => {
    void invoke("open_task_handoff_folder", { taskId }).catch((err) => {
      toast.error(diagnostic(err instanceof Error ? err.message : String(err)));
    });
  };

  const handleMergeWorktree = (task: TaskDetailView) => {
    confirm({
      title: t("将改动合并到主目录？"),
      description: t("会把本次独立副本中的代码改动合并回原项目当前分支。请先确认原项目没有未提交的本地修改。"),
      action: t("合并改动"),
      execute: async () => {
        const res = await bridge.run(
          t("正在合并副本改动"),
          "merge_task_worktree",
          { taskId: task.task_id },
          t("改动已合并到主目录"),
        );
        await loadTasks();
        if (!res.ok) {
          const rawErr = res.error ?? "";
          const lower = rawErr.toLowerCase();
          const kind: "dirty_main" | "sensitive_worktree" | "conflict" =
            lower.includes("sensitive paths in worktree")
              ? "sensitive_worktree"
              : lower.includes("primary repository has uncommitted") ||
                  lower.includes("primary repo")
                ? "dirty_main"
                : "conflict";
          setMergeConflictDialog({
            task,
            error: diagnostic(rawErr),
            kind,
          });
        }
        return res.ok;
      },
    });
  };

  const copyMergeConflictPrompt = async () => {
    if (!mergeConflictDialog) return;
    try {
      const prompt = buildMergeConflictPrompt(
        language,
        mergeConflictDialog.task,
        currentSpaceLabel,
        mergeConflictDialog.error,
      );
      await navigator.clipboard.writeText(prompt);
      toast.success(t("冲突处理指令已复制，可粘贴给本机 Agent 协助解决"));
      setMergeConflictDialog(null);
    } catch {
      toast.error(t("复制失败，请手动选中复制。"));
    }
  };

  const handleDiscardWorktree = (task: TaskDetailView) => {
    const safeToClean = Boolean(task.worktree_merged && !task.worktree_has_unmerged);
    const hasPostMergeChanges = Boolean(task.worktree_merged && task.worktree_has_unmerged);
    confirm({
      title: safeToClean ? t("清理临时副本？") : t("放弃未合并的代码改动？"),
      description: safeToClean
        ? t("改动已合并回原项目，此操作只删除临时副本目录，不影响现有代码。")
        : hasPostMergeChanges
          ? t("该副本此前虽已合并，但之后又产生了新的未合并改动。继续将永久删除这些新增改动，原项目文件不受影响。此操作无法撤销。")
          : t("将删除此任务的独立副本及未合并改动，原项目文件不受影响。此操作无法撤销。"),
      action: safeToClean ? t("清理副本") : t("放弃改动"),
      variant: safeToClean ? "default" : "danger",
      execute: async () => {
        const res = await bridge.run(
          t("正在清理隔离副本"),
          "discard_task_worktree",
          {
            taskId: task.task_id,
            forceUnmerged: !safeToClean,
            expectedChangeSeq: task.last_change_seq,
          },
          t("隔离副本已清理"),
        );
        if (!res.ok) await refreshDetail(task.task_id);
        await loadTasks();
        return res.ok;
      },
    });
  };

  const showLegacyBriefNotice = enabled && hasPreviouslyConnectedMuse && !briefNoticeDismissed;
  const busy = Boolean(bridge.busy);
  const cliRunner = snap.cli_runner;
  const availableCliTools = (cliRunner?.detected_tools ?? []).filter((item) => item.available);
  const defaultCliTool = cliRunner?.auto_run_tool ?? availableCliTools[0]?.tool ?? null;
  const selectedCliRun = selectedTask
    ? (cliRunner?.runs ?? []).find((r) => r.task_id === selectedTask.task_id) ?? null
    : null;
  const mcpClients = tasksSnap?.mcp_clients ?? [];
  const mcpClientsCount = mcpClients.length;
  const mcpHealthy = Boolean(
    enabled && tasksSnap?.mcp_running && !tasksSnap?.mcp_last_auth_error_at,
  );
  const noConnectedAgent = Boolean(
    mcpHealthy && mcpClientsCount === 0 && !tasksSnap?.mcp_last_seen_at,
  );
  const mcpNeedsAttention = Boolean(enabled && !mcpHealthy);
  const serverNowMs = snap.server_now_ms || Date.now();
  const hasRecentMcpClient = mcpClients.some((c) => {
    const ts = Date.parse(c.last_seen_at);
    return Number.isFinite(ts) && serverNowMs - ts <= 15 * 60 * 1000;
  });
  const awaitingReviewTasksInSpace = useMemo(
    () =>
      canvasTasks.filter(
        (item) => item.status === "awaiting_review" && !isReverseHandoff(item),
      ),
    [canvasTasks],
  );
  const visibleSelectedEntries = useMemo(() => {
    if (!batchAcceptDialog || batchAcceptDialog.resultSummary) return [];
    const currentById = new Map(
      awaitingReviewTasksInSpace.map((item) => [item.task_id, item]),
    );
    const out: Array<{
      task_id: string;
      expected_space_id: string;
      expected_change_seq: number;
    }> = [];
    for (const [taskId, snap] of Object.entries(batchAcceptDialog.selected)) {
      const cur = currentById.get(taskId);
      if (
        cur &&
        cur.space_id === snap.spaceId &&
        cur.last_change_seq === snap.lastChangeSeq
      ) {
        out.push({
          task_id: taskId,
          expected_space_id: snap.spaceId,
          expected_change_seq: snap.lastChangeSeq,
        });
      }
    }
    return out;
  }, [batchAcceptDialog, awaitingReviewTasksInSpace]);
  const visibleSelectedIdSet = useMemo(
    () => new Set(visibleSelectedEntries.map((item) => item.task_id)),
    [visibleSelectedEntries],
  );
  const isBatchAcceptSubmitting = Boolean(batchAcceptDialog?.submitting);
  const openBatchAcceptDialog = () => {
    const selected: Record<string, { spaceId: string; lastChangeSeq: number }> = {};
    for (const item of awaitingReviewTasksInSpace) {
      const warnings = item.latest_result?.git_evidence?.drift_warnings;
      if (
        item.latest_result &&
        Array.isArray(warnings) &&
        warnings.length === 0 &&
        typeof item.last_change_seq === "number"
      ) {
        selected[item.task_id] = {
          spaceId: item.space_id,
          lastChangeSeq: item.last_change_seq,
        };
      }
    }
    setBatchAcceptDialog({
      spaceId: selectedSpaceId,
      selected,
      changedNotice: false,
      submitting: false,
      resultSummary: null,
    });
  };
  useEffect(() => {
    setBatchAcceptDialog((prev) => {
      if (!prev || prev.submitting || prev.resultSummary) return prev;
      if (prev.spaceId !== selectedSpaceId) return null;
      const currentById = new Map(awaitingReviewTasksInSpace.map((item) => [item.task_id, item]));
      const entries = Object.entries(prev.selected);
      let pruned = false;
      const nextSelected: Record<string, { spaceId: string; lastChangeSeq: number }> = {};
      for (const [taskId, snap] of entries) {
        const cur = currentById.get(taskId);
        if (cur && cur.space_id === snap.spaceId && cur.last_change_seq === snap.lastChangeSeq) {
          nextSelected[taskId] = snap;
        } else {
          pruned = true;
        }
      }
      return pruned ? { ...prev, selected: nextSelected, changedNotice: true } : prev;
    });
  }, [awaitingReviewTasksInSpace, selectedSpaceId, isBatchAcceptSubmitting]);
  const formatSkipReason = (reason: string) => {
    switch (reason) {
      case "space_changed":
        return t("已移出原空间");
      case "task_changed":
        return t("内容已更新");
      case "not_awaiting_review":
        return t("状态已变化");
      case "task_archived":
        return t("已归档");
      case "task_not_found":
        return t("已不存在");
      case "task_being_deleted":
        return t("正在删除");
      case "wrong_direction":
        return t("方向不支持");
      default:
        return reason;
    }
  };
  const confirmBatchAccept = async () => {
    if (!batchAcceptDialog || batchAcceptDialog.submitting) return;
    const items = visibleSelectedEntries;
    if (items.length === 0) return;
    const titleById = new Map(allTasks.map((item) => [item.task_id, item.spec.title]));
    setBatchAcceptDialog((prev) => (prev ? { ...prev, submitting: true } : null));
    const CHUNK_SIZE = 50;
    const acceptedIds: string[] = [];
    const allSkipped: BatchAcceptOutcome["skipped"] = [];
    let failedChunkIndex: number | null = null;
    let currentChunkIndex = 0;
    let errorMessage: string | undefined;
    const formatBatchError = (raw: string | undefined) => {
      const trimmed = (raw ?? "").trim();
      return trimmed ? diagnostic(trimmed) : t("请求失败");
    };
    try {
      for (let i = 0; i < items.length; i += CHUNK_SIZE) {
        currentChunkIndex = i;
        const chunk = items.slice(i, i + CHUNK_SIZE);
        const res = await bridge.run<BatchAcceptOutcome>(
          t("正在批量验收任务"),
          "batch_accept_agent_tasks",
          { items: chunk, note: null },
          undefined,
        );
        if (!res.ok) {
          failedChunkIndex = i;
          errorMessage = formatBatchError(res.error);
          break;
        }
        acceptedIds.push(...res.data.accepted_ids);
        allSkipped.push(...res.data.skipped);
      }
    } catch (err) {
      failedChunkIndex = currentChunkIndex;
      errorMessage = formatBatchError(err instanceof Error ? err.message : String(err));
    }
    await loadTasks();
    if (!mountedRef.current) return;
    const accepted = acceptedIds.length;
    const skippedEntries = allSkipped.map((s) => ({
      taskId: s.task_id,
      title: titleById.get(s.task_id) ?? s.task_id,
      reason: formatSkipReason(s.reason),
    }));
    if (failedChunkIndex !== null) {
      const uncertain = items
        .slice(failedChunkIndex, failedChunkIndex + CHUNK_SIZE)
        .map((it) => ({
          taskId: it.task_id,
          title: titleById.get(it.task_id) ?? it.task_id,
        }));
      const unsent = items.slice(failedChunkIndex + CHUNK_SIZE).map((it) => ({
        taskId: it.task_id,
        title: titleById.get(it.task_id) ?? it.task_id,
      }));
      toast.warning(
        t(
          "批量验收中断：已验收 {0} 条，跳过 {1} 条，未确认 {2} 条，未发送 {3} 条",
          accepted,
          skippedEntries.length,
          uncertain.length,
          unsent.length,
        ),
      );
      setBatchAcceptDialog((prev) =>
        prev
          ? {
              ...prev,
              submitting: false,
              resultSummary: {
                acceptedCount: accepted,
                skipped: skippedEntries,
                uncertain,
                unsent,
                errorMessage,
              },
            }
          : null,
      );
      return;
    }
    if (skippedEntries.length > 0) {
      if (accepted === 0) {
        toast.warning(
          t("未能验收所选任务（跳过 {0} 条，请在弹窗查看完整明细）", skippedEntries.length),
        );
      } else {
        toast.warning(
          t("已验收 {0} 条任务，跳过 {1} 条，请在弹窗查看完整明细", accepted, skippedEntries.length),
        );
      }
      setBatchAcceptDialog((prev) =>
        prev
          ? {
              ...prev,
              submitting: false,
              resultSummary: {
                acceptedCount: accepted,
                skipped: skippedEntries,
                uncertain: [],
                unsent: [],
              },
            }
          : null,
      );
      return;
    }
    toast.success(t("已验收 {0} 条任务", accepted));
    setBatchAcceptDialog(null);
  };
  const pendingApprovalTasksInSpace = useMemo(
    () => canvasTasks.filter((item) => item.status === "awaiting_approval"),
    [canvasTasks],
  );
  const handleBatchApprovePending = () => {
    const targets = pendingApprovalTasksInSpace;
    if (targets.length === 0) return;
    let submitting = false;
    confirm({
      title: t("确认放行当前空间的全部 {0} 条待确认任务？", targets.length),
      description: t("确认后将依次放行这些任务（有前置依赖的会自动等待上游完成，反向交接将送达 Muse 收件箱）。"),
      action: t("全部确认（{0}）", targets.length),
      execute: async () => {
        if (submitting) return false;
        submitting = true;
        try {
          let okCount = 0;
          for (const [index, item] of targets.entries()) {
            const label = t("正在批量确认任务（{0}/{1}）", index + 1, targets.length);
            if (await decideTask(item, true, label)) okCount += 1;
          }
          if (mountedRef.current) void loadTasks();
          if (okCount > 0) toast.success(t("已确认 {0} 条任务", okCount));
          return okCount > 0;
        } finally {
          submitting = false;
        }
      },
    });
  };

  const savedModels = snap.desktop.agent_task_cli_models ?? {};
  const savedEfforts = snap.desktop.agent_task_cli_efforts ?? {};
  const handleOverrideWorker = async (
    task: TaskDetailView,
    newTool: TargetWorker | null,
  ) => {
    const label = newTool ? targetWorkerMeta(newTool).label : t("原定工具");
    const result = await bridge.run(
      t("正在改派执行工具"),
      "override_agent_task_worker",
      {
        taskId: task.task_id,
        newTool,
        expectedChangeSeq: task.last_change_seq ?? 0,
      },
      newTool ? t("已改派给 {0}", label) : t("已恢复原定执行工具"),
    );
    if (result.ok) setNextRun(null);
    void loadTasks();
  };

  const handleRunWithCli = async (
    task: TaskDetailView,
    tool?: LocalCliTool,
    model?: string,
    effort?: string,
  ) => {
    const resolvedTool =
      tool ??
      (isManagedCliTool(task.effective_target_worker) ? task.effective_target_worker : undefined) ??
      defaultCliTool ??
      "claude";
    const label = cliToolMeta(resolvedTool).label;
    const args: Record<string, unknown> = {
      taskId: task.task_id,
      model,
      expectedChangeSeq: task.last_change_seq ?? 0,
    };
    if (tool !== undefined) args.tool = tool;
    if (effort !== undefined) args.effort = effort;
    const result = await bridge
      .run(
        t("正在启动 {0} 接手任务", label),
        "run_agent_task_with_cli",
        args,
        t("已启动 {0} 执行任务", label),
      );
    if (result.ok) setNextRun(null);
    void loadTasks();
  };

  const handleStopCliRun = (task: TaskDetailView) => {
    void bridge
      .run(
        t("正在停止本机执行进程"),
        "stop_agent_task_cli_run",
        { taskId: task.task_id },
        t("已停止本机执行进程"),
      )
      .then(() => void loadTasks());
  };

  const topToolbarNode = (
    <TaskTopToolbar
      viewMode={viewMode}
      spaces={visibleSpaces}
      allTasks={visibleActiveTasks}
      activeSpaceIds={activeSpaceIdSet}
      selectedSpaceId={currentSpace?.space_id ?? selectedSpaceId}
      currentSpaceLabel={currentSpaceLabel}
      sidebarOpen={taskSidebarOpen}
      onToggleSidebar={() => setTaskSidebarOpen((prev) => !prev)}
      onSelectSpace={handleSelectSpace}
      onCreateSpace={openCreateSpace}
      onEditSpaceContext={openEditSpaceContext}
      onArchiveSpace={handleArchiveSpace}
      onDeleteSpace={(spaceId) => handleDeleteSpace(spaceId)}
      onSwitchViewMode={viewMode === "list" ? handleSwitchToCanvas : handleSwitchToList}
      onRefresh={() => void refreshTasks()}
      refreshing={loading}
      onBackToList={viewMode === "list" ? () => setMobileShowDetail(false) : undefined}
    />
  );

  const canvasSidebarNode = (
    <TaskSidebar
      spaces={visibleSpaces}
      allTasks={visibleActiveTasks}
      activeSpaceIds={activeSpaceIdSet}
      selectedSpaceId={selectedSpaceId}
      selectedTaskId={selectedTask?.task_id ?? null}
      selectSpaceOnExpand={false}
      onSelectSpace={handleSelectSpace}
      onSelectTask={handleSelectTaskFromTree}
      onCreateSpace={openCreateSpace}
      onEditSpaceContext={openEditSpaceContext}
      onArchiveSpace={handleArchiveSpace}
      onDeleteSpace={(spaceId) => handleDeleteSpace(spaceId)}
      className="w-full"
    />
  );

  const archivedSpaceIds = useMemo(
    () => new Set(spaces.filter((s) => s.archived).map((s) => s.space_id)),
    [spaces],
  );
  const detailBusy = Boolean(
    busy || (selectedTask && decidingTaskIds.includes(selectedTask.task_id)),
  );
  const canvasInspectorNode = (
    <TaskDetail
      task={selectedTask}
      allTasks={allTasks}
      archivedSpaceIds={archivedSpaceIds}
      mode="canvas"
      spaceLabel={currentSpaceLabel}
      platform={snap.platform}
      busy={detailBusy}
      replyText={replyText}
      onReplyTextChange={setReplyText}
      messageText={messageText}
      onMessageTextChange={setMessageText}
      onApproval={handleApproval}
      onReply={handleReply}
      onPostMessage={handlePostMessage}
      onUnblock={handleUnblock}
      onRequeue={handleRequeue}
      onCancel={handleCancel}
      onToggleArchive={handleToggleArchive}
      onOpenTrash={openTrashDialog}
      onOpenHandoffFolder={handleOpenHandoffFolder}
      onMergeWorktree={handleMergeWorktree}
      onDiscardWorktree={handleDiscardWorktree}
      onSelectDependencyTask={handleSelectTaskFromTree}
      detectedCliTools={cliRunner?.detected_tools ?? []}
      availableCliTools={availableCliTools}
      connectedMcpWorkers={connectedExternalMcpWorkers}
      defaultCliTool={defaultCliTool}
      cliRun={selectedCliRun}
      approvalExpiresInSec={selectedTask ? approvalBaseExpiryMap.get(selectedTask.task_id) ?? null : null}
      approvalReceivedTick={snap?.received_tick}
      onOverrideWorker={handleOverrideWorker}
      onChangeNextRun={setNextRun}
      nextRun={nextRun}
      savedModels={savedModels}
      savedEfforts={savedEfforts}
      onRunWithCli={handleRunWithCli}
      onStopCliRun={handleStopCliRun}
      mcpClientsCount={mcpClientsCount}
      hasRecentMcpClient={hasRecentMcpClient}
      onOpenMcpModal={openMcp}
      onClose={() => setSelectedTaskId(null)}
    />
  );

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      {/* 异常/未接入/未授权/旧版本/多条待确认提醒条（仅必要时占据极薄顶条，正常态 0 额外高度） */}
      {!enabled ||
      mcpNeedsAttention ||
      noConnectedAgent ||
      eligibleMuseCount === 0 ||
      showLegacyBriefNotice ||
      pendingApprovalTasksInSpace.length >= 2 ||
      awaitingReviewTasksInSpace.length >= 2 ? (
        <div className="flex shrink-0 flex-col gap-2 border-b border-border bg-surface-rail px-4 py-2.5">
          {awaitingReviewTasksInSpace.length >= 2 ? (
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border bg-muted/50 px-3 py-2 text-xs">
              <span className="text-foreground tabular-nums">
                {t("当前空间有 {0} 条已完成交付待验收。", awaitingReviewTasksInSpace.length)}
              </span>
              <Button
                size="sm"
                variant="outline"
                disabled={busy}
                className="h-7 px-2.5 text-xs"
                onClick={openBatchAcceptDialog}
              >
                <CheckCircle2 data-icon="inline-start" className="size-3.5" />
                {t("批量验收（{0}）", awaitingReviewTasksInSpace.length)}
              </Button>
            </div>
          ) : null}
          {pendingApprovalTasksInSpace.length >= 2 ? (() => {
            const expiryValues = pendingApprovalTasksInSpace
              .map((item) => approvalBaseExpiryMap.get(item.task_id))
              .filter((v): v is number => typeof v === "number");
            const earliestBaseSec = expiryValues.length > 0 ? Math.min(...expiryValues) : null;
            return (
              <SpacePendingApprovalBanner
                count={pendingApprovalTasksInSpace.length}
                earliestBaseSec={earliestBaseSec}
                receivedTick={snap?.received_tick}
                disabled={busy || decidingTaskIds.length > 0}
                onApproveAll={handleBatchApprovePending}
              />
            );
          })() : null}
          {!enabled ? (
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-status-warning/45 bg-banner-sandbox-bg/30 px-3 py-2 text-xs">
              <span className="text-status-warning">
                {t("本机 Agent 协作服务已关闭，开启后才能承接 Muse 派发的任务。")}
              </span>
              <Button size="sm" variant="outline" className="h-7 px-2.5 text-xs" onClick={openMcp}>
                <Settings2 data-icon="inline-start" />
                {t("连接 Agent")}
              </Button>
            </div>
          ) : mcpNeedsAttention ? (
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-status-warning/45 bg-banner-sandbox-bg/30 px-3 py-2 text-xs">
              <span className="text-status-warning">
                {tasksSnap?.mcp_last_auth_error_at
                  ? t("本机 MCP 密钥不匹配，请重新复制配置给本机 Agent。")
                  : t("本机 MCP 服务未就绪，请检查接入状态。")}
              </span>
              <Button size="sm" variant="outline" className="h-7 px-2.5 text-xs" onClick={openMcp}>
                <Settings2 data-icon="inline-start" />
                {t("连接 Agent")}
              </Button>
            </div>
          ) : noConnectedAgent ? (
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border bg-muted/60 px-3 py-2 text-xs">
              <span className="text-muted-foreground">
                {t("尚未检测到本机 Agent 接入，完成一次配置后即可接取任务。")}
              </span>
              <Button size="sm" variant="outline" className="h-7 px-2.5 text-xs" onClick={openMcp}>
                {t("连接 Agent")}
                <ArrowRight data-icon="inline-end" />
              </Button>
            </div>
          ) : eligibleMuseCount === 0 ? (
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-status-warning/45 bg-banner-sandbox-bg/30 px-3 py-2 text-xs">
              <div className="flex items-center gap-2 text-status-warning">
                <KeyRound className="size-4 shrink-0" />
                <span>{t("暂无具备协作权限的 Muse 令牌，请在「权限」与「连接」页完成授权并开启协作。")}</span>
              </div>
              {onManageTokens ? (
                <Button size="sm" variant="outline" className="h-7 px-2.5 text-xs" onClick={onManageTokens}>
                  {t("前往连接页")}
                  <ArrowRight data-icon="inline-end" />
                </Button>
              ) : null}
            </div>
          ) : null}

          {showLegacyBriefNotice ? (
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border bg-muted px-3 py-2 text-xs">
              <div className="flex min-w-0 flex-1 items-center gap-2 text-foreground">
                <Info className="size-4 shrink-0 text-muted-foreground" />
                <span className="leading-snug">
                  {t("若已有 Muse 是在旧版本接入的，请前往「连接」页重新复制接入说明发给 Muse，之后它才能向本机派发协作任务。")}
                </span>
              </div>
              <div className="flex shrink-0 items-center gap-1.5">
                {onManageTokens ? (
                  <Button
                    size="sm"
                    variant="secondary"
                    className="h-7 rounded-md border border-input bg-input px-2.5 text-xs font-medium text-foreground hover:bg-input/85"
                    onClick={onManageTokens}
                  >
                    {t("前往复制说明")}
                    <ArrowRight data-icon="inline-end" />
                  </Button>
                ) : null}
                <Button
                  size="sm"
                  className="h-7 rounded-md px-2.5 text-xs font-medium"
                  onClick={() => {
                    markCollabBriefSynced(profileKey);
                    setBriefNoticeDismissed(true);
                  }}
                >
                  {t("知道了")}
                </Button>
              </div>
            </div>
          ) : null}
        </div>
      ) : null}

      {/* 主工作区：边到边无冗余外框（>= sm 左右无缝分栏；< sm 列表/详情单栏切换） */}
      {viewMode === "canvas" ? (
        <TaskCanvas
          selectedSpaceId={selectedSpaceId}
          tasks={canvasTasks}
          selectedTaskId={selectedTaskId}
          onSelectTask={setSelectedTaskId}
          focusTaskRequest={canvasFocusRequest}
          topBar={topToolbarNode}
          sidebar={canvasSidebarNode}
          sidebarOpen={taskSidebarOpen}
          sidebarWidth={sidebarWidth}
          onSidebarWidthChange={updateSidebarWidth}
          onCloseSidebar={() => setTaskSidebarOpen(false)}
          inspector={canvasInspectorNode}
        />
      ) : (
        <div className="flex min-h-0 flex-1 overflow-hidden">
          {taskSidebarOpen ? (
            <aside
              style={{ "--sidebar-w": `${sidebarWidth}px` } as CSSProperties}
              className={
                mobileShowDetail && selectedTask
                  ? "relative hidden h-full min-h-0 shrink-0 sm:flex sm:w-[var(--sidebar-w)]"
                  : "relative flex h-full min-h-0 w-full shrink-0 sm:w-[var(--sidebar-w)]"
              }
            >
              <TaskSidebar
                spaces={visibleSpaces}
                allTasks={visibleActiveTasks}
                activeSpaceIds={activeSpaceIdSet}
                selectedSpaceId={selectedSpaceId}
                selectedTaskId={selectedTask?.task_id ?? null}
                onSelectSpace={handleSelectSpace}
                onSelectTask={handleSelectTaskFromTree}
                onCreateSpace={openCreateSpace}
                onEditSpaceContext={openEditSpaceContext}
                onArchiveSpace={handleArchiveSpace}
                onDeleteSpace={(spaceId) => handleDeleteSpace(spaceId)}
                className="w-full"
              />
              <div
                role="separator"
                aria-orientation="vertical"
                aria-label={t("拖动调整任务空间栏宽度")}
                onPointerDown={handleListSidebarResizeDown}
                onPointerMove={handleListSidebarResizeMove}
                onPointerUp={handleListSidebarResizeUp}
                onPointerCancel={handleListSidebarResizeUp}
                className="group absolute inset-y-0 right-0 z-20 hidden w-2 cursor-col-resize select-none sm:block"
              >
                <span
                  className={
                    resizingSidebar
                      ? "pointer-events-none absolute inset-y-0 right-0 w-px bg-resize-border transition-colors"
                      : "pointer-events-none absolute inset-y-0 right-0 w-px bg-transparent transition-colors group-hover:bg-resize-border"
                  }
                />
              </div>
            </aside>
          ) : null}
          <TaskDetail
            task={selectedTask}
            allTasks={allTasks}
            archivedSpaceIds={archivedSpaceIds}
            mode="list"
            topBar={topToolbarNode}
            spaceLabel={currentSpaceLabel}
            spaceDescription={currentSpace?.description}
            platform={snap.platform}
            busy={detailBusy}
            refreshing={loading}
            replyText={replyText}
            onReplyTextChange={setReplyText}
            messageText={messageText}
            onMessageTextChange={setMessageText}
            onApproval={handleApproval}
            onReply={handleReply}
            onPostMessage={handlePostMessage}
            onUnblock={handleUnblock}
            onRequeue={handleRequeue}
            onCancel={handleCancel}
            onToggleArchive={handleToggleArchive}
            onOpenTrash={openTrashDialog}
            onOpenHandoffFolder={handleOpenHandoffFolder}
            onMergeWorktree={handleMergeWorktree}
            onDiscardWorktree={handleDiscardWorktree}
            onSelectDependencyTask={handleSelectTaskFromTree}
            detectedCliTools={cliRunner?.detected_tools ?? []}
            availableCliTools={availableCliTools}
            connectedMcpWorkers={connectedExternalMcpWorkers}
            defaultCliTool={defaultCliTool}
            cliRun={selectedCliRun}
            approvalExpiresInSec={selectedTask ? approvalBaseExpiryMap.get(selectedTask.task_id) ?? null : null}
            approvalReceivedTick={snap?.received_tick}
            onOverrideWorker={handleOverrideWorker}
            onChangeNextRun={setNextRun}
            nextRun={nextRun}
            savedModels={savedModels}
            savedEfforts={savedEfforts}
            onRunWithCli={handleRunWithCli}
            onStopCliRun={handleStopCliRun}
            mcpClientsCount={mcpClientsCount}
            hasRecentMcpClient={hasRecentMcpClient}
            onEditSpaceContext={currentSpace ? () => openEditSpaceContext(currentSpace) : undefined}
            onSwitchToCanvas={handleSwitchToCanvas}
            onRefresh={() => void refreshTasks()}
            onOpenMcpModal={openMcp}
            onBackToList={() => setMobileShowDetail(false)}
            className={
              taskSidebarOpen
                ? mobileShowDetail && selectedTask
                  ? "min-h-0 flex-1"
                  : "hidden min-h-0 flex-1 sm:flex"
                : "min-h-0 flex-1"
            }
          />
        </div>
      )}

      {/* 新建 / 编辑空间与上下文说明弹窗 */}
      <Dialog open={spaceDialog !== null} onOpenChange={(open) => { if (!open) setSpaceDialog(null); }}>
        <DialogContent className="max-h-[86vh] max-w-lg overflow-y-auto rounded-xl">
          <DialogHeader>
            <DialogTitle>
              {spaceDialog?.mode === "edit" ? t("编辑空间") : t("新建任务空间")}
            </DialogTitle>
            <DialogDescription>
              {spaceDialog?.mode === "edit"
                ? t("调整空间名称，或填写该空间所有任务共享的公共约定。")
                : t("用独立空间整理某一条开发线或主题的全部交接任务与执行记录。")}
            </DialogDescription>
          </DialogHeader>
          {spaceDialog ? (
            <div className="flex flex-col gap-3">
              {!spaceDialog.isDefault ? (
                <Field className="gap-1.5">
                  <FieldLabel htmlFor="space-dialog-name">{t("空间名称")}</FieldLabel>
                  <Input
                    id="space-dialog-name"
                    value={spaceDialog.name}
                    maxLength={64}
                    placeholder={t("例如：子机线验证、v0.7 发版")}
                    onChange={(e) =>
                      setSpaceDialog((prev) => (prev ? { ...prev, name: e.target.value } : null))
                    }
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && !busy && spaceDialog.name.trim() && spaceDialogValidation.valid) {
                        e.preventDefault();
                        void handleSaveSpaceDialog();
                      }
                    }}
                  />
                </Field>
              ) : null}
              <Field className="gap-1.5">
                <FieldLabel htmlFor="space-dialog-desc">{t("空间公共约定（选填）")}</FieldLabel>
                <textarea
                  id="space-dialog-desc"
                  rows={4}
                  maxLength={2000}
                  value={spaceDialog.description}
                  placeholder={t("例如：必须运行的检查命令、禁止改动的目录、统一代码规范（留空则不附带）")}
                  onChange={(e) =>
                    setSpaceDialog((prev) =>
                      prev ? { ...prev, description: e.target.value } : null,
                    )
                  }
                  className="w-full resize-y rounded-md border border-input bg-transparent px-3 py-2 text-xs text-foreground placeholder:text-muted-foreground focus-visible:outline focus-visible:outline-ring"
                />
                <FieldDescription>
                  {t("最多 2,000 字；本机 Agent 接取此空间内的任务时会自动带上，平时不填也可以。")}
                </FieldDescription>
              </Field>
              {spaceDialog.mode === "edit" ? (() => {
                const draftPolicy = spaceDialog.policy;
                const hasOverrides = normalizeSpacePolicy(draftPolicy) !== null;
                const selectedWorker = draftPolicy.default_worker ?? null;
                const workerNotAutoAllowed = Boolean(
                  selectedWorker &&
                    (!isManagedCliTool(selectedWorker) ||
                      !cliRunner?.auto_run_enabled ||
                      !(cliRunner?.allowed_auto_tools ?? []).includes(selectedWorker)),
                );
                return (
                  <div className="flex flex-col gap-3 rounded-lg border border-border bg-muted/25 p-3">
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-xs font-medium text-foreground">
                        {t("空间协作策略")}
                      </span>
                      {hasOverrides ? (
                        <Button
                          type="button"
                          size="sm"
                          variant="ghost"
                          className="h-6 gap-1 px-2 text-[11px] text-muted-foreground hover:text-foreground"
                          onClick={() =>
                            setSpaceDialog((prev) => (prev ? { ...prev, policy: {} } : null))
                          }
                        >
                          <RotateCcw className="size-3" />
                          {t("恢复继承全局")}
                        </Button>
                      ) : null}
                    </div>

                    <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
                      <Field className="gap-1">
                        <FieldLabel htmlFor="space-policy-worker" className="text-[11px]">
                          {t("默认执行工具")}
                        </FieldLabel>
                        <Select
                          value={
                            draftPolicy.disable_auto_cli === true
                              ? CLAIM_ONLY_VALUE
                              : (draftPolicy.default_worker ?? INHERIT_VALUE)
                          }
                          onValueChange={(val) =>
                            setSpaceDialog((prev) =>
                              prev
                                ? {
                                    ...prev,
                                    policy:
                                      val === CLAIM_ONLY_VALUE
                                        ? {
                                            ...prev.policy,
                                            disable_auto_cli: true,
                                            default_worker: null,
                                          }
                                        : {
                                            ...prev.policy,
                                            disable_auto_cli: null,
                                            default_worker:
                                              val === INHERIT_VALUE ? null : (val as TargetWorker),
                                          },
                                  }
                                : null,
                            )
                          }
                        >
                          <SelectTrigger id="space-policy-worker" className="h-8 w-full text-xs">
                            <SelectValue />
                          </SelectTrigger>
                          <SelectContent>
                            <SelectItem value={INHERIT_VALUE}>
                              {t("不指定（沿用全局默认）")}
                            </SelectItem>
                            <SelectItem value={CLAIM_ONLY_VALUE}>
                              {t("仅等待外部认领（不自动启动 CLI）")}
                            </SelectItem>
                            {ALL_SPACE_POLICY_WORKERS.map((worker) => (
                              <SelectItem key={worker} value={worker}>
                                {targetWorkerMeta(worker).label}
                              </SelectItem>
                            ))}
                          </SelectContent>
                        </Select>
                      </Field>

                      <Field className="gap-1">
                        <FieldLabel htmlFor="space-policy-inbox" className="text-[11px]">
                          {t("收件确认方式")}
                        </FieldLabel>
                        <Select
                          value={draftPolicy.inbox_mode ?? INHERIT_VALUE}
                          onValueChange={(val) =>
                            setSpaceDialog((prev) =>
                              prev
                                ? {
                                    ...prev,
                                    policy: {
                                      ...prev.policy,
                                      inbox_mode:
                                        val === INHERIT_VALUE ? null : (val as AgentTaskInboxMode),
                                    },
                                  }
                                : null,
                            )
                          }
                        >
                          <SelectTrigger id="space-policy-inbox" className="h-8 w-full text-xs">
                            <SelectValue />
                          </SelectTrigger>
                          <SelectContent>
                            <SelectItem value={INHERIT_VALUE}>{t("继承全局设置")}</SelectItem>
                            <SelectItem value="strict_approval">
                              {t("每条任务先人工确认")}
                            </SelectItem>
                            <SelectItem value="notify_direct">
                              {t("通知后直接入队")}
                            </SelectItem>
                          </SelectContent>
                        </Select>
                      </Field>

                      <Field className="gap-1">
                        <FieldLabel htmlFor="space-policy-workspace" className="text-[11px]">
                          {t("默认工作区")}
                        </FieldLabel>
                        <Select
                          value={draftPolicy.workspace_mode ?? INHERIT_VALUE}
                          onValueChange={(val) =>
                            setSpaceDialog((prev) =>
                              prev
                                ? {
                                    ...prev,
                                    policy: {
                                      ...prev.policy,
                                      workspace_mode:
                                        val === INHERIT_VALUE ? null : (val as WorkspaceMode),
                                    },
                                  }
                                : null,
                            )
                          }
                        >
                          <SelectTrigger id="space-policy-workspace" className="h-8 w-full text-xs">
                            <SelectValue />
                          </SelectTrigger>
                          <SelectContent>
                            <SelectItem value={INHERIT_VALUE}>{t("继承全局设置")}</SelectItem>
                            <SelectItem value="managed_worktree">
                              {t("独立副本（Worktree）")}
                            </SelectItem>
                            <SelectItem value="inplace">{t("原目录修改")}</SelectItem>
                          </SelectContent>
                        </Select>
                      </Field>

                      <Field className="gap-1">
                        <FieldLabel htmlFor="space-policy-acceptance" className="text-[11px]">
                          {t("验收方式")}
                        </FieldLabel>
                        <Select
                          value={draftPolicy.acceptance_mode ?? INHERIT_VALUE}
                          onValueChange={(val) =>
                            setSpaceDialog((prev) =>
                              prev
                                ? {
                                    ...prev,
                                    policy: {
                                      ...prev.policy,
                                      acceptance_mode:
                                        val === INHERIT_VALUE ? null : (val as AcceptanceMode),
                                    },
                                  }
                                : null,
                            )
                          }
                        >
                          <SelectTrigger id="space-policy-acceptance" className="h-8 w-full text-xs">
                            <SelectValue />
                          </SelectTrigger>
                          <SelectContent>
                            <SelectItem value={INHERIT_VALUE}>
                              {t("默认（Muse 或人工均可验收）")}
                            </SelectItem>
                            <SelectItem value="user">{t("仅桌面人工验收")}</SelectItem>
                            <SelectItem value="auto_when_clean">
                              {t("干净时自动验收")}
                            </SelectItem>
                          </SelectContent>
                        </Select>
                      </Field>
                    </div>

                    <div className="flex items-center justify-between gap-3 pt-0.5">
                      <div className="min-w-0">
                        <div className="text-xs font-medium text-foreground">
                          {t("强制先审方案")}
                        </div>
                        <div className="text-[11px] text-muted-foreground">
                          {t("开启后，此空间内任务须先经方案批准才能提交交付结果。")}
                        </div>
                      </div>
                      <Switch
                        checked={draftPolicy.force_plan_review === true}
                        onCheckedChange={(checked) =>
                          setSpaceDialog((prev) =>
                            prev
                              ? {
                                  ...prev,
                                  policy: {
                                    ...prev.policy,
                                    force_plan_review: checked ? true : null,
                                  },
                                }
                              : null,
                          )
                        }
                      />
                    </div>

                    {workerNotAutoAllowed ? (
                      <p className="text-[11px] leading-relaxed text-muted-foreground">
                        {t("所选工具当前未纳入全局自动启动白名单（或为仅认领客户端），将仅作定向待领，不会绕过全局开关自动启动。")}
                      </p>
                    ) : null}

                    <p className="text-[11px] leading-relaxed text-muted-foreground">
                      {t("空间策略适用于所有向此空间派单的 Muse；各 Muse 的文件授权与任务可见性仍保持彼此隔离。")}
                    </p>

                    {draftPolicy.acceptance_mode === "auto_when_clean" ? (
                      <p className="text-[11px] leading-relaxed text-status-warning">
                        {t("仅在仓库基线干净、Git 证据完整、零漂移/敏感/越界路径、无未通过自检项、零待验证项且无不可逆副作用时自动验收；任一不满足将回退人工复核。自动验收或桌面验收完成后，会保留待 Muse 确认收到记录。")}
                      </p>
                    ) : null}
                  </div>
                );
              })() : null}

              <details
                open={spaceDialog.governanceOpen}
                onToggle={(e) => {
                  const isOpen = e.currentTarget.open;
                  setSpaceDialog((prev) =>
                    prev && prev.governanceOpen !== isOpen
                      ? { ...prev, governanceOpen: isOpen }
                      : prev,
                  );
                }}
                className="group rounded-lg border border-border/80 bg-muted/20 px-3 py-2.5"
              >
                <summary className="flex cursor-pointer list-none items-center justify-between gap-2 text-xs font-medium text-foreground select-none">
                  <span>{t("默认边界与对齐条款（选填）")}</span>
                  <span className="text-[11px] font-normal text-muted-foreground tabular-nums">
                    {spaceDialogValidation.guardrails.length}/8
                  </span>
                </summary>
                <div className="mt-3 flex flex-col gap-3 border-t border-border/60 pt-3">
                  <Field className="gap-1.5">
                    <FieldLabel htmlFor="space-dialog-guardrails">
                      {t("空间对齐条款（每行一条，最多 8 条、每条 ≤ 120 字）")}
                    </FieldLabel>
                    <textarea
                      id="space-dialog-guardrails"
                      rows={3}
                      value={spaceDialog.guardrailsText}
                      placeholder={t("例如：提交前必须通过单元测试\n不得静默修改外部接口契约")}
                      onChange={(e) =>
                        setSpaceDialog((prev) =>
                          prev ? { ...prev, guardrailsText: e.target.value } : null,
                        )
                      }
                      className="w-full resize-y rounded-md border border-input bg-transparent px-3 py-2 text-xs text-foreground placeholder:text-muted-foreground focus-visible:outline focus-visible:outline-ring"
                    />
                    <FieldDescription>
                      {t("自动注入本机 Agent 认领提示，并同步给 Muse 助理对账。")}
                    </FieldDescription>
                  </Field>

                  <Field className="gap-1.5">
                    <FieldLabel htmlFor="space-dialog-out-of-scope">
                      {t("空间默认不做项（每行一条，最多 8 条）")}
                    </FieldLabel>
                    <textarea
                      id="space-dialog-out-of-scope"
                      rows={2}
                      value={spaceDialog.defaultOutOfScopeText}
                      placeholder={t("例如：docs/\n不要改动发版工作流")}
                      onChange={(e) =>
                        setSpaceDialog((prev) =>
                          prev ? { ...prev, defaultOutOfScopeText: e.target.value } : null,
                        )
                      }
                      className="w-full resize-y rounded-md border border-input bg-transparent px-3 py-2 text-xs text-foreground placeholder:text-muted-foreground focus-visible:outline focus-visible:outline-ring"
                    />
                  </Field>

                  <div className="grid grid-cols-3 gap-2">
                    <Field className="gap-1">
                      <FieldLabel htmlFor="space-dialog-handoffs" className="text-[11px]">
                        {t("默认交接上限")}
                      </FieldLabel>
                      <Input
                        id="space-dialog-handoffs"
                        inputMode="numeric"
                        value={spaceDialog.defaultMaxHandoffs}
                        placeholder="4 (1–10)"
                        className="h-8 text-xs tabular-nums"
                        onChange={(e) =>
                          setSpaceDialog((prev) =>
                            prev ? { ...prev, defaultMaxHandoffs: e.target.value } : null,
                          )
                        }
                      />
                    </Field>
                    <Field className="gap-1">
                      <FieldLabel htmlFor="space-dialog-revisions" className="text-[11px]">
                        {t("默认返工上限")}
                      </FieldLabel>
                      <Input
                        id="space-dialog-revisions"
                        inputMode="numeric"
                        value={spaceDialog.defaultMaxRevisions}
                        placeholder="3 (1–5)"
                        className="h-8 text-xs tabular-nums"
                        onChange={(e) =>
                          setSpaceDialog((prev) =>
                            prev ? { ...prev, defaultMaxRevisions: e.target.value } : null,
                          )
                        }
                      />
                    </Field>
                    <Field className="gap-1">
                      <FieldLabel htmlFor="space-dialog-timeout" className="text-[11px]">
                        {t("默认超时（秒）")}
                      </FieldLabel>
                      <Input
                        id="space-dialog-timeout"
                        inputMode="numeric"
                        value={spaceDialog.defaultTimeoutSec}
                        placeholder="1800"
                        className="h-8 text-xs tabular-nums"
                        onChange={(e) =>
                          setSpaceDialog((prev) =>
                            prev ? { ...prev, defaultTimeoutSec: e.target.value } : null,
                          )
                        }
                      />
                    </Field>
                  </div>
                </div>
              </details>

              {spaceDialogValidation.error ? (
                <p className="text-xs text-status-error">{spaceDialogValidation.error}</p>
              ) : null}
            </div>
          ) : null}
          <DialogFooter>
            <Button variant="outline" onClick={() => setSpaceDialog(null)}>
              {t("取消")}
            </Button>
            <Button
              disabled={
                busy ||
                !spaceDialog ||
                !spaceDialogValidation.valid ||
                (!spaceDialog.isDefault && !spaceDialog.name.trim())
              }
              onClick={() => void handleSaveSpaceDialog()}
            >
              {spaceDialog?.mode === "edit" ? t("保存设置") : t("创建空间")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 批量验收待审阅交付弹窗 */}
      <Dialog
        open={batchAcceptDialog !== null}
        onOpenChange={(open) => {
          if (!open && !batchAcceptDialog?.submitting) setBatchAcceptDialog(null);
        }}
      >
        <DialogContent className="max-w-lg rounded-xl">
          <DialogHeader>
            <DialogTitle>
              {batchAcceptDialog?.resultSummary
                ? t("批量验收结果明细")
                : t("批量验收待审阅交付")}
            </DialogTitle>
            <DialogDescription>
              {batchAcceptDialog?.resultSummary
                ? batchAcceptDialog.resultSummary.uncertain.length > 0 ||
                  batchAcceptDialog.resultSummary.unsent.length > 0
                  ? t(
                      "已验收 {0} 条，跳过 {1} 条，结果未确认 {2} 条，未发送 {3} 条。未确认批次可能已部分生效，请先核对最新状态再决定是否重试。",
                      batchAcceptDialog.resultSummary.acceptedCount,
                      batchAcceptDialog.resultSummary.skipped.length,
                      batchAcceptDialog.resultSummary.uncertain.length,
                      batchAcceptDialog.resultSummary.unsent.length,
                    )
                  : t(
                      "已验收 {0} 条，以下 {1} 条任务被跳过，请按任务编号核对原因：",
                      batchAcceptDialog.resultSummary.acceptedCount,
                      batchAcceptDialog.resultSummary.skipped.length,
                    )
                : t("勾选确认验收的任务；存在代码漂移警告的任务默认不勾选，建议先打开核对。")}
            </DialogDescription>
          </DialogHeader>
          {batchAcceptDialog?.resultSummary ? (
            <div className="flex flex-col gap-2">
              {batchAcceptDialog.resultSummary.errorMessage ? (
                <p role="alert" className="rounded-md border border-danger-border bg-danger-surface/60 px-2.5 py-1.5 text-[11px] break-all text-danger-foreground">
                  {batchAcceptDialog.resultSummary.errorMessage}
                </p>
              ) : null}
              <ScrollArea
                type="always"
                className="rounded-lg border border-border/70 bg-muted/15 [&>[data-slot=scroll-area-viewport]]:max-h-[min(52vh,420px)] [&>[data-slot=scroll-area-viewport]>div]:!block [&>[data-slot=scroll-area-viewport]>div]:w-full [&_[data-slot=scroll-area-thumb]]:bg-scrollbar-thumb-strong hover:[&_[data-slot=scroll-area-thumb]]:bg-scrollbar-thumb-strong-hover"
              >
                <div className="flex flex-col gap-1.5 p-2 pr-3" data-testid="batch-accept-skipped-list">
                {batchAcceptDialog.resultSummary.skipped.map((entry) => (
                  <div
                    key={`skip-${entry.taskId}`}
                    className="flex items-start justify-between gap-2 rounded-md border border-border bg-card/60 px-2.5 py-2 text-xs"
                  >
                    <div className="flex min-w-0 flex-col gap-0.5">
                      <span className="truncate font-medium text-foreground">
                        {entry.title}
                      </span>
                      <span className="font-mono text-[11px] break-all text-muted-foreground">
                        {entry.taskId}
                      </span>
                    </div>
                    <Badge variant="warning" className="shrink-0 px-1.5 py-0 text-[10px]">
                      {entry.reason}
                    </Badge>
                  </div>
                ))}
                {batchAcceptDialog.resultSummary.uncertain.map((entry) => (
                  <div
                    key={`uncertain-${entry.taskId}`}
                    data-testid="batch-accept-uncertain-item"
                    className="flex items-start justify-between gap-2 rounded-md border border-danger-border/60 bg-danger-surface/30 px-2.5 py-2 text-xs"
                  >
                    <div className="flex min-w-0 flex-col gap-0.5">
                      <span className="truncate font-medium text-foreground">
                        {entry.title}
                      </span>
                      <span className="font-mono text-[11px] break-all text-muted-foreground">
                        {entry.taskId}
                      </span>
                    </div>
                    <Badge variant="danger" className="shrink-0 px-1.5 py-0 text-[10px]">
                      {t("结果未确认")}
                    </Badge>
                  </div>
                ))}
                {batchAcceptDialog.resultSummary.unsent.map((entry) => (
                  <div
                    key={`unsent-${entry.taskId}`}
                    data-testid="batch-accept-unsent-item"
                    className="flex items-start justify-between gap-2 rounded-md border border-border bg-muted/40 px-2.5 py-2 text-xs"
                  >
                    <div className="flex min-w-0 flex-col gap-0.5">
                      <span className="truncate font-medium text-foreground">
                        {entry.title}
                      </span>
                      <span className="font-mono text-[11px] break-all text-muted-foreground">
                        {entry.taskId}
                      </span>
                    </div>
                    <Badge variant="secondary" className="shrink-0 px-1.5 py-0 text-[10px]">
                      {t("未发送")}
                    </Badge>
                  </div>
                ))}
                </div>
              </ScrollArea>
            </div>
          ) : batchAcceptDialog ? (() => {
            const totalCount = awaitingReviewTasksInSpace.length;
            const selectableItems = awaitingReviewTasksInSpace.filter(
              (item) => typeof item.last_change_seq === "number",
            );
            const cleanItems = selectableItems.filter(
              (item) =>
                item.latest_result &&
                Array.isArray(item.latest_result.git_evidence?.drift_warnings) &&
                item.latest_result.git_evidence.drift_warnings.length === 0,
            );
            const cleanIdSet = new Set(cleanItems.map((item) => item.task_id));
            const flaggedCount = totalCount - cleanItems.length;
            const selectedFlaggedCount = visibleSelectedEntries.filter(
              (entry) => !cleanIdSet.has(entry.task_id),
            ).length;
            const allSelectableChecked =
              selectableItems.length > 0 &&
              visibleSelectedEntries.length >= selectableItems.length;
            return (
            <div className="flex flex-col gap-2">
              {batchAcceptDialog.changedNotice ? (
                <p role="status" className="rounded-md border border-status-warning/40 bg-banner-sandbox-bg/20 px-2.5 py-1.5 text-[11px] text-status-warning">
                  {t("部分已选任务已更新或移出当前空间，已自动取消勾选，请核对后再验收。")}
                </p>
              ) : null}
              <div className="flex flex-wrap items-center justify-between gap-2 px-0.5 text-[11px] text-muted-foreground">
                <span className="tabular-nums">
                  {t("共 {0} 条待验收", totalCount)}
                  {flaggedCount > 0 ? (
                    <>
                      {" · "}
                      <span className="text-status-warning">
                        {t("含告警 {0} 条", flaggedCount)}
                      </span>
                    </>
                  ) : null}
                </span>
                <div className="flex items-center gap-1">
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    className="h-6 px-2 text-[11px]"
                    disabled={batchAcceptDialog.submitting || cleanItems.length === 0}
                    onClick={() =>
                      setBatchAcceptDialog((prev) => {
                        if (!prev) return prev;
                        const next: Record<string, { spaceId: string; lastChangeSeq: number }> = {};
                        for (const item of cleanItems) {
                          if (typeof item.last_change_seq === "number") {
                            next[item.task_id] = {
                              spaceId: item.space_id,
                              lastChangeSeq: item.last_change_seq,
                            };
                          }
                        }
                        return { ...prev, selected: next, changedNotice: false };
                      })
                    }
                  >
                    {t("仅选干净项")}
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    className="h-6 px-2 text-[11px]"
                    disabled={batchAcceptDialog.submitting || selectableItems.length === 0}
                    onClick={() =>
                      setBatchAcceptDialog((prev) => {
                        if (!prev) return prev;
                        if (allSelectableChecked) {
                          return { ...prev, selected: {}, changedNotice: false };
                        }
                        const next: Record<string, { spaceId: string; lastChangeSeq: number }> = {};
                        for (const item of selectableItems) {
                          if (typeof item.last_change_seq === "number") {
                            next[item.task_id] = {
                              spaceId: item.space_id,
                              lastChangeSeq: item.last_change_seq,
                            };
                          }
                        }
                        return { ...prev, selected: next, changedNotice: false };
                      })
                    }
                  >
                    {allSelectableChecked ? t("清空") : t("全选")}
                  </Button>
                </div>
              </div>
              <ScrollArea
                type="always"
                className="rounded-lg border border-border/70 bg-muted/15 [&>[data-slot=scroll-area-viewport]]:max-h-[min(52vh,420px)] [&>[data-slot=scroll-area-viewport]>div]:!block [&>[data-slot=scroll-area-viewport]>div]:w-full [&_[data-slot=scroll-area-thumb]]:bg-scrollbar-thumb-strong hover:[&_[data-slot=scroll-area-thumb]]:bg-scrollbar-thumb-strong-hover"
              >
                <div className="flex flex-col gap-1.5 p-2 pr-3">
                  {awaitingReviewTasksInSpace.map((item) => {
                    const checked = visibleSelectedIdSet.has(item.task_id);
                    const missingResult = !item.latest_result;
                    const missingSeq = typeof item.last_change_seq !== "number";
                    const hasDrift =
                      (item.latest_result?.git_evidence?.drift_warnings?.length ?? 0) > 0;
                    return (
                      <label
                        key={item.task_id}
                        className="flex cursor-pointer items-center justify-between gap-2 rounded-md border border-border bg-card/60 px-2.5 py-2 text-xs hover:bg-muted/40"
                      >
                        <div className="flex min-w-0 items-center gap-2">
                          <input
                            type="checkbox"
                            checked={checked}
                            disabled={batchAcceptDialog.submitting || missingSeq}
                            onChange={() =>
                              setBatchAcceptDialog((prev) => {
                                if (!prev || typeof item.last_change_seq !== "number") return prev;
                                const next = { ...prev.selected };
                                if (visibleSelectedIdSet.has(item.task_id)) {
                                  delete next[item.task_id];
                                } else {
                                  next[item.task_id] = {
                                    spaceId: item.space_id,
                                    lastChangeSeq: item.last_change_seq,
                                  };
                                }
                                return { ...prev, selected: next };
                              })
                            }
                            className="size-3.5 shrink-0 cursor-pointer accent-checkbox-info"
                          />
                          <span className="truncate font-medium text-foreground">
                            {item.spec.title}
                          </span>
                        </div>
                        {missingSeq ? (
                          <Badge variant="warning" className="shrink-0 px-1.5 py-0 text-[10px]">
                            {t("缺少版本序号")}
                          </Badge>
                        ) : missingResult ? (
                          <Badge variant="warning" className="shrink-0 px-1.5 py-0 text-[10px]">
                            {t("缺少交付结果")}
                          </Badge>
                        ) : hasDrift ? (
                          <Badge variant="warning" className="shrink-0 px-1.5 py-0 text-[10px]">
                            {t("含漂移警告")}
                          </Badge>
                        ) : null}
                      </label>
                    );
                  })}
                </div>
              </ScrollArea>
              {selectedFlaggedCount > 0 ? (
                <p role="status" className="rounded-md border border-status-warning/40 bg-banner-sandbox-bg/20 px-2.5 py-1.5 text-[11px] text-status-warning">
                  {t("已勾选 {0} 条含漂移警告或缺少交付结果的任务，请确认已逐项核对。", selectedFlaggedCount)}
                </p>
              ) : null}
            </div>
            );
          })() : null}
          <DialogFooter>
            {batchAcceptDialog?.resultSummary ? (
              <Button onClick={() => setBatchAcceptDialog(null)}>
                {t("关闭")}
              </Button>
            ) : (
              <>
                <Button
                  variant="outline"
                  disabled={Boolean(batchAcceptDialog?.submitting)}
                  onClick={() => setBatchAcceptDialog(null)}
                >
                  {t("取消")}
                </Button>
                <Button
                  disabled={
                    !batchAcceptDialog ||
                    batchAcceptDialog.submitting ||
                    visibleSelectedEntries.length === 0
                  }
                  onClick={() => void confirmBatchAccept()}
                >
                  {t("验收已选（{0}）", visibleSelectedEntries.length)}
                </Button>
              </>
            )}
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 更换 Agent 接手弹窗（支持选填交接备注写入 progress_summary） */}
      <Dialog
        open={requeueDialog !== null}
        onOpenChange={(open) => {
          if (!open) setRequeueDialog(null);
        }}
      >
        <DialogContent className="max-w-lg rounded-xl">
          <DialogHeader>
            <DialogTitle>{requeueDialog?.task.cli_interrupted ? t("重新开放接手") : t("更换执行此任务的 Agent？")}</DialogTitle>
            <DialogDescription>
              {requeueDialog?.task.cli_interrupted
                ? cliRunner?.auto_run_enabled
                  ? t("已有改动会保留。重新开放后不会自动启动。你可以立即执行、改派，或等待 Agent 领取。")
                  : t("已有改动会保留。确认后可重新选择工具和模型执行。")
                : t("会断开当前 Agent 的连接并重新开放接取；已有代码改动、方案与沟通记录会完整保留，方便新 Agent 接着做。")}
            </DialogDescription>
          </DialogHeader>
          {requeueDialog ? (
            <div className="flex flex-col gap-3">
              {requeueTaskChanged ? (
                <div className="rounded-md border border-status-warning/45 bg-banner-sandbox-bg/25 px-3 py-2 text-xs leading-relaxed text-status-warning">
                  {requeueLiveStillAllowed && liveRequeueTask
                    ? t(
                        "任务状态或执行者刚刚发生变化（当前：{0}），请确认最新状态后再继续。",
                        [
                          getExternalAgentLabel(liveRequeueTask),
                          taskStatusMeta(t, liveRequeueTask).label,
                          (liveRequeueTask.handoff_count ?? 0) > 0
                            ? t(
                                "交接 {0}/{1}",
                                liveRequeueTask.handoff_count ?? 0,
                                liveRequeueTask.max_handoffs ?? 4,
                              )
                            : null,
                        ]
                          .filter(Boolean)
                          .join(" · "),
                      )
                    : t("当前任务状态已变化，已无需更换 Agent。")}
                </div>
              ) : null}
              {!requeueTaskChanged && (requeueDialog.task.handoff_count ?? 0) > 0 ? (
                <div className="rounded-md border border-border bg-muted/40 px-3 py-2 text-xs text-muted-foreground">
                  {(requeueDialog.task.handoff_count ?? 0) >=
                  (requeueDialog.task.max_handoffs ?? 4)
                    ? t(
                        "当前已交接 {0}/{1} 次（已达上限）；确认更换后将手动放行并重新开放接取。",
                        requeueDialog.task.handoff_count ?? 0,
                        requeueDialog.task.max_handoffs ?? 4,
                      )
                    : t(
                        "当前已交接 {0}/{1} 次。",
                        requeueDialog.task.handoff_count ?? 0,
                        requeueDialog.task.max_handoffs ?? 4,
                      )}
                </div>
              ) : null}
              {!requeueTaskChanged
                ? (() => {
                    const requeueCliRun =
                      (cliRunner?.runs ?? []).find(
                        (r) => r.task_id === requeueDialog.task.task_id,
                      ) ?? null;
                    const managedCliActive =
                      requeueCliRun?.state === "starting" ||
                      requeueCliRun?.state === "running" ||
                      requeueCliRun?.state === "verifying";
                    if (requeueDialog.task.cli_interrupted || !mayHaveActiveExternalAgent(requeueDialog.task, managedCliActive)) {
                      return null;
                    }
                    const externalAgentLabel = getExternalAgentLabel(requeueDialog.task);
                    return (
                      <div className="rounded-md border border-status-warning/35 bg-banner-sandbox-bg/20 px-3 py-2 text-xs leading-relaxed text-status-warning">
                        {externalAgentLabel
                          ? t(
                              "如果 {0} 是在外部终端或独立应用中运行的，MuseLink 无法远程终止它。切换前请先到对应窗口停止当前任务，避免多个 Agent 同时修改同一目录引发冲突。",
                              externalAgentLabel,
                            )
                          : t(
                              "如果当前 Agent 是在外部终端或独立应用中运行的，MuseLink 无法远程终止它。切换前请先到对应窗口停止当前任务，避免多个 Agent 同时修改同一目录引发冲突。",
                            )}
                      </div>
                    );
                  })()
                : null}
              <Field className="gap-1.5">
                <FieldLabel htmlFor="requeue-handoff-note">{t("交接备注（选填）")}</FieldLabel>
                <textarea
                  id="requeue-handoff-note"
                  rows={3}
                  maxLength={1000}
                  value={requeueDialog.note}
                  placeholder={t("例如：前任工具额度耗尽；界面已改完，剩单测报错需要继续排查…")}
                  onChange={(e) =>
                    setRequeueDialog((prev) => (prev ? { ...prev, note: e.target.value } : null))
                  }
                  className="w-full resize-y rounded-md border border-input bg-transparent px-3 py-2 text-xs text-foreground placeholder:text-muted-foreground focus-visible:outline focus-visible:outline-ring"
                />
                <FieldDescription>
                  {t("新 Agent 领单时会自动收到这段备注、已有代码改动和历史对话，不用重新解释。")}
                </FieldDescription>
              </Field>
            </div>
          ) : null}
          <DialogFooter>
            <Button variant="outline" onClick={() => setRequeueDialog(null)}>
              {t("取消")}
            </Button>
            {requeueTaskChanged && requeueLiveStillAllowed && liveRequeueTask ? (
              <Button
                disabled={busy}
                onClick={() =>
                  setRequeueDialog((prev) =>
                    prev ? { ...prev, task: liveRequeueTask } : null,
                  )
                }
              >
                {t("同步最新状态")}
              </Button>
            ) : (
              <Button
                disabled={busy || requeueTaskChanged}
                onClick={() => void confirmRequeueDialog()}
              >
                {requeueDialog?.task.cli_interrupted ? t("重新开放接手") : t("确认更换")}
              </Button>
            )}
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 合并回主目录失败 / 冲突兜底引导弹窗 */}
      <Dialog
        open={mergeConflictDialog !== null}
        onOpenChange={(open) => {
          if (!open) setMergeConflictDialog(null);
        }}
      >
        <DialogContent className="max-w-lg rounded-xl">
          <DialogHeader>
            <DialogTitle>
              {mergeConflictDialog?.kind === "dirty_main"
                ? t("原项目存在未提交改动，暂未合并")
                : mergeConflictDialog?.kind === "sensitive_worktree"
                  ? t("隔离副本包含敏感路径改动，暂未自动提交")
                  : t("合并到主目录时遇到冲突")}
            </DialogTitle>
            <DialogDescription>
              {mergeConflictDialog?.kind === "dirty_main"
                ? t("为保护你尚未提交的本地修改，本次合并已中止。请先在原项目提交或暂存本地改动，再点击重试；也可复制指令交给本机 Agent 安全处理。")
                : mergeConflictDialog?.kind === "sensitive_worktree"
                  ? t("为守住安全边界，MuseLink 不会自动提交涉及敏感目录或配置文件的改动。请先核对副本内容并手动处理，或复制指令交给本机 Agent 排查。")
                  : t("独立副本与主目录当前分支修改了同一处代码，已停止自动合并以避免覆盖原文件。建议复制指令交给本机 Agent 协助解决冲突；手工合并完成后再点一次合并即可同步状态。")}
            </DialogDescription>
          </DialogHeader>
          {mergeConflictDialog?.error ? (
            <pre className="max-h-36 overflow-auto rounded-md border border-border bg-muted/40 p-2.5 font-mono text-[11px] whitespace-pre-wrap break-words text-muted-foreground">
              {mergeConflictDialog.error}
            </pre>
          ) : null}
          <DialogFooter>
            <Button variant="outline" onClick={() => setMergeConflictDialog(null)}>
              {t("稍后处理")}
            </Button>
            <Button onClick={() => void copyMergeConflictPrompt()}>
              <Copy data-icon="inline-start" className="size-3.5" />
              {t("复制冲突处理指令")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 移至系统回收站 / 废纸篓确认弹窗 */}
      <Dialog open={trashTarget !== null} onOpenChange={(open) => { if (!open) closeTrashDialog(); }}>
        <DialogContent className="max-w-lg rounded-xl">
          <DialogHeader>
            <DialogTitle>{trash.confirmTaskTitle}</DialogTitle>
            <DialogDescription>{trash.confirmTaskDesc}</DialogDescription>
          </DialogHeader>
          {trashTarget && trashNeedsRetry ? (
            <div role="alert" className="flex items-center justify-between gap-3 text-sm">
              {t("无法读取最新任务详情，请重试")}
              <Button variant="outline" size="sm" onClick={() => void fetchTrashDetail(trashTarget)}>
                {t("重试")}
              </Button>
            </div>
          ) : trashTarget ? (
            <div className="flex flex-col gap-3 text-sm">
              <div className="rounded-md border bg-muted/30 px-3 py-2.5 text-xs text-muted-foreground">
                {trashLoading ? t("正在加载") : t(
                  "任务记录 {0} · 交接文件 {1}",
                  formatBytes(trashTarget.disk_usage.record_bytes),
                  formatBytes(trashTarget.disk_usage.handoff_bytes),
                )}
              </div>

              {trashTarget.worktree_branch && !trashTarget.worktree_cleaned ? (
                <div className="flex flex-col gap-2 rounded-md border p-3">
                  <label className="flex cursor-pointer items-center justify-between gap-2 text-xs">
                    <span className="font-medium text-foreground">
                      {trashLoading
                        ? t("同时清理隔离代码副本")
                        : t("同时清理隔离代码副本（释放 {0}）", formatBytes(trashTarget.disk_usage.worktree_bytes))}
                    </span>
                    <Switch
                      checked={trashIncludeWorktree}
                      onCheckedChange={(checked) => {
                        setTrashIncludeWorktree(checked);
                        setTrashError(null);
                      }}
                    />
                  </label>
                  {!trashLoading && trashIncludeWorktree && trashTarget.worktree_has_unmerged ? (
                    <div className="rounded-md border border-status-warning/40 bg-banner-sandbox-bg/25 p-2 text-xs leading-relaxed text-status-warning">
                      {trash.unmergedPatchNote}
                    </div>
                  ) : null}
                </div>
              ) : (
                <p className="text-caption text-muted-foreground">
                  {t("此操作不会删除或修改你的原项目目录文件。")}
                </p>
              )}

              {trashError ? (
                <div
                  role="alert"
                  className="flex flex-col gap-2 rounded-md border border-status-error/45 bg-status-error/10 p-2.5 text-xs text-status-error"
                >
                  <p className="whitespace-pre-wrap break-words leading-relaxed">{trashError}</p>
                  {trashTarget.worktree_branch && !trashTarget.worktree_cleaned && trashIncludeWorktree ? (
                    <div>
                      <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        className="h-7 text-xs"
                        onClick={() => {
                          setTrashIncludeWorktree(false);
                          setTrashError(null);
                        }}
                      >
                        {t("改为仅移走任务记录")}
                      </Button>
                    </div>
                  ) : null}
                </div>
              ) : null}
            </div>
          ) : null}
          <DialogFooter>
            <Button variant="outline" onClick={closeTrashDialog}>
              {t("取消")}
            </Button>
            <Button variant="danger" disabled={busy || trashLoading || trashNeedsRetry} onClick={() => void confirmMoveToTrash()}>
              <Trash2 data-icon="inline-start" />
              {trash.moveSystem}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
