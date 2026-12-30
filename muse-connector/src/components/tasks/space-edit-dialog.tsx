import { useEffect, useMemo, useRef, useState } from "react";
import { ChevronDown, ChevronRight, HelpCircle, RotateCcw } from "lucide-react";
import { isManagedCliTool, targetWorkerMeta } from "@/lib/cli-tools";
import { useLanguage, type Translate } from "@/lib/i18n";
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
import { Field, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectSeparator,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { AppTooltip } from "@/components/ui/tooltip";
import type {
  AcceptanceMode,
  AgentTaskInboxMode,
  CliRunnerSnapshot,
  SpaceGovernanceInput,
  SpacePolicy,
  TargetWorker,
  TaskSpaceSummary,
  WorkspaceMode,
} from "@/lib/use-bridge";
import { cn } from "@/lib/utils";

const MANAGED_CLI_WORKERS: TargetWorker[] = ["claude", "codex", "antigravity"];
const EXTERNAL_MCP_WORKERS: TargetWorker[] = [
  "cursor",
  "workbuddy",
  "codebuddy",
  "dsh",
  "omp",
  "opencode",
  "windsurf",
  "cline",
];

const HANDOFF_OPTIONS = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10] as const;
const REVISION_OPTIONS = [1, 2, 3, 4, 5] as const;
const TIMEOUT_PRESETS_SEC = [300, 600, 900, 1800, 2700, 3600, 5400, 7200] as const;

const INHERIT_VALUE = "__inherit__";
const CLAIM_ONLY_VALUE = "__claim_only__";
const DEFAULT_LIMIT_VALUE = "__default__";

type SpaceDialogTab = "basic" | "workflow" | "rules";

export interface SpaceEditSubmitPayload {
  mode: "create" | "edit";
  spaceId: string | null;
  isDefault: boolean;
  name: string;
  description: string;
  governance: SpaceGovernanceInput;
  policy: SpacePolicy | null;
  policyChanged: boolean;
}

export function normalizeSpacePolicy(policy: SpacePolicy | null | undefined): SpacePolicy | null {
  if (!policy) return null;
  const next: SpacePolicy = {};
  if (policy.inbox_mode) next.inbox_mode = policy.inbox_mode;
  if (policy.workspace_mode) next.workspace_mode = policy.workspace_mode;
  if (policy.disable_auto_cli === true) {
    next.disable_auto_cli = true;
  } else if (policy.default_worker) {
    next.default_worker = policy.default_worker;
  }
  if (policy.acceptance_mode) next.acceptance_mode = policy.acceptance_mode;
  if (policy.force_plan_review === true) next.force_plan_review = true;
  return Object.keys(next).length > 0 ? next : null;
}

export function spacePolicyKey(policy: SpacePolicy | null | undefined): string {
  const n = normalizeSpacePolicy(policy);
  return JSON.stringify([
    n?.inbox_mode ?? null,
    n?.workspace_mode ?? null,
    n?.default_worker ?? null,
    n?.acceptance_mode ?? null,
    n?.force_plan_review ?? null,
    n?.disable_auto_cli ?? null,
  ]);
}

function parseSpaceLines(raw: string): string[] {
  return raw
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
}

function formatTimeoutLabel(sec: number, t: Translate): string {
  const hrs = Math.floor(sec / 3600);
  const mins = Math.floor((sec % 3600) / 60);
  const remSec = sec % 60;
  if (hrs > 0 && mins === 0 && remSec === 0) return t("{0} 小时", hrs);
  if (hrs > 0 && remSec === 0) return t("{0} 小时 {1} 分钟", hrs, mins);
  if (hrs === 0 && mins > 0 && remSec === 0) return t("{0} 分钟", mins);
  if (hrs === 0 && mins > 0) return t("{0} 分 {1} 秒", mins, remSec);
  return t("{0} 秒", sec);
}

function countPolicyOverrides(policy: SpacePolicy): number {
  const n = normalizeSpacePolicy(policy);
  if (!n) return 0;
  let count = 0;
  if (n.inbox_mode) count += 1;
  if (n.disable_auto_cli || n.default_worker) count += 1;
  if (n.workspace_mode) count += 1;
  if (n.force_plan_review) count += 1;
  if (n.acceptance_mode) count += 1;
  return count;
}

function HelpTip({ label, content }: { label: string; content: string }) {
  return (
    <AppTooltip content={content}>
      <button
        type="button"
        aria-label={label}
        className="inline-flex cursor-help items-center text-muted-foreground transition-colors hover:text-foreground"
      >
        <HelpCircle className="size-3.5 translate-y-[0.5px]" />
      </button>
    </AppTooltip>
  );
}

