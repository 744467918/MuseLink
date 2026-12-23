import { useEffect, useRef, useState } from "react";
import { AlertTriangle, Check, Copy, Laptop, Pencil, RefreshCw, ShieldCheck, Smartphone, Trash2 } from "lucide-react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { toast } from "sonner";
import { useLanguage } from "@/lib/i18n";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Separator } from "@/components/ui/separator";
import { Switch } from "@/components/ui/switch";
import { AppTooltip } from "@/components/ui/tooltip";
import type { Confirmation } from "@/components/feedback";
import { publicAddress } from "@/lib/setup-progress";
import {
  formatTime,
  type BridgeModel,
  type IssuedPairingCode,
  type RemoteApprovalDeviceView,
  type RemoteApprovalMode,
  type RemoteDeviceIcon,
} from "@/lib/use-bridge";

function formatCountdown(msLeft: number) {
  const sec = Math.max(0, Math.ceil(msLeft / 1000));
  const m = Math.floor(sec / 60);
  const s = sec % 60;
  return `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
}

function inferDeviceIcon(platform: string, label: string): RemoteDeviceIcon {
  const hint = `${platform} ${label}`.toLowerCase();
  if (/(iphone|ipad|android|ios|phone|mobile)/.test(hint)) {
    return "phone";
  }
  return "computer";
}

function DeviceIcon({
  icon,
  platform,
  label,
}: {
  icon?: RemoteDeviceIcon | null;
  platform: string;
  label: string;
}) {
  const resolved = icon ?? inferDeviceIcon(platform, label);
  if (resolved === "phone") {
    return <Smartphone className="size-[22px] shrink-0 text-muted-foreground" />;
  }
  return <Laptop className="size-[22px] shrink-0 text-muted-foreground" />;
}

export default function RemoteApprovalPanel({
  bridge,
  confirm,
  execEnabled,
  onOpenConnection,
}: {
  bridge: BridgeModel;
  confirm: (value: Confirmation) => void;
  execEnabled: boolean;
  onOpenConnection?: () => void;
}) {
  const { language, t } = useLanguage();
  const snapshot = bridge.snapshot;
  const remote = snapshot?.remote_approval;
  const [copiedUrl, setCopiedUrl] = useState(false);
  const [copiedDialogUrl, setCopiedDialogUrl] = useState(false);
  const [pairDialogOpen, setPairDialogOpen] = useState(false);
  const [issuedCode, setIssuedCode] = useState<IssuedPairingCode | null>(null);
  const [issuingCode, setIssuingCode] = useState(false);
  const [pinDialogOpen, setPinDialogOpen] = useState(false);
  const [pinValue, setPinValue] = useState("");
  const [pinConfirm, setPinConfirm] = useState("");
  const [editingDevice, setEditingDevice] = useState<RemoteApprovalDeviceView | null>(null);
  const [editingNote, setEditingNote] = useState("");
  const [editingIcon, setEditingIcon] = useState<RemoteDeviceIcon>("computer");
  const [refreshingList, setRefreshingList] = useState(false);
  const [now, setNow] = useState(() => Date.now());
  const expiredCancelledRef = useRef(false);
  const deviceCountOnOpenRef = useRef(0);

  useEffect(() => {
    if (!pairDialogOpen && !remote?.pending_pairing) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [pairDialogOpen, remote?.pending_pairing]);

  // Auto-destroy expired pairing code on backend once countdown hits 0
  useEffect(() => {
    if (!pairDialogOpen || !issuedCode) return;
    if (issuedCode.expires_at_ms <= now && !expiredCancelledRef.current) {
      expiredCancelledRef.current = true;
      void bridge.run(t("正在作废配对码"), "cancel_remote_pairing_code", undefined, undefined, false);
    }
  }, [pairDialogOpen, issuedCode, now, bridge, t]);

  // Auto-close pairing dialog when a new device finishes binding
  useEffect(() => {
    if (!pairDialogOpen || !remote) return;
    if (remote.devices.length > deviceCountOnOpenRef.current) {
      setPairDialogOpen(false);
      setIssuedCode(null);
      toast.success(t("新设备已绑定"));
    }
  }, [pairDialogOpen, remote, t]);

  if (!snapshot || !remote) return null;

  const busy = !!bridge.busy;
  const isDev = snapshot.profile === "development";
  const hostDeviceName =
    snapshot.desktop.device_name?.trim() || snapshot.suggested_device_name?.trim() || "MuseLink";
  const origin = publicAddress(snapshot);
  const approvalUrl = origin
    ? `${origin.replace(/\/+$/, "")}/approval`
    : isDev && snapshot.status.api_up
      ? `http://127.0.0.1:${snapshot.status.api_port}/approval`
      : null;
  const tailnetOnly = snapshot.desktop.provider.kind === "tailscale_serve";
  const publicWithoutPin = remote.enabled && !isDev && !tailnetOnly && !remote.has_pin;
  const modeHint =
    remote.mode === "remote_only"
      ? t("仅允许在远程网页放行；本机不弹窗且禁用放行按钮（无远程在线时超时过期）。")
      : remote.mode === "both"
        ? t("本机强制弹窗与远程网页同时提醒，先确认的一端立即生效。")
        : t("远程在线时不强制弹窗提醒（主窗口已打开仍可见），离线时自动回退本机弹窗。");

  const copyText = async (value: string, onOk: () => void) => {
    try {
      await navigator.clipboard.writeText(value);
      onOk();
    } catch {
      toast.error(t("复制失败，请手动选中复制。"));
    }
  };

  const openApprovalInBrowser = async () => {
    if (!approvalUrl) return;
    try {
      await openUrl(approvalUrl);
    } catch {
      toast.error(t("无法自动打开浏览器，请复制地址后手动访问。"));
    }
  };

  const refreshDevices = async () => {
    setRefreshingList(true);
    try {
      await bridge.refresh();
    } finally {
      setTimeout(() => setRefreshingList(false), 300);
    }
  };

  const updateConfig = (enabled: boolean, mode: RemoteApprovalMode) => {
    void bridge.run(
      t("正在更新跨设备远程审批设置"),
      "set_remote_approval_config",
      { enabled, mode },
      enabled ? t("跨设备远程审批已更新") : t("跨设备远程审批已关闭"),
    );
  };

  const generateCode = async () => {
    setIssuingCode(true);
    expiredCancelledRef.current = false;
    try {
      const res = await bridge.run<IssuedPairingCode>(
        t("正在生成一次性配对码"),
        "create_remote_pairing_code",
        { label: "" },
        undefined,
      );
      if (res.ok) {
        setIssuedCode(res.data);
        setNow(Date.now());
      } else {
        setPairDialogOpen(false);
      }
    } finally {
      setIssuingCode(false);
    }
  };

  const openPairDialog = () => {
    deviceCountOnOpenRef.current = remote.devices.length;
    setIssuedCode(null);
    setCopiedDialogUrl(false);
    setPairDialogOpen(true);
    void generateCode();
  };

  const handlePairDialogOpenChange = (next: boolean) => {
    setPairDialogOpen(next);
    if (!next) {
      const shouldCancel = Boolean(issuedCode || remote.pending_pairing);
      setIssuedCode(null);
      expiredCancelledRef.current = false;
      if (shouldCancel) {
        void bridge.run(t("正在作废配对码"), "cancel_remote_pairing_code", undefined, undefined, false);
      }
    }
  };

  const saveDeviceEdits = async () => {
    if (!editingDevice) return;
    const res = await bridge.run(
      t("正在保存设备信息"),
      "update_remote_approval_device_note",
      { deviceId: editingDevice.id, note: editingNote.trim(), icon: editingIcon },
      t("审批设备信息已保存"),
    );
    if (res.ok) {
      setEditingDevice(null);
      setEditingNote("");
    }
  };

  const savePin = async () => {
    if (pinValue.trim().length < 4) {
      toast.error(t("高风险确认密码至少需要 4 位字符"));
      return;
    }
    if (pinValue !== pinConfirm) {
      toast.error(t("两次输入的密码不一致"));
      return;
    }
    const res = await bridge.run(
      t("正在保存高风险确认密码"),
      "set_remote_approval_pin",
      { pin: pinValue },
      t("远程高风险确认密码已保存"),
    );
    if (res.ok) {
      setPinValue("");
      setPinConfirm("");
      setPinDialogOpen(false);
    }
  };

  const codeRemainingMs = issuedCode ? issuedCode.expires_at_ms - now : 0;
  const codeExpired = Boolean(issuedCode && codeRemainingMs <= 0);

  return (
    <div id="remote-approval-card" tabIndex={-1} className="page-stack focus-visible:outline-none">
      {/* 1. 顶部总开关与通知策略卡 */}
      <Card>
        <CardHeader>
          <div className="flex flex-wrap items-center gap-2">
            <CardTitle>{t("跨设备远程审批")}</CardTitle>
            <Badge variant={remote.enabled ? (publicWithoutPin ? "warning" : "secondary") : "outline"}>
              {!remote.enabled
                ? t("已关闭")
                : publicWithoutPin
                  ? t("建议设密码")
                  : remote.active_clients > 0
                    ? t("在线 {0} 台", remote.active_clients)
                    : t("已开启")}
            </Badge>
          </div>
          <CardDescription>
            {execEnabled
              ? t("可在其他任意设备浏览器打开审批网页，用于远程审批协作任务与受控命令（不支持远程扩大授权目录）")
              : t("当前未开启远程命令执行；开启后可在手机或其他设备审批 Muse 协作任务与反向交接。")}
          </CardDescription>
          <CardAction>
            <Switch
              id="remote-approval-switch"
              aria-label={t("远程审批")}
              checked={remote.enabled}
              disabled={busy}
              onCheckedChange={(next) => updateConfig(next, remote.mode)}
            />
          </CardAction>
        </CardHeader>

        {remote.enabled ? (
          <CardContent className="flex flex-col gap-4">
            {publicWithoutPin ? (
              <div
                role="alert"
                className="flex flex-col gap-2.5 rounded-lg border border-status-warning/45 bg-banner-sandbox-bg/35 px-3.5 py-3"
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
                  <Button
                    type="button"
                    size="sm"
                    variant="default"
                    disabled={busy}
                    onClick={() => {
                      setPinValue("");
                      setPinConfirm("");
                      setPinDialogOpen(true);
                    }}
                  >
                    {t("设置确认密码")}
                  </Button>
                  {onOpenConnection ? (
                    <Button type="button" size="sm" variant="outline" disabled={busy} onClick={onOpenConnection}>
                      {t("改用内网连接")}
                    </Button>
                  ) : null}
                </div>
              </div>
            ) : null}

            <div className="flex flex-wrap items-center justify-between gap-3">
              <div className="flex min-w-0 flex-1 flex-col gap-1">
                <span className="text-sm font-medium text-foreground">{t("审批通知方式")}</span>
                <span className="text-caption text-muted-foreground">{modeHint}</span>
              </div>
              <Select
                value={remote.mode}
                disabled={busy}
                onValueChange={(value) => updateConfig(true, value as RemoteApprovalMode)}
              >
                <SelectTrigger className="min-w-[168px]">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="remote_preferred">{t("远程优先（推荐）")}</SelectItem>
                  <SelectItem value="remote_only">{t("仅远程网页")}</SelectItem>
                  <SelectItem value="both">{t("本机与远程同时")}</SelectItem>
                </SelectContent>
              </Select>
            </div>
          </CardContent>
        ) : null}
      </Card>

      {remote.enabled ? (
        <div className="grid grid-cols-1 gap-5 lg:grid-cols-12">
          {/* 2. 左列：接入入口与高风险密码安全卡 */}
          <Card className="lg:col-span-5">
            <CardHeader>
              <CardTitle>{t("接入与安全")}</CardTitle>
              <CardDescription>
                {t("在手机或其他电脑浏览器打开下方地址，输入 6 位配对码完成绑定。")}
              </CardDescription>
            </CardHeader>
            <CardContent className="flex flex-col gap-5">
              {/* 我的远程审批网址 */}
              <div className="flex flex-col gap-2">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="text-sm font-medium text-foreground">{t("我的远程审批网址")}</span>
                  <Badge variant="outline">
                    {isDev ? t("开发本地预览") : tailnetOnly ? t("仅 Tailnet 内网") : t("公网 HTTPS")}
                  </Badge>
                </div>
                {approvalUrl ? (
                  <div className="flex min-w-0 items-center gap-2">
                    <AppTooltip content={approvalUrl} className="max-w-sm break-all">
                      <button
                        type="button"
                        onClick={() => void openApprovalInBrowser()}
                        className="h-9 min-w-0 flex-1 cursor-pointer truncate rounded-md border border-input bg-background/70 px-3 text-left font-mono text-xs text-muted-foreground transition-colors hover:border-foreground/30 hover:text-foreground"
                      >
                        {approvalUrl}
                      </button>
                    </AppTooltip>
                    <Button
                      type="button"
                      size="icon-sm"
                      variant="outline"
                      aria-label={t("复制远程审批网址")}
                      className="size-9 shrink-0"
                      onClick={() =>
                        void copyText(approvalUrl, () => {
                          setCopiedUrl(true);
                          toast.success(t("远程审批地址已复制"));
                          setTimeout(() => setCopiedUrl(false), 2000);
                        })
                      }
                    >
                      {copiedUrl ? <Check className="size-3.5 text-status-success" /> : <Copy className="size-3.5" />}
                    </Button>
                  </div>
                ) : (
                  <p className="text-caption text-muted-foreground">{t("开启连接后将在此显示远程审批入口地址。")}</p>
                )}
              </div>

              <Separator />

              {/* 高风险确认密码 (PIN) */}
              <div className="flex flex-col gap-3">
                <div className="flex flex-col gap-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="text-sm font-medium text-foreground">{t("高风险确认密码")}</span>
                    <Badge variant={remote.has_pin ? "secondary" : "outline"}>
                      {remote.has_pin ? t("已设置") : t("未设置")}
                    </Badge>
                  </div>
                  <span className="text-caption text-muted-foreground">
                    {t("给远程网页放行高风险操作或开启完全放行时增加一道独立密码锁")}
                  </span>
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    disabled={busy}
                    onClick={() => {
                      setPinValue("");
                      setPinConfirm("");
                      setPinDialogOpen(true);
                    }}
                  >
                    {remote.has_pin ? t("修改密码") : t("设置密码")}
                  </Button>
                  {remote.has_pin ? (
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      disabled={busy}
                      onClick={() =>
                        confirm({
                          title: t("移除远程高风险确认密码？"),
                          description: t("移除后，已配对的远程浏览器放行高风险命令或开启完全放行时将不再要求输入密码。"),
                          action: t("确认移除"),
                          variant: "danger",
                          execute: async () =>
                            (
                              await bridge.run(
                                t("正在移除高风险确认密码"),
                                "clear_remote_approval_pin",
                                undefined,
                                t("已移除远程高风险确认密码"),
                              )
                            ).ok,
                        })
                      }
                    >
                      {t("移除")}
                    </Button>
                  ) : null}
                </div>
              </div>
            </CardContent>
          </Card>

          {/* 3. 右列：已配对远程设备管理卡 */}
          <Card className="lg:col-span-7">
            <CardHeader>
              <div className="flex items-center gap-1.5">
                <CardTitle>{t("我的远程设备（{0}）", remote.devices.length)}</CardTitle>
                <AppTooltip content={t("刷新设备列表")}>
                  <Button
                    type="button"
                    size="icon-sm"
                    variant="ghost"
                    disabled={busy || refreshingList}
                    aria-label={t("刷新设备列表")}
                    className="size-7"
                    onClick={() => void refreshDevices()}
                  >
                    <RefreshCw className={`size-3.5 text-muted-foreground ${refreshingList ? "animate-spin" : ""}`} />
                  </Button>
                </AppTooltip>
              </div>
              <CardAction>
                <div className="flex flex-wrap items-center gap-1.5">
                  {remote.devices.length > 0 ? (
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      className="text-status-error hover:text-status-error"
                      disabled={busy}
                      onClick={() =>
                        confirm({
                          title: t("解绑全部远程审批设备？"),
                          description: t("所有已绑定的远程浏览器会立即失效，需重新生成配对码才能审批。"),
                          action: t("全部解绑"),
                          variant: "danger",
                          execute: async () =>
                            (
                              await bridge.run(
                                t("正在解绑全部设备"),
                                "revoke_all_remote_approval_devices",
                                undefined,
                                t("已解绑全部远程审批设备"),
                              )
                            ).ok,
                        })
                      }
                    >
                      {t("全部解绑")}
                    </Button>
                  ) : null}
                  <Button type="button" size="sm" variant="default" disabled={busy} onClick={openPairDialog}>
                    {t("新增设备")}
                  </Button>
                </div>
              </CardAction>
            </CardHeader>
            <CardContent className="flex flex-1 flex-col">
              {remote.devices.length === 0 ? (
                <div className="flex flex-1 items-center justify-center px-4 py-8 text-center">
                  <p className="max-w-sm text-caption leading-relaxed text-muted-foreground">
                    {t("尚未配对任何远程审批设备。点击上方「新增设备」，在手机或另一台电脑浏览器打开审批网页并输入配对码即可绑定。")}
                  </p>
                </div>
              ) : (
                <div className="flex flex-col divide-y divide-border">
                  {remote.devices.map((dev) => {
                    const platformChips = dev.platform
                      ? dev.platform
                          .split("·")
                          .map((s) => s.trim())
                          .filter(Boolean)
                      : [];
                    return (
                      <div key={dev.id} className="flex flex-wrap items-center justify-between gap-2 py-3.5 first:pt-0 last:pb-0">
                        <div className="flex min-w-0 flex-1 items-center gap-2.5">
                          <div className="flex size-10 shrink-0 items-center justify-center rounded-lg border border-border bg-muted/30">
                            <DeviceIcon icon={dev.icon} platform={dev.platform} label={dev.label} />
                          </div>
                          <div className="flex min-w-0 flex-1 flex-col gap-1">
                            <div className="flex flex-wrap items-center gap-1.5">
                              <span className="truncate text-sm font-medium text-foreground">{dev.label}</span>
                              <span
                                className={`inline-flex items-center rounded-full border px-[7px] py-px text-[11px] leading-4 font-medium ${
                                  dev.online
                                    ? "border-status-success text-status-success"
                                    : "border-border text-muted-foreground"
                                }`}
                              >
                                {dev.online ? t("在线") : t("离线")}
                              </span>
                              {dev.note ? (
                                <span className="inline-flex items-center rounded-full bg-secondary px-[7px] py-px text-[11px] leading-4 font-medium text-foreground">
                                  {dev.note}
                                </span>
                              ) : null}
                            </div>
                            <div className="flex flex-wrap items-center gap-1.5 text-caption text-muted-foreground">
                              {platformChips.map((chip) => (
                                <span
                                  key={chip}
                                  className="rounded bg-muted px-1.5 py-0.5 font-mono text-[11px] leading-[15px] text-foreground/85"
                                >
                                  {chip}
                                </span>
                              ))}
                              <span>
                                {dev.last_seen_at
                                  ? t("最近活跃：{0}", formatTime(dev.last_seen_at, language))
                                  : t("绑定于：{0}", formatTime(dev.created_at, language))}
                              </span>
                            </div>
                          </div>
                        </div>
                        <div className="flex shrink-0 items-center gap-1">
                          <AppTooltip content={t("编辑设备")}>
                            <Button
                              type="button"
                              size="icon-sm"
                              variant="ghost"
                              disabled={busy}
                              aria-label={t("编辑设备 {0}", dev.label)}
                              onClick={() => {
                                setEditingDevice(dev);
                                setEditingNote(dev.note);
                                setEditingIcon(dev.icon ?? inferDeviceIcon(dev.platform, dev.label));
                              }}
                            >
                              <Pencil className="size-3.5 text-muted-foreground hover:text-foreground" />
                            </Button>
                          </AppTooltip>
                          <AppTooltip content={t("解绑设备")}>
                            <Button
                              type="button"
                              size="icon-sm"
                              variant="ghost"
                              disabled={busy}
                              aria-label={t("解绑设备 {0}", dev.label)}
                              onClick={() =>
                                void bridge.run(
                                  t("正在解绑远程审批设备"),
                                  "revoke_remote_approval_device",
                                  { deviceId: dev.id },
                                  t("已解绑该远程审批设备"),
                                )
                              }
                            >
                              <Trash2 className="size-3.5 text-muted-foreground hover:text-status-error" />
                            </Button>
                          </AppTooltip>
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}
            </CardContent>
          </Card>
        </div>
      ) : (
        <Card className="border-dashed bg-muted/15">
          <CardContent className="flex flex-col items-center justify-center gap-3 py-10 text-center">
            <p className="max-w-md text-xs leading-relaxed text-muted-foreground">
              {t("开启跨设备远程审批后，可在手机或其他电脑浏览器实时审批 Muse 协作任务、反向交接与受控命令，随时随地安全掌控本机进度。")}
            </p>
            <Button size="sm" disabled={busy} onClick={() => updateConfig(true, remote.mode)}>
              {t("开启远程审批")}
            </Button>
          </CardContent>
        </Card>
      )}

      {/* Instant One-Time Pairing Code Dialog */}
      <Dialog open={pairDialogOpen} onOpenChange={handlePairDialogOpenChange}>
        <DialogContent className="max-w-lg gap-4 rounded-[14px] border-border bg-popover p-6 shadow-[0px_16px_40px_0px_rgba(0,0,0,0.45)]">
          <DialogHeader className="items-center gap-1 pt-3 text-center">
            <DialogTitle className="text-xl leading-7 font-bold text-foreground">
              {t("本机配对码")}
            </DialogTitle>
            <DialogDescription className="text-center text-caption leading-[21px] text-muted-foreground">
              {t("（当前被控电脑：{0}）", hostDeviceName)}
            </DialogDescription>
          </DialogHeader>

          <div className="flex w-full flex-col gap-2">
            {approvalUrl ? (
              <div className="flex w-full items-center justify-center gap-2 rounded-md border border-border bg-muted px-3 py-2">
                <span className="truncate text-caption text-muted-foreground">{approvalUrl}</span>
                <button
                  type="button"
                  aria-label={t("复制远程审批网址")}
                  onClick={() =>
                    void copyText(approvalUrl, () => {
                      setCopiedDialogUrl(true);
                      toast.success(t("远程审批地址已复制"));
                      setTimeout(() => setCopiedDialogUrl(false), 2000);
                    })
                  }
                  className="inline-flex size-5 shrink-0 cursor-pointer items-center justify-center rounded text-muted-foreground transition-colors hover:text-foreground"
                >
                  {copiedDialogUrl ? <Check className="size-3.5 text-status-success" /> : <Copy className="size-3.5" />}
                </button>
              </div>
            ) : null}

            <div className="flex w-full flex-col items-center justify-center gap-2 rounded-xl border border-border bg-muted px-4 py-5">
              {issuedCode ? (
                <>
                  <AppTooltip content={codeExpired ? undefined : t("点击复制配对码")}>
                    <code
                      className={`font-mono text-2xl leading-8 font-bold tracking-[0.1em] ${
                        codeExpired
                          ? "text-muted-foreground line-through"
                          : "cursor-pointer select-all text-foreground"
                      }`}
                      onClick={() => {
                        if (codeExpired) return;
                        void copyText(issuedCode.code, () => toast.success(t("配对码已复制")));
                      }}
                    >
                      {issuedCode.code}
                    </code>
                  </AppTooltip>
                  {codeExpired ? (
                    <div className="flex items-center gap-2 text-caption">
                      <span className="text-muted-foreground">{t("配对码已过期")}</span>
                      <button
                        type="button"
                        disabled={issuingCode}
                        onClick={() => void generateCode()}
                        className="cursor-pointer text-status-success transition-opacity hover:underline disabled:opacity-50"
                      >
                        {t("点击刷新")}
                      </button>
                    </div>
                  ) : (
                    <span className="text-caption tabular-nums text-muted-foreground">
                      {t("剩余有效期：{0}", formatCountdown(codeRemainingMs))}
                    </span>
                  )}
                </>
              ) : (
                <span className="py-3 text-caption text-muted-foreground">
                  {t("正在生成配对码…")}
                </span>
              )}
            </div>
          </div>

          <p className="text-center text-caption leading-[21px] text-muted-foreground">
            {t("在其他任意设备浏览器打开上述审批网页，并输入本机匹配码后即可完成设备绑定")}
          </p>
        </DialogContent>
      </Dialog>

      {/* Edit Device Icon & Note Dialog */}
      <Dialog
        open={editingDevice !== null}
        onOpenChange={(next) => {
          if (!next) {
            setEditingDevice(null);
            setEditingNote("");
          }
        }}
      >
        <DialogContent className="max-w-lg gap-4 rounded-[14px] border-border bg-popover p-6">
          <DialogHeader className="gap-1.5">
            <DialogTitle>{t("编辑设备")}</DialogTitle>
            <DialogDescription>
              {t("为远程审批设备修改展示图标与本机备注，不会被远端浏览器覆盖。")}
            </DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-4">
            <div className="flex flex-col gap-1.5">
              <span className="text-caption font-medium text-muted-foreground">{t("设备类型")}</span>
              <div className="grid grid-cols-2 gap-1.5 rounded-xl border border-border bg-segmented-bg p-1">
                <button
                  type="button"
                  onClick={() => setEditingIcon("phone")}
                  className={`flex cursor-pointer items-center justify-center gap-2 rounded-lg px-2.5 py-2 text-xs font-medium transition-colors ${
                    editingIcon === "phone"
                      ? "border border-border bg-accent text-foreground"
                      : "border border-transparent text-muted-foreground hover:text-foreground"
                  }`}
                >
                  <Smartphone className="size-3.5" />
                  <span>{t("移动端")}</span>
                </button>
                <button
                  type="button"
                  onClick={() => setEditingIcon("computer")}
                  className={`flex cursor-pointer items-center justify-center gap-2 rounded-lg px-2.5 py-2 text-xs font-medium transition-colors ${
                    editingIcon === "computer"
                      ? "border border-border bg-accent text-foreground"
                      : "border border-transparent text-muted-foreground hover:text-foreground"
                  }`}
                >
                  <Laptop className="size-3.5" />
                  <span>{t("电脑")}</span>
                </button>
              </div>
            </div>
            <div className="flex flex-col gap-1.5">
              <span className="text-caption font-medium text-muted-foreground">{t("设备备注")}</span>
              <Input
                value={editingNote}
                maxLength={32}
                placeholder={t("例如：个人随身手机 / 个人办公室电脑")}
                onChange={(e) => setEditingNote(e.target.value)}
              />
            </div>
          </div>
          <DialogFooter className="gap-2">
            <Button type="button" variant="secondary" onClick={() => setEditingDevice(null)}>
              {t("取消")}
            </Button>
            <Button type="button" disabled={busy} onClick={() => void saveDeviceEdits()}>
              {t("保存")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* Independent High-Risk Confirmation Password (PIN) Dialog */}
      <Dialog open={pinDialogOpen} onOpenChange={setPinDialogOpen}>
        <DialogContent className="max-w-lg gap-4 rounded-[14px] border-border bg-popover p-6">
          <DialogHeader className="gap-1.5">
            <DialogTitle className="flex items-center gap-2">
              <ShieldCheck className="size-4" />
              {remote.has_pin ? t("修改高风险确认密码") : t("设置高风险确认密码")}
            </DialogTitle>
            <DialogDescription>
              {t("用于远程放行高风险命令或开启完全免审批时的二次确认（4–32 位，拒绝与紧急停用无需密码）。")}
            </DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-3">
            <div className="flex flex-col gap-1.5">
              <span className="text-caption font-medium text-muted-foreground">{t("新确认密码（4–32 位数字或字符）")}</span>
              <Input
                type="password"
                maxLength={32}
                value={pinValue}
                onChange={(e) => setPinValue(e.target.value)}
                autoComplete="new-password"
              />
            </div>
            <div className="flex flex-col gap-1.5">
              <span className="text-caption font-medium text-muted-foreground">{t("再次输入确认密码")}</span>
              <Input
                type="password"
                maxLength={32}
                value={pinConfirm}
                onChange={(e) => setPinConfirm(e.target.value)}
                autoComplete="new-password"
              />
            </div>
          </div>
          <DialogFooter className="gap-2">
            <Button type="button" variant="secondary" onClick={() => setPinDialogOpen(false)}>
              {t("取消")}
            </Button>
            <Button type="button" disabled={busy || pinValue.trim().length < 4} onClick={() => void savePin()}>
              {t("保存确认密码")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
