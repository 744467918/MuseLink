import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { Archive, FolderKanban, RefreshCw, Search, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { useLanguage } from "@/lib/i18n";
import type { Confirmation } from "@/components/feedback";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { statusMeta, trashCopy } from "@/components/tasks/task-meta";
import {
  formatBytes,
  type BridgeModel,
  type PurgeArchivedOutcome,
  type TaskDeleteOutcome,
  type TaskDetailView,
  type TaskSpaceSummary,
} from "@/lib/use-bridge";

type TypeFilter = "all" | "spaces" | "tasks";

interface ArchiveGroup {
  space: TaskSpaceSummary;
  spaceLabel: string;
  tasks: TaskDetailView[];
  totalBytes: number;
}

function formatArchivedDate(iso?: string | null): string {
  if (!iso) return "";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso.slice(0, 16).replace("T", " ");
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export default function ArchivedCollabDialog({
  open,
  onOpenChange,
  bridge,
  confirm,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  bridge: BridgeModel;
  confirm: (value: Confirmation) => void;
}) {
  const { t, diagnostic } = useLanguage();
  const s = bridge.snapshot;
  const busy = Boolean(bridge.busy);
  const trash = trashCopy(t, s?.platform);
  const spaces = s?.agent_tasks?.spaces ?? [];

  const [allTasks, setAllTasks] = useState<TaskDetailView[]>([]);
  const [loading, setLoading] = useState(false);
  const [typeFilter, setTypeFilter] = useState<TypeFilter>("all");
  const [spaceFilter, setSpaceFilter] = useState<string>("all");
  const [query, setQuery] = useState("");

  const requestSeq = useRef(0);
  const isOpen = useRef(false);
  const loadTasks = useCallback(async () => {
    if (!isOpen.current) return;
    const seq = ++requestSeq.current;
    if (!isTauri()) {
      setLoading(false);
      setAllTasks([]);
      return;
    }
    setLoading(true);
    try {
      const list = await invoke<TaskDetailView[]>("list_agent_tasks", {
        spaceId: null,
        includeArchived: true,
        includeDiskUsage: true,
      });
      if (seq === requestSeq.current) setAllTasks(list);
    } catch (err) {
      if (seq !== requestSeq.current) return;
      setAllTasks([]);
      toast.error(diagnostic(err instanceof Error ? err.message : String(err)));
    } finally {
      if (seq === requestSeq.current) setLoading(false);
    }
  }, [diagnostic]);

  const archiveSummaryKey = spaces
    .map((sp) => `${sp.space_id}:${sp.archived ? 1 : 0}:${sp.archived_tasks}:${sp.total_tasks}`)
    .join("|");

  useEffect(() => {
    isOpen.current = open;
    if (open) void loadTasks();
    return () => {
      isOpen.current = false;
      requestSeq.current += 1;
    };
  }, [open, archiveSummaryKey, loadTasks]);

  const rawGroups = useMemo<ArchiveGroup[]>(() => {
    const groups: ArchiveGroup[] = [];
    for (const space of spaces) {
      const spaceLabel = space.space_id === "default" ? t("默认空间") : space.name;
      const spaceTasks = allTasks.filter((task) => {
        if (task.space_id !== space.space_id) return false;
        return space.archived || task.archived;
      });
      if (!space.archived && spaceTasks.length === 0) continue;
      spaceTasks.sort((a, b) =>
        (b.archived_at ?? b.updated_at).localeCompare(a.archived_at ?? a.updated_at),
      );
      const totalBytes = spaceTasks.reduce(
        (sum, task) => sum + (task.disk_usage?.total_bytes ?? 0),
        0,
      );
      groups.push({ space, spaceLabel, tasks: spaceTasks, totalBytes });
    }
    groups.sort((a, b) => {
      if (a.space.archived !== b.space.archived) return a.space.archived ? -1 : 1;
      return b.space.updated_at.localeCompare(a.space.updated_at);
    });
    return groups;
  }, [spaces, allTasks, t]);

  const filteredGroups = useMemo<ArchiveGroup[]>(() => {
    const q = query.trim().toLowerCase();
    const result: ArchiveGroup[] = [];
    for (const group of rawGroups) {
      if (spaceFilter !== "all" && group.space.space_id !== spaceFilter) continue;
      if (typeFilter === "spaces" && !group.space.archived) continue;

      const candidateTasks =
        typeFilter === "tasks"
          ? group.tasks.filter((task) => task.archived)
          : group.tasks;

      if (typeFilter === "tasks" && candidateTasks.length === 0) continue;

      if (!q) {
        result.push({ ...group, tasks: candidateTasks });
        continue;
      }

      const spaceMatches = group.spaceLabel.toLowerCase().includes(q);
      const matchedTasks = candidateTasks.filter(
        (task) =>
          task.spec.title.toLowerCase().includes(q) ||
          task.spec.goal.toLowerCase().includes(q) ||
          task.effective_cwd.toLowerCase().includes(q),
      );
      if (spaceMatches || matchedTasks.length > 0) {
        result.push({
          ...group,
          tasks: spaceMatches && matchedTasks.length === 0 ? candidateTasks : matchedTasks,
        });
      }
    }
    return result;
  }, [rawGroups, typeFilter, spaceFilter, query]);

  const hasAnyArchived = rawGroups.length > 0;

  const handleRestoreSpace = (space: TaskSpaceSummary, label: string) => {
    void bridge
      .run(
        t("正在恢复空间"),
        "set_task_space_archived",
        { spaceId: space.space_id, archived: false },
        t("已恢复空间「{0}」", label),
      )
      .then(() => void loadTasks());
  };

  const handleTrashSpace = (space: TaskSpaceSummary) => {
    confirm({
      title: trash.confirmSpaceTitle,
      description: trash.confirmSpaceDesc,
      action: trash.moveSystem,
      variant: "danger",
      execute: async () => {
        const res = await bridge.run<PurgeArchivedOutcome>(
          trash.movingStatus,
          "delete_archived_space_to_trash",
          { spaceId: space.space_id, includeUnmergedWorktrees: false },
          undefined,
        );
        if (res.ok) {
          const { deleted_count, skipped_unmerged, freed_bytes } = res.data;
          if (skipped_unmerged > 0) {
            toast.warning(
              t(
                "已清理 {0} 条任务（释放 {1}），已保护跳过 {2} 条含未合并代码副本的任务。",
                deleted_count,
                formatBytes(freed_bytes),
                skipped_unmerged,
              ),
            );
          } else {
            toast.success(trash.purgedSuccess(deleted_count, formatBytes(freed_bytes)));
          }
          await loadTasks();
        }
        return res.ok;
      },
    });
  };

  const handleRestoreTask = (task: TaskDetailView) => {
    void bridge
      .run(
        t("正在还原任务"),
        "set_agent_task_archived",
        { taskId: task.task_id, archived: false },
        t("已还原到任务列表"),
      )
      .then(() => void loadTasks());
  };

  const handleTrashTask = (task: TaskDetailView) => {
    const hasUnmerged = Boolean(task.worktree_branch && !task.worktree_cleaned && task.worktree_has_unmerged);
    confirm({
      title: trash.confirmTaskTitle,
      description: hasUnmerged ? trash.unmergedPatchNote : trash.confirmTaskDesc,
      action: trash.moveSystem,
      variant: "danger",
      execute: async () => {
        const res = await bridge.run<TaskDeleteOutcome>(
          trash.movingStatus,
          "delete_agent_task_to_trash",
          {
            taskId: task.task_id,
            includeWorktree: Boolean(task.worktree_branch && !task.worktree_cleaned),
            forceUnmergedWorktree: hasUnmerged,
          },
          undefined,
        );
        if (res.ok) {
          toast.success(
            res.data.patch_saved
              ? trash.movedWithPatch(formatBytes(res.data.freed_bytes))
              : trash.movedWithBytes(formatBytes(res.data.freed_bytes)),
          );
          await loadTasks();
        }
        return res.ok;
      },
    });
  };

  const handlePurgeAll = () => {
    confirm({
      title: trash.confirmPurgeTitle,
      description: trash.confirmPurgeDesc,
      action: trash.moveSystem,
      variant: "danger",
      execute: async () => {
        const res = await bridge.run<PurgeArchivedOutcome>(
          t("正在清理已归档任务"),
          "purge_archived_agent_tasks",
          { spaceId: null, includeUnmergedWorktrees: false },
          undefined,
        );
        if (res.ok) {
          const { deleted_count, skipped_unmerged, freed_bytes } = res.data;
          if (skipped_unmerged > 0) {
            toast.warning(
              t(
                "已清理 {0} 条任务（释放 {1}），已保护跳过 {2} 条含未合并代码副本的任务。",
                deleted_count,
                formatBytes(freed_bytes),
                skipped_unmerged,
              ),
            );
          } else {
            toast.success(trash.purgedSuccess(deleted_count, formatBytes(freed_bytes)));
          }
          await loadTasks();
        }
        return res.ok;
      },
    });
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        onOpenAutoFocus={(e) => e.preventDefault()}
        className="flex max-h-[84vh] max-w-2xl flex-col gap-0 overflow-hidden rounded-2xl border-border/80 bg-background p-0 shadow-2xl"
      >
        <DialogHeader className="border-b border-border/70 px-5 py-4 pr-12 text-left">
          <DialogTitle className="text-[15px] font-semibold">{t("已归档的协作")}</DialogTitle>
          <DialogDescription className="text-xs leading-relaxed text-muted-foreground">
            {trash.isMac
              ? t("查找已归档的任务空间和任务，可随时恢复到协作列表，或移至系统废纸篓释放空间。")
              : t("查找已归档的任务空间和任务，可随时恢复到协作列表，或移至系统回收站释放空间。")}
          </DialogDescription>
        </DialogHeader>

        {/* 筛选与搜索栏（等高统一：类型 → 空间 → 搜索框 → 刷新） */}
        <div className="flex flex-wrap items-center gap-2 border-b border-border/70 bg-muted/15 px-5 py-3">
          <Select value={typeFilter} onValueChange={(v) => setTypeFilter(v as TypeFilter)}>
            <SelectTrigger className="h-8 w-32 border-border/70 bg-background/70 text-xs">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="all" className="text-xs">{t("全部类型")}</SelectItem>
              <SelectItem value="spaces" className="text-xs">{t("已归档空间")}</SelectItem>
              <SelectItem value="tasks" className="text-xs">{t("单独归档的任务")}</SelectItem>
            </SelectContent>
          </Select>

          <Select value={spaceFilter} onValueChange={setSpaceFilter}>
            <SelectTrigger className="h-8 w-32 border-border/70 bg-background/70 text-xs">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="all" className="text-xs">{t("所有空间")}</SelectItem>
              {rawGroups.map((g) => (
                <SelectItem key={g.space.space_id} value={g.space.space_id} className="text-xs">
                  {g.spaceLabel}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>

          <div className="relative min-w-[180px] flex-1">
            <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
            <Input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={t("搜索已归档的空间或任务…")}
              className="h-8 border-border/70 bg-background/70 pl-8 text-xs"
            />
          </div>
          <Button
            size="sm"
            variant="outline"
            disabled={loading || busy}
            className="h-8 gap-1.5 border-border/70 bg-background/70 px-2.5 text-xs text-muted-foreground hover:text-foreground"
            onClick={() => void loadTasks()}
          >
            <RefreshCw className={loading ? "size-3.5 animate-spin" : "size-3.5"} />
            {t("刷新")}
          </Button>
        </div>

        {/* 归档分组列表 */}
        <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-5 py-4">
          {loading ? (
            <div className="flex flex-1 items-center justify-center py-12 text-xs text-muted-foreground">
              {t("正在加载")}
            </div>
          ) : filteredGroups.length === 0 ? (
            <div className="flex flex-1 flex-col items-center justify-center gap-2 py-12 text-center text-xs text-muted-foreground">
              <Archive className="size-6 opacity-40" />
              <span>
                {hasAnyArchived
                  ? t("没有符合筛选条件的归档记录。")
                  : t("暂无已归档的空间或任务。")}
              </span>
            </div>
          ) : (
            filteredGroups.map((group) => (
              <div
                key={group.space.space_id}
                className="flex shrink-0 flex-col overflow-hidden rounded-xl border border-border/70 bg-card/40"
              >
                {/* 空间分组头 */}
                <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border/60 bg-muted/25 px-3.5 py-2">
                  <div className="flex min-w-0 items-center gap-2">
                    <FolderKanban className="size-3.5 shrink-0 text-muted-foreground" />
                    <span className="truncate text-xs font-medium text-foreground">
                      {group.spaceLabel}
                    </span>
                    <span className="text-[11px] tabular-nums text-muted-foreground/80">
                      {t("{0} 项任务 · {1}", group.tasks.length, formatBytes(group.totalBytes))}
                    </span>
                  </div>
                  {group.space.archived ? (
                    <div className="flex shrink-0 items-center gap-1">
                      <Button
                        size="sm"
                        variant="ghost"
                        disabled={busy}
                        className="h-7 gap-1 px-2 text-xs text-muted-foreground hover:bg-status-error/10 hover:text-status-error"
                        onClick={() => handleTrashSpace(group.space)}
                      >
                        <Trash2 className="size-3" />
                        {trash.moveShort}
                      </Button>
                      <Button
                        size="sm"
                        variant="outline"
                        disabled={busy}
                        className="h-7 border-border/70 bg-background/60 px-2.5 text-xs hover:bg-accent"
                        onClick={() => handleRestoreSpace(group.space, group.spaceLabel)}
                      >
                        {t("恢复空间")}
                      </Button>
                    </div>
                  ) : null}
                </div>

                {/* 空间下的任务行 */}
                {group.tasks.length === 0 ? (
                  <p className="px-3.5 py-3 text-caption text-muted-foreground">
                    {t("此空间下暂无归档任务。")}
                  </p>
                ) : (
                  <div className="flex flex-col divide-y divide-border/50">
                    {group.tasks.map((task) => {
                      const meta = statusMeta(t, task.status);
                      const originLabel =
                        group.space.archived && !task.archived
                          ? t("随空间归档")
                          : t("单独归档");
                      const dateText = formatArchivedDate(task.archived_at ?? task.updated_at);
                      return (
                        <div
                          key={task.task_id}
                          className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5 transition-colors hover:bg-muted/20"
                        >
                          <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                            <div className="flex flex-wrap items-center gap-1.5">
                              <span className="truncate text-xs font-medium text-foreground">
                                {task.spec.title}
                              </span>
                              {task.worktree_has_unmerged ? (
                                <Badge variant="warning" className="px-1.5 py-0 text-[10px]">
                                  {t("含未合并改动")}
                                </Badge>
                              ) : null}
                            </div>
                            <span className="text-[11px] tabular-nums text-muted-foreground/80">
                              {`${dateText} · ${meta.label} · ${originLabel} · ${formatBytes(task.disk_usage.total_bytes)}`}
                            </span>
                          </div>

                          <div className="flex shrink-0 items-center gap-1">
                            <Button
                              size="sm"
                              variant="ghost"
                              disabled={busy}
                              className="h-7 gap-1 px-2 text-xs text-muted-foreground hover:bg-status-error/10 hover:text-status-error"
                              onClick={() => handleTrashTask(task)}
                            >
                              <Trash2 className="size-3" />
                              {trash.moveShort}
                            </Button>
                            <Button
                              size="sm"
                              variant="outline"
                              disabled={busy}
                              className="h-7 border-border/70 bg-background/60 px-2.5 text-xs hover:bg-accent"
                              onClick={() => handleRestoreTask(task)}
                            >
                              {t("取消归档")}
                            </Button>
                          </div>
                        </div>
                      );
                    })}
                  </div>
                )}
              </div>
            ))
          )}
        </div>

        {/* 底部操作栏 */}
        <div className="flex flex-wrap items-center justify-between gap-3 border-t border-border/70 bg-muted/15 px-5 py-3">
          <span className="text-caption text-muted-foreground">{trash.archiveFooterHint}</span>
          <div className="flex shrink-0 items-center gap-2">
            <Button
              size="sm"
              variant="ghost"
              disabled={busy || loading || !hasAnyArchived}
              className="h-8 gap-1.5 px-2.5 text-xs text-status-error hover:bg-status-error/10 hover:text-status-error"
              onClick={handlePurgeAll}
            >
              <Trash2 className="size-3.5" />
              {trash.moveAllShort}
            </Button>
            <Button
              size="sm"
              variant="outline"
              className="h-8 border-border/70 bg-background/70 px-3 text-xs"
              onClick={() => onOpenChange(false)}
            >
              {t("关闭")}
            </Button>
          </div>
        </div>
      </DialogContent>
    </Dialog>
  );
}