export function SpaceEditDialog({
  open,
  mode,
  space,
  globalInboxMode,
  globalWorkspaceMode,
  cliRunner,
  busy,
  onOpenChange,
  onSubmit,
}: {
  open: boolean;
  mode: "create" | "edit";
  space: TaskSpaceSummary | null;
  globalInboxMode: AgentTaskInboxMode;
  globalWorkspaceMode: WorkspaceMode;
  cliRunner: CliRunnerSnapshot | null | undefined;
  busy: boolean;
  onOpenChange: (open: boolean) => void;
  onSubmit: (payload: SpaceEditSubmitPayload) => Promise<boolean>;
}) {
  const { t } = useLanguage();
  const isDefault = mode === "edit" && space?.space_id === "default";

  const [activeTab, setActiveTab] = useState<SpaceDialogTab>("basic");
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [guardrailsText, setGuardrailsText] = useState("");
  const [defaultOutOfScopeText, setDefaultOutOfScopeText] = useState("");
  const [defaultMaxHandoffs, setDefaultMaxHandoffs] = useState<number | null>(null);
  const [defaultMaxRevisions, setDefaultMaxRevisions] = useState<number | null>(null);
  const [defaultTimeoutSec, setDefaultTimeoutSec] = useState<number | null>(null);
  const [limitsOpen, setLimitsOpen] = useState(false);
  const [policy, setPolicy] = useState<SpacePolicy>({});
  const [initialPolicy, setInitialPolicy] = useState<SpacePolicy | null>(null);
  const [submitting, setSubmitting] = useState(false);

  const nameInputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (!open) return;
    setActiveTab("basic");
    setSubmitting(false);
    if (mode === "edit" && space) {
      const normalized = normalizeSpacePolicy(space.policy);
      const maxHandoffs = space.default_max_handoffs ?? null;
      const maxRevisions = space.default_max_revisions ?? null;
      const timeoutSec = space.default_timeout_sec ?? null;
      setName(space.space_id === "default" ? t("默认空间") : space.name);
      setDescription(space.description ?? "");
      setGuardrailsText((space.guardrails ?? []).join("\n"));
      setDefaultOutOfScopeText((space.default_out_of_scope ?? []).join("\n"));
      setDefaultMaxHandoffs(maxHandoffs);
      setDefaultMaxRevisions(maxRevisions);
      setDefaultTimeoutSec(timeoutSec);
      setLimitsOpen(maxHandoffs !== null || maxRevisions !== null || timeoutSec !== null);
      setPolicy(normalized ? { ...normalized } : {});
      setInitialPolicy(normalized);
    } else {
      setName("");
      setDescription("");
      setGuardrailsText("");
      setDefaultOutOfScopeText("");
      setDefaultMaxHandoffs(null);
      setDefaultMaxRevisions(null);
      setDefaultTimeoutSec(null);
      setLimitsOpen(false);
      setPolicy({});
      setInitialPolicy(null);
    }
    // Only reset draft when dialog opens or target space changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, mode, space?.space_id]);

  const timeoutOptions = useMemo(() => {
    const set = new Set<number>(TIMEOUT_PRESETS_SEC);
    if (defaultTimeoutSec !== null && defaultTimeoutSec >= 60 && defaultTimeoutSec <= 7200) {
      set.add(defaultTimeoutSec);
    }
    return [...set].sort((a, b) => a - b);
  }, [defaultTimeoutSec]);

  const validation = useMemo(() => {
    const guardrails = parseSpaceLines(guardrailsText);
    const outOfScope = parseSpaceLines(defaultOutOfScopeText);
    if (guardrails.length > 8) {
      return {
        valid: false,
        error: t("空间对齐条款最多填写 8 条。"),
        errorTab: "rules" as SpaceDialogTab,
        guardrails,
        outOfScope,
      };
    }
    if (guardrails.some((line) => line.length > 120)) {
      return {
        valid: false,
        error: t("单条空间对齐条款不能超过 120 字。"),
        errorTab: "rules" as SpaceDialogTab,
        guardrails,
        outOfScope,
      };
    }
    if (outOfScope.length > 8) {
      return {
        valid: false,
        error: t("禁止改动路径最多填写 8 条。"),
        errorTab: "rules" as SpaceDialogTab,
        guardrails,
        outOfScope,
      };
    }
    if (outOfScope.some((line) => line.length > 300)) {
      return {
        valid: false,
        error: t("单条禁止改动路径不能超过 300 字。"),
        errorTab: "rules" as SpaceDialogTab,
        guardrails,
        outOfScope,
      };
    }
    return {
      valid: true,
      error: null as string | null,
      errorTab: null as SpaceDialogTab | null,
      guardrails,
      outOfScope,
    };
  }, [guardrailsText, defaultOutOfScopeText, t]);

  const normalizedPolicy = useMemo(() => normalizeSpacePolicy(policy), [policy]);
  const policyOverrideCount = useMemo(() => countPolicyOverrides(policy), [policy]);
  const customLimitsCount = useMemo(() => {
    let count = 0;
    if (defaultMaxHandoffs !== null) count += 1;
    if (defaultMaxRevisions !== null) count += 1;
    if (defaultTimeoutSec !== null) count += 1;
    return count;
  }, [defaultMaxHandoffs, defaultMaxRevisions, defaultTimeoutSec]);
  const rulesCount = validation.guardrails.length + validation.outOfScope.length + customLimitsCount;

  const globalInboxLabel =
    globalInboxMode === "notify_direct" ? t("直接入队") : t("每条先确认");
  const globalWorkspaceLabel =
    globalWorkspaceMode === "inplace" ? t("原目录修改") : t("独立副本");
  const globalWorkerLabel = useMemo(() => {
    const autoTool = cliRunner?.auto_run_tool ?? null;
    if (
      cliRunner?.auto_run_enabled &&
      autoTool &&
      (cliRunner.allowed_auto_tools ?? []).includes(autoTool)
    ) {
      return targetWorkerMeta(autoTool).label;
    }
    return t("等待认领");
  }, [cliRunner, t]);

  const selectedWorker = policy.disable_auto_cli === true ? null : (policy.default_worker ?? null);
  const workerNotAutoAllowed = Boolean(
    selectedWorker &&
      (!isManagedCliTool(selectedWorker) ||
        !cliRunner?.auto_run_enabled ||
        !(cliRunner?.allowed_auto_tools ?? []).includes(selectedWorker)),
  );

  const headerSummary = useMemo(() => {
    const parts: string[] = [];
    if (policy.disable_auto_cli === true) {
      parts.push(t("仅外部认领"));
    } else if (policy.default_worker) {
      parts.push(targetWorkerMeta(policy.default_worker).label);
    }
    if (policy.inbox_mode === "notify_direct") {
      parts.push(t("直接入队"));
    } else if (policy.inbox_mode === "strict_approval") {
      parts.push(t("每条先确认"));
    }
    if (policy.workspace_mode === "managed_worktree") {
      parts.push(t("独立副本"));
    } else if (policy.workspace_mode === "inplace") {
      parts.push(t("原目录修改"));
    }
    if (policy.force_plan_review === true) {
      parts.push(t("先审方案"));
    }
    if (policy.acceptance_mode === "auto_when_clean") {
      parts.push(t("无异常自动验收"));
    } else if (policy.acceptance_mode === "user") {
      parts.push(t("仅人工验收"));
    }
    if (validation.guardrails.length > 0) {
      parts.push(t("{0} 条条款", validation.guardrails.length));
    }
    if (validation.outOfScope.length > 0) {
      parts.push(t("{0} 条禁止路径", validation.outOfScope.length));
    }
    if (parts.length === 0) {
      return mode === "edit"
        ? t("当前全部沿用全局默认设置，可按需在本空间单独调整。")
        : t("默认沿用全局设置，也可直接定制此空间的流转与限制。");
    }
    return parts.join(" · ");
  }, [policy, validation.guardrails.length, validation.outOfScope.length, mode, t]);

  const canSubmit =
    !busy && !submitting && validation.valid && (isDefault || name.trim().length > 0);

  const handleSave = async () => {
    if (!canSubmit) return;
    setSubmitting(true);
    try {
      const nextPolicy = normalizeSpacePolicy(policy);
      const policyChanged = spacePolicyKey(nextPolicy) !== spacePolicyKey(initialPolicy);
      const ok = await onSubmit({
        mode,
        spaceId: mode === "edit" ? (space?.space_id ?? null) : null,
        isDefault,
        name: name.trim(),
        description: description.trim(),
        governance: {
          default_out_of_scope: validation.outOfScope,
          default_max_handoffs: defaultMaxHandoffs,
          default_max_revisions: defaultMaxRevisions,
          default_timeout_sec: defaultTimeoutSec,
          guardrails: validation.guardrails,
        },
        policy: nextPolicy,
        policyChanged,
      });
      if (ok) {
        onOpenChange(false);
      }
    } finally {
      setSubmitting(false);
    }
  };

  const guardrailsOverLimit =
    validation.guardrails.length > 8 || validation.guardrails.some((line) => line.length > 120);
  const outOfScopeOverLimit =
    validation.outOfScope.length > 8 || validation.outOfScope.some((line) => line.length > 300);

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!submitting) onOpenChange(next);
      }}
    >
      <DialogContent
        className="flex max-h-[min(88dvh,720px)] flex-col gap-4 overflow-hidden rounded-2xl border-border bg-card p-6 sm:max-w-[640px]"
        onOpenAutoFocus={(e) => {
          if (mode === "edit") {
            e.preventDefault();
          } else if (nameInputRef.current) {
            e.preventDefault();
            nameInputRef.current.focus();
          }
        }}
      >
        {/* 固定顶栏：标题 + 当前配置一行摘要 */}
        <DialogHeader className="shrink-0 gap-1.5 pr-6">
          <div className="flex flex-wrap items-center gap-2">
            <DialogTitle className="text-[17px] leading-6 font-bold text-foreground">
              {mode === "edit" ? t("编辑空间") : t("新建任务空间")}
            </DialogTitle>
            {isDefault ? (
              <Badge variant="secondary" className="text-[11px] font-normal">
                {t("默认空间")}
              </Badge>
            ) : null}
          </div>
          <AppTooltip content={headerSummary}>
            <p className="truncate text-xs leading-5 text-muted-foreground">
              {headerSummary}
            </p>
          </AppTooltip>
          <DialogDescription className="sr-only">
            {mode === "edit"
              ? t("调整空间名称、背景说明、任务流转规则与约束条款。")
              : t("创建一个新的任务空间，整理同主题协作任务并配置流转规则。")}
          </DialogDescription>
        </DialogHeader>

        {/* 三段式分页导航：高频基本信息 / 协作流转 / 条款与限制 */}
        <div
          role="tablist"
          aria-label={t("空间设置分组")}
          className="grid shrink-0 grid-cols-3 gap-1 rounded-xl border border-border bg-segmented-bg p-1"
        >
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === "basic"}
            onClick={() => setActiveTab("basic")}
            className={cn(
              "inline-flex cursor-pointer items-center justify-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition-colors",
              activeTab === "basic"
                ? "border border-border bg-accent text-foreground"
                : "border border-transparent text-muted-foreground hover:text-foreground",
            )}
          >
            <span>{t("基本信息")}</span>
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={activeTab === "workflow"}
            onClick={() => setActiveTab("workflow")}
            className={cn(
              "inline-flex cursor-pointer items-center justify-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition-colors",
              activeTab === "workflow"
                ? "border border-border bg-accent text-foreground"
                : "border border-transparent text-muted-foreground hover:text-foreground",
            )}
          >
            <span>{t("协作流转")}</span>
            {policyOverrideCount > 0 ? (
              <span className="inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-muted px-1 text-[10px] font-medium text-foreground/85 tabular-nums">
                {policyOverrideCount}
              </span>
            ) : null}
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={activeTab === "rules"}
            onClick={() => setActiveTab("rules")}
            className={cn(
              "inline-flex cursor-pointer items-center justify-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition-colors",
              activeTab === "rules"
                ? "border border-border bg-accent text-foreground"
                : "border border-transparent text-muted-foreground hover:text-foreground",
            )}
          >
            <span>{t("条款与限制")}</span>
            {validation.errorTab === "rules" ? (
              <span className="size-1.5 rounded-full bg-status-error" aria-hidden="true" />
            ) : rulesCount > 0 ? (
              <span className="inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-muted px-1 text-[10px] font-medium text-foreground/85 tabular-nums">
                {rulesCount}
              </span>
            ) : null}
          </button>
        </div>

        {/* 中部内容区：舒展比例、边缘悬停滚动条 */}
        <div className="-mr-5 flex min-h-0 flex-1 flex-col overflow-y-auto pr-5 sm:min-h-[396px]">
          {activeTab === "basic" ? (
            <div role="tabpanel" className="flex flex-col gap-4">
              {!isDefault ? (
                <Field className="gap-1.5">
                  <FieldLabel htmlFor="space-dialog-name">{t("空间名称")}</FieldLabel>
                  <Input
                    ref={nameInputRef}
                    id="space-dialog-name"
                    value={name}
                    maxLength={64}
                    placeholder={t("例如：前端发布、后端接口重构")}
                    onChange={(e) => setName(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && canSubmit) {
                        e.preventDefault();
                        void handleSave();
                      }
                    }}
                  />
                </Field>
              ) : null}

              <Field className="gap-1.5">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-1.5">
                    <FieldLabel htmlFor="space-dialog-desc">{t("背景说明（选填）")}</FieldLabel>
                    <HelpTip
                      label={t("说明：背景说明")}
                      content={t(
                        "仅作项目背景参考，本机 Agent 接单时会自动带上，不做系统强制校验；留空完全不影响使用。需要系统自动检查的禁止路径，请填在「条款与限制」中。",
                      )}
                    />
                  </div>
                  {description.length > 0 ? (
                    <span className="text-[11px] text-muted-foreground tabular-nums">
                      {description.length}/2000
                    </span>
                  ) : null}
                </div>
                <textarea
                  id="space-dialog-desc"
                  rows={isDefault ? 10 : 7}
                  maxLength={2000}
                  value={description}
                  placeholder={t(
                    "例如：本项目使用 pnpm + Vite；主要源码位于 src/ 目录；修改界面后可运行 pnpm build 检查构建（留空则不附带）",
                  )}
                  onChange={(e) => setDescription(e.target.value)}
                  className="w-full resize-none rounded-md border border-input bg-transparent px-3 py-2.5 text-xs leading-relaxed text-foreground transition-[border-color] outline-none placeholder:text-muted-foreground hover:border-ring/70 focus:border-ring active:border-foreground"
                />
                <p className="text-[11px] leading-relaxed text-muted-foreground">
                  {t("给接单的本机 Agent 补充项目背景、目录结构或常用命令，平时不填也可以。")}
                </p>
              </Field>
            </div>
          ) : null}

          {activeTab === "workflow" ? (
            <div role="tabpanel" className="flex flex-col gap-3">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-1.5">
                  <span className="text-xs font-medium text-foreground">
                    {t("任务流转与执行规则")}
                  </span>
                  <HelpTip
                    label={t("说明：任务流转与执行规则")}
                    content={t(
                      "仅对本空间内的新任务生效，未改动的项自动沿用全局设置。空间规则适用于所有向此空间派单的 Muse，各 Muse 的文件授权与任务可见性仍保持彼此隔离。",
                    )}
                  />
                </div>
                {normalizedPolicy !== null ? (
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    className="h-6 gap-1 px-2 text-[11px] text-muted-foreground hover:text-foreground"
                    onClick={() => setPolicy({})}
                  >
                    <RotateCcw className="size-3" />
                    {t("恢复沿用全局")}
                  </Button>
                ) : null}
              </div>

              <div className="divide-y divide-border/70 rounded-xl border border-border bg-segmented-bg">
                {/* 1. 收单确认 */}
                <div className="flex flex-col gap-2 px-3.5 py-3 sm:flex-row sm:items-center sm:justify-between sm:gap-4">
                  <div className="min-w-0">
                    <label
                      htmlFor="space-policy-inbox"
                      className="block text-xs font-medium text-foreground"
                    >
                      {t("新任务入队")}
                    </label>
                    <p className="text-[11px] text-muted-foreground">
                      {t("收到 Muse 派单时是否先由你确认")}
                    </p>
                  </div>
                  <Select
                    value={policy.inbox_mode ?? INHERIT_VALUE}
                    onValueChange={(val) =>
                      setPolicy((prev) => ({
                        ...prev,
                        inbox_mode:
                          val === INHERIT_VALUE ? null : (val as AgentTaskInboxMode),
                      }))
                    }
                  >
                    <SelectTrigger
                      id="space-policy-inbox"
                      size="sm"
                      className="h-8 w-full shrink-0 bg-card/80 text-xs sm:w-[276px]"
                    >
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value={INHERIT_VALUE}>
                        {t("沿用全局（当前：{0}）", globalInboxLabel)}
                      </SelectItem>
                      <SelectItem value="strict_approval">{t("每条任务先人工确认")}</SelectItem>
                      <SelectItem value="notify_direct">{t("通知后直接入队")}</SelectItem>
                    </SelectContent>
                  </Select>
                </div>

                {/* 2. 执行方式 */}
                <div className="flex flex-col gap-2 px-3.5 py-3">
                  <div className="flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between sm:gap-4">
                    <div className="min-w-0">
                      <label
                        htmlFor="space-policy-worker"
                        className="block text-xs font-medium text-foreground"
                      >
                        {t("执行方式")}
                      </label>
                      <p className="text-[11px] text-muted-foreground">
                        {t("指定默认工具，或设为仅等外部工具认领")}
                      </p>
                    </div>
                    <Select
                      value={
                        policy.disable_auto_cli === true
                          ? CLAIM_ONLY_VALUE
                          : (policy.default_worker ?? INHERIT_VALUE)
                      }
                      onValueChange={(val) =>
                        setPolicy((prev) =>
                          val === CLAIM_ONLY_VALUE
                            ? { ...prev, disable_auto_cli: true, default_worker: null }
                            : {
                                ...prev,
                                disable_auto_cli: null,
                                default_worker:
                                  val === INHERIT_VALUE ? null : (val as TargetWorker),
                              },
                        )
                      }
                    >
                      <SelectTrigger
                        id="space-policy-worker"
                        size="sm"
                        className="h-8 w-full shrink-0 bg-card/80 text-xs sm:w-[276px]"
                      >
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectGroup>
                          <SelectItem value={INHERIT_VALUE}>
                            {t("沿用全局（当前：{0}）", globalWorkerLabel)}
                          </SelectItem>
                          <SelectItem value={CLAIM_ONLY_VALUE}>
                            {t("仅等待外部认领（不自动启动 CLI）")}
                          </SelectItem>
                        </SelectGroup>
                        <SelectSeparator />
                        <SelectGroup>
                          <SelectLabel>{t("本机托管 CLI")}</SelectLabel>
                          {MANAGED_CLI_WORKERS.map((worker) => (
                            <SelectItem key={worker} value={worker}>
                              {targetWorkerMeta(worker).label}
                            </SelectItem>
                          ))}
                        </SelectGroup>
                        <SelectSeparator />
                        <SelectGroup>
                          <SelectLabel>{t("外部 MCP 工具（定向待领）")}</SelectLabel>
                          {EXTERNAL_MCP_WORKERS.map((worker) => (
                            <SelectItem key={worker} value={worker}>
                              {targetWorkerMeta(worker).label}
                            </SelectItem>
                          ))}
                        </SelectGroup>
                      </SelectContent>
                    </Select>
                  </div>
                  {workerNotAutoAllowed ? (
                    <p className="text-[11px] leading-relaxed text-muted-foreground">
                      {t(
                        "该工具当前未开启自动启动（或为仅认领客户端），任务将定向待领，不会绕过全局开关自动拉起。",
                      )}
                    </p>
                  ) : null}
                </div>

                {/* 3. 代码工作区 */}
                <div className="flex flex-col gap-2 px-3.5 py-3 sm:flex-row sm:items-center sm:justify-between sm:gap-4">
                  <div className="min-w-0">
                    <label
                      htmlFor="space-policy-workspace"
                      className="block text-xs font-medium text-foreground"
                    >
                      {t("代码工作区")}
                    </label>
                    <p className="text-[11px] text-muted-foreground">
                      {t("执行 Agent 在哪里修改项目文件")}
                    </p>
                  </div>
                  <Select
                    value={policy.workspace_mode ?? INHERIT_VALUE}
                    onValueChange={(val) =>
                      setPolicy((prev) => ({
                        ...prev,
                        workspace_mode:
                          val === INHERIT_VALUE ? null : (val as WorkspaceMode),
                      }))
                    }
                  >
                    <SelectTrigger
                      id="space-policy-workspace"
                      size="sm"
                      className="h-8 w-full shrink-0 bg-card/80 text-xs sm:w-[276px]"
                    >
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value={INHERIT_VALUE}>
                        {t("沿用全局（当前：{0}）", globalWorkspaceLabel)}
                      </SelectItem>
                      <SelectItem value="managed_worktree">
                        {t("独立副本（Worktree）")}
                      </SelectItem>
                      <SelectItem value="inplace">{t("原目录修改")}</SelectItem>
                    </SelectContent>
                  </Select>
                </div>

                {/* 4. 先审方案再改代码 */}
                <div className="flex items-center justify-between gap-4 px-3.5 py-3">
                  <div className="min-w-0">
                    <div className="text-xs font-medium text-foreground">
                      {t("先审方案再改代码")}
                    </div>
                    <p className="text-[11px] text-muted-foreground">
                      {t("开启后，Agent 必须先提交方案获批才能动手改文件")}
                    </p>
                  </div>
                  <Switch
                    checked={policy.force_plan_review === true}
                    onCheckedChange={(checked) =>
                      setPolicy((prev) => ({
                        ...prev,
                        force_plan_review: checked ? true : null,
                      }))
                    }
                  />
                </div>

                {/* 5. 交付验收方式 */}
                <div className="flex flex-col gap-2 px-3.5 py-3">
                  <div className="flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between sm:gap-4">
                    <div className="min-w-0">
                      <div className="flex items-center gap-1.5">
                        <label
                          htmlFor="space-policy-acceptance"
                          className="text-xs font-medium text-foreground"
                        >
                          {t("交付验收方式")}
                        </label>
                        <HelpTip
                          label={t("说明：交付验收方式")}
                          content={t(
                            "仅在仓库基线干净、Git 证据完整、零漂移/敏感/越界路径、无未通过自检项、零待验证项且无不可逆副作用时自动验收；任一不满足将回退人工复核。自动验收或桌面验收完成后，会保留待 Muse 确认收到记录。",
                          )}
                        />
                      </div>
                      <p className="text-[11px] text-muted-foreground">
                        {t("Agent 提交结果后由谁拍板通过")}
                      </p>
                    </div>
                    <Select
                      value={policy.acceptance_mode ?? INHERIT_VALUE}
                      onValueChange={(val) =>
                        setPolicy((prev) => ({
                          ...prev,
                          acceptance_mode:
                            val === INHERIT_VALUE ? null : (val as AcceptanceMode),
                        }))
                      }
                    >
                      <SelectTrigger
                        id="space-policy-acceptance"
                        size="sm"
                        className="h-8 w-full shrink-0 bg-card/80 text-xs sm:w-[276px]"
                      >
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value={INHERIT_VALUE}>
                          {t("默认（Muse 或人工均可验收）")}
                        </SelectItem>
                        <SelectItem value="user">{t("仅桌面人工验收")}</SelectItem>
                        <SelectItem value="auto_when_clean">{t("干净时自动验收")}</SelectItem>
                      </SelectContent>
                    </Select>
                  </div>
                  {policy.acceptance_mode === "auto_when_clean" ? (
                    <p className="text-[11px] leading-relaxed text-status-warning">
                      {t("仅在改动干净且无异常时自动通过，检测到任何风险会自动转交你人工复核。")}
                    </p>
                  ) : null}
                </div>
              </div>
            </div>
          ) : null}

          {activeTab === "rules" ? (
            <div role="tabpanel" className="flex flex-col gap-4">
              {/* 1. 对齐条款（行为红线） */}
              <Field className="gap-1.5">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-1.5">
                    <FieldLabel htmlFor="space-dialog-guardrails">{t("对齐条款")}</FieldLabel>
                    <HelpTip
                      label={t("说明：对齐条款")}
                      content={t(
                        "每行一条，最多 8 条、每条 ≤ 120 字。会自动注入给执行 Agent 遵守，并同步给 Muse 助理在提出建议时对照核查。",
                      )}
                    />
                  </div>
                  {validation.guardrails.length > 0 ? (
                    <span
                      className={cn(
                        "text-[11px] tabular-nums",
                        guardrailsOverLimit ? "text-status-error" : "text-muted-foreground",
                      )}
                    >
                      {validation.guardrails.length}/8
                    </span>
                  ) : null}
                </div>
                <p className="text-[11px] text-muted-foreground">
                  {t("必须遵守的审查红线，给执行 Agent 遵守，也供 Muse 助理对照核查")}
                </p>
                <textarea
                  id="space-dialog-guardrails"
                  rows={4}
                  value={guardrailsText}
                  placeholder={t(
                    "每行一条，例如：\n不破坏既有对外接口\n新增核心逻辑须附单元测试",
                  )}
                  onChange={(e) => setGuardrailsText(e.target.value)}
                  className="w-full resize-none rounded-md border border-input bg-transparent px-3 py-2 text-xs leading-relaxed text-foreground transition-[border-color] outline-none placeholder:text-muted-foreground hover:border-ring/70 focus:border-ring active:border-foreground"
                />
              </Field>

              {/* 2. 禁止改动路径（机器前缀检查） */}
              <Field className="gap-1.5">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-1.5">
                    <FieldLabel htmlFor="space-dialog-out-of-scope">
                      {t("禁止改动路径")}
                    </FieldLabel>
                    <HelpTip
                      label={t("说明：禁止改动路径")}
                      content={t(
                        "每行填写一个相对目录或文件路径前缀（需含 / 且不含空格，不支持 * 通配符，最多 8 条）。系统会自动核对本机 Git 改动，命中时验收会标红提醒并拦截自动验收。",
                      )}
                    />
                  </div>
                  {validation.outOfScope.length > 0 ? (
                    <span
                      className={cn(
                        "text-[11px] tabular-nums",
                        outOfScopeOverLimit ? "text-status-error" : "text-muted-foreground",
                      )}
                    >
                      {validation.outOfScope.length}/8
                    </span>
                  ) : null}
                </div>
                <p className="text-[11px] text-muted-foreground">
                  {t("系统自动检查：填相对目录或文件路径前缀（不含通配符），命中将拦截自动验收")}
                </p>
                <textarea
                  id="space-dialog-out-of-scope"
                  rows={3}
                  value={defaultOutOfScopeText}
                  placeholder={t("每行一条，例如：\ndocs/\n.github/workflows/")}
                  onChange={(e) => setDefaultOutOfScopeText(e.target.value)}
                  className="w-full resize-none rounded-md border border-input bg-transparent px-3 py-2 font-mono text-xs leading-relaxed text-foreground transition-[border-color] outline-none placeholder:text-muted-foreground hover:border-ring/70 focus:border-ring active:border-foreground"
                />
              </Field>

              {/* 3. 高级：单任务默认上限（默认折叠，有自定义值时自动展开） */}
              <div className="rounded-xl border border-border bg-segmented-bg">
                <div className="flex items-center justify-between gap-2 px-3.5 py-2.5">
                  <button
                    type="button"
                    aria-expanded={limitsOpen}
                    onClick={() => setLimitsOpen((prev) => !prev)}
                    className="flex min-w-0 flex-1 cursor-pointer items-center gap-1.5 text-left text-xs font-medium text-foreground transition-colors hover:text-foreground/90"
                  >
                    {limitsOpen ? (
                      <ChevronDown className="size-3.5 shrink-0 text-muted-foreground" />
                    ) : (
                      <ChevronRight className="size-3.5 shrink-0 text-muted-foreground" />
                    )}
                    <span>{t("高级：单任务默认上限")}</span>
                  </button>
                  <div className="flex shrink-0 items-center gap-2">
                    <span className="text-[11px] text-muted-foreground tabular-nums">
                      {customLimitsCount > 0
                        ? t("已自定义 {0} 项", customLimitsCount)
                        : t("沿用系统默认")}
                    </span>
                    <HelpTip
                      label={t("说明：单任务默认上限")}
                      content={t(
                        "留空或选系统默认即可；仅当 Muse 派单未单独指定时生效。达到更换 Agent 或返工上限后任务会自动暂停，交由你决定是否继续。",
                      )}
                    />
                  </div>
                </div>

                {limitsOpen ? (
                  <div className="grid grid-cols-1 gap-3 border-t border-border/70 px-3.5 py-3 sm:grid-cols-3">
                    <Field className="gap-1.5">
                      <FieldLabel htmlFor="space-dialog-handoffs" className="text-[11px]">
                        {t("最多更换 Agent 次数")}
                      </FieldLabel>
                      <Select
                        value={
                          defaultMaxHandoffs !== null
                            ? String(defaultMaxHandoffs)
                            : DEFAULT_LIMIT_VALUE
                        }
                        onValueChange={(val) =>
                          setDefaultMaxHandoffs(
                            val === DEFAULT_LIMIT_VALUE ? null : Number.parseInt(val, 10),
                          )
                        }
                      >
                        <SelectTrigger
                          id="space-dialog-handoffs"
                          size="sm"
                          className="h-8 w-full bg-card/80 text-xs tabular-nums"
                        >
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value={DEFAULT_LIMIT_VALUE}>
                            {t("系统默认（4 次）")}
                          </SelectItem>
                          {HANDOFF_OPTIONS.map((count) => (
                            <SelectItem key={count} value={String(count)}>
                              {t("{0} 次", count)}
                            </SelectItem>
                          ))}
                        </SelectContent>
                      </Select>
                    </Field>

                    <Field className="gap-1.5">
                      <FieldLabel htmlFor="space-dialog-revisions" className="text-[11px]">
                        {t("最多返工次数")}
                      </FieldLabel>
                      <Select
                        value={
                          defaultMaxRevisions !== null
                            ? String(defaultMaxRevisions)
                            : DEFAULT_LIMIT_VALUE
                        }
                        onValueChange={(val) =>
                          setDefaultMaxRevisions(
                            val === DEFAULT_LIMIT_VALUE ? null : Number.parseInt(val, 10),
                          )
                        }
                      >
                        <SelectTrigger
                          id="space-dialog-revisions"
                          size="sm"
                          className="h-8 w-full bg-card/80 text-xs tabular-nums"
                        >
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value={DEFAULT_LIMIT_VALUE}>
                            {t("系统默认（3 次）")}
                          </SelectItem>
                          {REVISION_OPTIONS.map((count) => (
                            <SelectItem key={count} value={String(count)}>
                              {t("{0} 次", count)}
                            </SelectItem>
                          ))}
                        </SelectContent>
                      </Select>
                    </Field>

                    <Field className="gap-1.5">
                      <FieldLabel htmlFor="space-dialog-timeout" className="text-[11px]">
                        {t("单次任务超时")}
                      </FieldLabel>
                      <Select
                        value={
                          defaultTimeoutSec !== null
                            ? String(defaultTimeoutSec)
                            : DEFAULT_LIMIT_VALUE
                        }
                        onValueChange={(val) =>
                          setDefaultTimeoutSec(
                            val === DEFAULT_LIMIT_VALUE ? null : Number.parseInt(val, 10),
                          )
                        }
                      >
                        <SelectTrigger
                          id="space-dialog-timeout"
                          size="sm"
                          className="h-8 w-full bg-card/80 text-xs tabular-nums"
                        >
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value={DEFAULT_LIMIT_VALUE}>
                            {t("系统默认（30 分钟）")}
                          </SelectItem>
                          {timeoutOptions.map((sec) => (
                            <SelectItem key={sec} value={String(sec)}>
                              {formatTimeoutLabel(sec, t)}
                            </SelectItem>
                          ))}
                        </SelectContent>
                      </Select>
                    </Field>
                  </div>
                ) : null}
              </div>
            </div>
          ) : null}
        </div>

        {/* 固定底栏：左侧错误槽位 + 右侧操作按钮 */}
        <DialogFooter className="shrink-0 flex-col gap-2.5 border-t border-border/60 pt-3.5 sm:flex-row sm:items-center sm:justify-between">
          <div className="min-h-5 flex-1 text-left">
            {validation.error ? (
              <button
                type="button"
                role="alert"
                onClick={() => {
                  if (validation.errorTab && validation.errorTab !== activeTab) {
                    setActiveTab(validation.errorTab);
                  }
                }}
                className={cn(
                  "text-left text-xs leading-snug text-status-error",
                  validation.errorTab &&
                    validation.errorTab !== activeTab &&
                    "cursor-pointer underline underline-offset-2",
                )}
              >
                {validation.error}
              </button>
            ) : null}
          </div>
          <div className="flex shrink-0 items-center justify-end gap-2">
            <Button
              type="button"
              variant="outline"
              disabled={submitting}
              onClick={() => onOpenChange(false)}
            >
              {t("取消")}
            </Button>
            <Button type="button" disabled={!canSubmit} onClick={() => void handleSave()}>
              {submitting
                ? t("保存中…")
                : mode === "edit"
                  ? t("保存设置")
                  : t("创建空间")}
            </Button>
          </div>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
