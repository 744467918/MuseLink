import { useEffect, useLayoutEffect, useMemo, useState } from "react";
import { AlertTriangle, Globe, ShieldCheck, ShieldOff, Terminal } from "lucide-react";
import { useLanguage } from "@/lib/i18n";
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
import { Input } from "@/components/ui/input";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { AppTooltip, Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { formatTokenLabel } from "@/lib/agent-setup";
import type { BridgeModel, TimedGrantTier } from "@/lib/use-bridge";

const PRESET_SECONDS = [
  { sec: 900, label: "15 分钟" },
  { sec: 1800, label: "30 分钟" },
  { sec: 3600, label: "60 分钟" },
] as const;

export default function TimedGrantDialog({
  open,
  onOpenChange,
  bridge,
  initialTokenId = null,
  initialTier = null,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  bridge: BridgeModel;
  initialTokenId?: string | null;
  initialTier?: TimedGrantTier | null;
}) {
  const { t } = useLanguage();
  const tokens = useMemo(
    () => (bridge.snapshot?.agent_tokens ?? []).filter((tok) => tok.enabled && tok.effective_exec),
    [bridge.snapshot?.agent_tokens],
  );
  const activeGrants = bridge.snapshot?.timed_grants ?? [];
  const grantsByToken = useMemo(
    () => new Map(activeGrants.map((g) => [g.token_id, g])),
    [activeGrants],
  );

  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [tier, setTier] = useState<TimedGrantTier>("sandbox");
  const [preset, setPreset] = useState<string>("1800");
  const [customHours, setCustomHours] = useState<string>("2");
  const [customDays, setCustomDays] = useState<string>("3");
  const [longConfirmInput, setLongConfirmInput] = useState<string>("");
  const [acknowledged, setAcknowledged] = useState(false);
  const [countdown, setCountdown] = useState(0);
  const [submitting, setSubmitting] = useState(false);

  const isMultiMode = tokens.length > 1;
  const isFull = tier === "full";

  const maxDays = isFull ? 3 : 7;
  const custom = preset === "custom" || preset === "custom_days";
  const days = preset === "custom_days";
  const rawDuration = days ? customDays : customHours;
  const validCustom = /^[0-9]+$/.test(rawDuration) && Number(rawDuration) >= 1
    && Number(rawDuration) <= (days ? maxDays : 24);
  const durationSec = custom
    ? validCustom ? Number(rawDuration) * (days ? 86400 : 3600) : 0
    : Number(preset);

  const selectedTokens = useMemo(
    () => tokens.filter((tok) => selectedIds.includes(tok.id)),
    [tokens, selectedIds],
  );
  const selectedNames = selectedTokens.map((tok) => formatTokenLabel(tok));
  const presetLabel = PRESET_SECONDS.find((item) => item.sec === durationSec)?.label;
  const durationLabel = custom
    ? durationSec ? t(days ? "{0}天" : "{0} 小时", Number(rawDuration)) : "—"
    : presetLabel ? t(presetLabel) : "—";

  const longConfirm = useMemo(() => {
    if (isFull && durationSec > 24 * 3600) {
      return { required: true, kind: "full_days" as const, expected: String(Math.round(durationSec / 86400)) };
    }
    if (isFull && durationSec > 4 * 3600) {
      return { required: true, kind: "hours" as const, expected: String(Math.round(durationSec / 3600)) };
    }
    if (!isFull && durationSec > 24 * 3600) {
      return { required: true, kind: "days" as const, expected: String(Math.round(durationSec / 86400)) };
    }
    return { required: false, kind: "none" as const, expected: "" };
  }, [isFull, durationSec]);

  const longConfirmOk = !longConfirm.required || longConfirmInput.trim() === longConfirm.expected;
  const delaySeconds = isFull && durationSec > 24 * 3600
    ? 8
    : isFull || durationSec > 24 * 3600
      ? 5
      : durationSec > 3600
        ? 3
        : 0;
  const providerKind = bridge.snapshot?.desktop?.provider?.kind ?? "tailscale";
  const isPublicExposure = providerKind !== "tailscale_serve";
  const exposureChannelLabel =
    providerKind === "cloudflare_named"
      ? t("Cloudflare 命名隧道（公网）")
      : providerKind === "tailscale"
        ? t("Tailscale Funnel（公网）")
        : t("Tailscale Serve（仅 Tailnet 内网）");

  useEffect(() => {
    if (!open) return;
    setPreset("1800");
    setCustomHours("2");
    setCustomDays("3");
    if (initialTokenId && tokens.some((tok) => tok.id === initialTokenId)) {
      const existing = (bridge.snapshot?.timed_grants ?? []).find((g) => g.token_id === initialTokenId);
      setTier(initialTier ?? existing?.tier ?? "sandbox");
      setSelectedIds([initialTokenId]);
      return;
    }
    setTier("sandbox");
    const activeSet = new Set((bridge.snapshot?.timed_grants ?? []).map((g) => g.token_id));
    const preferred = tokens.find((tok) => !activeSet.has(tok.id)) ?? tokens[0];
    setSelectedIds(preferred ? [preferred.id] : []);
  }, [open, initialTokenId, initialTier]);

  useLayoutEffect(() => {
    if (!open) return;
    const valid = new Set(tokens.map((tok) => tok.id));
    setSelectedIds(prev => prev.every(id => valid.has(id)) ? prev : prev.filter(id => valid.has(id)));
  }, [open, tokens]);

  const expected = useMemo(() => ({
    run_id: bridge.snapshot?.run_id ?? "",
    targets: Object.fromEntries(selectedTokens.map((tok) => [tok.id, {
      grant_version: tok.grant_version,
      grant_id: grantsByToken.get(tok.id)?.grant_id ?? null,
    }])),
  }), [bridge.snapshot?.run_id, selectedTokens, grantsByToken]);
  const selectionKey = JSON.stringify(expected);
  useLayoutEffect(() => {
    if (!open) return;
    setAcknowledged(false);
    setLongConfirmInput("");
    if (delaySeconds <= 0) {
      setCountdown(0);
      return;
    }
    setCountdown(delaySeconds);
    const timer = setInterval(() => {
      setCountdown((prev) => {
        if (prev <= 1) {
          clearInterval(timer);
          return 0;
        }
        return prev - 1;
      });
    }, 1000);
    return () => clearInterval(timer);
  }, [open, selectionKey, delaySeconds, tier, preset, rawDuration, providerKind]);

  const overwriteCount = useMemo(
    () => selectedIds.filter((id) => grantsByToken.has(id)).length,
    [selectedIds, grantsByToken],
  );

  const ungrantedTokens = useMemo(
    () => tokens.filter((tok) => !grantsByToken.has(tok.id)),
    [tokens, grantsByToken],
  );

  const toggleToken = (id: string) => {
    if (isFull) {
      setSelectedIds([id]);
      return;
    }
    setSelectedIds((prev) => (prev.includes(id) ? prev.filter((item) => item !== id) : [...prev, id]));
  };

  const handleQuickSelect = () => {
    if (isFull) return;
    if (ungrantedTokens.length > 0 && ungrantedTokens.some((tok) => !selectedIds.includes(tok.id))) {
      setSelectedIds(ungrantedTokens.map((tok) => tok.id));
    } else if (selectedIds.length < tokens.length) {
      setSelectedIds(tokens.map((tok) => tok.id));
    } else {
      setSelectedIds([]);
    }
  };

  const quickSelectLabel = useMemo(() => {
    if (ungrantedTokens.length > 0 && ungrantedTokens.some((tok) => !selectedIds.includes(tok.id))) {
      return t("全选未授权");
    }
    if (selectedIds.length < tokens.length) {
      return t("全选");
    }
    return t("清空");
  }, [ungrantedTokens, selectedIds, tokens.length, t]);

  const canSubmit = durationSec > 0 && selectedIds.length > 0 && acknowledged && longConfirmOk && countdown === 0 && !submitting;
  const submit = async () => {
    if (!canSubmit) return;
    setSubmitting(true);
    try {
      const res = await bridge.run(
        t("正在开启限时免审批"),
        "grant_timed_auto_approve_batch",
        { tokenIds: selectedIds, tier, durationSec, expected },
        selectedIds.length > 1
          ? t("已为 {0} 个 Muse 开启限时免审批窗口", selectedIds.length)
          : t("已开启限时免审批窗口"),
      );
      if (res.ok) {
        onOpenChange(false);
      } else {
        setAcknowledged(false);
        setLongConfirmInput("");
        await bridge.refresh();
      }
    } finally {
      setSubmitting(false);
    }
  };

  const fullAckTemplate = t("我已充分理解 {0}，并愿意自行承担后果");
  const [fullAckBefore, fullAckAfter] = fullAckTemplate.split("{0}");

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="flex max-h-[90dvh] max-w-xl flex-col gap-4 overflow-hidden rounded-2xl border-border bg-card p-6">
        <DialogHeader className="gap-1.5">
          <DialogTitle className="flex items-center gap-2 text-[17px] leading-6 font-bold text-foreground">
            <AlertTriangle className={isFull ? "size-[18px] shrink-0 text-status-error" : "size-[18px] shrink-0 text-status-warning"} />
            <span>{isFull ? t("要开启完全放行吗？") : t("要开启沙箱内限时免审批吗？")}</span>
          </DialogTitle>
          <div data-slot="grant-summary" className="flex min-w-0 items-center gap-1 text-caption leading-5 text-muted-foreground">
            <AppTooltip content={selectedNames.length > 0 ? selectedNames.join(", ") : undefined}>
              <span className="truncate font-medium text-foreground">
                {selectedNames[0] || t("请选择 Muse")}
              </span>
            </AppTooltip>
            {selectedNames.length > 1 ? (
              <span className="shrink-0 font-medium text-foreground">
                {t("等 {0} 个 Muse", selectedNames.length)}
              </span>
            ) : null}
            <span className="shrink-0">· {isFull ? t("完全放行") : t("沙箱内免审批")} · {durationLabel}</span>
          </div>
        </DialogHeader>

        <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto pr-1 text-sm">
          <DialogDescription className="text-caption leading-[21px] text-muted-foreground">
            {isFull
              ? t("选定的 Muse 令牌将在限定时间内直接运行高风险与非沙箱命令。")
              : selectedIds.length > 1
                ? t("已选的 {0} 个 Muse 令牌将在限定时间内同时自动放行沙箱内的中低风险命令；高风险与非沙箱命令仍需人工审批。", selectedIds.length)
                : t("选定的 Muse 令牌将在限定时间内自动放行沙箱内的中低风险命令；高风险与非沙箱命令仍需人工审批。")}
          </DialogDescription>
          <div className="flex flex-col gap-1.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-caption font-medium text-muted-foreground">{t("Muse 令牌")}</span>
              {isMultiMode ? (
                <div className="flex items-center gap-2.5 text-xs">
                  {!isFull ? (
                    <button
                      type="button"
                      onClick={handleQuickSelect}
                      className="cursor-pointer font-medium text-foreground underline underline-offset-2 hover:opacity-80"
                    >
                      {quickSelectLabel}
                    </button>
                  ) : null}
                  <span className="tabular-nums text-muted-foreground">
                    {t("已选 {0}/{1}", selectedIds.length, tokens.length)}
                  </span>
                </div>
              ) : null}
            </div>
            {tokens.length === 0 ? (
              <p className="text-caption text-status-warning">{t("暂无具备命令执行权限的已启用 Muse 令牌")}</p>
            ) : !isMultiMode ? (
              <Select value={selectedIds[0] ?? ""} onValueChange={(val) => setSelectedIds(val ? [val] : [])}>
                <SelectTrigger aria-label={t("Muse 令牌")} className="w-full">
                  <SelectValue placeholder={t("请选择 Muse")} />
                </SelectTrigger>
                <SelectContent>
                  {tokens.map((tok) => (
                    <SelectItem key={tok.id} value={tok.id}>
                      {formatTokenLabel(tok)} ({tok.token_hint})
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            ) : (
              <div className="overflow-hidden rounded-xl border border-border bg-segmented-bg p-1.5">
                <ScrollArea
                  type="hover"
                  scrollHideDelay={150}
                  className="[&>[data-slot=scroll-area-viewport]]:max-h-[208px]"
                >
                  <div className="flex flex-col gap-1.5">
                    {tokens.map((tok) => {
                      const checked = selectedIds.includes(tok.id);
                      const active = grantsByToken.get(tok.id);
                      return (
                        <label
                          key={tok.id}
                          className={`flex cursor-pointer items-center justify-between gap-2.5 rounded-lg border px-3 py-2 transition-colors ${
                            checked ? "border-ring/70 bg-accent/60" : "border-border bg-card/70 hover:bg-accent/40"
                          }`}
                        >
                          <div className="flex min-w-0 items-center gap-2.5">
                            <input
                              type={isFull ? "radio" : "checkbox"}
                              name="timed-grant-token"
                              checked={checked}
                              onChange={() => toggleToken(tok.id)}
                              className={`size-4 shrink-0 cursor-pointer ${
                                isFull ? "accent-checkbox-danger" : "accent-checkbox-info"
                              }`}
                            />
                            <span className="truncate text-sm font-medium text-foreground">
                              {formatTokenLabel(tok)}
                            </span>
                            <span className="shrink-0 font-mono text-xs text-muted-foreground">
                              ({tok.token_hint})
                            </span>
                          </div>
                          {active ? (
                            <Badge variant={active.tier === "full" ? "danger" : "warning"}>
                              {active.tier === "full" ? t("完全放行") : t("沙箱内免审批")}
                            </Badge>
                          ) : null}
                        </label>
                      );
                    })}
                  </div>
                </ScrollArea>
              </div>
            )}
            {isMultiMode && isFull ? (
              <p className="text-xs text-muted-foreground">
                {selectedIds.length === 0
                  ? t("请选择一个 Muse 完全放行。")
                  : t("完全放行仅支持逐个 Muse 令牌单独开启。")}
              </p>
            ) : null}
            {overwriteCount > 0 ? (
              <p className="text-xs text-status-warning">
                {t("其中 {0} 个 Muse 已有授权，确认后将按本次设置更新。", overwriteCount)}
              </p>
            ) : null}
          </div>

          <div className="flex flex-col gap-1.5">
            <span className="text-caption font-medium text-muted-foreground">{t("自动执行档位")}</span>
            <div className="grid grid-cols-2 gap-1.5 rounded-xl border border-border bg-segmented-bg p-1">
              <button
                type="button"
                onClick={() => setTier("sandbox")}
                className={`cursor-pointer rounded-lg px-2.5 py-2 text-xs font-medium transition-colors ${
                  !isFull
                    ? "border border-border bg-accent text-foreground"
                    : "border border-transparent text-muted-foreground hover:text-foreground"
                }`}
              >
                {t("沙箱内免审批")}
              </button>
              <button
                type="button"
                onClick={() => {
                  if (tier === "full") return;
                  setTier("full");
                  setSelectedIds((prev) => (prev.length > 1 ? [] : prev));
                }}
                className={`cursor-pointer rounded-lg px-2.5 py-2 text-xs font-medium transition-colors ${
                  isFull
                    ? "border border-border bg-accent text-foreground"
                    : "border border-transparent text-muted-foreground hover:text-foreground"
                }`}
              >
                {t("完全放行")}
              </button>
            </div>
          </div>

          <div className="flex flex-col gap-1.5">
            <span className="text-caption font-medium text-muted-foreground">{t("限时时长")}</span>
            <div className="flex flex-wrap gap-1.5">
              {PRESET_SECONDS.map((item) => (
                <Button
                  key={item.sec}
                  type="button"
                  size="sm"
                  variant={preset === String(item.sec) ? "default" : "outline"}
                  onClick={() => setPreset(String(item.sec))}
                >
                  {t(item.label)}
                </Button>
              ))}
              <Button
                type="button"
                size="sm"
                variant={preset === "custom" ? "default" : "outline"}
                onClick={() => setPreset("custom")}
              >
                {t("自定义小时")}
              </Button>
              <Button
                type="button"
                size="sm"
                variant={preset === "custom_days" ? "default" : "outline"}
                onClick={() => setPreset("custom_days")}
              >
                {t("自定义天数")}
              </Button>
            </div>
            {preset === "custom" ? (
              <div className="mt-1 flex items-center gap-2">
                <Input
                  type="number"
                  min={1}
                  max={24}
                  step={1}
                  value={customHours}
                  aria-label={t("自定义小时")}
                  aria-invalid={!durationSec}
                  onChange={(e) => setCustomHours(e.target.value)}
                  className="w-24 bg-transparent font-mono aria-invalid:border-status-error"
                />
                <span className="text-caption text-muted-foreground">{t("小时（1–24，上限 24 小时）")}</span>
              </div>
            ) : preset === "custom_days" ? (
              <div className="mt-1 flex items-center gap-2">
                <Input
                  type="number"
                  min={1}
                  max={maxDays}
                  step={1}
                  value={customDays}
                  aria-label={t("自定义天数")}
                  aria-invalid={!durationSec}
                  onChange={(e) => setCustomDays(e.target.value)}
                  className="w-24 bg-transparent font-mono aria-invalid:border-status-error"
                />
                <span className="text-caption text-muted-foreground">
                  {isFull ? t("天（1–3，上限 72 小时）") : t("天（1–7，上限 7 天）")}
                </span>
              </div>
            ) : null}
            {custom && !validCustom ? (
              <p role="alert" className="text-xs text-status-warning">
                {t("请填写范围内的整数时长。")}
              </p>
            ) : null}
          </div>

          {isFull ? (
            <div
              data-slot="exposure-callout"
              className={`flex flex-col gap-1 rounded-xl border px-3.5 py-2.5 text-caption leading-5 ${
                isPublicExposure
                  ? "border-status-error/45 bg-danger-surface text-status-error"
                  : "border-status-warning/45 bg-banner-sandbox-bg/25 text-status-warning"
              }`}
            >
              <div className="flex items-center gap-1.5 font-medium">
                <Globe className="size-3.5 shrink-0" />
                <span>
                  {t("当前连接暴露面：{0}", exposureChannelLabel)}
                </span>
              </div>
              <p className="text-foreground/85">
                {providerKind === "cloudflare_named"
                  ? t("完全放行将在公网可达通道下开放无沙箱远程命令执行。授权仅存内存（重启或暂停即清空），请勿长时间无人值守开启。")
                  : providerKind === "tailscale"
                    ? t("完全放行将在公网可达通道下开放无沙箱远程命令执行，且本机处于 Tailnet 组网中（建议核对本机共享或远程桌面开关）。授权仅存内存（重启或暂停即清空），请勿长时间无人值守开启。")
                    : t("当前仅同 Tailnet 内网设备可达，但云端提示词注入与同网段设备互访风险依然存在（建议确认未对外开放多余的文件共享或远程桌面）；授权仅存内存（重启或暂停即清空）。")}
              </p>
            </div>
          ) : null}

          <div className="flex flex-col gap-3 rounded-2xl border border-border/80 bg-transparent p-4">
            <div className="flex items-start gap-3">
              <div
                className={`flex size-8 shrink-0 items-center justify-center rounded-lg ${
                  isFull ? "bg-danger-surface text-status-error" : "bg-checkbox-info/20 text-link-accent"
                }`}
              >
                {isFull ? <ShieldOff className="size-4" /> : <ShieldCheck className="size-4" />}
              </div>
              <div className="min-w-0">
                <div className="text-sm font-medium text-foreground">
                  {isFull ? t("跳出写受限沙箱") : t("限定在写受限沙箱内")}
                </div>
                <p className="text-caption leading-5 text-muted-foreground">
                  {isFull
                    ? t("允许命令突破项目目录限制，以当前系统账户权限修改或删除本机任意可写位置的文件")
                    : t("写入仍被锁死在当前授权项目目录与临时目录内；跳出沙箱或触碰敏感目录依然会弹窗确认")}
                </p>
              </div>
            </div>

            <div className="flex items-start gap-3">
              <div className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-accent text-foreground">
                <Terminal className="size-4" />
              </div>
              <div className="min-w-0">
                <div className="text-sm font-medium text-foreground">
                  {isFull ? t("高危命令与系统变更") : t("开发工具与只读系统诊断")}
                </div>
                <p className="text-caption leading-5 text-muted-foreground">
                  {isFull
                    ? t("无需逐次确认即可执行受控 Shell 脚本、修改系统配置与服务、强制删除或推送代码")
                    : t("自动放行沙箱内的脚本、依赖安装及只读诊断（查事件日志、驱动、服务状态），高危修改仍需确认")}
                </p>
              </div>
            </div>

            <div className="flex items-start gap-3">
              <div className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-checkbox-info/20 text-link-accent">
                <Globe className="size-4" />
              </div>
              <div className="min-w-0">
                <div className="text-sm font-medium text-foreground">
                  {isFull ? t("网络访问与本机数据读取") : t("网络请求与高危拦截")}
                </div>
                <p className="text-caption leading-5 text-muted-foreground">
                  {isFull
                    ? t("命令可访问外部网络、下载并运行远端脚本，且可读取当前系统账户有权限查看的本机文件")
                    : t("可在沙箱内发起常规依赖下载或联网请求，但远端下载即执行等高危行为仍会拦截确认")}
                </p>
              </div>
            </div>
          </div>

          <label className="flex cursor-pointer items-center gap-2 text-caption text-foreground">
            <input
              type="checkbox"
              className={`size-4 shrink-0 cursor-pointer rounded ${
                isFull ? "accent-checkbox-danger" : "accent-checkbox-info"
              }`}
              checked={acknowledged}
              onChange={(e) => setAcknowledged(e.target.checked)}
            />
            {isFull ? (
              <span>
                {fullAckBefore}
                <Tooltip>
                  <TooltipTrigger asChild>
                    <span
                      tabIndex={0}
                      className="cursor-help text-status-error underline underline-offset-2"
                      onClick={(e) => e.preventDefault()}
                    >
                      {t("风险与免责声明")}
                    </span>
                  </TooltipTrigger>
                  <TooltipContent className="max-w-80 leading-relaxed">
                    {t("风险与免责声明：这会带来敏感数据丢失或泄露、提示注入（Prompt Injection）被利用等高危风险。官方强烈不建议设定长时间无人值守免审批；授权仅存内存且随时可一键收回，开启后产生的一切后果由您自行承担。")}
                  </TooltipContent>
                </Tooltip>
                {fullAckAfter}
              </span>
            ) : (
              <span>{t("我已了解沙箱免审批范围，确认开启")}</span>
            )}
          </label>
          {longConfirm.required ? (
            <div className="flex flex-col gap-1.5">
              <span id="long-duration-label" className={`text-caption font-medium ${isFull ? "text-status-error" : "text-status-warning"}`}>
                {longConfirm.kind === "full_days"
                  ? t("超过 24 小时的完全放行需二次确认：请输入天数数字「{0}」", longConfirm.expected)
                  : longConfirm.kind === "days"
                    ? t("超过 24 小时的沙箱免审批需二次确认：请输入天数数字「{0}」", longConfirm.expected)
                    : t("超过 4 小时的完全放行需二次确认：请输入时长数字「{0}」", longConfirm.expected)}
              </span>
              <Input
                type="text"
                inputMode="numeric"
                aria-labelledby="long-duration-label"
                value={longConfirmInput}
                onChange={(e) => setLongConfirmInput(e.target.value)}
                placeholder={t("输入 {0}", longConfirm.expected)}
                className="w-32 font-mono"
              />
            </div>
          ) : null}
        </div>

        <DialogFooter className="shrink-0 gap-2 pt-1">
          <Button type="button" variant="secondary" onClick={() => onOpenChange(false)}>
            {t("取消")}
          </Button>
          <Button
            type="button"
            variant={isFull ? "danger" : "warning"}
            disabled={!canSubmit}
            onClick={() => void submit()}
          >
            <AlertTriangle data-icon="inline-start" className="size-4" />
            {countdown > 0 ? t("确认（{0}s）", countdown) : t("确认开启")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
