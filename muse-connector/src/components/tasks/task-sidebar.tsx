import { ModelLabel, modelSummary } from "./cli-model";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Archive,
  ArrowRight,
  ChevronRight,
  ChevronsDownUp,
  ChevronsUpDown,
  Copy,
  ListFilter,
  Folder,
  FolderOpen,
  GitBranch,
  MoreHorizontal,
  Pencil,
  Plus,
  SlidersHorizontal,
  Trash2,
} from "lucide-react";
import { toast } from "sonner";
import { useLanguage } from "@/lib/i18n";
import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Separator } from "@/components/ui/separator";
import { AppTooltip, Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { AgentBrandLogo, MuseLogo } from "@/components/tasks/brand-logos";
import { targetWorkerMeta } from "@/lib/cli-tools";
import {
  buildSpacePickupPrompt,
  formatEndpointLabel,
  formatTaskShortCode,
  hasPendingWorktreeMerge,
  isArchivable,
  isReverseHandoff,
  isTerminal,
  sortActiveTasks,
  taskStatusMeta,
} from "@/components/tasks/task-meta";
import type { TaskDetailView, TaskSpaceSummary } from "@/lib/use-bridge";
import { cn } from "@/lib/utils";

function TaskTreeItem({
  task,
  selected,
  onSelect,
}: {
  task: TaskDetailView;
  selected: boolean;
  onSelect: () => void;
}) {
  const { t } = useLanguage();
  const meta = taskStatusMeta(t, task);
  const shortCodeLabel = formatTaskShortCode(task.short_code);
  const reverse = isReverseHandoff(task);
  const pendingMerge = task.status === "completed" && hasPendingWorktreeMerge(task);
  const museLabel = formatEndpointLabel(t, reverse ? task.to : task.from, task.token_label);
  const showWaitingPickup =
    !reverse &&
    !task.worker &&
    (task.status === "awaiting_approval" ||
      task.status === "queued" ||
      task.status === "waiting_dependencies");
  const originalTarget = task.target_worker ?? task.spec.target_worker ?? null;
  const effectiveTarget =
    task.effective_target_worker ?? task.routing_override ?? originalTarget;
  const targetMeta = effectiveTarget ? targetWorkerMeta(effectiveTarget) : null;
  const targetHint =
    effectiveTarget && originalTarget && effectiveTarget !== originalTarget
      ? t("已改派给 {0}（原定 {1}）", targetWorkerMeta(effectiveTarget).label, targetWorkerMeta(originalTarget).label)
      : targetMeta
        ? t("指定由 {0} 执行", targetMeta.label)
        : null;
  const workerLabel =
    task.worker?.worker_name ??
    task.worker?.worker_kind ??
    (reverse ? t("本机 Agent") : targetMeta ? targetMeta.label : showWaitingPickup ? t("等待接取") : "");
  const modelInfo = modelSummary(task, t);
  const routeTooltip = reverse
    ? `${workerLabel} → ${museLabel} · ${t("执行者名称由本机 MCP 客户端自报，未做身份验签；代码改动以 MuseLink 独立采集的 Git 差集为准。")}`
    : task.worker
      ? [
          `${museLabel} → ${workerLabel}`,
          modelInfo?.title,
          t("执行者名称由本机 MCP 客户端自报，未做身份验签；代码改动以 MuseLink 独立采集的 Git 差集为准。"),
        ]
          .filter(Boolean)
          .join(" · ")
      : targetHint
        ? `${museLabel} → ${targetHint}`
        : showWaitingPickup
          ? `${museLabel} → ${t("等待接取")}`
          : museLabel;

  return (
    <div
      role="button"
      tabIndex={0}
      onClick={onSelect}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          onSelect();
        }
      }}
      className={cn(
        "group/task relative flex w-full cursor-pointer flex-col gap-1 rounded-md border px-2 py-1.5 text-left transition-colors focus-visible:outline focus-visible:outline-ring",
        selected
          ? "border-border bg-muted text-foreground"
          : "border-transparent bg-transparent hover:bg-muted/50",
      )}
    >
      <div className="flex items-center justify-between gap-2">
        <span className="min-w-0 flex-1 truncate text-xs leading-snug font-medium text-foreground">
          {shortCodeLabel ? (
            <span className="mr-1.5 font-mono text-xs font-medium text-muted-foreground tabular-nums">
              {shortCodeLabel}
            </span>
          ) : null}
          {task.spec.title}
        </span>
        <div className="flex h-4 shrink-0 items-center">
          <span
            className={cn(
              "text-[10px] leading-[15px] font-medium whitespace-nowrap",
              meta.textClass,
            )}
          >
            {meta.label}
          </span>
        </div>
      </div>

      <div className="flex items-center gap-1.5 text-[11px] leading-none text-muted-foreground">
        <AppTooltip content={routeTooltip} side="right">
          <span className="inline-flex min-w-0 items-center gap-1">
          {reverse ? (
            <>
              <AgentBrandLogo
                workerKind={task.worker?.worker_kind}
                workerName={task.worker?.worker_name}
                className="size-3.5 text-foreground/90"
              />
              <ArrowRight className="size-3 shrink-0 opacity-55" />
              <MuseLogo className="size-3.5" />
            </>
          ) : (
            <>
              <MuseLogo className="size-3.5" />
              {task.worker ? (
                <>
                  <ArrowRight className="size-3 shrink-0 opacity-55" />
                  <AgentBrandLogo
                    workerKind={task.worker.worker_kind}
                    workerName={task.worker.worker_name}
                    className="size-3.5 text-foreground/90"
                  />
                  <ModelLabel task={task} />
                </>
              ) : targetMeta ? (
                <>
                  <ArrowRight className="size-3 shrink-0 opacity-55" />
                  <AgentBrandLogo brand={targetMeta.brand} className="size-3.5 text-foreground/85" />
                  <span className="truncate text-[10px] text-foreground/85">
                    {targetMeta.label}
                  </span>
                </>
              ) : showWaitingPickup ? (
                <>
                  <ArrowRight className="size-3 shrink-0 opacity-55" />
                  <span className="truncate text-[10px] text-muted-foreground/85">
                    {t("等待接取")}
                  </span>
                </>
              ) : null}
            </>
          )}
          </span>
        </AppTooltip>

        {task.host_restarted_stale ? (
          <Tooltip>
            <TooltipTrigger asChild>
              <span className="ml-auto inline-flex items-center text-status-warning">
                <AlertTriangle className="size-3.5" />
              </span>
            </TooltipTrigger>
            <TooltipContent side="right">{t("应用或电脑曾重启，原 Agent 会话可能已断开")}</TooltipContent>
          </Tooltip>
        ) : task.attention_reason === "queued_unclaimed_timeout" ? (
          <Tooltip>
            <TooltipTrigger asChild>
              <span className="ml-auto inline-flex items-center text-status-warning">
                <AlertTriangle className="size-3.5" />
              </span>
            </TooltipTrigger>
            <TooltipContent side="right">
              {t("排队超过 3 分钟仍未被认领，请检查目标 Agent 或空间配置")}
            </TooltipContent>
          </Tooltip>
        ) : pendingMerge ? (
          <Tooltip>
            <TooltipTrigger asChild>
              <span className="ml-auto inline-flex shrink-0 items-center gap-1 whitespace-nowrap rounded bg-muted px-1.5 py-0.5 text-[10px] text-link-accent">
                <GitBranch className="size-3" />
                {t("待合并")}
              </span>
            </TooltipTrigger>
            <TooltipContent side="right">{t("改动尚在隔离副本中，需合并到主目录")}</TooltipContent>
          </Tooltip>
        ) : null}
      </div>
    </div>
  );
}

