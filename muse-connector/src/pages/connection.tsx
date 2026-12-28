import { useLanguage, type Translate } from "@/lib/i18n";
import { useEffect, useRef, useState } from "react";
import { AlertTriangle, ChevronDown, ChevronRight, CircleHelp, Clipboard, ExternalLink, RefreshCw, Save, ShieldCheck } from "lucide-react";
import { CopyLabel } from "@/components/copy-label";
import { toast } from "sonner";
import { Card, CardHeader, CardTitle, CardDescription, CardContent } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { Field, FieldGroup, FieldLabel, FieldDescription, FieldError } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Select, SelectTrigger, SelectValue, SelectContent, SelectGroup, SelectItem } from "@/components/ui/select";
import { Progress } from "@/components/ui/progress";
import { Separator } from "@/components/ui/separator";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { Notice, type Confirmation } from "@/components/feedback";
import DeviceNameField from "@/components/device-name-field";
import AgentConnection from "@/components/agent-connection";
import TailscaleMeshAuditDialog from "@/components/tailscale-mesh-audit-dialog";
import type { DeviceNameModel } from "@/lib/use-device-name";
import { extractTailscaleAuthUrl, needsTailscaleAclHelp } from "@/lib/setup-progress";
import { providerLabels, type BridgeModel, type MeshAuditReport, type ProviderKind, type ProviderSettings } from "@/lib/use-bridge";

const tailscalePresetPorts = [443, 8443, 10000] as const;
const isPresetPort = (port: number) => (tailscalePresetPorts as readonly number[]).includes(port);
const effectivePort = (port?: number) => (typeof port === "number" && Number.isInteger(port) && port >= 1 && port <= 65535 ? port : 443);

