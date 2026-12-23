import { useEffect, useRef, useState } from "react";
import { useServerTime } from "./grant-time";
import { Check, Clock, Copy, Folder, Square, Terminal } from "lucide-react";
import { toast } from "sonner";
import { useLanguage } from "@/lib/i18n";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { AppTooltip } from "@/components/ui/tooltip";
import type { BridgeModel, TimedGrantView } from "@/lib/use-bridge";

function formatElapsed(ms: number) {
  const totalSec = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(totalSec / 3600);
  const m = Math.floor((totalSec % 3600) / 60);
  const s = totalSec % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${pad(h)}:${pad(m)}:${pad(s)}` : `${pad(m)}:${pad(s)}`;
}

export default function RunningJobsPopover({
  grant,
  busy,
  bridge,
}: {
  grant: TimedGrantView;
  busy: boolean;
  bridge: BridgeModel;
}) {
  const { t } = useLanguage();
  const [open, setOpen] = useState(false);
  const now = useServerTime(bridge.snapshot, open);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const closeTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  const clearCloseTimer = () => {
    if (closeTimer.current) {
      clearTimeout(closeTimer.current);
      closeTimer.current = null;
    }
  };

  const openOnHover = () => {
    clearCloseTimer();
    setOpen(true);
  };

  const scheduleClose = () => {
    clearCloseTimer();
    closeTimer.current = setTimeout(() => {
      setOpen(false);
    }, 180);
  };

  useEffect(() => () => clearCloseTimer(), []);

  useEffect(() => {
    if (!copiedId) return;
    const timer = setTimeout(() => setCopiedId(null), 1800);
    return () => clearTimeout(timer);
  }, [copiedId]);

  const items = grant.running_job_items?.length
    ? grant.running_job_items
    : grant.running_preview
      ? [{ job_id: "", command: grant.running_preview, workspace_path: "", started_at_ms: 0 }]
      : [];

  const copyCommand = async (id: string, command: string) => {
    try {
      await navigator.clipboard.writeText(command);
      setCopiedId(id || command);
      toast.success(t("已复制命令"));
    } catch {
      toast.error(t("复制失败，请手动选择复制。"));
    }
  };

  const abortSingle = async (jobId: string) => {
    if (!jobId || busy) return;
    const res = await bridge.run<boolean>(
      t("正在中止命令"),
      "abort_exec_job",
      { jobId },
    );
    if (res.ok && res.data) {
      toast.success(t("已中止该运行中命令"));
    }
  };

  const abortAll = async () => {
    if (busy) return;
    const res = await bridge.run<number>(
      t("正在中止命令"),
      "abort_running_exec_jobs",
      { tokenId: grant.token_id },
    );
    if (res.ok) {
      toast.success(t("已中止 {0} 个运行中命令", res.data));
      setOpen(false);
    }
  };

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          onMouseEnter={openOnHover}
          onMouseLeave={scheduleClose}
          className={`group inline-flex shrink-0 cursor-pointer items-center gap-1.5 font-sans text-xs transition-colors focus-visible:outline-none ${
            open ? "text-foreground" : "text-muted-foreground hover:text-foreground"
          }`}
        >
          <span className="size-1.5 shrink-0 rounded-full bg-status-success" aria-hidden="true" />
          <span
            className={`border-b pb-px leading-4 tabular-nums transition-colors ${
              open
                ? "border-foreground"
                : "border-muted-foreground/70 group-hover:border-foreground"
            }`}
          >
            {t("{0} 个命令执行中", grant.running_jobs)}
          </span>
        </button>
      </PopoverTrigger>
      <PopoverContent
        align="end"
        sideOffset={8}
        onMouseEnter={openOnHover}
        onMouseLeave={scheduleClose}
        onOpenAutoFocus={(event) => event.preventDefault()}
        className="w-[460px] max-w-[calc(100vw-2rem)] p-3.5"
      >
        <div className="flex flex-col gap-3">
          <div className="flex items-center justify-between gap-2">
            <div className="flex min-w-0 items-center gap-1.5">
              <Terminal className="size-3.5 shrink-0 text-warning-foreground" aria-hidden="true" />
              <span className="truncate text-[13px] font-medium text-foreground">
                {t("正在执行的命令")}
              </span>
            </div>
            <button
              type="button"
              disabled={busy}
              onClick={() => void abortAll()}
              className="shrink-0 cursor-pointer rounded-md px-1.5 py-0.5 text-xs font-medium text-status-error transition-colors hover:bg-danger-surface/60 disabled:pointer-events-none disabled:opacity-50"
            >
              {t("中止全部 ({0})", grant.running_jobs)}
            </button>
          </div>

          <div className="flex max-h-72 flex-col gap-2 overflow-y-auto pr-0.5">
            {items.map((job, idx) => {
              const key = job.job_id || `${idx}:${job.command}`;
              const isCopied = copiedId === (job.job_id || job.command);
              return (
                <div
                  key={key}
                  className="flex flex-col gap-2 rounded-lg border border-border bg-muted/70 px-3 py-2.5"
                >
                  <div className="flex items-start justify-between gap-2">
                    <div className="min-w-0 flex-1 break-all font-mono text-xs leading-[18px] text-foreground">
                      {job.command}
                    </div>
                    <div className="flex shrink-0 items-center gap-1">
                      <button
                        type="button"
                        aria-label={isCopied ? t("已复制") : t("复制命令")}
                        onClick={() => void copyCommand(job.job_id, job.command)}
                        className="inline-flex size-6 cursor-pointer items-center justify-center rounded-md bg-accent/55 text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                      >
                        {isCopied ? <Check className="size-3.5 text-status-success" /> : <Copy className="size-3.5" />}
                      </button>
                      {job.job_id ? (
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => void abortSingle(job.job_id)}
                          className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md border border-danger-border bg-danger-surface px-2 text-[11px] font-medium text-danger-foreground transition-colors hover:bg-danger-surface-hover hover:text-banner-full-fg disabled:pointer-events-none disabled:opacity-45"
                        >
                          <Square className="size-2.5 fill-current" aria-hidden="true" />
                          <span>{t("中止")}</span>
                        </button>
                      ) : null}
                    </div>
                  </div>
                  {(job.workspace_path || job.started_at_ms > 0) ? (
                    <div className="flex flex-wrap items-center gap-3 font-mono text-[11px] text-muted-foreground">
                      {job.workspace_path ? (
                        <AppTooltip content={job.workspace_path} className="max-w-sm break-all">
                          <span className="inline-flex min-w-0 max-w-full items-center gap-1.5">
                            <Folder className="size-3 shrink-0" aria-hidden="true" />
                            <span className="truncate">{job.workspace_path}</span>
                          </span>
                        </AppTooltip>
                      ) : null}
                      {job.started_at_ms > 0 ? (
                        <span className="inline-flex shrink-0 items-center gap-1.5 tabular-nums">
                          <Clock className="size-3 shrink-0" aria-hidden="true" />
                          <span>{t("已运行 {0}", formatElapsed(now - job.started_at_ms))}</span>
                        </span>
                      ) : null}
                    </div>
                  ) : null}
                </div>
              );
            })}
          </div>
        </div>
      </PopoverContent>
    </Popover>
  );
}
