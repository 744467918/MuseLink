import { useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import {
  ChevronDown,
  ChevronRight,
  FolderOpen,
  Pencil,
  Play,
  Plus,
  Trash2,
} from "lucide-react";
import { toast } from "sonner";
import { useLanguage } from "@/lib/i18n";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardAction,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Field, FieldDescription, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import {
  formatTime,
  type BridgeModel,
  type EnqueueHookAction,
  type EnqueueHookRule,
  type EnqueueHookRunView,
  type EnqueueHooksConfig,
  type EnqueueHooksSnapshot,
} from "@/lib/use-bridge";

const MAX_RULES = 16;

type RuleDraft = {
  id: string;
  label: string;
  enabled: boolean;
  kind: EnqueueHookAction["kind"];
  url: string;
  program: string;
  argsText: string;
  spaceIdsText: string;
  targetWorkersText: string;
  cooldownSec: string;
};

function makeEmptyDraft(): RuleDraft {
  return {
    id: "",
    label: "",
    enabled: true,
    kind: "loopback_webhook",
    url: "",
    program: "",
    argsText: "",
    spaceIdsText: "",
    targetWorkersText: "",
    cooldownSec: "30",
  };
}

function draftFromRule(rule: EnqueueHookRule): RuleDraft {
  return {
    id: rule.id,
    label: rule.label,
    enabled: rule.enabled,
    kind: rule.action.kind,
    url: rule.action.kind === "loopback_webhook" ? rule.action.url : "",
    program: rule.action.kind === "local_command" ? rule.action.program : "",
    argsText: rule.action.kind === "local_command" ? rule.action.args.join("\n") : "",
    spaceIdsText: rule.space_ids.join(", "),
    targetWorkersText: rule.target_workers.join(", "),
    cooldownSec: String(rule.cooldown_sec),
  };
}

function splitList(raw: string): string[] {
  return raw
    .split(/[,，]/)
    .map((item) => item.trim())
    .filter(Boolean);
}

function targetSummary(action: EnqueueHookAction): string {
  if (action.kind === "loopback_webhook") return action.url;
  const parts = action.program.split(/[/\\]/);
  return parts[parts.length - 1] || action.program;
}

function statusBadgeVariant(status: string): "secondary" | "warning" | "outline" {
  if (status === "ok") return "secondary";
  if (status === "timed_out" || status === "failed" || status === "skipped_busy") return "warning";
  return "outline";
}

export default function EnqueueHooksSection({
  bridge,
  snapshot,
}: {
  bridge: BridgeModel;
  snapshot: EnqueueHooksSnapshot | undefined;
}) {
  const { t, language, diagnostic } = useLanguage();
  const config: EnqueueHooksConfig = snapshot?.config ?? { enabled: false, rules: [] };
  const recentRuns = snapshot?.recent_runs ?? [];
  const busy = Boolean(bridge.busy);

  const [dialogOpen, setDialogOpen] = useState(false);
  const [editingIndex, setEditingIndex] = useState<number | null>(null);
  const [draft, setDraft] = useState<RuleDraft>(makeEmptyDraft);
  const [formError, setFormError] = useState<string | null>(null);
  const [savingRule, setSavingRule] = useState(false);
  const [testingRuleId, setTestingRuleId] = useState<string | null>(null);
  const [runsOpen, setRunsOpen] = useState(false);

  const saveConfig = async (nextConfig: EnqueueHooksConfig, success?: string, reportError = true) => {
    return bridge.run<EnqueueHooksSnapshot>(
      t("正在保存入队通知设置"),
      "save_enqueue_hooks_config",
      { config: nextConfig },
      success,
      reportError,
    );
  };

  const toggleGlobal = (enabled: boolean) => {
    void saveConfig(
      { ...config, enabled },
      enabled ? t("已开启入队通知") : t("已关闭入队通知"),
    );
  };

  const toggleRule = (index: number, enabled: boolean) => {
    const rules = config.rules.map((rule, idx) => (idx === index ? { ...rule, enabled } : rule));
    void saveConfig({ ...config, rules });
  };

  const removeRule = (index: number) => {
    const rules = config.rules.filter((_, idx) => idx !== index);
    void saveConfig({ ...config, rules }, t("已删除入队通知规则"));
  };

  const openCreate = () => {
    setEditingIndex(null);
    setDraft(makeEmptyDraft());
    setFormError(null);
    setDialogOpen(true);
  };

  const openEdit = (index: number, rule: EnqueueHookRule) => {
    setEditingIndex(index);
    setDraft(draftFromRule(rule));
    setFormError(null);
    setDialogOpen(true);
  };

  const pickProgram = async () => {
    if (!isTauri() || savingRule) return;
    try {
      const picked = await invoke<string | null>("pick_executable", { kind: "enqueue_hook" });
      if (picked) {
        setDraft((prev) => ({ ...prev, program: picked }));
        setFormError(null);
      }
    } catch (err) {
      setFormError(diagnostic(err instanceof Error ? err.message : String(err)));
    }
  };

  const submitRule = async () => {
    const label = draft.label.trim();
    if (!label) {
      setFormError(t("请填写规则名称。"));
      return;
    }
    const cooldown = Number(draft.cooldownSec.trim());
    if (!Number.isInteger(cooldown) || cooldown < 10 || cooldown > 3600) {
      setFormError(t("冷却时间须为 10–3600 之间的整数秒。"));
      return;
    }
    let action: EnqueueHookAction;
    if (draft.kind === "loopback_webhook") {
      const url = draft.url.trim();
      if (!url) {
        setFormError(t("请填写带端口的 HTTP 回环地址。"));
        return;
      }
      action = { kind: "loopback_webhook", url };
    } else {
      const program = draft.program.trim();
      if (!program) {
        setFormError(t("请填写或选择本机程序路径。"));
        return;
      }
      const args = draft.argsText
        .split(/\r?\n/)
        .filter((line) => line.length > 0);
      action = { kind: "local_command", program, args };
    }

    const spaceIds = splitList(draft.spaceIdsText);
    if (draft.spaceIdsText.trim().length > 0 && spaceIds.length === 0) {
      setFormError(t("限定空间 ID 包含无效分隔符；若需匹配全部空间请留空。"));
      return;
    }
    const targetWorkers = splitList(draft.targetWorkersText);
    if (draft.targetWorkersText.trim().length > 0 && targetWorkers.length === 0) {
      setFormError(t("限定目标工具包含无效分隔符；若需匹配全部工具请留空。"));
      return;
    }

    const nextRule: EnqueueHookRule = {
      id: draft.id,
      label,
      enabled: draft.enabled,
      space_ids: spaceIds,
      target_workers: targetWorkers,
      cooldown_sec: cooldown,
      action,
    };
    const rules = editingIndex === null
      ? [...config.rules, nextRule]
      : config.rules.map((item, idx) => (idx === editingIndex ? nextRule : item));

    setSavingRule(true);
    setFormError(null);
    try {
      const res = await saveConfig(
        { ...config, rules },
        t("入队通知设置已保存"),
        false,
      );
      if (res.ok) {
        setDialogOpen(false);
      } else {
        setFormError(diagnostic(res.error));
      }
    } finally {
      setSavingRule(false);
    }
  };

  const statusText = (status: string) => {
    switch (status) {
      case "ok":
        return t("成功");
      case "skipped_busy":
        return t("跳过（繁忙）");
      case "timed_out":
        return t("超时");
      case "cancelled":
        return t("已取消");
      default:
        return t("失败");
    }
  };

  const testRule = async (rule: EnqueueHookRule) => {
    if (!config.enabled || !rule.enabled || testingRuleId) return;
    setTestingRuleId(rule.id);
    try {
      const res = await bridge.run<EnqueueHookRunView>(
        t("正在测试入队通知"),
        "test_enqueue_hook",
        { ruleId: rule.id },
        undefined,
        false,
      );
      if (res.ok) {
        const resultLabel = statusText(res.data.status);
        if (res.data.status === "ok") {
          toast.success(t("测试通知已发送（{0} · {1}ms）", resultLabel, res.data.duration_ms));
        } else {
          toast.warning(t("测试通知结果：{0}", resultLabel));
        }
      } else {
        toast.error(diagnostic(res.error));
      }
    } finally {
      setTestingRuleId(null);
    }
  };

  const showBody = config.enabled || config.rules.length > 0;

  return (
    <Card data-slot="enqueue-hooks-card">
      <CardHeader>
        <div className="flex flex-wrap items-center gap-2">
          <CardTitle>{t("入队通知（Hook）")}</CardTitle>
          <Badge variant={config.enabled ? "secondary" : "outline"}>
            {config.enabled
              ? t("已开启 · {0} 条规则", config.rules.length)
              : t("已关闭")}
          </Badge>
        </div>
        <CardDescription>
          {t("新任务进入待认领队列时通知本机工具或脚本前来认领（默认关闭，仅传脱敏元数据）。")}
        </CardDescription>
        <CardAction>
          <Switch
            aria-label={t("开启或关闭入队通知")}
            checked={config.enabled}
            disabled={busy}
            onCheckedChange={toggleGlobal}
          />
        </CardAction>
      </CardHeader>

      <CardContent className="flex flex-col gap-3">
        {showBody ? (
          <>
            {config.rules.length > 0 ? (
              <div className="flex flex-col divide-y divide-border/70 rounded-lg border border-border/80 bg-muted/15">
                {config.rules.map((rule, index) => (
                  <div
                    key={rule.id || `rule-${index}`}
                    className="flex flex-col gap-2 px-3 py-2.5 sm:flex-row sm:items-center sm:justify-between"
                  >
                    <div className="flex min-w-0 flex-1 flex-col gap-1">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="truncate text-xs font-medium text-foreground">
                          {rule.label}
                        </span>
                        <Badge variant="outline" className="h-[18px] px-1.5 py-0 text-[10px]">
                          {rule.action.kind === "loopback_webhook"
                            ? t("回环 Webhook")
                            : t("本机程序")}
                        </Badge>
                        <span className="text-[11px] text-muted-foreground tabular-nums">
                          {t("冷却 {0} 秒", rule.cooldown_sec)}
                        </span>
                      </div>
                      <p className="truncate font-mono text-[11px] text-muted-foreground">
                        {targetSummary(rule.action)}
                      </p>
                      {(rule.space_ids.length > 0 || rule.target_workers.length > 0) ? (
                        <p className="truncate text-[11px] text-muted-foreground">
                          {[
                            rule.space_ids.length > 0
                              ? t("空间：{0}", rule.space_ids.join(", "))
                              : null,
                            rule.target_workers.length > 0
                              ? t("目标：{0}", rule.target_workers.join(", "))
                              : null,
                          ]
                            .filter(Boolean)
                            .join(" · ")}
                        </p>
                      ) : null}
                    </div>

                    <div className="flex shrink-0 items-center gap-1.5">
                      <Switch
                        aria-label={t("启用规则 {0}", rule.label)}
                        checked={rule.enabled}
                        disabled={busy}
                        onCheckedChange={(next) => toggleRule(index, next)}
                      />
                      <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        className="h-7 px-2 text-xs"
                        disabled={busy || !config.enabled || !rule.enabled || testingRuleId !== null}
                        onClick={() => void testRule(rule)}
                      >
                        <Play data-icon="inline-start" className="size-3" />
                        {testingRuleId === rule.id ? t("测试中…") : t("测试")}
                      </Button>
                      <Button
                        type="button"
                        size="sm"
                        variant="ghost"
                        aria-label={t("编辑规则 {0}", rule.label)}
                        className="size-7 p-0 text-muted-foreground hover:text-foreground"
                        disabled={busy}
                        onClick={() => openEdit(index, rule)}
                      >
                        <Pencil className="size-3.5" />
                      </Button>
                      <Button
                        type="button"
                        size="sm"
                        variant="ghost"
                        aria-label={t("删除规则 {0}", rule.label)}
                        className="size-7 p-0 text-muted-foreground hover:text-foreground"
                        disabled={busy}
                        onClick={() => removeRule(index)}
                      >
                        <Trash2 className="size-3.5" />
                      </Button>
                    </div>
                  </div>
                ))}
              </div>
            ) : (
              <p className="text-caption text-muted-foreground">
                {t("尚未添加入队通知规则。")}
              </p>
            )}

            <div className="flex flex-wrap items-center justify-between gap-2">
              <Button
                type="button"
                size="sm"
                variant="outline"
                disabled={busy || config.rules.length >= MAX_RULES}
                onClick={openCreate}
              >
                <Plus data-icon="inline-start" className="size-3.5" />
                {t("添加规则")}
              </Button>

              {recentRuns.length > 0 ? (
                <button
                  type="button"
                  aria-expanded={runsOpen}
                  onClick={() => setRunsOpen((open) => !open)}
                  className="inline-flex cursor-pointer items-center gap-1 text-xs text-muted-foreground transition-colors hover:text-foreground"
                >
                  {runsOpen ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
                  <span>{t("最近触发记录（{0}）", recentRuns.length)}</span>
                </button>
              ) : null}
            </div>

            {runsOpen && recentRuns.length > 0 ? (
              <div className="flex max-h-48 flex-col divide-y divide-border/60 overflow-y-auto rounded-lg border border-border/70 bg-muted/15">
                {recentRuns.map((run, idx) => (
                  <div
                    key={`${run.rule_id}-${run.task_id}-${run.triggered_at}-${idx}`}
                    className="flex flex-wrap items-center justify-between gap-2 px-3 py-1.5 text-[11px]"
                  >
                    <div className="flex min-w-0 items-center gap-2">
                      <Badge variant={statusBadgeVariant(run.status)} className="h-[18px] px-1.5 py-0 text-[10px]">
                        {statusText(run.status)}
                      </Badge>
                      <span className="truncate font-medium text-foreground">{run.rule_label}</span>
                      <span className="truncate font-mono text-muted-foreground">{run.task_id}</span>
                    </div>
                    <span className="shrink-0 text-muted-foreground tabular-nums">
                      {run.duration_ms}ms · {formatTime(run.triggered_at, language)}
                    </span>
                  </div>
                ))}
              </div>
            ) : null}
          </>
        ) : (
          <div className="flex flex-wrap items-center gap-2">
            <Button
              type="button"
              size="sm"
              variant="outline"
              disabled={busy}
              onClick={openCreate}
            >
              <Plus data-icon="inline-start" className="size-3.5" />
              {t("添加规则")}
            </Button>
          </div>
        )}
      </CardContent>

      <Dialog open={dialogOpen} onOpenChange={setDialogOpen}>
        <DialogContent className="sm:max-w-lg">
          <DialogHeader>
            <DialogTitle>
              {editingIndex === null ? t("添加入队通知规则") : t("编辑入队通知规则")}
            </DialogTitle>
            <DialogDescription>
              {t("仅在任务已批准进入待认领队列时触发；高风险审批节点不会自动触发。")}
            </DialogDescription>
          </DialogHeader>

          <div className="flex flex-col gap-3.5">
            <Field>
              <FieldLabel htmlFor="enqueue-hook-label">{t("规则名称")}</FieldLabel>
              <Input
                id="enqueue-hook-label"
                value={draft.label}
                maxLength={48}
                placeholder={t("例如 唤醒本地脚本")}
                onChange={(e) => setDraft((prev) => ({ ...prev, label: e.target.value }))}
              />
            </Field>

            <Field>
              <FieldLabel htmlFor="enqueue-hook-kind">{t("通知方式")}</FieldLabel>
              <Select
                value={draft.kind}
                onValueChange={(value) => {
                  setDraft((prev) => ({ ...prev, kind: value as EnqueueHookAction["kind"] }));
                  setFormError(null);
                }}
              >
                <SelectTrigger id="enqueue-hook-kind" className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectGroup>
                    <SelectItem value="loopback_webhook">{t("回环 Webhook（HTTP）")}</SelectItem>
                    <SelectItem value="local_command">{t("本机程序（固定参数 + JSON stdin）")}</SelectItem>
                  </SelectGroup>
                </SelectContent>
              </Select>
            </Field>

            {draft.kind === "loopback_webhook" ? (
              <Field>
                <FieldLabel htmlFor="enqueue-hook-url">{t("回环地址")}</FieldLabel>
                <Input
                  id="enqueue-hook-url"
                  autoComplete="off"
                  spellCheck={false}
                  value={draft.url}
                  placeholder="http://127.0.0.1:8787/hook"
                  className="font-mono text-xs"
                  onChange={(e) => setDraft((prev) => ({ ...prev, url: e.target.value }))}
                />
                <FieldDescription>
                  {t("仅允许带端口的 http://127.0.0.1 或 http://[::1] 地址，不跟随重定向。")}
                </FieldDescription>
              </Field>
            ) : (
              <>
                <Field>
                  <FieldLabel htmlFor="enqueue-hook-program">{t("程序路径")}</FieldLabel>
                  <div className="flex items-center gap-2">
                    <Input
                      id="enqueue-hook-program"
                      autoComplete="off"
                      spellCheck={false}
                      value={draft.program}
                      className="min-w-0 flex-1 font-mono text-xs"
                      onChange={(e) => setDraft((prev) => ({ ...prev, program: e.target.value }))}
                    />
                    <Button
                      type="button"
                      size="sm"
                      variant="outline"
                      disabled={savingRule}
                      onClick={() => void pickProgram()}
                    >
                      <FolderOpen data-icon="inline-start" className="size-3.5" />
                      {t("选择程序")}
                    </Button>
                  </div>
                </Field>

                <Field>
                  <FieldLabel htmlFor="enqueue-hook-args">{t("固定参数（可选）")}</FieldLabel>
                  <textarea
                    id="enqueue-hook-args"
                    rows={3}
                    value={draft.argsText}
                    onChange={(e) => setDraft((prev) => ({ ...prev, argsText: e.target.value }))}
                    className="w-full rounded-md border border-input bg-transparent px-3 py-2 font-mono text-xs text-foreground placeholder:text-muted-foreground focus-visible:outline focus-visible:outline-ring"
                  />
                  <FieldDescription>
                    {t("每行一个固定参数；任务元数据通过标准输入 JSON 传入，不经过 Shell。")}
                  </FieldDescription>
                </Field>
              </>
            )}

            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <Field>
                <FieldLabel htmlFor="enqueue-hook-spaces">{t("空间筛选（可选）")}</FieldLabel>
                <Input
                  id="enqueue-hook-spaces"
                  value={draft.spaceIdsText}
                  placeholder={t("留空匹配全部")}
                  onChange={(e) => setDraft((prev) => ({ ...prev, spaceIdsText: e.target.value }))}
                />
              </Field>
              <Field>
                <FieldLabel htmlFor="enqueue-hook-workers">{t("目标工具筛选（可选）")}</FieldLabel>
                <Input
                  id="enqueue-hook-workers"
                  value={draft.targetWorkersText}
                  placeholder={t("留空匹配全部")}
                  onChange={(e) => setDraft((prev) => ({ ...prev, targetWorkersText: e.target.value }))}
                />
              </Field>
            </div>

            <Field>
              <FieldLabel htmlFor="enqueue-hook-cooldown">{t("冷却秒数")}</FieldLabel>
              <Input
                id="enqueue-hook-cooldown"
                inputMode="numeric"
                value={draft.cooldownSec}
                className="w-32 tabular-nums"
                onChange={(e) => setDraft((prev) => ({ ...prev, cooldownSec: e.target.value }))}
              />
              <FieldDescription>{t("同一任务在冷却期内不重复触发（10–3600 秒）。")}</FieldDescription>
            </Field>

            {formError ? (
              <p role="alert" className="text-xs text-status-warning">
                {formError}
              </p>
            ) : null}
          </div>

          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => setDialogOpen(false)}>
              {t("取消")}
            </Button>
            <Button type="button" disabled={savingRule} onClick={() => void submitRule()}>
              {savingRule ? t("保存中…") : t("保存规则")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </Card>
  );
}