const normalize = (v: ProviderSettings): ProviderSettings => ({
  kind: v.kind,
  tunnel_id: v.kind === "cloudflare_named" ? v.tunnel_id.trim() : "",
  hostname: v.kind === "cloudflare_named" ? v.hostname.trim() : "",
  https_port: v.kind === "cloudflare_named"
    ? 443
    : v.kind === "tailscale"
      ? (isPresetPort(effectivePort(v.https_port)) ? effectivePort(v.https_port) : 443)
      : (typeof v.https_port === "number" ? v.https_port : 443),
});
const keyOf = (v: ProviderSettings) => JSON.stringify(normalize(v));
function validate(t: Translate, v: ProviderSettings) {
  const errors: { tunnel_id?: string; hostname?: string; https_port?: string } = {};
  if (v.kind === "tailscale") {
    if (!isPresetPort(v.https_port ?? 443)) errors.https_port = t("Tailscale Funnel 仅支持 443、8443 或 10000 端口。");
    return errors;
  }
  if (v.kind === "tailscale_serve") {
    const port = v.https_port;
    if (typeof port !== "number" || !Number.isInteger(port) || port < 1 || port > 65535) {
      errors.https_port = t("填写 1–65535 之间的有效端口号。");
    }
    return errors;
  }
  if (!/^[a-zA-Z0-9_-]{1,100}$/.test(v.tunnel_id.trim())) errors.tunnel_id = t("填写 1–100 个字母、数字、连字符或下划线。");
  const host = v.hostname.trim();
  if (host.length > 253 || !host.includes(".") || !host.split(".").every(part => /^[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?$/.test(part))) errors.hostname = t("填写有效域名，不含协议、端口或路径。");
  return errors;
}

export default function Connection({
  bridge,
  deviceName,
  confirm,
  guideVisible,
  guiding,
  guideCanContinue,
  onDirtyChange,
  onStartGuide,
  onCollapseGuide,
  onOpenRemoteApproval,
}: {
  bridge: BridgeModel;
  deviceName: DeviceNameModel;
  confirm: (value: Confirmation) => void;
  guideVisible: boolean;
  guiding: boolean;
  guideCanContinue: boolean;
  onDirtyChange: (dirty: boolean) => void;
  onStartGuide: () => void;
  onCollapseGuide: () => void;
  onOpenRemoteApproval?: () => void;
}) {
  const { t, language, diagnostic } = useLanguage();
  const { snapshot: s, busy, run } = bridge;
  const rawCurrent = s?.desktop.provider;
  const current: ProviderSettings = normalize(rawCurrent ?? { kind: "tailscale", tunnel_id: "", hostname: "", https_port: 443 });
  const [draft, setDraft] = useState<ProviderSettings>(current);
  const [customPortMode, setCustomPortMode] = useState(() => current.kind === "tailscale_serve" && !isPresetPort(effectivePort(current.https_port)));
  const [customPortText, setCustomPortText] = useState(() => String(effectivePort(current.https_port)));
  const previous = useRef(current);
  const [touched, setTouched] = useState({ tunnel_id: false, hostname: false, https_port: false });
  const tunnelInput = useRef<HTMLInputElement>(null);
  const hostnameInput = useRef<HTMLInputElement>(null);
  const portInput = useRef<HTMLInputElement>(null);
  const [tunnels, setTunnels] = useState<Array<{ id: string; name: string }>>([]);
  const [newName, setNewName] = useState("");
  const [authorized, setAuthorized] = useState(false);
  const [routed, setRouted] = useState(false);
  const [refreshingTools, setRefreshingTools] = useState(false);
  const [meshChecklistOpen, setMeshChecklistOpen] = useState(false);
  const [meshAuditOpen, setMeshAuditOpen] = useState(false);
  const [meshAuditReport, setMeshAuditReport] = useState<MeshAuditReport | null>(null);
  const [auditingMesh, setAuditingMesh] = useState(false);
  const [renameCopied, setRenameCopied] = useState(false);
  const renameCopyTimer = useRef<number | null>(null);
  useEffect(() => () => {
    if (renameCopyTimer.current !== null) window.clearTimeout(renameCopyTimer.current);
  }, []);
  useEffect(() => {
    const before = previous.current;
    previous.current = current;
    setDraft(value => {
      if (keyOf(value) !== keyOf(before)) return value;
      const port = effectivePort(current.https_port);
      setCustomPortMode(current.kind === "tailscale_serve" && !isPresetPort(port));
      setCustomPortText(String(port));
      return current;
    });
  }, [current.kind, current.tunnel_id, current.hostname, current.https_port]);
  const dirty = keyOf(draft) !== keyOf(current);
  useEffect(() => { onDirtyChange(dirty); }, [dirty, onDirtyChange]);
  const hasSnapshot = Boolean(s);
  const development = s?.profile === "development";
  const needsCloudflare = draft.kind === "cloudflare_named";
  const usesTailscale = draft.kind === "tailscale" || draft.kind === "tailscale_serve";
  const installed = s ? (needsCloudflare ? s.dependencies.cloudflared : s.dependencies.tailscale) : false;
  useEffect(() => {
    if (!hasSnapshot || development || !usesTailscale || !installed) return;
    void bridge.checkTailscalePreflight(false);
  }, [hasSnapshot, development, usesTailscale, installed, bridge.checkTailscalePreflight]);
  if (!s) return null;
  const preflight = usesTailscale && !development ? bridge.tailscalePreflight : null;
  const refreshTools = async () => {
    setRefreshingTools(true);
    try {
      await bridge.refresh();
      if (usesTailscale && !development) await bridge.checkTailscalePreflight(true);
    } finally {
      setRefreshingTools(false);
    }
  };
  const runMeshAudit = async () => {
    setAuditingMesh(true);
    try {
      const result = await run<MeshAuditReport>(
        t("正在执行组网只读自查"),
        "run_tailscale_mesh_audit",
        undefined,
        undefined,
        true,
      );
      if (result.ok) {
        setMeshAuditReport(result.data);
        setMeshAuditOpen(true);
      }
    } finally {
      setAuditingMesh(false);
    }
  };
  const errors = validate(t, draft);
  const valid = !errors.tunnel_id && !errors.hostname && !errors.https_port;
  const command = async (action: string, extra?: Record<string, string>) => run<{ message?: string; tunnels?: Array<{ id: string; name: string }> }>(t("正在处理 Cloudflare 操作"), "cloudflare_action", { action, ...extra });
  const refreshTunnels = async () => { const result = await command("list"); if (result.ok) { setTunnels(result.data.tunnels ?? []); setAuthorized(true); } };

  const statusHint = dirty
    ? !installed && !development
      ? needsCloudflare
        ? t("请先安装 cloudflared，再应用更改。")
        : t("请先安装并登录 Tailscale，再应用更改。")
      : !valid
        ? needsCloudflare
          ? t("填写有效的隧道和主机名后可应用。")
          : t("填写有效的 HTTPS 端口后可应用。")
        : s.desktop.desired_enabled
          ? t("切换将短暂中断连接。")
          : t("更改将在下次开启连接时使用。")
    : !installed && !development
      ? needsCloudflare
        ? t("未检测到 cloudflared，请先安装后再开启连接。")
        : t("未检测到 Tailscale，请先安装并登录。")
      : null;

  const selectedPortValue = draft.kind === "tailscale_serve" && customPortMode
    ? "custom"
    : String(effectivePort(draft.https_port));

  // The suffix shows the port actually bound, not the configured one:
  // after a relocation the runtime port lives on status, and the
  // configured port in desktop.provider is unchanged by design.
  const boundPort = s.status.effective_https_port ?? effectivePort(current.https_port);
  const currentPortSuffix = current.kind !== "cloudflare_named" && boundPort !== 443
    ? ` · HTTPS :${boundPort}`
    : "";

  const draftDisplayPort = typeof draft.https_port === "number" && draft.https_port >= 1 && draft.https_port <= 65535
    ? draft.https_port
    : 443;

  const meshPlatformChecklist = s.platform === "windows"
    ? t("本机共享与远程桌面（Windows）：在「设置 → 网络和 Internet → 高级网络设置 → 高级共享设置」（Win10 见「控制面板 → 网络和共享中心」）关闭不需要的文件和打印机共享（端口 135、139、445），在「系统 → 远程桌面」关闭不需要的远程桌面（端口 3389），并保持 Windows 防火墙仅放行信任网络。")
    : s.platform === "macos"
      ? t("本机共享与远程访问（macOS）：在「系统设置 → 通用 → 共享」确认不需要的「文件共享」（SMB 端口 445）、「远程登录」（SSH 端口 22）与「屏幕共享」（端口 5900）保持关闭（系统默认关闭），并开启「系统设置 → 网络 → 防火墙」。")
      : t("本机服务与防火墙（Linux）：核对是否监听 SSH（端口 22）、Samba（端口 445）或 VNC/RDP（端口 5900、3389），不需要时停用对应服务，或用 ufw / firewalld / nftables 限制 tailscale0 网卡的入站端口（不影响 Tailscale Serve 转发）。");

  const meshAclChecklist = s.platform === "macos"
    ? t("Tailscale 管理台（Access Controls / ACL）：仅保留信任设备在同一 Tailnet，进阶可在 Grants / ACL 中限制设备互访（使用 Serve 时需保留 Muse 访问本机 HTTPS :{0} 的规则；请勿开启 Shields Up 阻止传入连接）。", draftDisplayPort)
    : t("Tailscale 管理台（Access Controls / ACL）：仅保留信任设备在同一 Tailnet，进阶可在 Grants / ACL 中限制设备互访（使用 Serve 时需保留 Muse 访问本机 HTTPS :{0} 的规则）。", draftDisplayPort);

  const meshHoverTip = s.platform === "windows"
    ? t("Windows 收紧方式：① 在「设置 → 网络和 Internet → 高级网络设置 → 高级共享设置」（Win10 见控制面板）关闭不需要的文件共享（135/139/445），在「系统 → 远程桌面」关闭不需要的远程桌面（3389）并核对 Windows 防火墙；② 进阶可在 Tailscale Access Controls（Grants / ACL）收紧互访，使用 Serve 时需保留 HTTPS :{0}。", draftDisplayPort)
    : s.platform === "macos"
      ? t("macOS 收紧方式：① 在「系统设置 → 通用 → 共享」确认文件共享（445）、远程登录（22）与屏幕共享（5900）按需保持关闭（默认关闭），并开启「网络 → 防火墙」；② 进阶可在 Tailscale Access Controls（Grants / ACL）收紧互访，使用 Serve 时需保留 HTTPS :{0}（勿开启 Shields Up）。", draftDisplayPort)
      : t("Linux 收紧方式：① 停用不需要的 SSH（22）、Samba（445）或 VNC/RDP（5900/3389），或用 ufw / firewalld / nftables 限制 tailscale0 入站端口（不影响 Serve）；② 进阶可在 Tailscale Access Controls（Grants / ACL）收紧互访，使用 Serve 时需保留 HTTPS :{0}。", draftDisplayPort);

  const publicRemoteWithoutPin =
    !development
    && s.exec_enabled
    && Boolean(s.remote_approval?.enabled)
    && !s.remote_approval?.has_pin
    && current.kind !== "tailscale_serve";

  return <div className="page-stack">
    {development ? <Notice title={t("开发隔离模式")}>{t("提供方切换只修改开发配置并使用模拟连接。真实登录、隧道创建、DNS 和公网测试已禁用。")}</Notice> : null}

    {publicRemoteWithoutPin ? (
      <div
        role="alert"
        className="flex flex-col gap-2.5 rounded-lg border border-status-warning/45 bg-banner-sandbox-bg/35 px-4 py-3"
      >
        <div className="flex items-start gap-2.5">
          <AlertTriangle className="mt-0.5 size-4 shrink-0 text-status-warning" />
          <div className="flex min-w-0 flex-1 flex-col gap-0.5">
            <span className="text-sm font-medium text-status-warning">
              {t("公网暴露下尚未设置高风险确认密码")}
            </span>
            <p className="text-caption text-muted-foreground">
              {t("当前隧道为公网 HTTPS，/approval 配对页公网可达。强烈建议设置独立高风险确认密码（PIN），或改用 Tailscale Serve 仅内网访问。")}
            </p>
          </div>
        </div>
        <div className="flex flex-wrap items-center gap-2 pl-6">
          {onOpenRemoteApproval ? (
            <Button type="button" size="sm" variant="default" disabled={!!busy} onClick={onOpenRemoteApproval}>
              {t("开启 PIN")}
            </Button>
          ) : null}
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={!!busy}
            onClick={() => {
              setDraft({ kind: "tailscale_serve", tunnel_id: "", hostname: "", https_port: 443 });
              setCustomPortMode(false);
              setCustomPortText("443");
              document.getElementById("connection-provider-card")?.scrollIntoView({ behavior: "smooth", block: "start" });
            }}
          >
            {t("切换 Serve")}
          </Button>
        </div>
      </div>
    ) : null}

    <Card>
      <CardContent className="flex items-center justify-between gap-4">
        <CardTitle>{t("指引")}</CardTitle>
        <Button size="sm" variant={guideVisible ? "outline" : "default"} onClick={guideVisible ? onCollapseGuide : onStartGuide}>
          {guideVisible ? t("关闭指引") : guideCanContinue ? t("继续指引") : t("开始指引")}
        </Button>
      </CardContent>
    </Card>

    {!guiding && (!s.fresh_setup || s.access_configured) ? (
      <Card>
        <CardHeader>
          <CardTitle>{t("设备")}</CardTitle>
        </CardHeader>
        <CardContent className="flex flex-col gap-4">
          <DeviceNameField id="connection-device-name" deviceName={deviceName} layout="inline" />
          {deviceName.pending ? (
            <div className="flex flex-col gap-2 border-t pt-4">
              <p role="status" className="text-sm">{t("待在 Muse 中更新")}</p>
              <p className="text-caption text-muted-foreground">{t(deviceName.copyRename ? "复制说明并粘贴给 Muse，改名确认后会自动清除这条状态。" : "恢复公网连接后可复制改名说明。")}</p>
              {deviceName.manualCopy ? (
                <textarea
                  aria-label={t("改名说明")}
                  readOnly
                  rows={4}
                  className="w-full rounded-md border border-input bg-transparent p-2 text-caption"
                  value={deviceName.manualCopy}
                  onFocus={event => event.currentTarget.select()}
                />
              ) : null}
              <div className="flex flex-wrap gap-2">
                <Button type="button" size="sm" className="px-2.5" disabled={!deviceName.copyRename} onClick={() => void deviceName.copyRename?.().then(ok => {
                  if (ok) {
                    if (renameCopyTimer.current !== null) window.clearTimeout(renameCopyTimer.current);
                    setRenameCopied(true);
                    renameCopyTimer.current = window.setTimeout(() => {
                      renameCopyTimer.current = null;
                      setRenameCopied(false);
                    }, 2000);
                    toast.success(t("改名说明已复制，请粘贴给 Muse。"));
                  }
                })}>
                  <CopyLabel
                    copied={renameCopied}
                    icon={<Clipboard className="size-4 shrink-0" />}
                    label={t("复制改名说明")}
                    copiedLabel={t("说明已复制")}
                  />
                </Button>
                <Button type="button" size="sm" variant="outline" disabled={!!busy} onClick={() => void deviceName.confirmUpdate()}>{t("我已在 Muse 更新")}</Button>
              </div>
            </div>
          ) : null}
        </CardContent>
      </Card>
    ) : null}

    <Card id="connection-provider-card" tabIndex={-1} className="focus-visible:outline focus-visible:outline-ring">
      <CardHeader>
        <div className="flex flex-wrap items-center gap-2">
          <CardTitle>{t("连接方式")}</CardTitle>
          {dirty ? <Badge variant="outline">{t("未应用更改")}</Badge> : null}
        </div>
        <CardDescription>{t("当前生效：{0}", t(providerLabels[current.kind]))}{current.kind === "cloudflare_named" ? " · " + current.hostname : currentPortSuffix}</CardDescription>
        {s.status.relocated_from != null && s.status.effective_https_port != null ? (
          <p className="mt-2 break-words text-caption text-muted-foreground" role="status">
            {t("HTTPS 端口 {0} 不可用，已自动切换到端口 {1} 继续运行。", s.status.relocated_from, s.status.effective_https_port)}
          </p>
        ) : null}
        {s.desktop.desired_enabled && (s.status.health === "Degraded" || s.status.health === "Down" || s.status.health === "Conflict") ? (
          <div className="mt-2 flex flex-wrap items-center justify-between gap-2 rounded-md border px-3 py-2">
            <p className="min-w-0 flex-1 break-words text-caption text-muted-foreground" role="status">
              {diagnostic(s.status.note)}
            </p>
            <div className="flex flex-wrap items-center gap-2">
              {(() => {
                const authUrl = extractTailscaleAuthUrl(s.status.note);
                return authUrl ? (
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    disabled={!!busy}
                    onClick={() => void run(t("正在打开 Tailscale 授权页面"), "open_tailscale_auth_url", { url: authUrl })}
                  >
                    <ExternalLink data-icon="inline-start" />
                    {current.kind === "tailscale_serve" ? t("打开 Tailscale 授权页") : t("打开 Funnel 授权页")}
                  </Button>
                ) : null;
              })()}
              {s.status.note.includes("HTTPS Certificates") ? (
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  disabled={!!busy}
                  onClick={() => void run(t("正在打开 Tailscale DNS 设置"), "open_tool_setup", { tool: "tailscale_dns" })}
                >
                  <ExternalLink data-icon="inline-start" />
                  {t("打开 Tailscale DNS 设置")}
                </Button>
              ) : null}
              {!extractTailscaleAuthUrl(s.status.note) && needsTailscaleAclHelp(s.status.note) ? (
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  disabled={!!busy}
                  onClick={() => void run(t("正在打开 Tailscale ACL 设置"), "open_tool_setup", { tool: "tailscale_acls" })}
                >
                  <ExternalLink data-icon="inline-start" />
                  {t("打开 Tailscale ACL 设置")}
                </Button>
              ) : null}
              <Button
                type="button"
                size="sm"
                variant="outline"
                disabled={!!busy}
                onClick={() => void run(t("立即重试"), "toggle_connection", { enable: true })}
              >
                <RefreshCw data-icon="inline-start" />
                {t("立即重试")}
              </Button>
            </div>
          </div>
        ) : null}
        {usesTailscale && installed && !development && (s.status.tailscale_out_of_sync || preflight?.state === "out_of_sync") ? (
          <div className="mt-2">
            <Notice
              tone="warning"
              title={t("Tailscale 同步状态异常")}
            >
              <p>
                {t("检测到本机 Tailscale 可能无法连接协调服务器，可能导致自检失败或连接中断。请先查看 Tailscale 同步状态，并检查本机代理/VPN 环境（包括但不限于 TUN 模式、节点可用性与分流规则，可放行 tailscaled / tailscale / tailscale-ipn 进程、100.64.0.0/10 网段及 tailscale.com / tailscale.io 域名直连）。")}
              </p>
              {((s.status.tailscale_health && s.status.tailscale_health.length > 0) || (preflight?.health_warnings && preflight.health_warnings.length > 0)) ? (
                <p className="mt-1.5 break-words font-mono text-caption text-muted-foreground">
                  {(s.status.tailscale_health && s.status.tailscale_health.length > 0
                    ? s.status.tailscale_health
                    : preflight?.health_warnings ?? []
                  ).join(" · ")}
                </p>
              ) : null}
              <div className="mt-2 flex flex-wrap gap-2">
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  disabled={!!busy || refreshingTools || bridge.preflightChecking}
                  onClick={() => void refreshTools()}
                >
                  <RefreshCw data-icon="inline-start" />
                  {refreshingTools || bridge.preflightChecking ? t("正在检测…") : t("重新检测")}
                </Button>
              </div>
            </Notice>
          </div>
        ) : null}
        {usesTailscale && installed && !development && !s.status.funnel_up && preflight && (preflight.state === "logged_out" || preflight.state === "https_disabled") && !(s.desktop.desired_enabled && s.status.note.includes("HTTPS Certificates")) ? (
          <div className="mt-2">
            <Notice
              tone="warning"
              title={preflight.state === "https_disabled" ? t("尚未开启 Tailscale HTTPS Certificates") : t("Tailscale 尚未登录或未运行")}
            >
              <p>
                {preflight.state === "https_disabled"
                  ? t("未开启证书前，Funnel 与 Serve 都无法建立 HTTPS 隧道。请先在 Tailscale 管理台 DNS 页面开启 MagicDNS 与 HTTPS Certificates。")
                  : t("请先在系统托盘打开 Tailscale 客户端完成登录，再开启连接。")}
              </p>
              <div className="mt-2 flex flex-wrap gap-2">
                {preflight.state === "https_disabled" ? (
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    disabled={!!busy}
                    onClick={() => void run(t("正在打开 Tailscale DNS 设置"), "open_tool_setup", { tool: "tailscale_dns" })}
                  >
                    <ExternalLink data-icon="inline-start" />
                    {t("打开 Tailscale DNS 设置")}
                  </Button>
                ) : (
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    disabled={!!busy}
                    onClick={() => void run(t("正在打开工具说明"), "open_tool_setup", { tool: "tailscale_login" })}
                  >
                    <ExternalLink data-icon="inline-start" />
                    {t("登录帮助")}
                  </Button>
                )}
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  disabled={!!busy || refreshingTools || bridge.preflightChecking}
                  onClick={() => void refreshTools()}
                >
                  <RefreshCw data-icon="inline-start" />
                  {refreshingTools || bridge.preflightChecking ? t("正在检测…") : t("重新检测")}
                </Button>
              </div>
            </Notice>
          </div>
        ) : null}
        {current.kind === "cloudflare_named" ? (
          <div className="mt-2 flex flex-col gap-1.5" role="status">
            <div className="flex flex-wrap items-center gap-1.5">
              <Badge variant="outline">
                {t("进程")} · {s.status.cloudflared_running ? t("运行中") : t("已停止")}
              </Badge>
              <Badge variant="outline">
                {t("边缘连接")} · {s.status.funnel_up ? t("已就绪") : t("未就绪")}
              </Badge>
              <Badge variant="outline">
                {s.status.agent_peer_verified_at
                  ? t("Muse 实测可达")
                  : t("本机入口验证")} · {s.status.agent_peer_verified_at
                    ? new Date(s.status.agent_peer_verified_at).toLocaleString(language)
                    : s.status.agent_probe_at
                      ? new Date(s.status.agent_probe_at).toLocaleString(language)
                      : "—"}
                {s.status.agent_peer_verified_at
                  ? " ✓"
                  : s.status.agent_public_verified === true
                    ? " ✓"
                    : s.status.agent_public_verified === false
                      ? (s.status.agent_probe_inconclusive ? " ?" : " ✗")
                      : ""}
              </Badge>
            </div>
            {s.status.cloudflare_diagnostic ? (
              <p className="text-caption text-status-warn">
                {new Date(s.status.cloudflare_diagnostic.time).toLocaleString(language)} · {diagnostic(s.status.cloudflare_diagnostic.message)}
              </p>
            ) : null}
          </div>
        ) : null}
      </CardHeader>
      <CardContent><form noValidate className="flex flex-col gap-5" onSubmit={event => {
        event.preventDefault();
        if (!dirty || busy || (!installed && !development)) return;
        if (!valid) {
          setTouched({ tunnel_id: true, hostname: true, https_port: true });
          (errors.https_port ? portInput : errors.tunnel_id ? tunnelInput : hostnameInput).current?.focus();
          return;
        }
        const provider = normalize(draft);
        const providerName = t(providerLabels[provider.kind]) + (provider.kind !== "cloudflare_named" && effectivePort(provider.https_port) !== 443 ? ` (:${effectivePort(provider.https_port)})` : "");
        const timing = s.desktop.desired_enabled ? t("切换将短暂中断连接。") : t("更改将在下次开启连接时使用。");
        confirm({ title: t("应用连接更改？"), description: t("将使用 {0}。{1}入口地址改变后需要在 Muse 更新地址。", providerName, timing), action: t("应用更改"), execute: async () => {
          const result = await run(t("正在应用连接方式"), "save_provider", { provider }, t("连接方式已应用"));
          if (result.ok) {
            setDraft(provider);
            const savedPort = effectivePort(provider.https_port);
            setCustomPortMode(provider.kind === "tailscale_serve" && !isPresetPort(savedPort));
            setCustomPortText(String(savedPort));
          }
          return result.ok;
        } });
      }}>
        <FieldGroup>
          <Field>
            <FieldLabel htmlFor="provider">{t("提供方")}</FieldLabel>
            <Select name="provider" value={draft.kind} onValueChange={value => {
              const nextKind = value as ProviderKind;
              setDraft(v => {
                const currentPort = effectivePort(v.https_port);
                const nextPort = nextKind === "tailscale" && !isPresetPort(currentPort) ? 443 : currentPort;
                setCustomPortMode(nextKind === "tailscale_serve" && !isPresetPort(nextPort));
                setCustomPortText(String(nextPort));
                const savedCf = s.desktop.saved_cloudflare;
                const tunnel_id = nextKind === "cloudflare_named"
                  ? (v.tunnel_id.trim() || savedCf?.tunnel_id || "")
                  : v.tunnel_id;
                const hostname = nextKind === "cloudflare_named"
                  ? (v.hostname.trim() || savedCf?.hostname || "")
                  : v.hostname;
                return { ...v, kind: nextKind, tunnel_id, hostname, https_port: nextPort };
              });
              setRouted(false);
            }}>
              <SelectTrigger id="provider" className="w-full"><SelectValue /></SelectTrigger>
              <SelectContent><SelectGroup>{Object.entries(providerLabels).map(([value, label]) => <SelectItem value={value} key={value}>{t(label)}</SelectItem>)}</SelectGroup></SelectContent>
            </Select>
            <FieldDescription>{draft.kind === "tailscale" ? t("入口经公网可达，靠令牌鉴权；需要 Tailscale 已登录，并具备 Funnel 授权。") : draft.kind === "tailscale_serve" ? t("仅限同一 Tailnet 内网访问，不暴露公网；需 Muse 云电脑已加入同一 Tailscale 网络。") : t("需要 Cloudflare 账户下的可用域名与命名隧道。")}</FieldDescription>
          </Field>
          {usesTailscale ? <>
            <Field data-invalid={touched.https_port && !!errors.https_port}>
              <FieldLabel htmlFor="tailscale-https-port">{t("HTTPS 端口")}</FieldLabel>
              <Select value={selectedPortValue} onValueChange={value => {
                if (value === "custom") {
                  setCustomPortMode(true);
                  const currentPort = effectivePort(draft.https_port);
                  setCustomPortText(String(currentPort));
                  setDraft(v => ({ ...v, https_port: currentPort }));
                  requestAnimationFrame(() => portInput.current?.focus());
                } else {
                  const port = Number(value);
                  setCustomPortMode(false);
                  setCustomPortText(String(port));
                  setDraft(v => ({ ...v, https_port: port }));
                }
              }}>
                <SelectTrigger id="tailscale-https-port" className="w-full"><SelectValue /></SelectTrigger>
                <SelectContent><SelectGroup>
                  <SelectItem value="443">{t("443（默认）")}</SelectItem>
                  <SelectItem value="8443">8443</SelectItem>
                  <SelectItem value="10000">10000</SelectItem>
                  {draft.kind === "tailscale_serve" ? <SelectItem value="custom">{t("自定义端口")}</SelectItem> : null}
                </SelectGroup></SelectContent>
              </Select>
              {draft.kind === "tailscale_serve" && customPortMode ? (
                <Input
                  ref={portInput}
                  id="tailscale-custom-port"
                  name="https_port"
                  inputMode="numeric"
                  autoComplete="off"
                  spellCheck={false}
                  value={customPortText}
                  onBlur={() => setTouched(v => ({ ...v, https_port: true }))}
                  onChange={event => {
                    const raw = event.target.value.replace(/[^\d]/g, "").slice(0, 5);
                    setCustomPortText(raw);
                    const parsed = raw ? Number(raw) : 0;
                    setDraft(v => ({ ...v, https_port: parsed }));
                  }}
                  aria-invalid={touched.https_port && !!errors.https_port}
                  aria-describedby={touched.https_port && errors.https_port ? "https-port-error" : "https-port-help"}
                  placeholder={t("例如 8443 或 18443")}
                />
              ) : null}
              <FieldDescription id="https-port-help">
                {draft.kind === "tailscale"
                  ? t("443 已被其他 Tailscale 服务占用时，可改用 8443 或 10000。")
                  : t("默认 443；如 443 已被其他服务占用，可改用其他端口（1–65535），不会影响其他端口上的服务。")}
              </FieldDescription>
              {touched.https_port && errors.https_port ? <FieldError id="https-port-error">{errors.https_port}</FieldError> : null}
            </Field>
          </> : null}
          {draft.kind === "cloudflare_named" ? <>
            <Field data-invalid={touched.tunnel_id && !!errors.tunnel_id}>
              <FieldLabel htmlFor="tunnel-id">{t("隧道 ID 或名称")}</FieldLabel>
              <Input ref={tunnelInput} id="tunnel-id" name="tunnel_id" autoComplete="off" spellCheck={false} required value={draft.tunnel_id} onBlur={() => setTouched(v => ({ ...v, tunnel_id: true }))} onChange={e => { setDraft(v => ({ ...v, tunnel_id: e.target.value })); setRouted(false); }} aria-invalid={touched.tunnel_id && !!errors.tunnel_id} aria-describedby={touched.tunnel_id && errors.tunnel_id ? "tunnel-id-error" : undefined} placeholder={t("输入或从下方已授权列表选择")} />
              {touched.tunnel_id && errors.tunnel_id ? <FieldError id="tunnel-id-error">{errors.tunnel_id}</FieldError> : null}
            </Field>
            <Field data-invalid={touched.hostname && !!errors.hostname}>
              <FieldLabel htmlFor="hostname">{t("主机名")}</FieldLabel>
              <Input ref={hostnameInput} id="hostname" name="hostname" autoComplete="off" spellCheck={false} required value={draft.hostname} onBlur={() => setTouched(v => ({ ...v, hostname: true }))} onChange={e => { setDraft(v => ({ ...v, hostname: e.target.value })); setRouted(false); }} aria-invalid={touched.hostname && !!errors.hostname} aria-describedby={touched.hostname && errors.hostname ? "hostname-error" : "hostname-help"} placeholder={t("例如 muse.example.com")} />
              <FieldDescription id="hostname-help">{t("只填写域名，不含 https://、端口或路径。")}</FieldDescription>
              {touched.hostname && errors.hostname ? <FieldError id="hostname-error">{errors.hostname}</FieldError> : null}
            </Field>
          </> : null}
        </FieldGroup>
        {statusHint ? <p className="text-caption text-muted-foreground" role="status">{statusHint}</p> : null}
        <div className="flex flex-wrap items-center gap-3">
          <Button type="submit" disabled={!!busy || !dirty || !valid || (!installed && !development)}>
            <Save data-icon="inline-start" />
            {s.desktop.desired_enabled ? t("应用并切换") : t("应用更改")}
          </Button>
          {!guiding || dirty ? (
            <Button type="button" variant="ghost" disabled={!!busy} onClick={() => void run(t("正在打开工具说明"), "open_tool_setup", { tool: needsCloudflare ? "cloudflared" : installed ? (draft.kind === "tailscale_serve" ? "tailscale_serve" : "tailscale_login") : "tailscale" })}>
              <ExternalLink data-icon="inline-start" />
              {installed ? (draft.kind === "tailscale_serve" ? t("Serve 说明") : t("登录帮助")) : (needsCloudflare ? t("下载 cloudflared") : t("下载 Tailscale"))}
            </Button>
          ) : null}
          {!installed && !development ? (
            <Button type="button" variant="outline" disabled={!!busy || refreshingTools} onClick={() => void refreshTools()}>
              <RefreshCw data-icon="inline-start" />
              {refreshingTools ? t("正在检测…") : t("重新检测")}
            </Button>
          ) : null}
          {dirty ? (
            <Button type="button" variant="ghost" disabled={!!busy} onClick={() => {
              const resetPort = effectivePort(current.https_port);
              setDraft(current);
              setCustomPortMode(current.kind === "tailscale_serve" && !isPresetPort(resetPort));
              setCustomPortText(String(resetPort));
              setTouched({ tunnel_id: false, hostname: false, https_port: false });
              setRouted(false);
            }}>
              {t("撤销更改")}
            </Button>
          ) : null}
        </div>
      </form></CardContent>
    </Card>

    {usesTailscale ? (
      <Card>
        <CardHeader>
          <CardTitle>{draft.kind === "tailscale_serve" ? t("Tailnet 内网连接说明") : t("Tailscale Funnel 公网连接说明")}</CardTitle>
          <CardDescription>
            {draft.kind === "tailscale_serve"
              ? t("无需手动输入 tailscale serve 命令，由本应用自动托管 HTTPS :{0} 内网转发。", draftDisplayPort)
              : t("由本应用自动托管公网 HTTPS :{0} 转发，适合 Muse 云电脑跨网络访问。", draftDisplayPort)}
          </CardDescription>
        </CardHeader>
        <CardContent className="flex flex-col gap-3 text-sm">
          <ul className="list-disc space-y-1.5 pl-4 text-caption text-muted-foreground">
            {draft.kind === "tailscale_serve" ? (
              <li>{t("自动托管与复用：开启连接后自动转发 HTTPS :{0} 到本机文件服务，不暴露公网；若此前已手动运行过同端口的 tailscale serve，开启后会自动识别复用。", draftDisplayPort)}</li>
            ) : (
              <li>{t("若 Muse 的云电脑已加入与本机相同的 Tailscale 网络，也可改用 Tailscale Serve（仅内网），无需配置 Funnel 公网授权；否则请使用 Funnel。")}</li>
            )}
            <li>
              {(draft.kind === "tailscale_serve"
                ? t("需在 Tailscale 管理台开启 {magicdns} 与 {https}，并确保 Muse 云电脑已加入同一 Tailscale 网络；否则请改用 Tailscale Funnel 或 Cloudflare 命名隧道。")
                : t("开启前需完成本机 Tailscale 登录，并在 Tailscale 管理台 DNS 页面开启 {magicdns} 与 {https}；首次开启公网入口时按提示完成 Funnel 授权即可。"))
                .split(/(\{magicdns\}|\{https\})/)
                .map((part, index) => {
                  if (part !== "{magicdns}" && part !== "{https}") return <span key={index}>{part}</span>;
                  const label = part === "{magicdns}" ? "MagicDNS" : "HTTPS Certificates";
                  const tip = part === "{magicdns}"
                    ? t("让同一 Tailnet 内的 Muse 云电脑直接解析本机的 .ts.net 域名，无需填写内网 IP。")
                    : t("让本机自动签发受信任的 HTTPS 证书，避免开启连接或健康检查因证书无效失败。");
                  return (
                    <Tooltip key={label}>
                      <TooltipTrigger asChild>
                        <button
                          type="button"
                          disabled={!!busy}
                          onClick={() => void run(t("正在打开 Tailscale DNS 设置"), "open_tool_setup", { tool: "tailscale_dns" })}
                          className="inline cursor-pointer font-medium text-sky-400 underline decoration-sky-400/50 underline-offset-4 transition-colors hover:text-sky-300 focus-visible:outline focus-visible:outline-ring disabled:pointer-events-none disabled:opacity-50"
                        >
                          {label}
                        </button>
                      </TooltipTrigger>
                      <TooltipContent className="max-w-64">{tip}</TooltipContent>
                    </Tooltip>
                  );
                })}
            </li>
          </ul>
          <div
            data-slot="tailscale-mesh-notice"
            className="flex flex-col gap-2 rounded-xl border border-border/80 bg-muted/30 px-3.5 py-2.5 text-caption leading-5 text-muted-foreground"
          >
            <div className="flex items-start gap-2">
              <ShieldCheck className="mt-0.5 size-3.5 shrink-0 text-foreground/80" />
              <div className="flex min-w-0 flex-1 flex-col gap-1.5">
                <p className="text-foreground/90">
                  <span>
                    {draft.kind === "tailscale_serve"
                      ? t("组网安全提醒：不暴露公网，但 Tailscale 默认允许同一账号下的设备互相访问本机共享服务。若本机未开启文件共享或远程桌面可放心使用；若开过，建议按需核对或通过访问控制收紧。")
                      : t("组网安全提醒：Funnel 入口公网可达且依赖令牌校验（建议在「权限 → 远程审批」开启独立密码）；同时本机仍处于 Tailscale 网络内，若同网段连有其他设备，也建议按需核对本机共享或远程桌面开关。")}
                  </span>
                  <Tooltip>
                    <TooltipTrigger asChild>
                      <button
                        type="button"
                        data-slot="tailscale-mesh-help"
                        aria-label={t("查看当前系统的收紧指引")}
                        className="ml-1 inline-flex cursor-pointer align-middle text-muted-foreground transition-colors hover:text-foreground focus-visible:outline focus-visible:outline-ring"
                      >
                        <CircleHelp className="size-3.5" aria-hidden="true" />
                      </button>
                    </TooltipTrigger>
                    <TooltipContent className="max-w-80 leading-5">
                      {meshHoverTip}
                    </TooltipContent>
                  </Tooltip>
                </p>
                <div className="flex flex-wrap items-center gap-2">
                  <button
                    type="button"
                    aria-expanded={meshChecklistOpen}
                    aria-controls="tailscale-mesh-checklist"
                    onClick={() => setMeshChecklistOpen((open) => !open)}
                    className="inline-flex w-fit cursor-pointer items-center gap-1 text-xs font-medium text-foreground underline decoration-border underline-offset-4 transition-colors hover:opacity-80 focus-visible:outline focus-visible:outline-ring"
                  >
                    {meshChecklistOpen ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
                    <span>{meshChecklistOpen ? t("收起自查清单") : t("查看端口与自查清单")}</span>
                  </button>
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    className="h-7 px-2.5 text-xs"
                    disabled={!!busy || auditingMesh}
                    onClick={() => void runMeshAudit()}
                  >
                    <ShieldCheck data-icon="inline-start" className="size-3.5" />
                    {auditingMesh ? t("正在自查…") : t("一键只读自查")}
                  </Button>
                </div>
              </div>
            </div>
            {meshChecklistOpen ? (
              <ul
                id="tailscale-mesh-checklist"
                className="list-disc space-y-1 border-t border-border/60 pt-2 pl-5 text-caption leading-5 text-muted-foreground"
              >
                <li>{meshPlatformChecklist}</li>
                <li>{meshAclChecklist}</li>
                <li>{t("说明：MuseLink 仅作安全提醒，不会改动你的系统防火墙或共享设置。")}</li>
              </ul>
            ) : null}
          </div>
        </CardContent>
      </Card>
    ) : null}

    {draft.kind === "cloudflare_named" ? <Card><CardHeader><CardTitle>{t("命名隧道向导")}</CardTitle><CardDescription>{t("授权、隧道、主机名依次配置。没有域名时可保留 Tailscale。")}</CardDescription></CardHeader><CardContent className="flex flex-col gap-5">
      <Progress value={((authorized ? 1 : 0) + (draft.tunnel_id ? 1 : 0) + (routed ? 1 : 0)) / 3 * 100} aria-label={t("域名向导配置进度")} />
      <FieldGroup>
        <Field><FieldLabel>{t("账户授权")}</FieldLabel><FieldDescription>{t("在浏览器选择可用域名并完成授权，凭证保存在本机。")}</FieldDescription><div className="flex flex-wrap gap-3"><Button variant="outline" disabled={!!busy || development || !installed} onClick={async () => { const result = await command("login"); if (result.ok) { setAuthorized(true); await refreshTunnels(); } }}><ExternalLink data-icon="inline-start" />{t("打开浏览器授权")}</Button><Button variant="ghost" disabled={!!busy || development} onClick={() => void run(t("正在打开域名控制台"), "open_tool_setup", { tool: "domains" })}>{t("查看账户域名")}</Button></div></Field><Separator />
        <Field><FieldLabel htmlFor="existing-tunnel">{t("已有隧道")}</FieldLabel><Select name="existing_tunnel" value={tunnels.some(t => t.id === draft.tunnel_id) ? draft.tunnel_id : ""} onValueChange={value => { setDraft(v => ({ ...v, tunnel_id: value })); setRouted(false); }}><SelectTrigger id="existing-tunnel" className="w-full"><SelectValue placeholder={t("授权后刷新列表")} /></SelectTrigger><SelectContent><SelectGroup>{tunnels.map(t => <SelectItem value={t.id} key={t.id}>{t.name} · {t.id.slice(0, 8)}</SelectItem>)}</SelectGroup></SelectContent></Select><Button variant="outline" className="self-start" disabled={!!busy || development || !installed} onClick={() => void refreshTunnels()}><RefreshCw data-icon="inline-start" />{t("刷新隧道列表")}</Button></Field>
        <Field><FieldLabel htmlFor="new-tunnel-name">{t("创建新隧道")}</FieldLabel><Input id="new-tunnel-name" name="new_tunnel_name" autoComplete="off" spellCheck={false} value={newName} onChange={e => setNewName(e.target.value)} placeholder={t("例如 muse-files")} /><Button variant="outline" className="self-start" disabled={!!busy || development || !installed || !/^[a-zA-Z0-9_-]{1,100}$/.test(newName.trim())} onClick={() => confirm({ title: t("创建 Cloudflare 隧道？"), description: t("将在当前已授权账户创建 {0}，不会覆盖已有隧道。", newName.trim()), action: t("创建隧道"), execute: async () => { const result = await command("create", { name: newName.trim() }); if (result.ok) await refreshTunnels(); return result.ok; } })}>{t("确认创建隧道")}</Button></Field><Separator />
        <Field><FieldLabel>{t("绑定主机名")}</FieldLabel><FieldDescription>{t("将上方主机名绑定到所选隧道。已有冲突记录将报错。")}</FieldDescription><Button variant="outline" className="self-start" disabled={!!busy || development || !installed || !valid} onClick={() => confirm({ title: t("绑定此主机名？"), description: t("将在 Cloudflare 将 {0} 绑定至隧道 {1}。成功后再应用连接更改。", draft.hostname.trim(), draft.tunnel_id.trim()), action: t("确认绑定"), execute: async () => { const result = await command("route", { name: draft.tunnel_id.trim(), hostname: draft.hostname.trim() }); if (result.ok) setRouted(true); return result.ok; } })}>{routed ? t("主机名已绑定") : t("确认绑定主机名")}</Button></Field>
      </FieldGroup>
    </CardContent></Card> : null}

    {!guiding ? (
      <AgentConnection
        bridge={bridge}
        snapshot={s}
        deviceName={deviceName}
        onEditDeviceName={() => {
          const input = document.getElementById("connection-device-name");
          input?.scrollIntoView({ block: "center", behavior: "smooth" });
          input?.focus();
        }}
        confirm={confirm}
      />
    ) : null}

    <TailscaleMeshAuditDialog
      open={meshAuditOpen}
      onOpenChange={setMeshAuditOpen}
      report={meshAuditReport}
      running={auditingMesh}
      onRerun={() => void runMeshAudit()}
    />
  </div>;
}
