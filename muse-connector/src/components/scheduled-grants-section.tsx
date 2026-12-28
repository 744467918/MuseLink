import { useMemo, useState } from "react";
import { CalendarClock, Pause, Play, Plus, SkipForward, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { useLanguage } from "@/lib/i18n";
import { formatTokenLabel } from "@/lib/agent-setup";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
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

function formatDurationCompact(sec: number, t: ReturnType<typeof useLanguage>["t"]): string {
  if (sec % 3600 === 0) return t("{0} 小时", sec / 3600);
  if (sec >= 3600) {
    const h = Math.floor(sec / 3600);
    const m = Math.round((sec % 3600) / 60);
    return `${t("{0} 小时", h)} ${t("{0} 分钟", m)}`;
  }
  return t("{0} 分钟", Math.max(1, Math.round(sec / 60)));
}

function formatPatternSummary(rule: ScheduledGrantView, t: ReturnType<typeof useLanguage>["t"]): string {
  const dur = formatDurationCompact(rule.pattern.duration_sec, t);
  if (rule.pattern.kind === "once") {
    const d = new Date(rule.pattern.start_at_ms);
    const stamp = `${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
    return `${t("单次")} · ${stamp} · ${dur}`;
  }
  const days = rule.pattern.weekdays;
  const h = Math.floor(rule.pattern.start_minute_of_day / 60);
  const m = rule.pattern.start_minute_of_day % 60;
  const time = `${pad2(h)}:${pad2(m)}`;
  let dayText: string;
  if (days.length === 7) {
    dayText = t("每天");
  } else if (days.length === 5 && days.every((d, i) => d === i + 1)) {
    dayText = t("工作日");
  } else if (days.length === 2 && days[0] === 6 && days[1] === 7) {
    dayText = t("周末");
  } else {
    dayText = days
      .map((d) => {
        const key = WEEKDAY_SHORT[d as keyof typeof WEEKDAY_SHORT];
        return key ? t(key) : String(d);
      })
      .join(" / ");
  }
  return `${dayText} ${time} · ${dur}`;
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

  const handleSkipNext = async (rule: ScheduledGrantView) => {
    const res = await bridge.run<ScheduledGrantView>(
      t("正在跳过下一次预约"),
      "skip_next_scheduled_grant",
      { ruleId: rule.id },
      undefined,
      false,
    );
    if (res.ok) {
      toast.success(t("已跳过下一次预约窗口"));
    } else {
      toast.error(describeScheduleError(res.error ?? "", t));
    }
  };

  const handleDelete = (rule: ScheduledGrantView) => {
    const tokenName = tokenLabels.get(rule.token_id) ?? rule.token_id;
    confirm({
      title: t("删除这条预约规则？"),
      description: t("将删除「{0}」的定时预约配置，如该规则当前处于放行窗口内也会一并收回。", rule.label || tokenName),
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
        <div className="flex min-w-0 flex-1 flex-col gap-1">
          <div className="flex flex-wrap items-center gap-2">
            <CalendarClock className="size-4 text-muted-foreground" />
            <span className="text-sm font-medium text-foreground">{t("定时预约放行")}</span>
            {rules.length > 0 ? (
              <Badge variant="outline" className="tabular-nums">
                {rules.length}
              </Badge>
            ) : null}
          </div>
          <p className="text-caption text-muted-foreground">
            {t("按闹钟规则定时开启放行窗口，重启后自动接续未来窗口（错窗不补放），手机端可只读查看并随时跳过或急停。")}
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
          {t("新建预约")}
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
                className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border px-3 py-2"
              >
                <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="truncate text-caption font-medium text-foreground">
                      {rule.label || tokenName}
                    </span>
                    {rule.label ? (
                      <span className="truncate text-xs text-muted-foreground">· {tokenName}</span>
                    ) : null}
                    <Badge variant={rule.tier === "full" ? "danger" : "warning"}>
                      {rule.tier === "full" ? t("完全放行") : t("沙箱内免审批")}
                    </Badge>
                    {statusBadge ? <Badge variant={statusBadge.variant}>{statusBadge.text}</Badge> : null}
                    {isEnabled && rule.skip_next_start_ms ? (
                      <Badge variant="outline">{t("已跳过下次")}</Badge>
                    ) : null}
                  </div>
                  <div className="flex flex-wrap items-center gap-2 font-mono text-xs text-muted-foreground">
                    <span>{formatPatternSummary(rule, t)}</span>
                    {rule.mute_pre_alert ? <span>· {t("静默")}</span> : null}
                  </div>
                </div>

                <div className="flex shrink-0 items-center gap-1">
                  {isEnabled && !rule.skip_next_start_ms ? (
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      disabled={busy}
                      onClick={() => void handleSkipNext(rule)}
                    >
                      <SkipForward className="mr-1 size-3.5" />
                      {t("跳过下次")}
                    </Button>
                  ) : null}
                  {rule.status !== "completed_once" ||
                  rule.pattern.kind === "recurring" ||
                  rule.pattern.start_at_ms > Date.now() ? (
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      disabled={busy}
                      onClick={() => void handleToggleStatus(rule, !isEnabled)}
                    >
                      {isEnabled ? (
                        <>
                          <Pause className="mr-1 size-3.5" />
                          {t("暂停")}
                        </>
                      ) : (
                        <>
                          <Play className="mr-1 size-3.5" />
                          {t("启用")}
                        </>
                      )}
                    </Button>
                  ) : null}
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    disabled={busy}
                    onClick={() => {
                      setEditingRule(rule);
                      setDialogOpen(true);
                    }}
                  >
                    {t("编辑")}
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    className="text-status-error hover:text-status-error"
                    disabled={busy}
                    aria-label={t("删除规则")}
                    onClick={() => handleDelete(rule)}
                  >
                    <Trash2 className="size-3.5" />
                  </Button>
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
