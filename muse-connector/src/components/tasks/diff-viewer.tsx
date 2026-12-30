import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import {
  AlertTriangle,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  FileDiff,
  RefreshCw,
} from "lucide-react";
import { useLanguage } from "@/lib/i18n";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { ScrollArea } from "@/components/ui/scroll-area";
import { AppTooltip } from "@/components/ui/tooltip";
import type { TaskFileDiff } from "@/lib/use-bridge";
import { cn } from "@/lib/utils";

const COMPACT_PREVIEW_COUNT = 3;

function splitFilePath(fullPath: string): { dir: string; file: string } {
  const normalized = fullPath.replace(/\\/g, "/");
  const idx = normalized.lastIndexOf("/");
  if (idx < 0) return { dir: "", file: normalized };
  return {
    dir: normalized.slice(0, idx + 1),
    file: normalized.slice(idx + 1),
  };
}

function renderDiffLines(patch: string) {
  const lines = patch.replace(/\r\n/g, "\n").split("\n");
  return lines.map((line, idx) => {
    const isAdd = line.startsWith("+") && !line.startsWith("+++ ");
    const isDel = line.startsWith("-") && !line.startsWith("--- ");
    const isHunk = line.startsWith("@@");
    const isHeader =
      line.startsWith("diff --git") ||
      line.startsWith("index ") ||
      line.startsWith("--- ") ||
      line.startsWith("+++ ") ||
      line.startsWith("new file") ||
      line.startsWith("deleted file");

    return (
      <div
        key={idx}
        className={cn(
          "px-3 font-mono text-[11px] leading-5 whitespace-pre",
          isAdd && "bg-status-success/12 text-status-success",
          isDel && "bg-status-error/12 text-status-error",
          isHunk && "bg-muted/70 text-link-accent",
          isHeader && "text-muted-foreground/80",
          !isAdd && !isDel && !isHunk && !isHeader && "text-foreground/85",
        )}
      >
        {line || " "}
      </div>
    );
  });
}

