import { useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, Clock } from "lucide-react";
import { toast } from "sonner";
import { useLanguage, type Translate } from "@/lib/i18n";
import { Button } from "@/components/ui/button";
import { DatePicker, TimePicker } from "@/components/ui/date-time-picker";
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
import { Switch } from "@/components/ui/switch";
import { AppTooltip } from "@/components/ui/tooltip";
import { formatTokenLabel } from "@/lib/agent-setup";
import type {
  BridgeModel,
  SchedulePattern,
  ScheduledGrantDraft,
  ScheduledGrantView,
  TimedGrantTier,
} from "@/lib/use-bridge";
import { cn } from "@/lib/utils";

const WEEKDAYS = [
  { day: 1, label: "一", short: "周一" },
  { day: 2, label: "二", short: "周二" },
  { day: 3, label: "三", short: "周三" },
  { day: 4, label: "四", short: "周四" },
  { day: 5, label: "五", short: "周五" },
  { day: 6, label: "六", short: "周六" },
  { day: 7, label: "日", short: "周日" },
] as const;

const SANDBOX_DURATION_HOURS = [1, 2, 4, 8, 12, 24] as const;
const FULL_DURATION_HOURS = [1, 2, 4, 8, 12] as const;

type RepeatMode = "once" | "daily" | "workdays" | "weekends" | "custom";

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

