import { useLanguage } from "@/lib/i18n";
import { lazy, Suspense, useEffect, useRef, useState } from "react";
import {
  Copy,
  Laptop,
  RefreshCw,
  ShieldCheck,
  Smartphone,
} from "lucide-react";
import { CopyLabel } from "@/components/copy-label";
import { toast } from "sonner";
import { Card, CardAction, CardContent, CardDescription, CardFooter, CardHeader, CardTitle } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { Skeleton } from "@/components/ui/skeleton";
import { AppTooltip } from "@/components/ui/tooltip";
import { Notice, type Confirmation } from "@/components/feedback";
import { publicAddress } from "@/lib/setup-progress";
import { formatBytes, formatTime, providerLabels, type BridgeModel, type RemoteDeviceIcon } from "@/lib/use-bridge";
const RequestTrend = lazy(() => import("@/components/request-trend"));

function inferOverviewDeviceIcon(platform: string, label: string): RemoteDeviceIcon {
  const hint = `${platform} ${label}`.toLowerCase();
  if (/(iphone|ipad|android|ios|phone|mobile)/.test(hint)) return "phone";
  return "computer";
}

function splitPlatformChips(platform: string): string[] {
  return platform
    .split(/[·/|]+/)
    .map((part) => part.trim())
    .filter(Boolean)
    .slice(0, 2);
}

