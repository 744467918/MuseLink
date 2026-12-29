import { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Copy,
  ExternalLink,
  Info,
  RefreshCw,
  ShieldCheck,
} from "lucide-react";
import { toast } from "sonner";
import { useLanguage, type Translate } from "@/lib/i18n";
import { CopyLabel } from "@/components/copy-label";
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
import { cn } from "@/lib/utils";

interface GroupedPort {
  service: string;
  port: number;
  binds: string[];
}

function describePort(port: number, service: string, t: Translate) {
  switch (port) {
    case 445:
      return {
        title: t("系统文件共享"),
        summary: t("同网设备可能尝试访问本机共享文件夹；不需要时可在系统设置中关闭文件共享。"),
      };
    case 3389:
      return {
        title: t("远程桌面"),
        summary: t("同网设备可尝试连接本机远程桌面；不需要时建议在系统设置中关闭。"),
      };
    case 22:
      return {
        title: t("远程登录（SSH）"),
        summary: t("同网设备可尝试登录本机终端；不需要时建议停用 SSH 服务或限制访问。"),
      };
    case 5900:
      return {
        title: t("屏幕共享（VNC）"),
        summary: t("同网设备可尝试远程查看或控制屏幕；不需要时建议关闭屏幕共享。"),
      };
    default:
      return {
        title: service,
        summary: "",
      };
  }
}

function actionForPort(
  port: number,
  platform: string,
  t: Translate,
): { key: "os_sharing_settings" | "os_remote_desktop_settings"; label: string } | null {
  if (platform === "windows") {
    if (port === 445) {
      return { key: "os_sharing_settings", label: t("打开系统共享设置") };
    }
    if (port === 3389) {
      return { key: "os_remote_desktop_settings", label: t("打开远程桌面设置") };
    }
  }
  if (platform === "macos" && (port === 445 || port === 22 || port === 5900)) {
    return { key: "os_sharing_settings", label: t("打开系统共享设置") };
  }
  return null;
}