function formatDateValue(d: Date): string {
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}`;
}

function offsetDateValue(daysOffset: number): string {
  const d = new Date();
  d.setHours(0, 0, 0, 0);
  d.setDate(d.getDate() + daysOffset);
  return formatDateValue(d);
}

function minuteToTimeValue(minuteOfDay: number): string {
  const clamped = ((Math.floor(minuteOfDay) % 1440) + 1440) % 1440;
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

function parseLocalDateAndTime(dateStr: string, timeStr: string): number | null {
  const dm = /^(\d{4})-(\d{2})-(\d{2})$/.exec(dateStr.trim());
  const min = timeValueToMinute(timeStr);
  if (!dm || min === null) return null;
  const y = Number(dm[1]);
  const mo = Number(dm[2]);
  const day = Number(dm[3]);
  const d = new Date(y, mo - 1, day, Math.floor(min / 60), min % 60, 0, 0);
  if (d.getFullYear() !== y || d.getMonth() !== mo - 1 || d.getDate() !== day) {
    return null;
  }
  return d.getTime();
}

function inferRepeatMode(days: number[]): RepeatMode {
  const sorted = [...new Set(days)].sort((a, b) => a - b);
  if (sorted.length === 7 && sorted.every((d, i) => d === i + 1)) return "daily";
  if (sorted.length === 5 && sorted.every((d, i) => d === i + 1)) return "workdays";
  if (sorted.length === 2 && sorted[0] === 6 && sorted[1] === 7) return "weekends";
  return "custom";
}

function weekdaysForMode(mode: RepeatMode, customDays: number[]): number[] {
  switch (mode) {
    case "daily":
      return [1, 2, 3, 4, 5, 6, 7];
    case "workdays":
      return [1, 2, 3, 4, 5];
    case "weekends":
      return [6, 7];
    case "custom":
      return [...customDays].sort((a, b) => a - b);
    default:
      return [];
  }
}

function formatDurationHuman(sec: number, t: Translate): string {
  const totalMin = Math.max(1, Math.round(sec / 60));
  const h = Math.floor(totalMin / 60);
  const m = totalMin % 60;
  if (h > 0 && m > 0) {
    return `${t("{0} 小时", h)} ${t("{0} 分钟", m)}`;
  }
  if (h > 0) {
    return t("{0} 小时", h);
  }
  return t("{0} 分钟", m);
}

const WEEK_MINUTES = 7 * 1440;

function recurringIntervalsInWeek(weekdays: number[], startMin: number, durationMin: number): Array<[number, number]> {
  const result: Array<[number, number]> = [];
  for (const day of weekdays) {
    const start = (day - 1) * 1440 + startMin;
    const end = start + durationMin;
    if (end <= WEEK_MINUTES) {
      result.push([start, end]);
    } else {
      result.push([start, WEEK_MINUTES]);
      result.push([0, end - WEEK_MINUTES]);
    }
  }
  return result;
}

function recurringSpansAroundMs(
  weekdays: number[],
  startMin: number,
  durationMs: number,
  anchorMs: number,
): Array<[number, number]> {
  const anchor = new Date(anchorMs);
  anchor.setHours(0, 0, 0, 0);
  const spans: Array<[number, number]> = [];
  for (let offset = -1; offset <= 2; offset += 1) {
    const d = new Date(anchor);
    d.setDate(anchor.getDate() + offset);
    const isoDay = d.getDay() === 0 ? 7 : d.getDay();
    if (!weekdays.includes(isoDay)) continue;
    const start = new Date(
      d.getFullYear(),
      d.getMonth(),
      d.getDate(),
      Math.floor(startMin / 60),
      startMin % 60,
      0,
      0,
    ).getTime();
    spans.push([start, start + durationMs]);
  }
  return spans;
}

function patternsOverlap(a: SchedulePattern, b: SchedulePattern): boolean {
  if (a.kind === "once" && b.kind === "once") {
    const aEnd = a.start_at_ms + a.duration_sec * 1000;
    const bEnd = b.start_at_ms + b.duration_sec * 1000;
    return a.start_at_ms <= bEnd && b.start_at_ms <= aEnd;
  }
  if (a.kind === "recurring" && b.kind === "recurring") {
    const aInts = recurringIntervalsInWeek(
      a.weekdays,
      a.start_minute_of_day,
      Math.max(1, Math.ceil(a.duration_sec / 60)),
    );
    const bInts = recurringIntervalsInWeek(
      b.weekdays,
      b.start_minute_of_day,
      Math.max(1, Math.ceil(b.duration_sec / 60)),
    );
    return aInts.some(([as, ae]) => bInts.some(([bs, be]) => as <= be && bs <= ae));
  }
  const once = a.kind === "once" ? a : (b as Extract<SchedulePattern, { kind: "once" }>);
  const rec = a.kind === "recurring" ? a : (b as Extract<SchedulePattern, { kind: "recurring" }>);
  const onceEnd = once.start_at_ms + once.duration_sec * 1000;
  const recSpans = recurringSpansAroundMs(
    rec.weekdays,
    rec.start_minute_of_day,
    rec.duration_sec * 1000,
    once.start_at_ms,
  );
  return recSpans.some(([rs, re]) => once.start_at_ms <= re && rs <= onceEnd);
}

function formatRuleShortName(rule: ScheduledGrantView): string {
  if (rule.label?.trim()) return rule.label.trim();
  const durMin = Math.max(1, Math.round(rule.pattern.duration_sec / 60));
  if (rule.pattern.kind === "once") {
    const start = new Date(rule.pattern.start_at_ms);
    const end = new Date(rule.pattern.start_at_ms + rule.pattern.duration_sec * 1000);
    return `${pad2(start.getHours())}:${pad2(start.getMinutes())}–${pad2(end.getHours())}:${pad2(end.getMinutes())}`;
  }
  const startMin = rule.pattern.start_minute_of_day;
  const endMod = (startMin + durMin) % 1440;
  return `${pad2(Math.floor(startMin / 60))}:${pad2(startMin % 60)}–${pad2(Math.floor(endMod / 60))}:${pad2(endMod % 60)}`;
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
      return t("同一时间只能为一个 Muse 令牌启用完全放行定时。");
    case "schedule_full_daily_limit":
      return t("完全放行每 24 小时内累计不能超过 12 小时，请缩短时长或错开已有时段。");
    case "schedule_no_future":
      return t("开始时间需晚于当前时间");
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

  const [selectedTokenIds, setSelectedTokenIds] = useState<string[]>([]);
  const [tier, setTier] = useState<TimedGrantTier>("sandbox");
  const [repeatMode, setRepeatMode] = useState<RepeatMode>("once");
  const [customWeekdays, setCustomWeekdays] = useState<number[]>([1, 2, 3, 4, 5]);
  const [onceDateStr, setOnceDateStr] = useState<string>("");
  const [startTimeStr, setStartTimeStr] = useState<string>("00:00");
  const [endTimeStr, setEndTimeStr] = useState<string>("02:00");
  const [label, setLabel] = useState<string>("");
  const [notifyBeforeStart, setNotifyBeforeStart] = useState<boolean>(true);
  const [autoShiftedTomorrow, setAutoShiftedTomorrow] = useState<boolean>(false);
  const [submitting, setSubmitting] = useState<boolean>(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  const lastInitKeyRef = useRef<string | null>(null);
  const initialDurationSecRef = useRef<number | null>(null);
  const initialTimeRangeKeyRef = useRef<string | null>(null);
  const initialOnceStartMsRef = useRef<number | null>(null);
  const initialOnceDateTimeKeyRef = useRef<string | null>(null);

  const isEditing = Boolean(editingRule);
  const isEditingPaused = Boolean(editingRule && editingRule.status !== "enabled");
  const isFull = tier === "full";
  const isOnce = repeatMode === "once";
  const maxHours = isFull ? 12 : 24;
  const maxDurationSec = maxHours * 3600;
  const durationPresets = isFull ? FULL_DURATION_HOURS : SANDBOX_DURATION_HOURS;
  const isMultiTokenList = !isEditing && tokens.length > 1;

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
      return;
    }
    lastInitKeyRef.current = initKey;
    setErrorMsg(null);
    setAutoShiftedTomorrow(false);

    const defaultStart = new Date(Date.now() + 15 * 60 * 1000);
    defaultStart.setSeconds(0, 0);
    const defaultStartDate = formatDateValue(defaultStart);
    const defaultStartMin = defaultStart.getHours() * 60 + defaultStart.getMinutes();
    const defaultStartVal = minuteToTimeValue(defaultStartMin);
    const defaultEndVal = minuteToTimeValue(defaultStartMin + 2 * 60);

    if (editingRule) {
      setSelectedTokenIds([editingRule.token_id]);
      setTier(editingRule.tier);
      setLabel(editingRule.label ?? "");
      setNotifyBeforeStart(!editingRule.mute_pre_alert);
      initialDurationSecRef.current = editingRule.pattern.duration_sec;

      if (editingRule.pattern.kind === "recurring") {
        const startMin = editingRule.pattern.start_minute_of_day;
        const startVal = minuteToTimeValue(startMin);
        const durMin = Math.max(1, Math.round(editingRule.pattern.duration_sec / 60));
        const endVal = minuteToTimeValue(startMin + durMin);
        const mode = inferRepeatMode(editingRule.pattern.weekdays);
        setRepeatMode(mode);
        setCustomWeekdays([...editingRule.pattern.weekdays]);
        setOnceDateStr(defaultStartDate);
        setStartTimeStr(startVal);
        setEndTimeStr(endVal);
        initialTimeRangeKeyRef.current = `recurring:${startVal}:${endVal}`;
        initialOnceStartMsRef.current = null;
        initialOnceDateTimeKeyRef.current = null;
      } else {
        const startD = new Date(editingRule.pattern.start_at_ms);
        const dateVal = formatDateValue(startD);
        const startMin = startD.getHours() * 60 + startD.getMinutes();
        const startVal = minuteToTimeValue(startMin);
        const durMin = Math.max(1, Math.round(editingRule.pattern.duration_sec / 60));
        const endVal = minuteToTimeValue(startMin + durMin);
        setRepeatMode("once");
        setCustomWeekdays([1, 2, 3, 4, 5]);
        setOnceDateStr(dateVal);
        setStartTimeStr(startVal);
        setEndTimeStr(endVal);
        initialTimeRangeKeyRef.current = `once:${dateVal}:${startVal}:${endVal}`;
        initialOnceStartMsRef.current = editingRule.pattern.start_at_ms;
        initialOnceDateTimeKeyRef.current = `${dateVal}:${startVal}`;
      }
      return;
    }

    initialDurationSecRef.current = null;
    initialTimeRangeKeyRef.current = null;
    initialOnceStartMsRef.current = null;
    initialOnceDateTimeKeyRef.current = null;
    setSelectedTokenIds(tokens[0]?.id ? [tokens[0].id] : []);
    setTier("sandbox");
    setRepeatMode("once");
    setCustomWeekdays([1, 2, 3, 4, 5]);
    setOnceDateStr(defaultStartDate);
    setStartTimeStr(defaultStartVal);
    setEndTimeStr(defaultEndVal);
    setLabel("");
    setNotifyBeforeStart(true);
  }, [initKey, editingRule, tokens]);

  const validTokenSet = useMemo(() => new Set(tokens.map((tok) => tok.id)), [tokens]);
  const validSelectedIds = useMemo(
    () => selectedTokenIds.filter((id) => validTokenSet.has(id)),
    [selectedTokenIds, validTokenSet],
  );
  const selectedTokens = useMemo(
    () => tokens.filter((tok) => validSelectedIds.includes(tok.id)),
    [tokens, validSelectedIds],
  );
  const selectedNames = useMemo(
    () => selectedTokens.map((tok) => formatTokenLabel(tok)),
    [selectedTokens],
  );
  const singleTokenId = selectedTokenIds[0] ?? "";
  const hasInvalidToken = selectedTokenIds.length > 0 && validSelectedIds.length !== selectedTokenIds.length;

  const activeWeekdays = useMemo(
    () => weekdaysForMode(repeatMode, customWeekdays),
    [repeatMode, customWeekdays],
  );

  const currentRangeKey = isOnce
    ? `once:${onceDateStr}:${startTimeStr}:${endTimeStr}`
    : `recurring:${startTimeStr}:${endTimeStr}`;
  const unchangedInitialRange =
    initialDurationSecRef.current !== null &&
    initialTimeRangeKeyRef.current !== null &&
    currentRangeKey === initialTimeRangeKeyRef.current;

  const onceStartMs = useMemo(() => {
    if (!isOnce) return null;
    if (
      initialOnceStartMsRef.current !== null &&
      initialOnceDateTimeKeyRef.current !== null &&
      `${onceDateStr}:${startTimeStr}` === initialOnceDateTimeKeyRef.current
    ) {
      return initialOnceStartMsRef.current;
    }
    return parseLocalDateAndTime(onceDateStr, startTimeStr);
  }, [isOnce, onceDateStr, startTimeStr]);

  const computedTiming = useMemo(() => {
    const startMin = timeValueToMinute(startTimeStr);
    const endMin = timeValueToMinute(endTimeStr);
    if (startMin === null || endMin === null) {
      return {
        durationSec: 0,
        crossesMidnight: false,
        invalidReason: t("请填写有效的开始时间与重复星期。"),
      };
    }
    const crossesMidnight =
      unchangedInitialRange && initialDurationSecRef.current !== null
        ? startMin + Math.round(initialDurationSecRef.current / 60) >= 1440
        : endMin <= startMin;
    const durationSec =
      unchangedInitialRange && initialDurationSecRef.current !== null
        ? initialDurationSecRef.current
        : (crossesMidnight ? 1440 - startMin + endMin : endMin - startMin) * 60;

    let invalidReason: string | null = null;
    if (isOnce) {
      if (onceStartMs === null) {
        invalidReason = t("请填写有效的开始时间与重复星期。");
      } else if (!isEditingPaused && onceStartMs <= Date.now()) {
        invalidReason = t("开始时间需晚于当前时间");
      }
    }
    if (!invalidReason && (durationSec < 60 || durationSec > maxDurationSec)) {
      invalidReason = t("当前时长 {0}，超出上限（{1} 小时）", formatDurationHuman(durationSec, t), maxHours);
    }
    return { durationSec, crossesMidnight, invalidReason };
  }, [startTimeStr, endTimeStr, isOnce, onceStartMs, isEditingPaused, unchangedInitialRange, maxDurationSec, maxHours, t]);

  const applyDurationPreset = (hours: number) => {
    setErrorMsg(null);
    const startMin = timeValueToMinute(startTimeStr) ?? 0;
    const nextEndMin = (startMin + hours * 60) % 1440;
    setEndTimeStr(minuteToTimeValue(nextEndMin));
  };

  const toggleToken = (id: string) => {
    setErrorMsg(null);
    if (isFull) {
      setSelectedTokenIds([id]);
      return;
    }
    setSelectedTokenIds((prev) =>
      prev.includes(id) ? prev.filter((item) => item !== id) : [...prev, id],
    );
  };

  const handleQuickSelectTokens = () => {
    if (isFull) return;
    setErrorMsg(null);
    if (validSelectedIds.length < tokens.length) {
      setSelectedTokenIds(tokens.map((tok) => tok.id));
    } else {
      setSelectedTokenIds([]);
    }
  };

  const toggleWeekday = (day: number) => {
    setErrorMsg(null);
    setCustomWeekdays((prev) =>
      prev.includes(day) ? prev.filter((d) => d !== day) : [...prev, day].sort((a, b) => a - b),
    );
  };

  const handleSelectTier = (nextTier: TimedGrantTier) => {
    if (nextTier === tier) return;
    setTier(nextTier);
    setErrorMsg(null);
    if (nextTier === "full") {
      setSelectedTokenIds((prev) => (prev.length > 1 ? [prev[0]] : prev));
      if (computedTiming.durationSec > 12 * 3600) {
        const startMin = timeValueToMinute(startTimeStr) ?? 0;
        setEndTimeStr(minuteToTimeValue(startMin + 12 * 60));
      }
    }
  };

  const todayStr = offsetDateValue(0);
  const tomorrowStr = offsetDateValue(1);

  const handleStartTimeChange = (next: string) => {
    setStartTimeStr(next);
    setErrorMsg(null);
    if (!isOnce) return;
    const todayCandidate = parseLocalDateAndTime(todayStr, next);
    if (onceDateStr === todayStr && todayCandidate !== null && todayCandidate <= Date.now()) {
      setOnceDateStr(tomorrowStr);
      setAutoShiftedTomorrow(true);
    } else if (
      autoShiftedTomorrow &&
      onceDateStr === tomorrowStr &&
      todayCandidate !== null &&
      todayCandidate > Date.now()
    ) {
      setOnceDateStr(todayStr);
      setAutoShiftedTomorrow(false);
    }
  };

  const handleRepeatModeChange = (nextMode: RepeatMode) => {
    setRepeatMode(nextMode);
    setErrorMsg(null);
    if (nextMode === "once") {
      const todayCandidate = parseLocalDateAndTime(todayStr, startTimeStr);
      if (onceDateStr === todayStr && todayCandidate !== null && todayCandidate <= Date.now()) {
        setOnceDateStr(tomorrowStr);
        setAutoShiftedTomorrow(true);
      }
    } else {
      setAutoShiftedTomorrow(false);
    }
  };

  const friendlyOnceDate = useMemo(() => {
    if (onceDateStr === todayStr) return t("今天");
    if (onceDateStr === tomorrowStr) return t("明天");
    return onceDateStr;
  }, [onceDateStr, todayStr, tomorrowStr, t]);

  const repeatSummaryLabel = useMemo(() => {
    switch (repeatMode) {
      case "once":
        return `${t("仅一次")} · ${friendlyOnceDate}`;
      case "daily":
        return t("每天");
      case "workdays":
        return t("工作日");
      case "weekends":
        return t("周末");
      case "custom": {
        if (customWeekdays.length === 0) return t("自定义");
        return customWeekdays
          .map((d) => {
            const found = WEEKDAYS.find((w) => w.day === d);
            return found ? t(found.short) : String(d);
          })
          .join(" / ");
      }
    }
  }, [repeatMode, friendlyOnceDate, customWeekdays, t]);

  const headerScheduleSummary = useMemo(() => {
    const range = computedTiming.crossesMidnight
      ? `${startTimeStr}–${t("次日 {0}", endTimeStr)}`
      : `${startTimeStr}–${endTimeStr}`;
    const dur =
      !computedTiming.invalidReason && computedTiming.durationSec >= 60
        ? ` (${formatDurationHuman(computedTiming.durationSec, t)})`
        : "";
    return `${repeatSummaryLabel} · ${range}${dur}`;
  }, [computedTiming, startTimeStr, endTimeStr, repeatSummaryLabel, t]);

  const durationSummaryText = useMemo(() => {
    if (computedTiming.durationSec < 60) return null;
    const durText = formatDurationHuman(computedTiming.durationSec, t);
    if (computedTiming.crossesMidnight) {
      return t("次日 {0} · 共 {1}", endTimeStr, durText);
    }
    return t("共 {0}", durText);
  }, [computedTiming, endTimeStr, t]);

  const overlappingRules = useMemo(() => {
    if (computedTiming.invalidReason || computedTiming.durationSec < 60) return [];
    if (validSelectedIds.length === 0) return [];
    let candidate: SchedulePattern | null = null;
    if (isOnce) {
      if (onceStartMs === null) return [];
      candidate = {
        kind: "once",
        start_at_ms: onceStartMs,
        duration_sec: computedTiming.durationSec,
      };
    } else {
      const startMin = timeValueToMinute(startTimeStr);
      if (startMin === null || activeWeekdays.length === 0) return [];
      candidate = {
        kind: "recurring",
        weekdays: activeWeekdays,
        start_minute_of_day: startMin,
        duration_sec: computedTiming.durationSec,
      };
    }
    const existing = bridge.snapshot?.scheduled_grants?.rules ?? [];
    const targetSet = new Set(isEditing ? [validSelectedIds[0]] : validSelectedIds);
    return existing.filter(
      (rule) =>
        rule.status === "enabled" &&
        rule.id !== editingRule?.id &&
        targetSet.has(rule.token_id) &&
        patternsOverlap(candidate, rule.pattern),
    );
  }, [
    computedTiming,
    validSelectedIds,
    isOnce,
    onceStartMs,
    startTimeStr,
    activeWeekdays,
    bridge.snapshot?.scheduled_grants?.rules,
    isEditing,
    editingRule?.id,
  ]);

  const footerNotice = useMemo((): { tone: "error" | "warning" | "muted"; text: string } | null => {
    if (errorMsg) {
      return { tone: "error", text: errorMsg };
    }
    if (hasInvalidToken) {
      return {
        tone: "error",
        text: t("所选 Muse 令牌已失效或未开启命令权限，请重新选择。"),
      };
    }
    if (validSelectedIds.length === 0 && tokens.length > 0) {
      return { tone: "error", text: t("请至少选择一个 Muse 令牌") };
    }
    if (!isOnce && activeWeekdays.length === 0) {
      return { tone: "error", text: t("请至少选择一天重复星期") };
    }
    if (computedTiming.invalidReason) {
      return { tone: "error", text: computedTiming.invalidReason };
    }
    if (overlappingRules.length > 0) {
      return {
        tone: "warning",
        text:
          overlappingRules.length === 1
            ? t(
                "与「{0}」时间重叠，后开始的定时会被跳过",
                formatRuleShortName(overlappingRules[0]),
              )
            : t(
                "与「{0}」等 {1} 条定时时间重叠，后开始的定时会被跳过",
                formatRuleShortName(overlappingRules[0]),
                overlappingRules.length,
              ),
      };
    }
    if (isOnce && autoShiftedTomorrow && onceDateStr === tomorrowStr) {
      return { tone: "muted", text: t("今日该时刻已过，已自动设为明天") };
    }
    if (isEditingPaused) {
      return { tone: "muted", text: t("当前为暂停状态，保存后需在列表手动启用") };
    }
    return null;
  }, [
    errorMsg,
    hasInvalidToken,
    validSelectedIds.length,
    tokens.length,
    isOnce,
    activeWeekdays.length,
    computedTiming.invalidReason,
    overlappingRules,
    autoShiftedTomorrow,
    onceDateStr,
    tomorrowStr,
    isEditingPaused,
    t,
  ]);

  const canSubmit = useMemo(() => {
    if (validSelectedIds.length === 0 || hasInvalidToken || submitting) return false;
    if (isFull && validSelectedIds.length !== 1) return false;
    if (label.trim().length > 48) return false;
    if (computedTiming.invalidReason || computedTiming.durationSec < 60) return false;
    if (!isOnce) {
      return activeWeekdays.length > 0 && timeValueToMinute(startTimeStr) !== null;
    }
    return onceStartMs !== null && (isEditingPaused || onceStartMs > Date.now());
  }, [
    validSelectedIds,
    hasInvalidToken,
    submitting,
    isFull,
    label,
    computedTiming,
    isOnce,
    activeWeekdays,
    startTimeStr,
    onceStartMs,
    isEditingPaused,
  ]);

  const handleSubmit = async () => {
    if (!canSubmit) return;
    setErrorMsg(null);
    let pattern: SchedulePattern;
    if (!isOnce) {
      const minute = timeValueToMinute(startTimeStr);
      if (minute === null || activeWeekdays.length === 0) {
        setErrorMsg(t("请填写有效的开始时间与重复星期。"));
        return;
      }
      pattern = {
        kind: "recurring",
        weekdays: activeWeekdays,
        start_minute_of_day: minute,
        duration_sec: computedTiming.durationSec,
      };
    } else {
      if (onceStartMs === null || (!isEditingPaused && onceStartMs <= Date.now())) {
        setErrorMsg(t("开始时间需晚于当前时间"));
        return;
      }
      pattern = {
        kind: "once",
        start_at_ms: onceStartMs,
        duration_sec: computedTiming.durationSec,
      };
    }

    const targets = isEditing ? [validSelectedIds[0]] : validSelectedIds;
    setSubmitting(true);
    try {
      let created = 0;
      const failedIds: string[] = [];
      let firstError = "";
      for (const tokId of targets) {
        const input: ScheduledGrantDraft = {
          id: isEditing ? editingRule?.id ?? null : null,
          label: label.trim() ? label.trim() : null,
          token_id: tokId,
          tier,
          pattern,
          mute_pre_alert: !notifyBeforeStart,
          expected_revision: editingRule ? (editingRule.rule_revision ?? 0) : null,
          expected_updated_at_ms: editingRule ? editingRule.updated_at_ms : null,
        };
        const res = await bridge.run<ScheduledGrantView>(
          isEditing ? t("正在更新预约规则") : t("正在保存预约规则"),
          "upsert_scheduled_grant",
          { input },
          undefined,
          false,
        );
        if (res.ok) {
          created += 1;
        } else {
          failedIds.push(tokId);
          if (!firstError) firstError = describeScheduleError(res.error ?? "", t);
        }
      }

      if (failedIds.length === 0) {
        toast.success(
          isEditing
            ? t("预约规则已更新")
            : created > 1
              ? t("已创建 {0} 条预约规则", created)
              : t("预约规则已创建"),
        );
        onOpenChange(false);
      } else if (created > 0) {
        setSelectedTokenIds(failedIds);
        setErrorMsg(t("已创建 {0} 条，另有 {1} 条保存失败：{2}", created, failedIds.length, firstError));
      } else {
        setErrorMsg(firstError);
      }
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={(next) => { if (!submitting) onOpenChange(next); }}>
      <DialogContent
        className="flex max-h-[90dvh] max-w-xl flex-col gap-4 overflow-hidden rounded-2xl border-border bg-card p-6"
        onOpenAutoFocus={(e) => e.preventDefault()}
      >
        <DialogHeader className="gap-1.5">
          <DialogTitle className="flex items-center gap-2 text-[17px] leading-6 font-bold text-foreground">
            {isFull ? (
              <AlertTriangle className="size-[18px] shrink-0 text-status-error" />
            ) : (
              <Clock className="size-[18px] shrink-0 text-status-warning" />
            )}
            <span>{isEditing ? t("编辑定时自动执行") : t("新建定时自动执行")}</span>
          </DialogTitle>
          <div className="flex min-w-0 flex-wrap items-center gap-x-1 text-caption leading-5 text-muted-foreground">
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
            <span className="shrink-0">· {isFull ? t("完全放行") : t("沙箱内免审批")}</span>
            <span className="truncate tabular-nums">· {headerScheduleSummary}</span>
          </div>
          <DialogDescription className="sr-only">
            {t("到点自动生效、到期自动收回，仅在软件运行时按时生效。")}
          </DialogDescription>
        </DialogHeader>

        <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto pr-1 text-sm">
          {/* 1. Muse 令牌 */}
          <div className="flex flex-col gap-1.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-caption font-medium text-muted-foreground">{t("Muse 令牌")}</span>
              {isMultiTokenList && !isFull ? (
                <div className="flex items-center gap-2.5 text-xs">
                  <button
                    type="button"
                    onClick={handleQuickSelectTokens}
                    className="cursor-pointer font-medium text-foreground underline underline-offset-2 hover:opacity-80"
                  >
                    {validSelectedIds.length < tokens.length ? t("全选") : t("清空")}
                  </button>
                  <span className="tabular-nums text-muted-foreground">
                    {t("已选 {0}/{1}", validSelectedIds.length, tokens.length)}
                  </span>
                </div>
              ) : null}
            </div>

            {tokens.length === 0 ? (
              <p className="text-caption text-status-warning">{t("暂无具备命令执行权限的已启用 Muse 令牌")}</p>
            ) : !isMultiTokenList ? (
              <Select
                value={singleTokenId}
                onValueChange={(value) => setSelectedTokenIds(value ? [value] : [])}
              >
                <SelectTrigger aria-label={t("Muse 令牌")} className="w-full">
                  <SelectValue placeholder={t("请选择 Muse 令牌")} />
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
                  className="[&>[data-slot=scroll-area-viewport]]:max-h-[168px]"
                >
                  <div className="flex flex-col gap-1.5">
                    {tokens.map((tok) => {
                      const checked = selectedTokenIds.includes(tok.id);
                      return (
                        <label
                          key={tok.id}
                          className={cn(
                            "flex cursor-pointer items-center justify-between gap-2.5 rounded-lg border px-3 py-2 transition-colors",
                            checked
                              ? "border-ring/70 bg-accent/60"
                              : "border-border bg-card/70 hover:bg-accent/40",
                          )}
                        >
                          <div className="flex min-w-0 items-center gap-2.5">
                            <input
                              type={isFull ? "radio" : "checkbox"}
                              name="scheduled-grant-token"
                              checked={checked}
                              onChange={() => toggleToken(tok.id)}
                              className={cn(
                                "size-4 shrink-0 cursor-pointer",
                                isFull ? "accent-checkbox-danger" : "accent-checkbox-info",
                              )}
                            />
                            <span className="truncate text-sm font-medium text-foreground">
                              {formatTokenLabel(tok)}
                            </span>
                            <span className="shrink-0 font-mono text-xs text-muted-foreground">
                              ({tok.token_hint})
                            </span>
                          </div>
                        </label>
                      );
                    })}
                  </div>
                </ScrollArea>
              </div>
            )}

            {isMultiTokenList && isFull ? (
              <p className="text-xs text-muted-foreground">
                {t("完全放行同一时间仅支持 1 个 Muse 令牌")}
              </p>
            ) : null}
          </div>

          {/* 2. 自动执行档位 */}
          <div className="flex flex-col gap-1.5">
            <span className="text-caption font-medium text-muted-foreground">{t("自动执行档位")}</span>
            <div className="grid grid-cols-2 gap-1.5 rounded-xl border border-border bg-segmented-bg p-1">
              <button
                type="button"
                onClick={() => handleSelectTier("sandbox")}
                className={cn(
                  "cursor-pointer rounded-lg px-2.5 py-2 text-xs font-medium transition-colors",
                  !isFull
                    ? "border border-border bg-accent text-foreground"
                    : "border border-transparent text-muted-foreground hover:text-foreground",
                )}
              >
                {t("沙箱内免审批")}
              </button>
              <button
                type="button"
                onClick={() => handleSelectTier("full")}
                className={cn(
                  "cursor-pointer rounded-lg px-2.5 py-2 text-xs font-medium transition-colors",
                  isFull
                    ? "border border-border bg-accent text-foreground"
                    : "border border-transparent text-muted-foreground hover:text-foreground",
                )}
              >
                {t("完全放行")}
              </button>
            </div>
            {isFull ? (
              <div className="mt-1 flex items-start gap-2 rounded-xl border border-danger-border/80 bg-danger-surface/40 px-3 py-2.5 text-xs text-danger-foreground">
                <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-status-error" />
                <div className="flex flex-col gap-0.5 leading-relaxed">
                  <span>
                    {t("当前暴露面：{0}。完全放行将跳过写受限沙箱与高风险确认。", exposureLabel)}
                  </span>
                  <span className="text-[11px] text-danger-foreground/80">
                    {isOnce
                      ? t("单次最长 12 小时，每 24 小时内累计不超过 12 小时。")
                      : t("单次最长 12 小时，每 24 小时内累计不超过 12 小时；长期未实际使用会自动暂停。")}
                  </span>
                </div>
              </div>
            ) : null}
          </div>

          {/* 3. 定时时间（闹钟式渐进披露） */}
          <div className="flex flex-col gap-1.5">
            <span className="text-caption font-medium text-muted-foreground">{t("定时时间")}</span>
            <div className="flex flex-col gap-3 rounded-xl border border-border bg-segmented-bg p-3.5">
              {/* 起止时间 */}
              <div className="grid grid-cols-2 gap-3">
                <div className="flex flex-col gap-1">
                  <label htmlFor="sched-start-time" className="text-xs text-muted-foreground">
                    {t("开始时间")}
                  </label>
                  <TimePicker
                    id="sched-start-time"
                    ariaLabel={t("开始时间")}
                    value={startTimeStr}
                    onChange={handleStartTimeChange}
                  />
                </div>
                <div className="flex flex-col gap-1">
                  <label htmlFor="sched-end-time" className="text-xs text-muted-foreground">
                    {t("结束时间")}
                  </label>
                  <TimePicker
                    id="sched-end-time"
                    ariaLabel={t("结束时间")}
                    value={endTimeStr}
                    onChange={(next) => {
                      setEndTimeStr(next);
                      setErrorMsg(null);
                    }}
                  />
                </div>
              </div>

              {/* 快捷时长 + 实时汇总 */}
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-1.5">
                  {durationPresets.map((h) => {
                    const active =
                      !computedTiming.invalidReason && computedTiming.durationSec === h * 3600;
                    return (
                      <button
                        key={h}
                        type="button"
                        onClick={() => applyDurationPreset(h)}
                        className={cn(
                          "h-7 min-w-9 cursor-pointer rounded-md border px-2 font-mono text-xs transition-colors",
                          active
                            ? "border-foreground/30 bg-accent text-foreground"
                            : "border-border/70 bg-card/60 text-muted-foreground hover:border-border hover:text-foreground",
                        )}
                      >
                        {h}h
                      </button>
                    );
                  })}
                </div>
                {durationSummaryText ? (
                  <span className="text-xs tabular-nums text-muted-foreground">{durationSummaryText}</span>
                ) : null}
              </div>

              {/* 重复（整合常用模板，默认仅一次） */}
              <div className="flex flex-col gap-2.5 border-t border-border/70 pt-3">
                <div className="flex items-center justify-between gap-3">
                  <span className="shrink-0 text-xs font-medium text-foreground">{t("重复")}</span>
                  <Select
                    value={repeatMode}
                    onValueChange={(value) => handleRepeatModeChange(value as RepeatMode)}
                  >
                    <SelectTrigger size="sm" aria-label={t("重复")} className="w-56 bg-card/80 text-xs">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="once">{t("仅一次")}</SelectItem>
                      <SelectItem value="daily">{t("每天")}</SelectItem>
                      <SelectItem value="workdays">{t("工作日（周一至五）")}</SelectItem>
                      <SelectItem value="weekends">{t("周末（周六、周日）")}</SelectItem>
                      <SelectItem value="custom">{t("自定义")}</SelectItem>
                    </SelectContent>
                  </Select>
                </div>

                {repeatMode === "custom" ? (
                  <div className="grid grid-cols-7 gap-1.5">
                    {WEEKDAYS.map((item) => {
                      const active = customWeekdays.includes(item.day);
                      return (
                        <button
                          key={item.day}
                          type="button"
                          onClick={() => toggleWeekday(item.day)}
                          className={cn(
                            "flex h-8 cursor-pointer items-center justify-center rounded-md border text-xs font-medium transition-colors",
                            active
                              ? "border-foreground/30 bg-accent text-foreground"
                              : "border-border/70 bg-card/60 text-muted-foreground hover:border-border hover:text-foreground",
                          )}
                        >
                          {t(item.label)}
                        </button>
                      );
                    })}
                  </div>
                ) : null}

                {isOnce ? (
                  <div className="flex items-center justify-between gap-3">
                    <label htmlFor="sched-once-date" className="shrink-0 text-xs font-medium text-foreground">
                      {t("日期")}
                    </label>
                    <DatePicker
                      id="sched-once-date"
                      ariaLabel={t("日期")}
                      value={onceDateStr}
                      minDate={todayStr}
                      onChange={(next) => {
                        setOnceDateStr(next);
                        setAutoShiftedTomorrow(false);
                        setErrorMsg(null);
                      }}
                      className="w-56"
                    />
                  </div>
                ) : null}
              </div>
            </div>
          </div>

          {/* 4. 备注与提醒（闹钟底部设置分组） */}
          <div className="divide-y divide-border/70 rounded-xl border border-border bg-segmented-bg">
            <div className="flex items-center justify-between gap-3 px-3.5 py-2.5">
              <label htmlFor="sched-label" className="shrink-0 text-xs font-medium text-foreground">
                {t("备注（选填）")}
              </label>
              <Input
                id="sched-label"
                maxLength={48}
                placeholder={t("例如：凌晨队列任务")}
                value={label}
                onChange={(e) => {
                  setLabel(e.target.value);
                  setErrorMsg(null);
                }}
                className="h-9 w-56 bg-card/80 text-xs"
              />
            </div>
            <label className="flex cursor-pointer items-center justify-between gap-3 px-3.5 py-2.5">
              <span className="text-xs font-medium text-foreground">
                {t("开始前 5 分钟弹出桌面通知")}
              </span>
              <Switch checked={notifyBeforeStart} onCheckedChange={setNotifyBeforeStart} />
            </label>
          </div>
        </div>

        <DialogFooter className="shrink-0 flex-row items-center justify-between gap-3 pt-1 sm:justify-between">
          <div className="min-w-0 flex-1 text-left">
            {footerNotice ? (
              <span
                role={footerNotice.tone === "error" ? "alert" : "status"}
                className={cn(
                  "block text-xs leading-snug",
                  footerNotice.tone === "error"
                    ? "text-status-error"
                    : footerNotice.tone === "warning"
                      ? "text-status-warning"
                      : "text-muted-foreground",
                )}
              >
                {footerNotice.text}
              </span>
            ) : null}
          </div>
          <div className="flex shrink-0 items-center gap-2">
            <Button type="button" variant="secondary" disabled={submitting} onClick={() => onOpenChange(false)}>
              {t("取消")}
            </Button>
            <Button
              type="button"
              variant={isFull ? "danger" : "default"}
              disabled={!canSubmit}
              onClick={() => void handleSubmit()}
            >
              {isEditing ? t("保存修改") : t("创建定时")}
            </Button>
          </div>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
