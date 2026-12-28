import { useEffect, useState } from "react";
import { AlertTriangle, CheckCircle2, Copy, Info, RefreshCw, ShieldCheck } from "lucide-react";
import { toast } from "sonner";
import { useLanguage } from "@/lib/i18n";
import { CopyLabel } from "@/components/copy-label";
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
import type { MeshAuditReport } from "@/lib/use-bridge";

export default function TailscaleMeshAuditDialog({
  open,
  onOpenChange,
  report,
  running,
  onRerun,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  report: MeshAuditReport | null;
  running: boolean;
  onRerun: () => void;
}) {
  const { t } = useLanguage();
  const [copiedIndex, setCopiedIndex] = useState<number | null>(null);

  useEffect(() => {
    if (!open) setCopiedIndex(null);
  }, [open]);

  const copyCommand = async (command: string, index: number) => {
    try {
      await navigator.clipboard.writeText(command);
      setCopiedIndex(index);
      toast.success(t("命令已复制"));
      window.setTimeout(() => setCopiedIndex((prev) => (prev === index ? null : prev)), 2000);
    } catch {
      toast.error(t("复制失败，请手动选中复制。"));
    }
  };

  const severityMeta = report?.severity === "warning"
    ? { variant: "warning" as const, label: t("发现待核对项") }
    : report?.severity === "info"
      ? { variant: "outline" as const, label: t("建议留意") }
      : { variant: "secondary" as const, label: t("状态良好") };

  const tailscaleStateLabel = !report
    ? ""
    : !report.tailscale_installed
      ? t("Tailscale 未安装")
      : report.tailscale_running
        ? t("Tailscale 运行中")
        : t("Tailscale 未运行");

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[85vh] overflow-hidden sm:max-w-xl">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <ShieldCheck className="size-4 shrink-0 text-foreground/85" />
            <span>{t("组网只读自查")}</span>
          </DialogTitle>
          <DialogDescription>
            {t("本自查全程只读，不会修改你的系统防火墙或共享设置。")}
          </DialogDescription>
        </DialogHeader>

        <div className="flex max-h-[58vh] flex-col gap-4 overflow-y-auto pr-1">
          {report ? (
            <>
              <div className="flex flex-wrap items-center gap-2">
                <Badge variant={severityMeta.variant}>{severityMeta.label}</Badge>
                <Badge variant="outline">{tailscaleStateLabel}</Badge>
                <Badge variant="outline">{report.exposure_mode}</Badge>
                <Badge variant="outline">{t("{0} 台同网设备", report.peer_count)}</Badge>
              </div>

              {report.health_warnings.length > 0 ? (
                <div className="flex flex-col gap-1.5 rounded-lg border border-status-warning/45 bg-banner-sandbox-bg/25 px-3 py-2.5 text-xs">
                  <div className="flex items-center gap-1.5 font-medium text-status-warning">
                    <AlertTriangle className="size-3.5 shrink-0" />
                    <span>{t("Tailscale 健康提示")}</span>
                  </div>
                  <ul className="list-disc space-y-1 pl-5 text-caption text-muted-foreground">
                    {report.health_warnings.map((warning, index) => (
                      <li key={index} className="break-words">{warning}</li>
                    ))}
                  </ul>
                </div>
              ) : null}

              <div className="flex flex-col gap-2">
                <h4 className="text-xs font-medium text-foreground">
                  {t("高风险共享与远程端口")}
                </h4>
                {report.port_scan_coverage === "failed" ? (
                  <div className="flex items-center gap-2 rounded-lg border border-status-warning/45 bg-banner-sandbox-bg/25 px-3 py-2 text-xs text-status-warning">
                    <AlertTriangle className="size-3.5 shrink-0" />
                    <span>{t("未能读取本机监听端口列表，无法确认端口暴露情况，请稍后重试。")}</span>
                  </div>
                ) : report.risky_ports.length === 0 && report.port_scan_coverage === "partial" ? (
                  <div className="flex items-center gap-2 rounded-lg border border-status-warning/45 bg-banner-sandbox-bg/25 px-3 py-2 text-xs text-status-warning">
                    <AlertTriangle className="size-3.5 shrink-0" />
                    <span>{t("仅完成部分协议族端口检查，其余协议未能读取，无法确认全部端口状态。")}</span>
                  </div>
                ) : report.risky_ports.length === 0 ? (
                  <div className="flex items-center gap-2 rounded-lg border border-border bg-muted/25 px-3 py-2 text-xs text-muted-foreground">
                    <CheckCircle2 className="size-3.5 shrink-0 text-status-success" />
                    <span>{t("未发现暴露在非回环地址的高风险共享或远程端口")}</span>
                  </div>
                ) : (
                  <div className="flex flex-col gap-1.5">
                    {report.port_scan_coverage === "partial" ? (
                      <div className="flex items-center gap-2 rounded-lg border border-status-warning/45 bg-banner-sandbox-bg/25 px-3 py-2 text-xs text-status-warning">
                        <AlertTriangle className="size-3.5 shrink-0" />
                        <span>{t("部分协议族端口检查未能完成，以下列表可能不完整。")}</span>
                      </div>
                    ) : null}
                    {report.risky_ports.map((item) => (
                      <div
                        key={`${item.service}:${item.port}:${item.bind_summary}`}
                        className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-status-warning/40 bg-banner-sandbox-bg/20 px-3 py-2 text-xs"
                      >
                        <div className="flex items-center gap-2">
                          <AlertTriangle className="size-3.5 shrink-0 text-status-warning" />
                          <span className="font-medium text-foreground">{item.service}</span>
                          <span className="font-mono text-caption text-muted-foreground">:{item.port}</span>
                        </div>
                        <span className="font-mono text-caption text-muted-foreground">
                          {item.bind_summary}
                        </span>
                      </div>
                    ))}
                  </div>
                )}
              </div>

              {report.hints.length > 0 ? (
                <div className="flex flex-col gap-2">
                  <h4 className="flex items-center gap-1.5 text-xs font-medium text-foreground">
                    <Info className="size-3.5 text-muted-foreground" />
                    <span>{t("参考排查与收紧命令")}</span>
                  </h4>
                  <div className="flex flex-col gap-2">
                    {report.hints.map((hint, index) => (
                      <div
                        key={`${hint.title}-${index}`}
                        className="flex flex-col gap-1.5 rounded-lg border border-border bg-muted/20 p-3 text-xs"
                      >
                        <div className="flex items-start justify-between gap-2">
                          <div className="min-w-0 flex-1">
                            <p className="font-medium text-foreground">{hint.title}</p>
                            <p className="mt-0.5 text-caption text-muted-foreground">{hint.description}</p>
                          </div>
                          <Button
                            type="button"
                            size="sm"
                            variant="outline"
                            className="h-7 shrink-0 px-2 text-xs"
                            onClick={() => void copyCommand(hint.command, index)}
                          >
                            <CopyLabel
                              copied={copiedIndex === index}
                              icon={<Copy className="size-3 shrink-0" />}
                              label={t("复制")}
                              copiedLabel={t("已复制")}
                            />
                          </Button>
                        </div>
                        <pre className="overflow-x-auto rounded-md border border-border/70 bg-background/70 px-2.5 py-2 font-mono text-[11px] leading-relaxed text-foreground/90">
                          {hint.command}
                        </pre>
                      </div>
                    ))}
                  </div>
                </div>
              ) : null}
            </>
          ) : (
            <p className="py-4 text-center text-xs text-muted-foreground">
              {running ? t("正在执行组网只读自查…") : t("暂无自查结果")}
            </p>
          )}
        </div>

        <DialogFooter className="gap-2 sm:justify-between">
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={running}
            onClick={onRerun}
          >
            <RefreshCw data-icon="inline-start" className={running ? "size-3.5 animate-spin" : "size-3.5"} />
            {running ? t("正在自查…") : t("重新自查")}
          </Button>
          <Button type="button" size="sm" onClick={() => onOpenChange(false)}>
            {t("关闭")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