export default function TailscaleMeshAuditDialog({
  open,
  onOpenChange,
  report,
  running,
  onRerun,
  onOpenTool,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  report: MeshAuditReport | null;
  running: boolean;
  onRerun: () => void;
  onOpenTool?: (tool: "os_sharing_settings" | "os_remote_desktop_settings" | "tailscale_acls") => void;
}) {
  const { t } = useLanguage();
  const [copiedIndex, setCopiedIndex] = useState<number | null>(null);
  const [commandsOpen, setCommandsOpen] = useState(false);

  useEffect(() => {
    if (!open) {
      setCopiedIndex(null);
      setCommandsOpen(false);
    }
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

  const groupedPorts = useMemo<GroupedPort[]>(() => {
    if (!report) return [];
    const map = new Map<string, GroupedPort>();
    for (const item of report.risky_ports) {
      const key = `${item.service}:${item.port}`;
      const suffix = `:${item.port}`;
      const bindHost = item.bind_summary.endsWith(suffix)
        ? item.bind_summary.slice(0, -suffix.length)
        : item.bind_summary;
      const existing = map.get(key);
      if (existing) {
        if (!existing.binds.includes(bindHost)) {
          existing.binds.push(bindHost);
        }
      } else {
        map.set(key, {
          service: item.service,
          port: item.port,
          binds: [bindHost],
        });
      }
    }
    return Array.from(map.values());
  }, [report]);

  const summaryParts = useMemo(() => {
    if (!report) return [];
    const parts: string[] = [
      !report.tailscale_installed
        ? t("Tailscale 未安装")
        : report.tailscale_running
          ? t("Tailscale 运行中")
          : t("Tailscale 未运行"),
    ];
    if (report.exposure_mode === "funnel") {
      parts.push(t("Funnel 公网"));
    } else if (report.exposure_mode === "serve") {
      parts.push(t("Serve 内网"));
    } else if (report.exposure_mode === "cloudflare") {
      parts.push(t("Cloudflare"));
    }
    if (report.tailscale_installed && report.tailscale_running) {
      parts.push(t("{0} 台同网设备", report.peer_count));
    }
    return parts;
  }, [report, t]);

  const hasPorts = groupedPorts.length > 0;
  const severityMeta = report?.severity === "warning"
    ? {
        icon: AlertTriangle,
        iconColor: "text-status-warning",
        label: hasPorts
          ? t("检测到 {0} 项共享或远程服务", groupedPorts.length)
          : t("发现待核对项"),
      }
    : report?.severity === "info"
      ? {
          icon: Info,
          iconColor: "text-muted-foreground",
          label: t("建议留意"),
        }
      : {
          icon: CheckCircle2,
          iconColor: "text-status-success",
          label: t("状态良好"),
        };

  const showTailscaleAclAction = Boolean(
    report &&
    onOpenTool &&
    (hasPorts || (report.tailscale_installed && report.tailscale_running && report.peer_count > 0)),
  );

  const StatusIcon = severityMeta.icon;

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[85vh] overflow-hidden rounded-2xl bg-card p-6 sm:max-w-lg">
        <DialogHeader className="gap-1.5">
          <DialogTitle className="flex items-center gap-2 text-base font-bold">
            <ShieldCheck className="size-5 shrink-0 text-foreground/85" />
            <span>{t("组网只读自查")}</span>
          </DialogTitle>
          <DialogDescription className="text-caption">
            {t("全程只读，不会修改系统防火墙或共享设置。")}
          </DialogDescription>
        </DialogHeader>

        <div className="-mr-1 flex max-h-[58vh] flex-col gap-3 overflow-y-auto pr-1">
          {report ? (
            <>
              <div className="flex items-start gap-3 rounded-lg border border-border bg-muted/15 px-4 py-3.5">
                <StatusIcon className={cn("mt-0.5 size-4 shrink-0", severityMeta.iconColor)} />
                <div className="flex min-w-0 flex-1 flex-col gap-1.5">
                  <div className="text-sm font-medium leading-5 text-foreground">
                    {severityMeta.label}
                  </div>
                  {hasPorts ? (
                    <p className="text-caption leading-5 text-muted-foreground">
                      {t("仅对同一 Tailscale 网络里的设备可见；如果同网都是你自己的设备，可放心忽略。")}
                    </p>
                  ) : null}
                  <div className="mt-1 flex flex-wrap items-center justify-between gap-2 border-t border-border/50 pt-2.5 text-caption text-muted-foreground">
                    <span>{summaryParts.join(" · ")}</span>
                    {showTailscaleAclAction ? (
                      <button
                        type="button"
                        onClick={() => onOpenTool?.("tailscale_acls")}
                        className="inline-flex cursor-pointer items-center gap-1 text-caption font-medium text-foreground/85 underline-offset-4 transition-colors hover:text-foreground hover:underline"
                      >
                        <span>{t("管理访问控制")}</span>
                        <ExternalLink className="size-3 shrink-0" />
                      </button>
                    ) : null}
                  </div>
                </div>
              </div>

              {report.health_warnings.length > 0 ? (
                <div className="flex items-start gap-3 rounded-lg border border-status-warning/40 bg-banner-sandbox-bg/15 px-4 py-3">
                  <AlertTriangle className="mt-0.5 size-4 shrink-0 text-status-warning" />
                  <div className="flex min-w-0 flex-1 flex-col gap-1.5">
                    <div className="text-sm font-medium leading-5 text-status-warning">
                      {t("Tailscale 健康提示")}
                    </div>
                    <ul className="list-disc space-y-1 pl-4 text-caption leading-5 text-muted-foreground">
                      {report.health_warnings.map((warning, index) => (
                        <li key={index} className="break-words">{warning}</li>
                      ))}
                    </ul>
                  </div>
                </div>
              ) : null}

              <div className="flex flex-col gap-2">
                {report.port_scan_coverage === "failed" ? (
                  <div className="flex items-center gap-3 rounded-lg border border-status-warning/40 bg-banner-sandbox-bg/15 px-4 py-3 text-caption text-status-warning">
                    <AlertTriangle className="size-4 shrink-0" />
                    <span>{t("未能读取本机监听端口列表，无法确认端口暴露情况，请稍后重试。")}</span>
                  </div>
                ) : !hasPorts && report.port_scan_coverage === "partial" ? (
                  <div className="flex items-center gap-3 rounded-lg border border-status-warning/40 bg-banner-sandbox-bg/15 px-4 py-3 text-caption text-status-warning">
                    <AlertTriangle className="size-4 shrink-0" />
                    <span>{t("仅完成部分协议族端口检查，其余协议未能读取，无法确认全部端口状态。")}</span>
                  </div>
                ) : !hasPorts ? (
                  <div className="flex items-center gap-3 rounded-lg border border-border bg-muted/15 px-4 py-3 text-caption text-muted-foreground">
                    <CheckCircle2 className="size-4 shrink-0 text-status-success" />
                    <span>{t("未发现暴露在非回环地址的高风险共享或远程端口")}</span>
                  </div>
                ) : (
                  <div className="flex flex-col gap-2">
                    {report.port_scan_coverage === "partial" ? (
                      <div className="flex items-center gap-3 rounded-lg border border-status-warning/40 bg-banner-sandbox-bg/15 px-4 py-3 text-caption text-status-warning">
                        <AlertTriangle className="size-4 shrink-0" />
                        <span>{t("部分协议族端口检查未能完成，以下列表可能不完整。")}</span>
                      </div>
                    ) : null}
                    <div className="divide-y divide-border/70 rounded-lg border border-border bg-muted/15">
                      {groupedPorts.map((item) => {
                        const meta = describePort(item.port, item.service, t);
                        const portAction = actionForPort(item.port, report.platform, t);
                        return (
                          <div
                            key={`${item.service}:${item.port}`}
                            className="flex items-start gap-3 px-4 py-3.5"
                          >
                            <AlertTriangle className="mt-0.5 size-4 shrink-0 text-status-warning" />
                            <div className="flex min-w-0 flex-1 flex-col gap-1.5">
                              <div className="flex items-center justify-between gap-2">
                                <span className="text-sm font-medium leading-5 text-foreground">
                                  {meta.title}
                                </span>
                                <span className="font-mono text-caption text-muted-foreground">
                                  {t("端口 {0}", item.port)}
                                </span>
                              </div>
                              {meta.summary ? (
                                <p className="text-caption leading-5 text-muted-foreground">
                                  {meta.summary}
                                </p>
                              ) : null}
                              {portAction && onOpenTool ? (
                                <div className="mt-1 flex justify-end border-t border-border/50 pt-2.5">
                                  <button
                                    type="button"
                                    onClick={() => onOpenTool(portAction.key)}
                                    className="inline-flex cursor-pointer items-center gap-1 text-caption font-medium text-foreground/85 underline-offset-4 transition-colors hover:text-foreground hover:underline"
                                  >
                                    <span>{portAction.label}</span>
                                    <ExternalLink className="size-3 shrink-0" />
                                  </button>
                                </div>
                              ) : null}
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  </div>
                )}
              </div>

              {report.hints.length > 0 ? (
                <div className="flex flex-col gap-2 border-t border-border/60 pt-2.5">
                  <button
                    type="button"
                    aria-expanded={commandsOpen}
                    onClick={() => setCommandsOpen((prev) => !prev)}
                    className="inline-flex w-fit cursor-pointer items-center gap-1 text-xs text-muted-foreground transition-colors hover:text-foreground"
                  >
                    {commandsOpen ? (
                      <ChevronDown className="size-3.5" />
                    ) : (
                      <ChevronRight className="size-3.5" />
                    )}
                    <span>
                      {commandsOpen ? t("收起终端排查命令") : t("高级：查看终端排查命令")}
                    </span>
                  </button>
                  {commandsOpen ? (
                    <div className="flex flex-col gap-2">
                      {report.hints.map((hint, index) => (
                        <div
                          key={`${hint.title}-${index}`}
                          className="flex flex-col gap-1.5 rounded-lg border border-border bg-muted/15 px-3 py-2 text-xs"
                        >
                          <div className="flex items-center justify-between gap-2">
                            <span className="font-medium text-foreground">{hint.title}</span>
                            <Button
                              type="button"
                              size="xs"
                              variant="outline"
                              className="shrink-0"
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
                          <code className="block overflow-x-auto rounded-md border border-border/60 bg-background/80 px-2.5 py-1.5 font-mono text-[11px] leading-relaxed text-foreground/85">
                            {hint.command}
                          </code>
                        </div>
                      ))}
                    </div>
                  ) : null}
                </div>
              ) : null}
            </>
          ) : (
            <p className="py-4 text-center text-xs text-muted-foreground">
              {running ? t("正在执行组网只读自查…") : t("暂无自查结果")}
            </p>
          )}
        </div>

        <DialogFooter className="gap-2 sm:justify-end">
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
            {t("我知道了")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