export function SpaceActionMenu({
  space,
  spaceLabel,
  hasArchiveBlockingTasks,
  hasActiveTasks,
  open,
  onOpenChange,
  onEditSpaceContext,
  onArchiveSpace,
  onDeleteSpace,
  alwaysVisible = false,
  compact = false,
  popoverSide = "right",
}: {
  space: TaskSpaceSummary;
  spaceLabel: string;
  hasArchiveBlockingTasks: boolean;
  hasActiveTasks: boolean;
  open: boolean;
  onOpenChange: (next: boolean) => void;
  onEditSpaceContext: (space: TaskSpaceSummary) => void;
  onArchiveSpace: (space: TaskSpaceSummary, spaceLabel: string) => void;
  onDeleteSpace: (spaceId: string, spaceLabel: string) => void;
  alwaysVisible?: boolean;
  compact?: boolean;
  popoverSide?: "right" | "bottom";
}) {
  const { language, t } = useLanguage();
  const isDefault = space.space_id === "default";

  const copySpacePrompt = async () => {
    try {
      await navigator.clipboard.writeText(buildSpacePickupPrompt(language, space.space_id, spaceLabel));
      toast.success(t("协作指令已复制，可直接粘贴给本机 Agent"));
    } catch {
      toast.error(t("复制失败，请手动选中复制。"));
    }
  };

  return (
    <Popover open={open} onOpenChange={onOpenChange}>
      <PopoverTrigger asChild>
        <button
          type="button"
          aria-label={t("空间操作")}
          onClick={(e) => e.stopPropagation()}
          className={cn(
            "inline-flex shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-opacity hover:bg-accent hover:text-foreground focus-visible:opacity-100 focus-visible:outline focus-visible:outline-ring",
            compact ? "size-5" : "size-6",
            alwaysVisible || open
              ? "opacity-100"
              : "opacity-0 group-hover/space:opacity-100",
          )}
        >
          <MoreHorizontal className="size-3.5" />
        </button>
      </PopoverTrigger>
      <PopoverContent align="end" side={popoverSide} sideOffset={6} className="w-[210px] rounded-lg border-border bg-popover p-1.5">
        <div className="flex flex-col gap-0.5 text-xs">
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              onOpenChange(false);
              void copySpacePrompt();
            }}
            className="flex w-full cursor-pointer items-center gap-2 rounded-[5px] px-2 py-1.5 text-left text-foreground transition-colors hover:bg-accent"
          >
            <Copy className="size-[13px] shrink-0 text-muted-foreground" />
            <span>{t("复制本空间协作指令")}</span>
          </button>

          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              onOpenChange(false);
              onEditSpaceContext(space);
            }}
            className="flex w-full cursor-pointer items-center gap-2 rounded-[5px] px-2 py-1.5 text-left text-foreground transition-colors hover:bg-accent disabled:pointer-events-none disabled:opacity-50"
          >
            <Pencil className="size-[13px] shrink-0 text-muted-foreground" />
            <span>{t("编辑空间")}</span>
          </button>

          {!isDefault ? (
            <>
              <AppTooltip
                side="right"
                content={
                  hasArchiveBlockingTasks
                    ? t("此空间仍有进行中的任务，请等待完成后再归档。")
                    : undefined
                }
              >
                <span className="block w-full">
                  <button
                    type="button"
                    disabled={hasArchiveBlockingTasks}
                    onClick={(e) => {
                      e.stopPropagation();
                      onOpenChange(false);
                      onArchiveSpace(space, spaceLabel);
                    }}
                    className="flex w-full cursor-pointer items-center gap-2 rounded-[5px] px-2 py-1.5 text-left text-foreground transition-colors hover:bg-accent disabled:pointer-events-none disabled:opacity-45"
                  >
                    <Archive className="size-[13px] shrink-0 text-muted-foreground" />
                    <span>{t("归档此空间")}</span>
                  </button>
                </span>
              </AppTooltip>

              <Separator className="my-0.5" />

              <AppTooltip
                side="right"
                content={
                  hasActiveTasks
                    ? t("此空间仍有进行中的任务，请等待完成后再删除。")
                    : undefined
                }
              >
                <span className="block w-full">
                  <button
                    type="button"
                    disabled={hasActiveTasks}
                    onClick={(e) => {
                      e.stopPropagation();
                      onOpenChange(false);
                      onDeleteSpace(space.space_id, spaceLabel);
                    }}
                    className="flex w-full cursor-pointer items-center gap-2 rounded-[5px] px-2 py-1.5 text-left text-status-error transition-colors hover:bg-status-error/10 disabled:pointer-events-none disabled:opacity-45"
                  >
                    <Trash2 className="size-[13px] shrink-0" />
                    <span>{t("删除空间")}</span>
                  </button>
                </span>
              </AppTooltip>
            </>
          ) : null}
        </div>
      </PopoverContent>
    </Popover>
  );
}

