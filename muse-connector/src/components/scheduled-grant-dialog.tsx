import { useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, Clock } from "lucide-react";
import { toast } from "sonner";
import { useLanguage } from "@/lib/i18n";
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
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { formatTokenLabel } from "@/lib/agent-setup";
import type {
  BridgeModel,
  SchedulePattern,
  ScheduledGrantDraft,
  ScheduledGrantView,
  TimedGrantTier,
} from "@/lib/use-bridge";

const WEEKDAYS = [
  { day: 1, label: "一" },
  { day: 2, label: "二" },
  { day: 3, label: "三" },
  { day: 4, label: "四" },
  { day: 5, label: "五" },
  { day: 6, label: "六" },
  { day: 7, label: "日" },
] as const;

const SANDBOX_DURATION_HOURS = [1, 2, 4, 8, 12, 24] as const;
const FULL_DURATION_HOURS = [1, 2, 4, 8, 12] as const;

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

function minuteToTimeValue(minuteOfDay: number): string {
  const clamped = Math.max(0, Math.min(1439, Math.floor(minuteOfDay)));
  return `${pad2(Math.floor(clamped / 60))}:${pad2(clamped % 60)}`;
}

function timeValueToMinute(value: string): number | null {
  const match = /^(\d{2}):(\d{2})$/.exec(value.trim());
  if (!match) return null;
  const h = Number(match[1]);
  const m = Number(match[2]);
  if (h < 0 || h > 23 || m < 0 || m > 59) return null;
  return h * 60 + m;
}

function msToDatetimeLocal(ms: number): string {
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "";
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}T${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
}

function formatDurationHours(durationSec: number): string {
  const hours = durationSec / 3600;
  return String(Number(hours.toFixed(2)));
}

export function describeScheduleError(code: string, t: ReturnType<typeof useLanguage>["t"]): string {
  switch (code.trim()) {
    case "schedule_limit":
      return t("预约规则数量已达上限（最多 32 条）。");
    case "schedule_duration":
      return t("放行时长超出允许范围（沙箱上限 24 小时，完全放行上限 12 小时）。");
    case "schedule_time":
      return t("请填写有效的开始时间与重复星期。");
    case "schedule_full_token_conflict":
      return t("同一时间只能为一个 Muse 令牌启用「完全放行」预约规则。");
    case "schedule_full_daily_limit":
      return t("「完全放行」在任意连续 24 小时内总计不可超过 12 小时（需至少留白 12 小时）。");
    case "schedule_no_future":
      return t("预约开始时间必须晚于当前时间。");
    case "schedule_scope_unavailable":
      return t("该 Muse 令牌当前未启用或缺少可写根目录权限，暂无法创建或启用预约。");
    case "schedule_label_too_long":
      return t("备注最多 48 个字符。");
    case "schedule_reset_required":
      return t("预约计划表校验异常，请先重置后再保存。");
    case "schedule_paused":
      return t("该规则已暂停，无需跳过下一次。");
    case "schedule_not_found":
      return t("未找到该预约规则，可能已被删除。");
    case "schedule_conflict":
      return t("预约规则已被其他操作修改或急停，请关闭弹窗核对最新状态后再编辑。");
    case "schedule_window_started":
      return t("该预约窗口已开始生效，无法再跳过本次，请直接暂停或撤销授权。");
    default:
      return code;
  }
}

