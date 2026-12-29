import { useMemo, useState } from "react";
import { Pause, Play, Plus, Settings, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { useLanguage } from "@/lib/i18n";
import { formatTokenLabel } from "@/lib/agent-setup";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { AppTooltip, Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { Notice, type Confirmation } from "@/components/feedback";
import ScheduledGrantDialog, { describeScheduleError } from "@/components/scheduled-grant-dialog";
import type { BridgeModel, ScheduledGrantView } from "@/lib/use-bridge";

const WEEKDAY_SHORT = {
  1: "周一",
  2: "周二",
  3: "周三",
  4: "周四",
  5: "周五",
  6: "周六",
  7: "周日",
} as const;

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

function formatDayStamp(d: Date, t: ReturnType<typeof useLanguage>["t"]): string {
  const today = new Date();
  today.setHours(0, 0, 0, 0);
  const tomorrow = new Date(today);
  tomorrow.setDate(today.getDate() + 1);
  const targetDay = new Date(d.getFullYear(), d.getMonth(), d.getDate());
  if (targetDay.getTime() === today.getTime()) return t("今天");
  if (targetDay.getTime() === tomorrow.getTime()) return t("明天");
  return `${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}`;
}

function formatSkippedTimestamp(ms: number, t: ReturnType<typeof useLanguage>["t"]): string {
  const d = new Date(ms);
  const time = `${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
  return `${formatDayStamp(d, t)} ${time}`;
}

function formatRuleTimeRange(rule: ScheduledGrantView, t: ReturnType<typeof useLanguage>["t"]): string {
  const durMin = Math.max(1, Math.round(rule.pattern.duration_sec / 60));
  if (rule.pattern.kind === "once") {
    const start = new Date(rule.pattern.start_at_ms);
    const end = new Date(rule.pattern.start_at_ms + rule.pattern.duration_sec * 1000);
    const startStr = `${pad2(start.getHours())}:${pad2(start.getMinutes())}`;
    const endStr = `${pad2(end.getHours())}:${pad2(end.getMinutes())}`;
    const sameCalendarDay =
      start.getFullYear() === end.getFullYear() &&
      start.getMonth() === end.getMonth() &&
      start.getDate() === end.getDate();
    return sameCalendarDay ? `${startStr}–${endStr}` : `${startStr}–${t("次日 {0}", endStr)}`;
  }
  const startMin = rule.pattern.start_minute_of_day;
  const endTotalMin = startMin + durMin;
  const startStr = `${pad2(Math.floor(startMin / 60))}:${pad2(startMin % 60)}`;
  const endMod = endTotalMin % 1440;
  const endStr = `${pad2(Math.floor(endMod / 60))}:${pad2(endMod % 60)}`;
  return endTotalMin >= 1440 ? `${startStr}–${t("次日 {0}", endStr)}` : `${startStr}–${endStr}`;
}

function formatRuleCadence(rule: ScheduledGrantView, t: ReturnType<typeof useLanguage>["t"]): string {
  if (rule.pattern.kind === "once") {
    return formatDayStamp(new Date(rule.pattern.start_at_ms), t);
  }
  const days = rule.pattern.weekdays;
  if (days.length === 7) return t("每天");
  if (days.length === 5 && days.every((d, i) => d === i + 1)) return t("工作日");
  if (days.length === 2 && days[0] === 6 && days[1] === 7) return t("周末");
  return days
    .map((d) => {
      const key = WEEKDAY_SHORT[d as keyof typeof WEEKDAY_SHORT];
      return key ? t(key) : String(d);
    })
    .join(" ");
}

export default function ScheduledGrantsSection({
  bridge,
  execAvailable,
  hasExecTokens,
  confirm,
}: {
  bridge: BridgeModel;
  execAvailable: boolean;
  hasExecTokens: boolean;
  confirm: (value: Confirmation) => void;
}) {
  const { t } = useLanguage();
  const snapshot = bridge.snapshot;
  const scheduled = snapshot?.scheduled_grants;
  const rules = scheduled?.rules ?? [];
  const tamperedAlert = scheduled?.tampered_alert ?? null;
  const busy = !!bridge.busy;

  const [dialogOpen, setDialogOpen] = useState(false);
  const [editingRule, setEditingRule] = useState<ScheduledGrantView | null>(null);

  const tokenLabels = useMemo(() => {
    const map = new Map<string, string>();
    for (const tok of snapshot?.agent_tokens ?? []) {
      map.set(tok.id, formatTokenLabel(tok));
    }
    return map;
  }, [snapshot?.agent_tokens]);

  const canCreate = execAvailable && hasExecTokens && !tamperedAlert;

  const handleToggleStatus = async (rule: ScheduledGrantView, enabled: boolean) => {
    const res = await bridge.run<ScheduledGrantView>(
      enabled ? t("正在启用预约规则") : t("正在暂停预约规则"),
      "set_scheduled_grant_status",
      { ruleId: rule.id, enabled },
      undefined,
      false,
    );
    if (res.ok) {
      toast.success(enabled ? t("预约规则已启用") : t("预约规则已暂停"));
    } else {
      toast.error(describeScheduleError(res.error ?? "", t));
    }
  };

  const handleDelete = (rule: ScheduledGrantView) => {
    const tokenName = tokenLabels.get(rule.token_id) ?? rule.token_id;
    const displayTitle = rule.label || `${formatRuleTimeRange(rule, t)} (${tokenName})`;
    confirm({
      title: t("删除这条预约规则？"),
      description: t("将删除「{0}」的定时预约配置，如该规则当前处于放行窗口内也会一并收回。", displayTitle),
      action: t("删除规则"),
      variant: "danger",
      execute: async () =>
        (
          await bridge.run<boolean>(
            t("正在删除预约规则"),
            "delete_scheduled_grant",
            { ruleId: rule.id },
            t("预约规则已删除"),
          )
        ).ok,
    });
  };

  const handleResetTampered = () => {
    confirm({
      title: t("重置并重建预约计划表？"),
      description: t("现有预约计划表校验失败或已被改动。重置会清空异常文件并生成新的本地签名密钥，随后你可以重新创建预约规则。"),
      action: t("确认重置"),
      variant: "danger",
      execute: async () =>
        (
          await bridge.run(
            t("正在重置预约计划表"),
            "reset_tampered_scheduled_grants",
            undefined,
            t("预约计划表已重置"),
          )
        ).ok,
    });
  };

  return (
    <div id="scheduled-grants-section" tabIndex={-1} className="flex scroll-mt-4 flex-col gap-3 focus-visible:outline-none">
      <div className="flex items-start justify-between gap-3">
        <div className="flex min-w-0 flex-1 flex-col gap-1.5">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-sm font-medium text-foreground">{t("定时允许 Muse 自动执行命令")}</span>
            {rules.length > 0 ? (
              <Badge variant="outline" role="status" className="tabular-nums">
                {t("已创建 {0} 条", rules.length)}
              </Badge>
            ) : null}
          </div>
          <p className="text-caption text-muted-foreground">
            {t("按设定时间段自动为指定 Muse 开启免审批，到期自动收回；仅在软件运行时按时生效。")}
          </p>
        </div>
        <Button
          type="button"
          size="sm"
          variant="outline"
          disabled={busy || !canCreate}
          onClick={() => {
            setEditingRule(null);
            setDialogOpen(true);
          }}
        >
          <Plus className="mr-1 size-3.5" />
          {t("新建定时")}
        </Button>
      </div>

      {tamperedAlert ? (
        <Notice title={t("预约计划表校验异常，已停用全部规则")} tone="error">
          <p>{tamperedAlert}</p>
          <div className="pt-1">
            <Button type="button" size="sm" variant="danger" disabled={busy} onClick={handleResetTampered}>
              {t("重置计划表")}
            </Button>
          </div>
        </Notice>
      ) : null}

      {rules.length > 0 ? (
        <div className="flex flex-col gap-2">
          {rules.map((rule) => {
            const tokenName = tokenLabels.get(rule.token_id) ?? rule.token_id;
            const isEnabled = rule.status === "enabled";
            const timeRange = formatRuleTimeRange(rule, t);
            const cadence = formatRuleCadence(rule, t);
            const statusBadge =
              rule.status === "paused_user"
                ? { text: t("已暂停"), variant: "outline" as const }
                : rule.status === "paused_idle"
                  ? { text: t("闲置已暂停"), variant: "warning" as const }
                  : rule.status === "paused_grant_changed"
                    ? { text: t("权限变更已暂停"), variant: "warning" as const }
                    : rule.status === "completed_once"
                      ? { text: t("已完成"), variant: "outline" as const }
                      : null;

            return (
              <div
                key={rule.id}
                className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border px-3 py-2.5"
              >
                <div className="flex min-w-0 flex-1 flex-col gap-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span
                      className={
                        isEnabled
                          ? "text-[15px] font-semibold tabular-nums text-foreground"
                          : "text-[15px] font-semibold tabular-nums text-muted-foreground"
                      }
                    >
                      {timeRange}
                    </span>
                    {rule.label ? <Badge variant="secondary">{rule.label}</Badge> : null}
                    {statusBadge ? <Badge variant={statusBadge.variant}>{statusBadge.text}</Badge> : null}
                  </div>
                  <div className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-xs tabular-nums text-muted-foreground">
                    <span>{cadence}</span>
                    <span>·</span>
                    <span>{rule.tier === "full" ? t("完全放行") : t("沙箱内免审批")}</span>
                    <span>·</span>
                    <span className="truncate">{tokenName}</span>
                    {isEnabled && rule.skip_next_start_ms ? (
                      <>
                        <span>·</span>
                        <Tooltip>
                          <TooltipTrigger asChild>
                            <span className="cursor-help text-status-warning">
                              {t("已跳过 {0}", formatSkippedTimestamp(rule.skip_next_start_ms, t))}
                            </span>
                          </TooltipTrigger>
                          <TooltipContent className="max-w-64 leading-5">
                            {t("仅跳过这一次，后续仍按原计划生效；如需恢复，可暂停后重新启用或编辑时间。")}
                          </TooltipContent>
                        </Tooltip>
                      </>
                    ) : null}
                    {rule.mute_pre_alert ? (
                      <>
                        <span>·</span>
                        <span>{t("静默")}</span>
                      </>
                    ) : null}
                  </div>
                </div>

                <div className="flex shrink-0 items-center gap-0.5">
                  {rule.status !== "completed_once" ||
                  rule.pattern.kind === "recurring" ||
                  rule.pattern.start_at_ms > Date.now() ? (
                    <AppTooltip content={isEnabled ? t("暂停") : t("启用")}>
                      <Button
                        type="button"
                        size="icon-sm"
                        variant="ghost"
                        disabled={busy}
                        aria-label={isEnabled ? t("暂停") : t("启用")}
                        onClick={() => void handleToggleStatus(rule, !isEnabled)}
                      >
                        {isEnabled ? <Pause /> : <Play />}
                      </Button>
                    </AppTooltip>
                  ) : null}
                  <AppTooltip content={t("编辑")}>
                    <Button
                      type="button"
                      size="icon-sm"
                      variant="ghost"
                      disabled={busy}
                      aria-label={t("编辑")}
                      onClick={() => {
                        setEditingRule(rule);
                        setDialogOpen(true);
                      }}
                    >
                      <Settings />
                    </Button>
                  </AppTooltip>
                  <AppTooltip content={t("删除规则")}>
                    <Button
                      type="button"
                      size="icon-sm"
                      variant="ghost"
                      disabled={busy}
                      aria-label={t("删除规则")}
                      onClick={() => handleDelete(rule)}
                    >
                      <Trash2 />
                    </Button>
                  </AppTooltip>
                </div>
              </div>
            );
          })}
        </div>
      ) : null}

      <ScheduledGrantDialog
        open={dialogOpen}
        onOpenChange={(next) => {
          setDialogOpen(next);
          if (!next) setEditingRule(null);
        }}
        bridge={bridge}
        editingRule={editingRule}
      />
    </div>
  );
}