export function DiffViewer({
  taskId,
  revision,
  changedFiles,
  sensitivePaths,
  outOfScopePaths,
  diffStat,
  worktreeCleaned,
  branch,
  baseCommit,
  headCommit,
}: {
  taskId: string;
  revision: number;
  changedFiles: string[];
  sensitivePaths: string[];
  outOfScopePaths: string[];
  diffStat: string;
  worktreeCleaned: boolean;
  branch?: string | null;
  baseCommit?: string | null;
  headCommit?: string | null;
}) {
  const { t, diagnostic } = useLanguage();
  const [diffs, setDiffs] = useState<TaskFileDiff[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [showAllFiles, setShowAllFiles] = useState(false);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const reqSeqRef = useRef(0);

  const sensitiveSet = useMemo(() => new Set(sensitivePaths), [sensitivePaths]);
  const outOfScopeSet = useMemo(() => new Set(outOfScopePaths), [outOfScopePaths]);
  const flaggedSet = useMemo(
    () => new Set([...sensitivePaths, ...outOfScopePaths]),
    [sensitivePaths, outOfScopePaths],
  );

  const loadDiffs = useCallback(async () => {
    const seq = ++reqSeqRef.current;
    if (!isTauri() || changedFiles.length === 0 || worktreeCleaned) {
      setDiffs([]);
      setError(null);
      setLoading(false);
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const items = await invoke<TaskFileDiff[]>("get_agent_task_diff", { taskId });
      if (seq !== reqSeqRef.current) return;
      setDiffs(items);
    } catch (err) {
      if (seq !== reqSeqRef.current) return;
      setError(diagnostic(err instanceof Error ? err.message : String(err)));
    } finally {
      if (seq === reqSeqRef.current) setLoading(false);
    }
  }, [taskId, changedFiles.length, worktreeCleaned, diagnostic]);

  useEffect(() => {
    setDiffs(null);
    setExpanded({});
    setShowAllFiles(false);
    setDialogOpen(false);
    setError(null);
    void loadDiffs();
  }, [loadDiffs, revision]);

  // Build unified file list sorted with flagged (out-of-scope / sensitive) files first.
  const orderedFiles = useMemo(() => {
    const byPath = new Map((diffs ?? []).map((d) => [d.path, d]));
    const sourceList: TaskFileDiff[] =
      diffs && diffs.length > 0
        ? diffs
        : changedFiles.map((path) => {
            const existing = byPath.get(path);
            return (
              existing ?? {
                path,
                status: "modified",
                additions: 0,
                deletions: 0,
                patch: "",
                truncated: false,
              }
            );
          });
    return [...sourceList].sort((a, b) => {
      const rank = (p: string) =>
        sensitiveSet.has(p) ? 0 : outOfScopeSet.has(p) ? 1 : 2;
      return rank(a.path) - rank(b.path);
    });
  }, [diffs, changedFiles, sensitiveSet, outOfScopeSet]);

  const totals = useMemo(() => {
    let additions = 0;
    let deletions = 0;
    let hasStats = false;
    for (const item of orderedFiles) {
      if (item.additions > 0 || item.deletions > 0) {
        additions += item.additions;
        deletions += item.deletions;
        hasStats = true;
      }
    }
    return { additions, deletions, hasStats };
  }, [orderedFiles]);

  const sensitiveCount = useMemo(
    () => orderedFiles.filter((f) => sensitiveSet.has(f.path)).length,
    [orderedFiles, sensitiveSet],
  );
  const outOfScopeOnlyCount = useMemo(
    () =>
      orderedFiles.filter((f) => !sensitiveSet.has(f.path) && outOfScopeSet.has(f.path)).length,
    [orderedFiles, sensitiveSet, outOfScopeSet],
  );

  const openDiffDialog = (focusPath?: string) => {
    const next: Record<string, boolean> = {};
    if (focusPath) {
      next[focusPath] = true;
    } else {
      let opened = 0;
      for (const item of orderedFiles) {
        if (flaggedSet.has(item.path)) {
          next[item.path] = true;
          opened += 1;
        }
      }
      if (opened === 0 && orderedFiles.length > 0) {
        next[orderedFiles[0].path] = true;
      }
    }
    setExpanded(next);
    setDialogOpen(true);
  };

  if (changedFiles.length === 0) {
    return <span className="text-xs text-muted-foreground">{t("未检测到仓库文件改动")}</span>;
  }

  if (worktreeCleaned) {
    return (
      <div className="flex flex-col gap-1.5">
        <div className="flex flex-wrap gap-1">
          {changedFiles.map((f) => (
            <code key={f} className="rounded bg-muted px-1.5 py-0.5 font-mono text-[11px]">
              {f}
            </code>
          ))}
        </div>
        {diffStat ? (
          <pre className="max-h-36 overflow-auto rounded bg-muted/50 p-2 font-mono text-[11px] text-muted-foreground">
            {diffStat}
          </pre>
        ) : null}
        <span className="text-caption text-muted-foreground">
          {t("隔离副本已清理，仅保留变更摘要。")}
        </span>
      </div>
    );
  }

  const visibleFiles = showAllFiles
    ? orderedFiles
    : orderedFiles.slice(0, COMPACT_PREVIEW_COUNT);
  const hiddenCount = Math.max(0, orderedFiles.length - COMPACT_PREVIEW_COUNT);
  const allDialogExpanded =
    orderedFiles.length > 0 && orderedFiles.every((item) => expanded[item.path]);

  return (
    <>
      <div className="overflow-hidden rounded-[10px] border border-border/80 bg-background/50">
        {/* 顶栏：Codex 风格紧凑文件数 + 总增删行数 + 「查看变更」弹窗入口 */}
        <div className="flex items-center justify-between gap-3 border-b border-border/70 px-3 py-2.5">
          <div className="flex min-w-0 items-center gap-2.5">
            <div className="flex size-8 shrink-0 items-center justify-center rounded-md border border-border/80 bg-muted/45 text-muted-foreground">
              <FileDiff className="size-4" />
            </div>
            <div className="flex min-w-0 flex-col gap-0.5">
              <div className="flex flex-wrap items-center gap-1.5">
                <span className="text-xs font-medium text-foreground">
                  {t("已编辑 {0} 个文件", orderedFiles.length)}
                </span>
                {sensitiveCount > 0 ? (
                  <Badge variant="danger" className="px-1.5 py-0 text-[10px] leading-4">
                    {t("敏感")}
                  </Badge>
                ) : null}
                {outOfScopeOnlyCount > 0 ? (
                  <Badge variant="warning" className="px-1.5 py-0 text-[10px] leading-4">
                    {t("越界")}
                  </Badge>
                ) : null}
              </div>
              <div className="flex items-center gap-1.5 font-mono text-[11px] leading-4 tabular-nums">
                {totals.hasStats ? (
                  <>
                    <span className="text-status-success">+{totals.additions}</span>
                    <span className="text-status-error">-{totals.deletions}</span>
                  </>
                ) : loading ? (
                  <span className="font-sans text-muted-foreground">{t("正在读取差异…")}</span>
                ) : (
                  <span className="font-sans text-muted-foreground">{t("点击查看行级代码差异")}</span>
                )}
              </div>
            </div>
          </div>

          <div className="flex shrink-0 items-center gap-1">
            <AppTooltip content={t("刷新")}>
              <Button
                size="sm"
                variant="ghost"
                aria-label={t("刷新")}
                disabled={loading}
                onClick={() => void loadDiffs()}
                className="size-7 rounded-md p-0 text-muted-foreground hover:text-foreground"
              >
                <RefreshCw className={cn("size-3.5", loading && "animate-spin")} />
              </Button>
            </AppTooltip>
            <Button
              size="sm"
              variant="outline"
              onClick={() => openDiffDialog()}
              className="h-7 rounded-md px-2.5 text-xs font-medium"
            >
              {t("查看变更")}
            </Button>
          </div>
        </div>

        {error ? (
          <p className="border-b border-border/60 px-3 py-1.5 text-caption text-status-error">
            {error}
          </p>
        ) : null}

        {/* 紧凑文件清单（默认最多展示前 3 项，点击任意文件直达对应 Diff 弹窗） */}
        <div className="divide-y divide-border/50">
          {visibleFiles.map((item) => {
            const { dir, file } = splitFilePath(item.path);
            return (
              <button
                key={item.path}
                type="button"
                onClick={() => openDiffDialog(item.path)}
                className="flex w-full cursor-pointer items-center justify-between gap-3 px-3 py-2 text-left text-xs transition-colors hover:bg-muted/35 focus-visible:bg-muted/40 focus-visible:outline-none"
              >
                <span className="min-w-0 flex-1 truncate font-mono">
                  {dir ? <span className="text-muted-foreground">{dir}</span> : null}
                  <span className="font-medium text-foreground">{file}</span>
                </span>
                <span className="inline-flex shrink-0 items-center gap-1.5 font-mono text-[11px] tabular-nums">
                  {item.status === "binary" ? (
                    <Badge variant="outline" className="px-1.5 py-0 text-[10px]">
                      {t("二进制")}
                    </Badge>
                  ) : item.additions > 0 || item.deletions > 0 ? (
                    <>
                      {item.additions > 0 ? (
                        <span className="text-status-success">+{item.additions}</span>
                      ) : null}
                      {item.deletions > 0 ? (
                        <span className="text-status-error">-{item.deletions}</span>
                      ) : null}
                    </>
                  ) : (
                    <ChevronRight className="size-3.5 text-muted-foreground" />
                  )}
                </span>
              </button>
            );
          })}
        </div>

        {/* 超过 3 个文件时的展开/收起底栏 */}
        {hiddenCount > 0 ? (
          <button
            type="button"
            onClick={() => setShowAllFiles((prev) => !prev)}
            className="flex w-full cursor-pointer items-center gap-1.5 border-t border-border/70 px-3 py-2 text-xs text-muted-foreground transition-colors hover:bg-muted/35 hover:text-foreground"
          >
            <span>
              {showAllFiles
                ? t("收起部分文件")
                : t("再显示 {0} 个文件", hiddenCount)}
            </span>
            {showAllFiles ? (
              <ChevronUp className="size-3.5" />
            ) : (
              <ChevronDown className="size-3.5" />
            )}
          </button>
        ) : null}
      </div>

      {/* 大尺寸代码变更审阅弹窗 */}
      <Dialog open={dialogOpen} onOpenChange={setDialogOpen}>
        <DialogContent className="flex h-[82vh] max-h-[82vh] w-[calc(100%-2rem)] max-w-4xl flex-col gap-0 overflow-hidden p-0 sm:max-w-4xl">
          <DialogHeader className="shrink-0 border-b border-border bg-surface-rail px-5 py-3.5 pr-12">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex min-w-0 flex-col gap-1">
                <div className="flex flex-wrap items-center gap-2">
                  <DialogTitle className="text-sm font-semibold">
                    {t("代码变更明细（共 {0} 个文件）", orderedFiles.length)}
                  </DialogTitle>
                  {totals.hasStats ? (
                    <span className="inline-flex items-center gap-1.5 font-mono text-xs tabular-nums">
                      <span className="text-status-success">+{totals.additions}</span>
                      <span className="text-status-error">-{totals.deletions}</span>
                    </span>
                  ) : null}
                </div>
                {branch || baseCommit || headCommit ? (
                  <span className="truncate font-mono text-[11px] text-muted-foreground">
                    {branch ?? "HEAD"} · {baseCommit ?? "?"} → {headCommit ?? "?"}
                  </span>
                ) : null}
              </div>

              <div className="flex shrink-0 items-center gap-1.5">
                {orderedFiles.length > 1 ? (
                  <Button
                    size="sm"
                    variant="ghost"
                    className="h-7 px-2.5 text-xs text-muted-foreground hover:text-foreground"
                    onClick={() => {
                      const next: Record<string, boolean> = {};
                      for (const item of orderedFiles) {
                        next[item.path] = !allDialogExpanded;
                      }
                      setExpanded(next);
                    }}
                  >
                    {allDialogExpanded ? t("全部收起") : t("全部展开")}
                  </Button>
                ) : null}
                <Button
                  size="sm"
                  variant="ghost"
                  className="h-7 gap-1 px-2.5 text-xs text-muted-foreground hover:text-foreground"
                  disabled={loading}
                  onClick={() => void loadDiffs()}
                >
                  <RefreshCw className={cn("size-3", loading && "animate-spin")} />
                  {t("刷新")}
                </Button>
              </div>
            </div>
          </DialogHeader>

          <ScrollArea className="min-h-0 flex-1 bg-surface-rail [&>[data-slot=scroll-area-viewport]>div]:!block">
            <div className="flex min-w-0 flex-col gap-2.5 p-4">
              {error ? (
                <p className="text-xs text-status-error">{error}</p>
              ) : null}

              {orderedFiles.map((item) => {
                const open = Boolean(expanded[item.path]);
                const isSensitive = sensitiveSet.has(item.path);
                const isOutOfScope = !isSensitive && outOfScopeSet.has(item.path);
                const { dir, file } = splitFilePath(item.path);
                return (
                  <div
                    key={item.path}
                    className="overflow-hidden rounded-lg border border-border"
                  >
                    <button
                      type="button"
                      onClick={() =>
                        setExpanded((prev) => ({ ...prev, [item.path]: !prev[item.path] }))
                      }
                      className="flex w-full cursor-pointer items-center justify-between gap-2 bg-muted/35 px-3 py-2 text-left text-xs transition-colors hover:bg-muted/60"
                    >
                      <span className="inline-flex min-w-0 flex-1 items-center gap-1.5 font-mono">
                        {open ? (
                          <ChevronDown className="size-3.5 shrink-0 text-muted-foreground" />
                        ) : (
                          <ChevronRight className="size-3.5 shrink-0 text-muted-foreground" />
                        )}
                        <span className="truncate">
                          {dir ? <span className="text-muted-foreground">{dir}</span> : null}
                          <span className="font-medium text-foreground">{file}</span>
                        </span>
                        {isSensitive ? (
                          <Badge variant="danger" className="gap-0.5 px-1 py-0 text-[10px]">
                            <AlertTriangle className="size-3" />
                            {t("敏感")}
                          </Badge>
                        ) : isOutOfScope ? (
                          <Badge variant="warning" className="gap-0.5 px-1 py-0 text-[10px]">
                            <AlertTriangle className="size-3" />
                            {t("越界")}
                          </Badge>
                        ) : null}
                      </span>
                      <span className="inline-flex shrink-0 items-center gap-1.5 font-mono text-[11px] tabular-nums">
                        {item.status === "binary" ? (
                          <Badge variant="outline" className="px-1.5 py-0 text-[10px]">
                            {t("二进制")}
                          </Badge>
                        ) : (
                          <>
                            {item.additions > 0 ? (
                              <span className="text-status-success">+{item.additions}</span>
                            ) : null}
                            {item.deletions > 0 ? (
                              <span className="text-status-error">-{item.deletions}</span>
                            ) : null}
                          </>
                        )}
                      </span>
                    </button>

                    {open ? (
                      <div className="border-t border-border bg-background/80">
                        {item.status === "binary" ? (
                          <div className="px-3 py-2.5 text-caption text-muted-foreground">
                            {t("二进制文件，不支持文本 Diff 预览。")}
                          </div>
                        ) : item.patch ? (
                          <>
                            <div className="overflow-x-auto py-1.5">
                              {renderDiffLines(item.patch)}
                            </div>
                            {item.truncated ? (
                              <div className="border-t border-border bg-muted/30 px-3 py-1.5 text-[11px] text-muted-foreground">
                                {t("文件变更较大，此处仅展示前 64 KiB 预览。")}
                              </div>
                            ) : null}
                          </>
                        ) : (
                          <div className="px-3 py-2.5 text-caption text-muted-foreground">
                            {t("暂无可展示的行级差异。")}
                          </div>
                        )}
                      </div>
                    ) : null}
                  </div>
                );
              })}

              {orderedFiles.length === 0 && !loading && diffStat ? (
                <pre className="overflow-auto rounded-lg border border-border bg-muted/40 p-3 font-mono text-[11px] text-muted-foreground">
                  {diffStat}
                </pre>
              ) : null}
            </div>
          </ScrollArea>
        </DialogContent>
      </Dialog>
    </>
  );
}