export default function ScheduledGrantDialog({
  open,
  onOpenChange,
  bridge,
  editingRule = null,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  bridge: BridgeModel;
  editingRule?: ScheduledGrantView | null;
}) {
  const { t } = useLanguage();
  const tokens = useMemo(
    () => (bridge.snapshot?.agent_tokens ?? []).filter((tok) => tok.enabled && tok.effective_exec),
    [bridge.snapshot?.agent_tokens],
  );

  const [tokenId, setTokenId] = useState<string>("");
  const [tier, setTier] = useState<TimedGrantTier>("sandbox");
  const [kind, setKind] = useState<"recurring" | "once">("recurring");
  const [weekdays, setWeekdays] = useState<number[]>([1, 2, 3, 4, 5, 6, 7]);
  const [timeStr, setTimeStr] = useState<string>("00:00");
  const [onceDateStr, setOnceDateStr] = useState<string>("");
  const [durationHours, setDurationHours] = useState<string>("8");
  const [label, setLabel] = useState<string>("");
  const [mutePreAlert, setMutePreAlert] = useState<boolean>(false);
  const [submitting, setSubmitting] = useState<boolean>(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const lastInitKeyRef = useRef<string | null>(null);
  const initialDurationSecRef = useRef<number | null>(null);
  const initialDurationHoursRef = useRef<string | null>(null);
  const initialOnceStartMsRef = useRef<number | null>(null);
  const initialOnceDateStrRef = useRef<string | null>(null);

  const isEditing = Boolean(editingRule);
  const isEditingPaused = Boolean(editingRule && editingRule.status !== "enabled");
  const isFull = tier === "full";
  const maxHours = isFull ? 12 : 24;
  const durationPresets = isFull ? FULL_DURATION_HOURS : SANDBOX_DURATION_HOURS;

  const providerKind = bridge.snapshot?.desktop?.provider?.kind ?? "tailscale";
  const exposureLabel =
    providerKind === "cloudflare_named"
      ? t("Cloudflare 命名隧道（公网）")
      : providerKind === "tailscale"
        ? t("Tailscale Funnel（公网）")
        : t("Tailscale Serve（仅 Tailnet 内网）");

  const initKey = open ? (editingRule ? `edit:${editingRule.id}` : "new") : null;
  useEffect(() => {
    if (!initKey) {
      lastInitKeyRef.current = null;
      return;
    }
    if (lastInitKeyRef.current === initKey) {
      // Never clobber in-progress user edits on background snapshot polls.
      return;
    }
    lastInitKeyRef.current = initKey;
    setErrorMsg(null);
    if (editingRule) {
      setTokenId(editingRule.token_id);
      setTier(editingRule.tier);
      setLabel(editingRule.label ?? "");
      setMutePreAlert(editingRule.mute_pre_alert);
      const exactHours = formatDurationHours(editingRule.pattern.duration_sec);
      initialDurationSecRef.current = editingRule.pattern.duration_sec;
      initialDurationHoursRef.current = exactHours;
      setDurationHours(exactHours);
      if (editingRule.pattern.kind === "recurring") {
        setKind("recurring");
        setWeekdays([...editingRule.pattern.weekdays]);
        setTimeStr(minuteToTimeValue(editingRule.pattern.start_minute_of_day));
        setOnceDateStr(msToDatetimeLocal(Date.now() + 15 * 60 * 1000));
        initialOnceStartMsRef.current = null;
        initialOnceDateStrRef.current = null;
      } else {
        setKind("once");
        const formattedOnce = msToDatetimeLocal(editingRule.pattern.start_at_ms);
        initialOnceStartMsRef.current = editingRule.pattern.start_at_ms;
        initialOnceDateStrRef.current = formattedOnce;
        setOnceDateStr(formattedOnce);
        setWeekdays([1, 2, 3, 4, 5, 6, 7]);
        setTimeStr("00:00");
      }
      return;
    }
    initialDurationSecRef.current = null;
    initialDurationHoursRef.current = null;
    initialOnceStartMsRef.current = null;
    initialOnceDateStrRef.current = null;
    setTokenId(tokens[0]?.id ?? "");
    setTier("sandbox");
    setKind("recurring");
    setWeekdays([1, 2, 3, 4, 5, 6, 7]);
    setTimeStr("00:00");
    setOnceDateStr(msToDatetimeLocal(Date.now() + 15 * 60 * 1000));
    setDurationHours("8");
    setLabel("");
    setMutePreAlert(false);
  }, [initKey, editingRule, tokens]);

  const tokenStillValid = Boolean(tokenId) && tokens.some((tok) => tok.id === tokenId);
  const unchangedInitialDuration =
    initialDurationSecRef.current !== null &&
    initialDurationHoursRef.current !== null &&
    durationHours === initialDurationHoursRef.current;
  const parsedHours = Number(durationHours);
  const validHours = unchangedInitialDuration
    ? initialDurationSecRef.current! >= 60 && initialDurationSecRef.current! <= maxHours * 3600
    : Number.isFinite(parsedHours) && parsedHours >= 0.5 && parsedHours <= maxHours;
  const durationSec = unchangedInitialDuration
    ? initialDurationSecRef.current!
    : validHours
      ? Math.round(parsedHours * 3600)
      : 0;

  const toggleWeekday = (day: number) => {
    setWeekdays((prev) =>
      prev.includes(day) ? prev.filter((d) => d !== day) : [...prev, day].sort((a, b) => a - b),
    );
  };

  const applyTemplate = (preset: "night_sandbox" | "workdays_sandbox" | "once_2h") => {
    setErrorMsg(null);
    if (preset === "night_sandbox") {
      setTier("sandbox");
      setKind("recurring");
      setWeekdays([1, 2, 3, 4, 5, 6, 7]);
      setTimeStr("00:00");
      setDurationHours("8");
      if (!label.trim()) setLabel(t("夜间沙箱窗口"));
    } else if (preset === "workdays_sandbox") {
      setTier("sandbox");
      setKind("recurring");
      setWeekdays([1, 2, 3, 4, 5]);
      setTimeStr("09:00");
      setDurationHours("9");
      if (!label.trim()) setLabel(t("工作日沙箱窗口"));
    } else {
      setKind("once");
      setOnceDateStr(msToDatetimeLocal(Date.now() + 15 * 60 * 1000));
      setDurationHours("2");
      if (!label.trim()) setLabel(t("单次临时窗口"));
    }
  };

  const canSubmit = useMemo(() => {
    if (!tokenId || !tokenStillValid || !validHours || submitting) return false;
    if (label.trim().length > 48) return false;
    if (kind === "recurring") {
      return weekdays.length > 0 && timeValueToMinute(timeStr) !== null;
    }
    const unchangedOnceStart =
      initialOnceStartMsRef.current !== null &&
      initialOnceDateStrRef.current !== null &&
      onceDateStr === initialOnceDateStrRef.current;
    const ms = unchangedOnceStart
      ? initialOnceStartMsRef.current!
      : new Date(onceDateStr).getTime();
    return Number.isFinite(ms) && (isEditingPaused || ms > Date.now());
  }, [tokenId, tokenStillValid, validHours, submitting, label, kind, weekdays, timeStr, onceDateStr, isEditingPaused]);

  const handleSubmit = async () => {
    if (!canSubmit) return;
    setErrorMsg(null);
    let pattern: SchedulePattern;
    if (kind === "recurring") {
      const minute = timeValueToMinute(timeStr);
      if (minute === null || weekdays.length === 0) {
        setErrorMsg(t("请填写有效的开始时间与重复星期。"));
        return;
      }
      pattern = {
        kind: "recurring",
        weekdays: [...weekdays].sort((a, b) => a - b),
        start_minute_of_day: minute,
        duration_sec: durationSec,
      };
    } else {
      const unchangedOnceStart =
        initialOnceStartMsRef.current !== null &&
        initialOnceDateStrRef.current !== null &&
        onceDateStr === initialOnceDateStrRef.current;
      const startMs = unchangedOnceStart
        ? initialOnceStartMsRef.current!
        : new Date(onceDateStr).getTime();
      if (!Number.isFinite(startMs) || (!isEditingPaused && startMs <= Date.now())) {
        setErrorMsg(t("预约开始时间必须晚于当前时间。"));
        return;
      }
      pattern = {
        kind: "once",
        start_at_ms: startMs,
        duration_sec: durationSec,
      };
    }

    const input: ScheduledGrantDraft = {
      id: editingRule?.id ?? null,
      label: label.trim() ? label.trim() : null,
      token_id: tokenId,
      tier,
      pattern,
      mute_pre_alert: mutePreAlert,
      expected_revision: editingRule ? (editingRule.rule_revision ?? 0) : null,
      expected_updated_at_ms: editingRule ? editingRule.updated_at_ms : null,
    };
    setSubmitting(true);
    try {
      const res = await bridge.run<ScheduledGrantView>(
        isEditing ? t("正在更新预约规则") : t("正在保存预约规则"),
        "upsert_scheduled_grant",
        { input },
        undefined,
        false,
      );
      if (res.ok) {
        toast.success(isEditing ? t("预约规则已更新") : t("预约规则已创建"));
        onOpenChange(false);
      } else {
        setErrorMsg(describeScheduleError(res.error ?? "", t));
      }
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={(next) => { if (!submitting) onOpenChange(next); }}>
      <DialogContent className="sm:max-w-lg" onOpenAutoFocus={(e) => e.preventDefault()}>
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <Clock className="size-4 text-muted-foreground" />
            {isEditing ? t("编辑定时预约放行") : t("新建定时预约放行")}
          </DialogTitle>
          <DialogDescription>
            {t("到点自动按档位放行，重启或暂停期间错过窗口不补放，可随时跳过或暂停。")}
          </DialogDescription>
        </DialogHeader>

        <div className="flex flex-col gap-4 py-1">
          {!isEditing ? (
            <div className="flex flex-col gap-1.5">
              <span className="text-caption text-muted-foreground">{t("快捷模板")}</span>
              <div className="flex flex-wrap gap-1.5">
                <Button type="button" size="sm" variant="outline" onClick={() => applyTemplate("night_sandbox")}>
                  {t("夜间沙箱 · 每日 00:00 (8h)")}
                </Button>
                <Button type="button" size="sm" variant="outline" onClick={() => applyTemplate("workdays_sandbox")}>
                  {t("工作日 · 09:00 (9h)")}
                </Button>
                <Button type="button" size="sm" variant="outline" onClick={() => applyTemplate("once_2h")}>
                  {t("单次窗口 · 15 分钟后 (2h)")}
                </Button>
              </div>
            </div>
          ) : null}

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div className="flex flex-col gap-1.5">
              <label className="text-caption font-medium text-foreground">{t("Muse 令牌")}</label>
              <Select value={tokenId} onValueChange={setTokenId} disabled={tokens.length === 0}>
                <SelectTrigger>
                  <SelectValue placeholder={t("请选择 Muse 令牌")} />
                </SelectTrigger>
                <SelectContent>
                  {tokens.map((tok) => (
                    <SelectItem key={tok.id} value={tok.id}>
                      {formatTokenLabel(tok)}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>

            <div className="flex flex-col gap-1.5">
              <label className="text-caption font-medium text-foreground">{t("放行档位")}</label>
              <div className="grid grid-cols-2 gap-1.5">
                <Button
                  type="button"
                  size="sm"
                  variant={tier === "sandbox" ? "warning" : "outline"}
                  onClick={() => setTier("sandbox")}
                >
                  {t("沙箱内免审批")}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant={tier === "full" ? "danger" : "outline"}
                  onClick={() => {
                    setTier("full");
                    if (Number(durationHours) > 12) setDurationHours("12");
                  }}
                >
                  {t("完全放行")}
                </Button>
              </div>
            </div>
          </div>

          {isFull ? (
            <div className="flex items-start gap-2 rounded-md border border-status-error/40 bg-status-error/5 px-3 py-2 text-caption text-foreground">
              <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-status-error" />
              <div className="flex flex-col gap-0.5">
                <span>
                  {t("当前暴露面：{0}。完全放行将跳过写受限沙箱与高风险确认。", exposureLabel)}
                </span>
                <span className="text-muted-foreground">
                  {t("单窗上限 12 小时，任意 24 小时需至少留白 12 小时；连续 14 天且至少 6 窗未使用自动暂停。")}
                </span>
              </div>
            </div>
          ) : null}

          <div className="flex flex-col gap-2">
            <div className="flex items-center justify-between gap-2">
              <span className="text-caption font-medium text-foreground">{t("周期与时间")}</span>
              <div className="flex items-center gap-1">
                <Button
                  type="button"
                  size="sm"
                  variant={kind === "recurring" ? "secondary" : "ghost"}
                  onClick={() => setKind("recurring")}
                >
                  {t("重复周期")}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant={kind === "once" ? "secondary" : "ghost"}
                  onClick={() => setKind("once")}
                >
                  {t("仅一次")}
                </Button>
              </div>
            </div>

            {kind === "recurring" ? (
              <div className="flex flex-col gap-2.5">
                <div className="flex flex-wrap gap-1.5">
                  {WEEKDAYS.map((item) => {
                    const active = weekdays.includes(item.day);
                    return (
                      <Button
                        key={item.day}
                        type="button"
                        size="sm"
                        variant={active ? "secondary" : "outline"}
                        className="h-8 w-9 px-0"
                        onClick={() => toggleWeekday(item.day)}
                      >
                        {t(item.label)}
                      </Button>
                    );
                  })}
                </div>
                <div className="grid grid-cols-2 gap-3">
                  <div className="flex flex-col gap-1">
                    <label htmlFor="sched-start-time" className="text-caption text-muted-foreground">
                      {t("开始时间")}
                    </label>
                    <Input
                      id="sched-start-time"
                      type="time"
                      value={timeStr}
                      onChange={(e) => setTimeStr(e.target.value)}
                      className="font-mono"
                    />
                  </div>
                  <div className="flex flex-col gap-1">
                    <label htmlFor="sched-duration-hours" className="text-caption text-muted-foreground">
                      {t("持续时长（小时，上限 {0}）", maxHours)}
                    </label>
                    <Input
                      id="sched-duration-hours"
                      type="number"
                      min={0.5}
                      max={maxHours}
                      step={0.5}
                      value={durationHours}
                      onChange={(e) => setDurationHours(e.target.value)}
                      className="font-mono"
                    />
                  </div>
                </div>
              </div>
            ) : (
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <div className="flex flex-col gap-1">
                  <label htmlFor="sched-once-start" className="text-caption text-muted-foreground">
                    {t("开始日期与时间")}
                  </label>
                  <Input
                    id="sched-once-start"
                    type="datetime-local"
                    value={onceDateStr}
                    onChange={(e) => setOnceDateStr(e.target.value)}
                    className="font-mono"
                  />
                </div>
                <div className="flex flex-col gap-1">
                  <label htmlFor="sched-once-hours" className="text-caption text-muted-foreground">
                    {t("持续时长（小时，上限 {0}）", maxHours)}
                  </label>
                  <Input
                    id="sched-once-hours"
                    type="number"
                    min={0.5}
                    max={maxHours}
                    step={0.5}
                    value={durationHours}
                    onChange={(e) => setDurationHours(e.target.value)}
                    className="font-mono"
                  />
                </div>
              </div>
            )}

            <div className="flex flex-wrap gap-1.5">
              {durationPresets.map((h) => (
                <Button
                  key={h}
                  type="button"
                  size="sm"
                  variant={Number(durationHours) === h ? "secondary" : "ghost"}
                  className="h-7 px-2 text-xs font-mono"
                  onClick={() => setDurationHours(String(h))}
                >
                  {t("{0} 小时", h)}
                </Button>
              ))}
            </div>
          </div>

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 sm:items-end">
            <div className="flex flex-col gap-1">
              <label htmlFor="sched-label" className="text-caption text-muted-foreground">
                {t("备注（可选）")}
              </label>
              <Input
                id="sched-label"
                maxLength={48}
                placeholder={t("例如：凌晨队列任务")}
                value={label}
                onChange={(e) => setLabel(e.target.value)}
              />
            </div>
            <label className="flex h-9 cursor-pointer items-center justify-between gap-2 rounded-md border border-border px-3 text-caption">
              <span className="truncate text-muted-foreground">{t("激活前静默（不弹通知）")}</span>
              <Switch checked={mutePreAlert} onCheckedChange={setMutePreAlert} />
            </label>
          </div>

          {tokenId && !tokenStillValid ? (
            <div role="alert" className="rounded-md border border-status-warning/40 bg-banner-sandbox-bg/25 px-3 py-2 text-caption text-status-warning">
              {t("所选 Muse 令牌已失效或未开启命令执行权限，请重新选择可用令牌后再保存。")}
            </div>
          ) : null}

          {isEditingPaused ? (
            <div className="rounded-md border border-border bg-muted/40 px-3 py-2 text-caption text-muted-foreground">
              {t("此规则当前处于暂停状态；保存修改不会自动恢复启用，需在列表手动点「启用」。")}
            </div>
          ) : null}

          {errorMsg ? (
            <div role="alert" className="rounded-md border border-status-error/40 bg-status-error/5 px-3 py-2 text-caption text-status-error">
              {errorMsg}
            </div>
          ) : null}
        </div>

        <DialogFooter>
          <Button type="button" variant="outline" disabled={submitting} onClick={() => onOpenChange(false)}>
            {t("取消")}
          </Button>
          <Button
            type="button"
            variant={isFull ? "danger" : "default"}
            disabled={!canSubmit}
            onClick={() => void handleSubmit()}
          >
            {isEditing ? t("保存修改") : t("保存预约")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