export function TaskSidebar({
  spaces,
  allTasks,
  activeSpaceIds,
  selectedSpaceId,
  selectedTaskId,
  selectSpaceOnExpand = true,
  onSelectSpace,
  onSelectTask,
  onCreateSpace,
  onEditSpaceContext,
  onArchiveSpace,
  onDeleteSpace,
  className,
}: {
  spaces: TaskSpaceSummary[];
  allTasks: TaskDetailView[];
  activeSpaceIds?: ReadonlySet<string>;
  selectedSpaceId: string;
  selectedTaskId: string | null;
  selectSpaceOnExpand?: boolean;
  onSelectSpace: (spaceId: string) => void;
  onSelectTask: (taskId: string, spaceId: string) => void;
  onCreateSpace: () => void;
  onEditSpaceContext: (space: TaskSpaceSummary) => void;
  onArchiveSpace: (space: TaskSpaceSummary, spaceLabel: string) => void;
  onDeleteSpace: (spaceId: string, spaceLabel: string) => void;
  className?: string;
}) {
  const { t } = useLanguage();
  const [openMenuSpaceId, setOpenMenuSpaceId] = useState<string | null>(null);
  const [collapsedSpaces, setCollapsedSpaces] = useState<Record<string, boolean>>({});
  const [onlyActive, setOnlyActive] = useState(false);

  const tasksBySpace = useMemo(() => {
    const map = new Map<string, TaskDetailView[]>();
    for (const item of allTasks) {
      if (onlyActive && isTerminal(item.status) && !hasPendingWorktreeMerge(item)) {
        continue;
      }
      const list = map.get(item.space_id);
      if (list) list.push(item);
      else map.set(item.space_id, [item]);
    }
    for (const [sid, list] of map.entries()) {
      map.set(sid, sortActiveTasks(list));
    }
    return map;
  }, [allTasks, onlyActive]);

  const unfilteredSpaceFlags = useMemo(() => {
    const archiveBlocked = new Set<string>();
    const active = new Set<string>();
    for (const item of allTasks) {
      if (!isArchivable(item.status)) {
        archiveBlocked.add(item.space_id);
      }
      if (!isTerminal(item.status)) {
        active.add(item.space_id);
      }
    }
    return { archiveBlocked, active };
  }, [allTasks]);

  // 首次进入协作页默认折叠所有任务空间；仅当后续跨空间切换（如通知跳转或点击依赖任务）时自动展开目标空间
  const prevSelectedSpaceRef = useRef<string | null>(null);
  useEffect(() => {
    if (!selectedSpaceId) return;
    if (prevSelectedSpaceRef.current === null) {
      prevSelectedSpaceRef.current = selectedSpaceId;
      return;
    }
    if (prevSelectedSpaceRef.current !== selectedSpaceId) {
      prevSelectedSpaceRef.current = selectedSpaceId;
      setCollapsedSpaces((prev) =>
        prev[selectedSpaceId] === false ? prev : { ...prev, [selectedSpaceId]: false },
      );
    }
  }, [selectedSpaceId]);

  const isSpaceCollapsed = (spaceId: string) => {
    if (spaceId in collapsedSpaces) return collapsedSpaces[spaceId];
    return true;
  };

  const toggleSpaceCollapsed = (spaceId: string, currentlyCollapsed: boolean) => {
    setCollapsedSpaces((prev) => ({ ...prev, [spaceId]: !currentlyCollapsed }));
    if (currentlyCollapsed && selectSpaceOnExpand) {
      onSelectSpace(spaceId);
    }
  };

  const allCollapsed = spaces.length > 0 && spaces.every((s) => isSpaceCollapsed(s.space_id));

  const toggleAllSpaces = () => {
    const nextCollapsed = !allCollapsed;
    const next: Record<string, boolean> = {};
    for (const space of spaces) {
      next[space.space_id] = nextCollapsed;
    }
    setCollapsedSpaces(next);
  };

  return (
    <div
      className={cn(
        "flex h-full min-h-0 flex-col overflow-hidden border-r border-border bg-surface-rail",
        className,
      )}
    >
      {/* 顶部栏：任务空间数量 + 筛选 + 全部收起/展开 + 新建空间 */}
      <div className="flex h-11 shrink-0 items-center justify-between gap-2 border-b border-border px-3">
        <div className="flex items-center gap-1.5 text-xs font-medium text-muted-foreground">
          <span>{t("任务空间")}</span>
          <span className="tabular-nums opacity-75">{spaces.length}</span>
        </div>
        <div className="flex items-center gap-0.5">
          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                size="sm"
                variant="ghost"
                aria-label={onlyActive ? t("显示全部任务") : t("仅看未完成任务")}
                aria-pressed={onlyActive}
                className={cn(
                  "size-6 rounded-md p-0",
                  onlyActive
                    ? "bg-muted text-foreground"
                    : "text-muted-foreground hover:text-foreground",
                )}
                onClick={() => setOnlyActive((prev) => !prev)}
              >
                <ListFilter className="size-3.5" />
              </Button>
            </TooltipTrigger>
            <TooltipContent side="bottom">
              {onlyActive ? t("仅看未完成（点击显示全部）") : t("仅看未完成任务")}
            </TooltipContent>
          </Tooltip>

          {spaces.length > 1 ? (
            <Tooltip>
              <TooltipTrigger asChild>
                <Button
                  size="sm"
                  variant="ghost"
                  aria-label={allCollapsed ? t("展开全部空间") : t("收起全部空间")}
                  className="size-6 rounded-md p-0 text-muted-foreground hover:text-foreground"
                  onClick={toggleAllSpaces}
                >
                  {allCollapsed ? (
                    <ChevronsUpDown className="size-3.5" />
                  ) : (
                    <ChevronsDownUp className="size-3.5" />
                  )}
                </Button>
              </TooltipTrigger>
              <TooltipContent side="bottom">
                {allCollapsed ? t("展开全部空间") : t("收起全部空间")}
              </TooltipContent>
            </Tooltip>
          ) : null}

          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                size="sm"
                variant="ghost"
                aria-label={t("新建任务空间")}
                className="size-6 rounded-md p-0 text-muted-foreground hover:text-foreground"
                onClick={onCreateSpace}
              >
                <Plus className="size-3.5" />
              </Button>
            </TooltipTrigger>
            <TooltipContent side="bottom">{t("新建任务空间")}</TooltipContent>
          </Tooltip>
        </div>
      </div>

      {/* 中部：可点击折叠收纳的文件夹式空间树 */}
      <div className="flex min-h-0 flex-1 flex-col gap-1.5 overflow-y-auto px-2 py-2">
        {spaces.map((space) => {
          const isSelectedSpace = space.space_id === selectedSpaceId;
          const spaceLabel = space.space_id === "default" ? t("默认空间") : space.name;
          const spaceTasks = tasksBySpace.get(space.space_id) ?? [];
          const hasArchiveBlockingTasks = unfilteredSpaceFlags.archiveBlocked.has(space.space_id);
          const hasActiveTasks =
            unfilteredSpaceFlags.active.has(space.space_id) ||
            Boolean(activeSpaceIds?.has(space.space_id)) ||
            (space.active_tasks ?? 0) > 0;
          const collapsed = isSpaceCollapsed(space.space_id);
          const attentionCount = space.needs_attention ?? 0;

          return (
            <div key={space.space_id} className="flex flex-col gap-0.5">
              <div
                onClick={() => toggleSpaceCollapsed(space.space_id, collapsed)}
                className={cn(
                  "group/space flex cursor-pointer items-center justify-between gap-1 rounded-md pr-1 text-xs transition-colors hover:bg-muted/35 hover:text-foreground",
                  isSelectedSpace ? "font-medium text-foreground" : "text-muted-foreground",
                )}
              >
                <button
                  type="button"
                  aria-expanded={!collapsed}
                  onClick={(e) => {
                    e.stopPropagation();
                    toggleSpaceCollapsed(space.space_id, collapsed);
                  }}
                  className="flex min-w-0 flex-1 cursor-pointer items-center gap-1.5 py-1.5 pl-1.5 pr-1 text-left"
                >
                  <ChevronRight
                    className={cn(
                      "size-3.5 shrink-0 text-muted-foreground/80 transition-transform duration-150",
                      !collapsed && "rotate-90",
                    )}
                  />
                  {collapsed ? (
                    <Folder className="size-3.5 shrink-0 opacity-85" />
                  ) : (
                    <FolderOpen className="size-3.5 shrink-0 opacity-90" />
                  )}
                  <span className="truncate">{spaceLabel}</span>
                  {space.policy && Object.values(space.policy).some((v) => v !== null && v !== undefined) ? (
                    <AppTooltip content={t("已配置空间协作策略")} side="right">
                      <span className="inline-flex shrink-0 items-center text-muted-foreground/75">
                        <SlidersHorizontal className="size-3" />
                      </span>
                    </AppTooltip>
                  ) : null}
                  <span className="ml-auto flex shrink-0 items-center gap-1.5 pl-1">
                    {collapsed && attentionCount > 0 ? (
                      <span
                        className="size-1.5 rounded-full bg-status-warning"
                        aria-hidden="true"
                      />
                    ) : null}
                    <span className="text-[11px] font-normal text-muted-foreground/70 tabular-nums">
                      {spaceTasks.length}
                    </span>
                  </span>
                </button>
                <SpaceActionMenu
                  space={space}
                  spaceLabel={spaceLabel}
                  hasArchiveBlockingTasks={hasArchiveBlockingTasks}
                  hasActiveTasks={hasActiveTasks}
                  open={openMenuSpaceId === space.space_id}
                  onOpenChange={(next) => setOpenMenuSpaceId(next ? space.space_id : null)}
                  onEditSpaceContext={onEditSpaceContext}
                  onArchiveSpace={onArchiveSpace}
                  onDeleteSpace={onDeleteSpace}
                />
              </div>

              {/* 嵌套任务列表（随文件夹展开/收纳） */}
              {!collapsed ? (
                <div className="ml-3 flex flex-col gap-0.5 border-l border-border/70 pl-2">
                  {spaceTasks.length === 0 ? (
                    <span className="px-2 py-1 text-[11px] text-muted-foreground/75">
                      {t("暂无任务")}
                    </span>
                  ) : (
                    spaceTasks.map((item) => (
                      <TaskTreeItem
                        key={item.task_id}
                        task={item}
                        selected={item.task_id === selectedTaskId}
                        onSelect={() => onSelectTask(item.task_id, space.space_id)}
                      />
                    ))
                  )}
                </div>
              ) : null}
            </div>
          );
        })}
      </div>
    </div>
  );
}