export default function Overview({
  bridge,
  confirm,
  guideVisible,
  guiding,
  guideCanContinue,
  onStartGuide,
  onOpenTasks,
  onOpenMcpModal,
  onOpenConnection,
  onOpenRemoteApproval,
  onTestPublicConnection,
}: {
  bridge: BridgeModel;
  confirm: (value: Confirmation) => void;
  guideVisible: boolean;
  guiding: boolean;
  guideCanContinue: boolean;
  onStartGuide: () => void;
  onOpenTasks: () => void;
  onOpenMcpModal: () => void;
  onOpenConnection: () => void;
  onOpenRemoteApproval: () => void;
  onTestPublicConnection: () => void;
}) {
  const { language, t } = useLanguage();
  const { snapshot: s, run, busy, legacy } = bridge;
  const [copied, setCopied] = useState(false);
  const [copiedApproval, setCopiedApproval] = useState(false);
  const copyTimer = useRef<number | null>(null);
  const approvalCopyTimer = useRef<number | null>(null);
  useEffect(() => () => {
    if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
    if (approvalCopyTimer.current !== null) window.clearTimeout(approvalCopyTimer.current);
  }, []);
  if (!s) return null;
  if (s.fresh_setup) {
    return guiding ? null : (
      <Card>
        <CardHeader>
          <CardTitle>{t("首次配置")}</CardTitle>
          <CardDescription>
            {t("按指引完成本机授权、加密连接与 Muse 接入，即可联动支持 MCP 的本机 Agent 协作。")}
          </CardDescription>
        </CardHeader>
        {!guideVisible ? (
          <CardFooter className="gap-2">
            <Button size="sm" onClick={onStartGuide}>
              {guideCanContinue ? t("继续指引") : t("开始指引")}
            </Button>
          </CardFooter>
        ) : null}
      </Card>
    );
  }
  const accessCard = guiding ? null : (
    <Card>
      <CardHeader>
        <CardTitle>{t("本机文件授权已保存")}</CardTitle>
        <CardDescription>
          {s.agent_ready
            ? t("专用令牌已生成。在连接页查看 Muse 接入说明。")
            : t("在连接页生成专用令牌，继续接入 Muse 文件工具。")}
        </CardDescription>
      </CardHeader>
      <CardFooter>
        <Button size="sm" onClick={onOpenConnection}>
          {t("前往连接页")}
        </Button>
      </CardFooter>
    </Card>
  );
  if (!s.connection_configured) return s.access_configured ? accessCard : null;

  const development = s.profile === "development";
  const tailnetOnly = s.desktop.provider.kind === "tailscale_serve";
  const verified = s.agent_ready ? s.status.agent_public_verified : s.status.public_verified;
  const peerVerifiedAt = s.agent_ready ? s.status.agent_peer_verified_at : null;
  const probeInconclusive = s.agent_ready && verified === false && Boolean(s.status.agent_probe_inconclusive);
  const reachabilityLabel = development
    ? t("开发隔离，不执行")
    : peerVerifiedAt
      ? verified === false
        ? t("已确认可达（Muse 已连入，以实测为准）")
        : t("已确认可达（Muse 已连入）")
      : verified === true
        ? t("本机自检已通过")
        : probeInconclusive
          ? t("本机自检未能确认（请以 Muse 实测为准）")
          : verified === false
            ? t("检查未通过，请重试")
            : t("尚未自检（可直接由 Muse 实测）");

  const stats = s.stats.file_activity;
  const timeLabel = (value: string | null) => (value ? formatTime(value, language) : t("尚无记录"));
  const errorRate = stats.completed ? `${((100 * stats.errors) / stats.completed).toFixed(1)}%` : t("尚未统计");

  const tasksSnap = s.agent_tasks;
  const attentionCount = tasksSnap?.needs_attention_count ?? 0;
  const queuedCount = tasksSnap?.queued_count ?? 0;
  const inProgressCount = tasksSnap?.in_progress_count ?? 0;
  const staleCount = tasksSnap?.stale_count ?? 0;
  const connectedAgentCount = tasksSnap?.mcp_clients?.length ?? 0;
  const mcpStatusText = !tasksSnap?.enabled
    ? t("已关闭")
    : !tasksSnap.mcp_running
      ? t("未监听")
      : tasksSnap.mcp_last_auth_error_at
        ? t("密钥不匹配")
        : connectedAgentCount > 0
          ? t("已接入 {0} 个 Agent", connectedAgentCount)
          : tasksSnap.mcp_last_seen_at
            ? tasksSnap.mcp_last_client
              ? t("已接入 · {0}", tasksSnap.mcp_last_client)
              : t("已接入")
            : t("等待本机 Agent 接入");
  const mcpConnectedHealthy = Boolean(
    tasksSnap?.enabled &&
      tasksSnap.mcp_running &&
      !tasksSnap.mcp_last_auth_error_at &&
      (connectedAgentCount > 0 || tasksSnap.mcp_last_seen_at),
  );
  const mcpBadgeVariant = !tasksSnap?.enabled
    ? "outline"
    : !tasksSnap.mcp_running || tasksSnap.mcp_last_auth_error_at
      ? "warning"
      : "outline";
  const sortedRemoteDevices = [...s.remote_approval.devices].sort((a, b) => {
    if (a.online !== b.online) return a.online ? -1 : 1;
    const at = a.last_seen_at ? Date.parse(a.last_seen_at) : 0;
    const bt = b.last_seen_at ? Date.parse(b.last_seen_at) : 0;
    return bt - at;
  });

  const origin = publicAddress(s);
  const approvalUrl = origin
    ? `${origin.replace(/\/+$/, "")}/approval`
    : development && s.status.api_up
      ? `http://127.0.0.1:${s.status.api_port}/approval`
      : null;

  return (
    <div className="page-stack">
      {!s.agent_ready && !s.initialized && s.file_access ? accessCard : null}
      {legacy?.needs_takeover && !development && legacy.migration_phase !== "active" ? (
        <Notice title={t("检测到旧计划任务")}>
          <p>{t("接管前会保存原状态，先停止看门狗，再切换文件服务。旧任务保留，可按快照恢复。")}</p>
          <div className="flex flex-wrap gap-3">
            <Button
              size="sm"
              disabled={!!busy || !s.initialized}
              onClick={() =>
                confirm({
                  title: t("接管旧文件服务？"),
                  description: t("将保存当前任务状态，停用旧看门狗与文件服务，并由本程序接管。失败会尝试按快照恢复。"),
                  action: t("确认接管"),
                  execute: async () =>
                    (
                      await run(
                        t("正在接管旧服务"),
                        "takeover_legacy",
                        undefined,
                        t("接管完成，仍需 Muse 实际读写验收"),
                      )
                    ).ok,
                })
              }
            >
              {t("接管旧系统")}
            </Button>
          </div>
        </Notice>
      ) : null}

      {/* 1. 本机 Agent 协作工作台总览卡（核心差异化能力前置） */}
      {tasksSnap ? (
        <Card>
          <CardHeader>
            <div className="flex flex-wrap items-center gap-2">
              <CardTitle>{t("本机 Agent 协作")}</CardTitle>
              <Badge
                variant={mcpBadgeVariant}
                className={
                  mcpConnectedHealthy
                    ? "border-status-success/35 bg-status-success/10 text-[11px] text-status-success"
                    : "text-[11px]"
                }
              >
                {mcpStatusText}
              </Badge>
            </div>
            <CardDescription>
              {t("由 Muse 派发任务，交由本机 Agent 在独立副本中执行并审阅合并。")}
            </CardDescription>
            <CardAction>
              <div className="flex flex-wrap items-center gap-2">
                <Button size="sm" variant="outline" onClick={onOpenMcpModal}>
                  {t("连接 Agent")}
                </Button>
                <Button size="sm" variant={attentionCount > 0 ? "default" : "secondary"} onClick={onOpenTasks}>
                  {attentionCount > 0 ? t("前往处理") : t("打开协作")}
                </Button>
              </div>
            </CardAction>
          </CardHeader>
          <CardContent>
            <dl className="grid grid-cols-3 gap-4 border-t border-border pt-4 max-[540px]:grid-cols-1">
              <div className="flex flex-col gap-1">
                <dt className="text-caption text-muted-foreground">{t("待我处理")}</dt>
                <dd
                  className={`text-xl font-semibold tabular-nums ${
                    attentionCount > 0 ? "text-status-warning" : "text-foreground"
                  }`}
                >
                  {attentionCount}
                </dd>
              </div>
              <div className="flex flex-col gap-1">
                <dt className="text-caption text-muted-foreground">{t("等待本机接取")}</dt>
                <dd className="text-xl font-semibold tabular-nums text-foreground">{queuedCount}</dd>
              </div>
              <div className="flex flex-col gap-1">
                <dt className="text-caption text-muted-foreground">{t("执行中")}</dt>
                <dd className="text-xl font-semibold tabular-nums text-foreground">{inProgressCount}</dd>
              </div>
            </dl>
            {staleCount > 0 ? (
              <p className="mt-3 text-xs text-status-warning">
                {t("含 {0} 个重启前中断的任务，可点击右上角前往重新排队。", staleCount)}
              </p>
            ) : null}
          </CardContent>
        </Card>
      ) : null}

      {/* 2. 连接入口与跨设备远程审批（宽屏双栏对齐，中窄屏自适应堆叠） */}
      <div className="grid gap-5 lg:grid-cols-5">
        <Card className={s.exec_supported && !guiding ? "lg:col-span-3" : "lg:col-span-5"}>
          <CardHeader>
            <CardTitle>{t("连接入口")}</CardTitle>
            <CardDescription>
              {t(providerLabels[s.desktop.provider.kind])}
              {s.desktop.provider.kind !== "cloudflare_named" && (s.desktop.provider.https_port ?? 443) !== 443
                ? ` · HTTPS :${s.desktop.provider.https_port}`
                : ""}
            </CardDescription>
          </CardHeader>
          <CardContent className="flex flex-col gap-5">
            {s.status.url ? (
              <div className="flex min-w-0 items-center gap-2.5">
                <AppTooltip content={s.status.url} className="max-w-sm break-all">
                  <code className="flex h-9 min-w-0 flex-1 items-center select-text rounded-md border border-input bg-background/70 px-3 font-mono text-xs font-normal text-foreground">
                    <span className="truncate">{s.status.url}</span>
                  </code>
                </AppTooltip>
                <Button
                  size="sm"
                  variant="outline"
                  className="h-9 px-3"
                  aria-label={tailnetOnly ? t("复制 Tailnet 地址") : t("复制公网地址")}
                  onClick={async () => {
                    try {
                      await navigator.clipboard.writeText(s.status.url!);
                      if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
                      setCopied(true);
                      toast.success(t("连接地址已复制"));
                      copyTimer.current = window.setTimeout(() => {
                        copyTimer.current = null;
                        setCopied(false);
                      }, 2000);
                    } catch {
                      toast.error(t("复制地址失败，请选择地址后手动复制。"));
                    }
                  }}
                >
                  <CopyLabel
                    copied={copied}
                    icon={<Copy className="size-3.5 shrink-0" />}
                    label={t("复制")}
                    copiedLabel={t("已复制")}
                    gapClassName="gap-1.5"
                  />
                </Button>
              </div>
            ) : (
              <p className="text-caption text-muted-foreground">
                {development ? t("开发模式使用模拟连接，不创建公网地址。") : t("开启连接后将在此显示实际地址。")}
              </p>
            )}
            <dl className="detail-grid">
              <div>
                <dt className="text-muted-foreground">{t("本地文件服务")}</dt>
                <dd className="flex flex-wrap items-center gap-x-2.5 gap-y-1 text-xs">
                  <span>{s.status.api_up ? t("运行中") : t("已停止监听")}</span>
                  {s.status.api_up ? <span className="font-mono tabular-nums text-muted-foreground">127.0.0.1:{s.status.api_port}</span> : null}
                </dd>
              </div>
              <div>
                <dt className="text-muted-foreground">{t("入口状态")}</dt>
                <dd className="text-xs">
                  {development
                    ? s.status.funnel_up
                      ? t("模拟入口就绪")
                      : t("模拟入口已暂停")
                    : s.status.funnel_up
                      ? t("转发已配置")
                      : s.desktop.desired_enabled
                        ? t("尚未就绪")
                        : t("已暂停")}
                </dd>
              </div>
              <div className="min-[600px]:col-span-2">
                <dt className="text-muted-foreground">
                  {tailnetOnly ? t("Tailnet 可达性") : t("公网可达性")}
                </dt>
                <dd className="text-xs">{reachabilityLabel}</dd>
              </div>
              <div>
                <dt className="text-muted-foreground">{t("最近探测")}</dt>
                <dd className="text-xs tabular-nums">{timeLabel(s.status.last_check)}</dd>
              </div>
              <div>
                <dt className="text-muted-foreground">{t("最近文件访问（已鉴权）")}</dt>
                <dd className="text-xs tabular-nums">{timeLabel(stats.last_request)}</dd>
              </div>
            </dl>
            {!guiding ? (
              <div className="flex flex-wrap gap-2">
                <Button
                  variant="outline"
                  size="sm"
                  disabled={
                    !!busy ||
                    development ||
                    !s.status.api_up ||
                    !s.status.funnel_up ||
                    !s.status.url ||
                    (!s.agent_ready && !(s.legacy_api_enabled && s.initialized))
                  }
                  onClick={onTestPublicConnection}
                >
                  <ShieldCheck data-icon="inline-start" />
                  {tailnetOnly ? t("测试 Tailnet 连接") : t("测试公网健康")}
                </Button>
                <Button size="sm" variant="ghost" disabled={!!busy} onClick={() => void bridge.refresh()}>
                  <RefreshCw data-icon="inline-start" />
                  {t("刷新状态")}
                </Button>
              </div>
            ) : null}
          </CardContent>
        </Card>

        {s.exec_supported && !guiding ? (
          s.remote_approval.enabled ? (
            <Card className="lg:col-span-2">
              <CardHeader>
                <CardTitle>{t("远程审批")}</CardTitle>
                <CardDescription>
                  {s.exec_enabled
                    ? t("跨设备审批协作任务与受控命令")
                    : t("跨设备审批协作任务与反向交接")}
                </CardDescription>
              </CardHeader>
              <CardContent className="flex flex-1 flex-col justify-between gap-4">
                <div className="flex min-h-0 flex-1 flex-col gap-3">
                  {approvalUrl ? (
                    <div className="flex min-w-0 items-center gap-2">
                      <AppTooltip content={approvalUrl} className="max-w-sm break-all">
                        <code className="flex h-9 min-w-0 flex-1 items-center select-text truncate rounded-md border border-input bg-background/70 px-3 py-1.5 font-mono text-xs font-normal text-foreground">
                          <span className="truncate">{approvalUrl}</span>
                        </code>
                      </AppTooltip>
                      <Button
                        size="sm"
                        variant="outline"
                        className="h-9 shrink-0 px-3"
                        aria-label={t("复制远程审批网址")}
                        onClick={async () => {
                          try {
                            await navigator.clipboard.writeText(approvalUrl);
                            if (approvalCopyTimer.current !== null) window.clearTimeout(approvalCopyTimer.current);
                            setCopiedApproval(true);
                            toast.success(t("远程审批地址已复制"));
                            approvalCopyTimer.current = window.setTimeout(() => {
                              approvalCopyTimer.current = null;
                              setCopiedApproval(false);
                            }, 2000);
                          } catch {
                            toast.error(t("复制地址失败，请选择地址后手动复制。"));
                          }
                        }}
                      >
                        <CopyLabel
                          copied={copiedApproval}
                          icon={<Copy className="size-3.5 shrink-0" />}
                          label={t("复制")}
                          copiedLabel={t("已复制")}
                          gapClassName="gap-1.5"
                        />
                      </Button>
                    </div>
                  ) : (
                    <p className="text-caption text-muted-foreground">
                      {t("开启连接后将在此显示远程审批入口地址。")}
                    </p>
                  )}
                  <p className="text-caption text-muted-foreground">
                    {t("已匹配 {0} 台设备 · 当前在线（{1}）", s.remote_approval.devices.length, s.remote_approval.active_clients)}
                  </p>
                  {sortedRemoteDevices.length > 0 ? (
                    <div className="flex max-h-[168px] flex-col gap-2 overflow-y-auto pr-0.5">
                      {sortedRemoteDevices.map((dev) => {
                        const iconKind = dev.icon ?? inferOverviewDeviceIcon(dev.platform, dev.label);
                        const chips = splitPlatformChips(dev.platform);
                        return (
                          <div
                            key={dev.id}
                            className="flex items-start gap-1 rounded-xl border border-border py-2 pr-2.5"
                          >
                            <div className="flex size-[44px] shrink-0 items-center justify-center rounded-lg text-muted-foreground">
                              {iconKind === "phone" ? (
                                <Smartphone className="size-[22px]" />
                              ) : (
                                <Laptop className="size-[22px]" />
                              )}
                            </div>
                            <div className="flex min-w-0 flex-1 flex-col gap-1">
                              <div className="flex flex-wrap items-center gap-1.5">
                                <span className="truncate text-sm leading-5 font-medium text-foreground">
                                  {dev.label}
                                </span>
                                <span
                                  className={
                                    dev.online
                                      ? "inline-flex shrink-0 items-center rounded-full border border-status-success px-[7px] py-px text-[11px] leading-4 font-medium text-status-success"
                                      : "inline-flex shrink-0 items-center rounded-full border border-border px-[7px] py-px text-[11px] leading-4 font-medium text-muted-foreground"
                                  }
                                >
                                  {dev.online ? t("在线") : t("离线")}
                                </span>
                                {dev.note?.trim() ? (
                                  <span className="inline-flex max-w-[120px] shrink-0 truncate rounded-full bg-secondary px-[7px] py-px text-[11px] leading-4 font-medium text-foreground">
                                    {dev.note.trim()}
                                  </span>
                                ) : null}
                              </div>
                              <div className="flex flex-wrap items-center gap-1.5">
                                {chips.map((chip) => (
                                  <span
                                    key={chip}
                                    className="rounded bg-muted px-1.5 py-0.5 font-mono text-[11px] leading-[15px] text-foreground/85"
                                  >
                                    {chip}
                                  </span>
                                ))}
                                <span className="truncate text-xs text-muted-foreground tabular-nums">
                                  {dev.last_seen_at
                                    ? t("最近活跃：{0}", formatTime(dev.last_seen_at, language))
                                    : t("尚无活跃记录")}
                                </span>
                              </div>
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  ) : null}
                </div>
                <div>
                  <Button type="button" size="sm" variant="outline" onClick={onOpenRemoteApproval}>
                    {t("管理远程审批")}
                  </Button>
                </div>
              </CardContent>
            </Card>
          ) : (
            <Card className="lg:col-span-2">
              <CardHeader>
                <CardTitle>{t("远程审批")}</CardTitle>
                <CardDescription>
                  {t("无需开启远程命令执行，也可在手机或其他电脑浏览器实时审批 Muse 协作任务与反向交接。")}
                </CardDescription>
              </CardHeader>
              <CardContent className="flex flex-col items-start">
                <Button type="button" size="sm" variant="outline" onClick={onOpenRemoteApproval}>
                  {t("前往跨设备开启")}
                </Button>
              </CardContent>
            </Card>
          )
        ) : null}
      </div>

      {/* 3. 文件活动与请求趋势 */}
      <Card>
        <CardHeader>
          <CardTitle>{t("本次会话的文件活动")}</CardTitle>
          <CardDescription>{t("统计目录列表、读取、写入和新建目录，包含失败请求，不含健康探测。")}</CardDescription>
        </CardHeader>
        <CardContent className="flex flex-col gap-5">
          <dl className="metric-grid">
            {[
              [t("文件请求"), stats.total.toLocaleString(language)],
              [t("鉴权失败"), stats.auth_failures.toLocaleString(language)],
              [t("读取"), formatBytes(stats.read_bytes)],
              [t("写入"), formatBytes(stats.written_bytes)],
            ].map(([label, value]) => (
              <div key={label}>
                <dt className="text-caption text-muted-foreground">{label}</dt>
                <dd className="mt-1 text-xl font-semibold tabular-nums">{value}</dd>
              </div>
            ))}
          </dl>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-caption text-muted-foreground">{t("最近 15 分钟 · 实线请求，虚线错误")}</span>
            <Badge variant="outline">{t("文件请求错误率 {0}", errorRate)}</Badge>
          </div>
          {stats.trend.length > 1 ? (
            <Suspense fallback={<Skeleton className="h-36 w-full" />}>
              <RequestTrend data={stats.trend} />
            </Suspense>
          ) : (
            <p className="py-4 text-center text-caption text-muted-foreground">
              {t("等待更多分钟的数据后显示趋势。")}
            </p>
          )}
        </CardContent>
      </Card>
    </div>
  );
}
