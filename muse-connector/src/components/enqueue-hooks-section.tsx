import { useMemo, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import {
  Check,
  ChevronDown,
  ChevronRight,
  Copy,
  FolderOpen,
  HelpCircle,
  Loader2,
  Plus,
  Send,
  Settings,
  Trash2,
} from "lucide-react";
import { toast } from "sonner";
import { useLanguage, type Language, type Translate } from "@/lib/i18n";
import { targetWorkerMeta } from "@/lib/cli-tools";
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
import { Field, FieldLabel } from "@/components/ui/field";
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
import { AppTooltip } from "@/components/ui/tooltip";
import {
  formatTime,
  type BridgeModel,
  type EnqueueHookAction,
  type EnqueueHookRule,
  type EnqueueHookRunView,
  type EnqueueHooksConfig,
  type EnqueueHooksSnapshot,
  type LocalCliTool,
  type TargetWorker,
  type TaskSpaceSummary,
} from "@/lib/use-bridge";
import { cn } from "@/lib/utils";

const MAX_RULES = 16;
const MAX_VISIBLE_RUNS = 10;
const COOLDOWN_PRESETS = [10, 30, 60, 300, 900, 1800, 3600] as const;

function formatCooldown(sec: number, t: Translate): string {
  if (sec === 3600) return t("1 小时");
  if (sec >= 60 && sec % 60 === 0) return t("{0} 分钟", sec / 60);
  return t("{0} 秒", sec);
}

function formatDurationMs(ms: number): string {
  if (ms < 1000) return `${ms}ms`;
  if (ms < 60_000) {
    const seconds = (ms / 1000).toFixed(1).replace(/\.0$/, "");
    return `${seconds}s`;
  }
  const minutes = Math.floor(ms / 60_000);
  const seconds = Math.floor((ms % 60_000) / 1000);
  return seconds > 0 ? `${minutes}m ${seconds}s` : `${minutes}m`;
}

const WORKER_CHOICES: TargetWorker[] = [
  "dsh",
  "workbuddy",
  "codebuddy",
  "cursor",
  "opencode",
  "omp",
  "windsurf",
  "cline",
  "claude",
  "codex",
  "antigravity",
];

type RuleDraft = {
  id: string;
  label: string;
  enabled: boolean;
  kind: EnqueueHookAction["kind"];
  url: string;
  program: string;
  argsText: string;
  spaceIds: string[];
  targetWorkers: string[];
  cooldownSec: string;
};

function makeEmptyDraft(): RuleDraft {
  return {
    id: "",
    label: "",
    enabled: true,
    kind: "local_command",
    url: "",
    program: "",
    argsText: "",
    spaceIds: [],
    targetWorkers: [],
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
    spaceIds: [...rule.space_ids],
    targetWorkers: [...rule.target_workers],
    cooldownSec: String(rule.cooldown_sec),
  };
}

function targetSummary(action: EnqueueHookAction): string {
  if (action.kind === "loopback_webhook") return action.url;
  const parts = action.program.split(/[/\\]/);
  return parts[parts.length - 1] || action.program;
}

function statusBadgeVariant(status: string): "secondary" | "danger" | "warning" | "outline" {
  if (status === "ok") return "secondary";
  if (status === "failed") return "danger";
  if (status === "timed_out" || status === "skipped_busy") return "warning";
  return "outline";
}

function toggleStringItem(list: string[], value: string): string[] {
  return list.includes(value) ? list.filter((item) => item !== value) : [...list, value];
}

function buildWakeGuidePrompt(
  language: Language,
  spaces: TaskSpaceSummary[],
  connectedWorkers: TargetWorker[],
): string {
  const activeSpaces = spaces.filter((space) => !space.archived);
  const spaceLines =
    activeSpaces.length > 0
      ? activeSpaces.map((s) => `- ${s.name} (space_id: ${s.space_id})`).join("\n")
      : language === "en"
        ? "- default (space_id: default)"
        : language === "ja"
          ? "- デフォルトスペース (space_id: default)"
          : language === "ko"
            ? "- 기본 스페이스 (space_id: default)"
            : "- 默认空间 (space_id: default)";

  const workerCodes = WORKER_CHOICES.map((w) => `${w} (${targetWorkerMeta(w).label})`).join(", ");
  const onlineList =
    connectedWorkers.length > 0
      ? connectedWorkers.map((w) => `${w} (${targetWorkerMeta(w).label})`).join(", ")
      : null;

  const samplePayload = JSON.stringify(
    {
      event: "task_queued",
      schema_version: 1,
      task_id: "tsk_example",
      space_id: activeSpaces[0]?.space_id ?? "default",
      root: "my-project",
      target_worker: "dsh",
      workspace_mode: "worktree",
      queued_seq: 12,
      timestamp: "2026-01-01T00:00:00Z",
    },
    null,
    2,
  );

  if (language === "en") {
    return [
      "Please help me configure MuseLink's \"External tool auto-wake\" (enqueue hook) on this computer.",
      "Note: For security, MuseLink does not allow AI tools to write wake rules via API. Please inspect my local environment, build any needed bridge script, and give me exact values to paste into MuseLink's desktop dialog.",
      "",
      "## 1. My MuseLink Context",
      "Available task spaces:",
      spaceLines,
      `Known target_worker IDs: ${workerCodes}`,
      ...(onlineList ? [`Currently online MCP workers: ${onlineList}`] : []),
      "",
      "## 2. MuseLink Wake Rules & Security Limits",
      "- Triggers ONLY after an approved task enters the claim queue (never on high-risk approval gates).",
      "- Mode A — Local program: absolute path to a local executable only (on Windows: .exe/.com only; .bat/.cmd and shell interpreters like cmd/powershell/bash are blocked). Fixed arguments go one per line. Task metadata JSON is sent on stdin. If the spawned tool claims the task, MuseLink automatically keeps it alive until completion and cleans up the process tree.",
      "- Mode B — Local HTTP webhook: http://127.0.0.1:<port> or http://[::1]:<port> only (POST JSON, no redirects, 5s timeout).",
      "- Payload JSON sent by MuseLink (sanitized metadata only, no task body):",
      "```json",
      samplePayload,
      "```",
      "",
      "## 3. What I Need You To Do",
      "1. Ask which tool I want to auto-wake (e.g., DeepSeek Harness / WorkBuddy / Cursor / a custom script) if I haven't told you yet.",
      "2. Check honestly whether that tool actually supports headless CLI wake-up on this machine (do not invent CLI flags). If it does, verify its executable path, headless MCP config, and credentials.",
      "3. If it supports headless CLI, output a copy-ready table matching MuseLink's dialog fields: Rule name, Wake method (Local program), Program path, Fixed arguments (one per line), Space filter, Target tool filter, and Cooldown.",
      "4. If it does not support headless CLI (or I prefer a local listener), help me write a small local loopback HTTP webhook script, tell me how to start it, and give me the exact Loopback URL to paste into MuseLink.",
      "5. Remind me to save the rule in MuseLink and click the Test button to verify.",
    ].join("\n");
  }

  if (language === "ja") {
    return [
      "この PC 上で MuseLink の「外部ツール自動起動（入隊フック）」を設定する手伝いをしてください。",
      "※セキュリティ上、AI から API 経由で直接ルールを書き込むことはできません。ローカル環境を確認し、必要な橋渡しスクリプトの作成と、MuseLink の画面にそのまま貼り付けられる設定一覧をまとめてください。",
      "",
      "## 1. 現在の MuseLink コンテキスト",
      "利用可能なタスクスペース:",
      spaceLines,
      `既知の target_worker ID: ${workerCodes}`,
      ...(onlineList ? [`現在オンラインの MCP ワーカー: ${onlineList}`] : []),
      "",
      "## 2. MuseLink の仕様とセキュリティ制約",
      "- 承認済みタスクが待機キューに入った時のみ発火します（高リスク承認ゲートでは自動発火しません）。",
      "- 方式 A（ローカルプログラム）: 絶対パスの実行ファイルのみ指定可能（Windows は .exe/.com のみ。.bat/.cmd や cmd/powershell/bash 等のシェルは禁止）。固定引数は 1 行 1 引数で指定し、タスクのメタデータ JSON は stdin で渡されます。タスクが受注されると完了まで自動で維持され、終了後にプロセスツリーごと回収されます。",
      "- 方式 B（ローカル HTTP 通知）: http://127.0.0.1:<ポート> または http://[::1]:<ポート> のみ許可（POST JSON、リダイレクト無効、タイムアウト 5 秒）。",
      "- MuseLink が送信する JSON 例（最小メタデータのみ、本文は含みません）:",
      "```json",
      samplePayload,
      "```",
      "",
      "## 3. やってほしいこと",
      "1. 自動起動したいツール（例: DeepSeek Harness / WorkBuddy / Cursor / 自作スクリプト）が未指定なら私に確認してください。",
      "2. そのツールがこの PC でヘッドレス CLI 起動に対応しているか事実確認してください（存在しない引数を推測しないでください）。対応している場合は実行ファイルパス、ヘッドレス用 MCP 設定、認証状態を確認してください。",
      "3. ヘッドレス CLI に対応していれば、MuseLink の入力欄にそのまま貼れる一覧（ルール名・起動方式・プログラムパス・固定引数・スペース絞り込み・対象ツール・待機秒数）を出力してください。",
      "4. 非対応またはローカル受信にしたい場合は、軽量なローカル Webhook スクリプトを作成して起動手順と入力用ループバック URL を案内してください。",
      "5. 最後に MuseLink 側で保存してテストボタンで確認するよう案内してください。",
    ].join("\n");
  }

  if (language === "ko") {
    return [
      "이 PC에서 MuseLink의 '외부 도구 자동 깨우기(대기열 훅)' 설정을 도와주세요.",
      "※ 보안상 AI가 API로 규칙을 직접 저장할 수 없습니다. 로컬 환경을 확인하고 필요한 브리지 스크립트를 작성한 뒤, MuseLink 창에 그대로 붙여 넣을 수 있는 설정 값을 정리해 주세요.",
      "",
      "## 1. 현재 MuseLink 컨텍스트",
      "사용 가능한 작업 스페이스:",
      spaceLines,
      `알려진 target_worker ID: ${workerCodes}`,
      ...(onlineList ? [`현재 온라인 MCP 워커: ${onlineList}`] : []),
      "",
      "## 2. MuseLink 동작 방식 및 보안 제한",
      "- 승인된 작업이 대기열에 들어갈 때만 실행됩니다(고위험 승인 단계에서는 자동 실행되지 않음).",
      "- 방식 A(로컬 프로그램): 절대 경로의 실행 파일만 허용됩니다(Windows는 .exe/.com만 허용, .bat/.cmd 및 cmd/powershell/bash 등 셸은 차단). 고정 인수는 한 줄에 하나씩 입력하며, 작업 메타데이터 JSON은 stdin으로 전달됩니다. 도구가 작업을 수령하면 완료 시까지 자동으로 유지된 뒤 프로세스 트리가 정리됩니다.",
      "- 방식 B(로컬 HTTP 알림): http://127.0.0.1:<포트> 또는 http://[::1]:<포트>만 허용됩니다(POST JSON, 리다이렉트 없음, 5초 제한).",
      "- MuseLink가 전송하는 JSON 예시(최소 메타데이터만 포함, 본문 제외):",
      "```json",
      samplePayload,
      "```",
      "",
      "## 3. 요청 사항",
      "1. 자동 깨우기를 연결할 도구(예: DeepSeek Harness / WorkBuddy / Cursor / 로컬 스크립트)를 제가 아직 말하지 않았다면 먼저 물어봐 주세요.",
      "2. 해당 도구가 이 PC에서 실제로 헤드리스 CLI 실행을 지원하는지 확인해 주세요(없는 플래그를 추측하지 마세요). 지원한다면 실행 파일 경로, 헤드리스 MCP 설정, 자격 증명 준비 여부를 점검해 주세요.",
      "3. 헤드리스 CLI를 지원하면 MuseLink 입력창에 그대로 복사해 넣을 항목(규칙 이름, 깨우기 방식, 프로그램 경로, 고정 인수, 스페이스/도구 필터, 대기 시간)을 정리해 주세요.",
      "4. 헤드리스 실행을 지원하지 않거나 로컬 리스너를 원하면 가벼운 로컬 HTTP Webhook 스크립트를 작성하고 실행 방법과 입력할 루프백 주소를 안내해 주세요.",
      "5. 마지막으로 MuseLink에서 규칙을 저장한 뒤 테스트 버튼으로 검증하도록 안내해 주세요.",
    ].join("\n");
  }

  return [
    "请帮我配置这台电脑上 MuseLink 的「外部工具自动唤醒」规则。",
    "说明：出于安全限制，MuseLink 不开放给 AI 直接通过接口写入唤醒规则。请你检查我的本机环境、按需帮我写好本地桥接脚本，并输出一份可直接逐项粘贴到 MuseLink 桌面弹窗里的配置清单。",
    "",
    "## 1. 我当前的 MuseLink 上下文",
    "可用任务空间：",
    spaceLines,
    `已知目标工具代号（target_worker）：${workerCodes}`,
    ...(onlineList ? [`当前在线的外部 MCP 工具：${onlineList}`] : []),
    "",
    "## 2. MuseLink 唤醒规则与安全限制",
    "- 仅在任务已确认并进入待认领队列时触发（高风险审批节点绝不会自动触发）。",
    "- 方式 A「本机程序」：必须填写本机可执行程序的绝对路径（Windows 仅支持 .exe/.com，禁止 .bat/.cmd 及 cmd/powershell/bash 等 Shell 解释器）。固定参数按每行一个填写，任务元数据以 JSON 经 stdin 传入。只要程序把任务认领走，MuseLink 会自动延长保活直至任务结束，再完整回收进程树。",
    "- 方式 B「本地 HTTP 通知」：仅允许带端口的 http://127.0.0.1:<端口> 或 http://[::1]:<端口>（POST JSON，不跟随重定向，5 秒超时）。",
    "- MuseLink 发送的 JSON 负载样例（仅精简元数据，不含任务正文）：",
    "```json",
    samplePayload,
    "```",
    "",
    "## 3. 请帮我完成以下步骤",
    "1. 如果我还没说明想自动唤醒哪个工具（例如 DeepSeek Harness / WorkBuddy / Cursor / 自建脚本），先问我。",
    "2. 如实核查该工具在这台电脑上是否真的支持命令行无头启动（切勿编造不存在的 CLI 参数）；如果支持，帮我查出真实可执行文件路径，并检查无头模式的 MCP 配置和登录凭据是否就绪。",
    "3. 如果支持无头 CLI，直接按 MuseLink 弹窗字段列出一份可逐项复制的配置清单：规则名称、唤醒方式（本机程序）、程序路径、固定参数（逐行）、限定空间、限定目标工具、冷却秒数。",
    "4. 如果不支持无头启动（或我想走本地脚本），帮我写一个轻量的本机 HTTP Webhook 监听脚本，说明启动方式并给出应填入 MuseLink 的回环地址。",
    "5. 最后提醒我回到 MuseLink 粘贴保存，并点击规则上的测试按钮验证是否通畅。",
  ].join("\n");
}

export default function EnqueueHooksSection({
  bridge,
  snapshot,
  spaces = [],
  connectedWorkers = [],
  autoRunEnabled = false,
  allowedAutoTools = [],
}: {
  bridge: BridgeModel;
  snapshot: EnqueueHooksSnapshot | undefined;
  spaces?: TaskSpaceSummary[];
  connectedWorkers?: TargetWorker[];
  autoRunEnabled?: boolean;
  allowedAutoTools?: LocalCliTool[];
}) {
  const { t, language, diagnostic } = useLanguage();
  const config: EnqueueHooksConfig = snapshot?.config ?? { enabled: false, rules: [] };
  const visibleRuns = (snapshot?.recent_runs ?? []).slice(0, MAX_VISIBLE_RUNS);

  const [pendingEnabled, setPendingEnabled] = useState<boolean | null>(null);
  const [pendingRuleEnabled, setPendingRuleEnabled] = useState<Record<string, boolean>>({});
  const [mutating, setMutating] = useState(false);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [editingIndex, setEditingIndex] = useState<number | null>(null);
  const [draft, setDraft] = useState<RuleDraft>(makeEmptyDraft);
  const [formError, setFormError] = useState<string | null>(null);
  const [savingRule, setSavingRule] = useState(false);
  const [testingRuleId, setTestingRuleId] = useState<string | null>(null);
  const [runsOpen, setRunsOpen] = useState(false);
  const [guideCopied, setGuideCopied] = useState(false);

  const effectiveEnabled = pendingEnabled ?? config.enabled;

  const autoRunOverlapNotice = useMemo(() => {
    if (!autoRunEnabled || allowedAutoTools.length === 0) return null;
    const overlappingBuiltIns = draft.targetWorkers.filter((w) =>
      allowedAutoTools.includes(w as LocalCliTool),
    );
    if (overlappingBuiltIns.length > 0) {
      const labels = overlappingBuiltIns
        .map((w) => targetWorkerMeta(w as TargetWorker).label)
        .join(" / ");
      return t(
        "上方已开启 {0} 的内置自动执行，同时唤醒可能重复抢单；建议改选外部工具或将对应空间设为「仅外部认领池」。",
        labels,
      );
    }
    if (draft.targetWorkers.length === 0) {
      const allSelectedSpacesDisableAutoCli =
        draft.spaceIds.length > 0 &&
        draft.spaceIds.every((id) =>
          spaces.find((s) => s.space_id === id)?.effective_policy?.disable_auto_cli === true,
        );
      if (!allSelectedSpacesDisableAutoCli) {
        return t(
          "上方已开启内置自动执行；未限定外部目标工具时，新任务可能同时触发内置执行与本次唤醒。建议限定目标工具，或将对应空间设为「仅外部认领池」。",
        );
      }
    }
    return null;
  }, [autoRunEnabled, allowedAutoTools, draft.targetWorkers, draft.spaceIds, spaces, t]);

  const activeSpaces = useMemo(() => spaces.filter((s) => !s.archived), [spaces]);
  const spaceNameMap = useMemo(() => {
    const map = new Map<string, string>();
    for (const space of spaces) {
      map.set(space.space_id, space.name);
    }
    return map;
  }, [spaces]);
  const connectedSet = useMemo(() => new Set<string>(connectedWorkers), [connectedWorkers]);

  const formatSpaceLabel = (spaceId: string) => spaceNameMap.get(spaceId) ?? spaceId;
  const formatWorkerLabel = (workerId: string) => {
    if ((WORKER_CHOICES as string[]).includes(workerId)) {
      return targetWorkerMeta(workerId as TargetWorker).label;
    }
    return workerId;
  };

  const saveConfig = async (
    nextConfig: EnqueueHooksConfig,
    success?: string,
    reportError = true,
  ): Promise<{ ok: true; data: EnqueueHooksSnapshot } | { ok: false; error: string }> => {
    if (!isTauri()) {
      return bridge.run<EnqueueHooksSnapshot>(
        t("正在保存外部唤醒设置"),
        "save_enqueue_hooks_config",
        { config: nextConfig },
        success,
        reportError,
      );
    }
    setMutating(true);
    try {
      const data = await invoke<EnqueueHooksSnapshot>("save_enqueue_hooks_config", {
        config: nextConfig,
      });
      await bridge.refresh();
      if (success) toast.success(success);
      return { ok: true, data };
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      if (reportError) toast.error(diagnostic(message));
      return { ok: false, error: message };
    } finally {
      setMutating(false);
    }
  };

  const toggleGlobal = async (enabled: boolean) => {
    if (mutating) return;
    setPendingEnabled(enabled);
    try {
      await saveConfig(
        { ...config, enabled },
        enabled ? t("已开启外部工具自动唤醒") : t("已关闭外部工具自动唤醒"),
      );
    } finally {
      setPendingEnabled(null);
    }
  };

  const toggleRule = async (index: number, enabled: boolean) => {
    if (mutating) return;
    const ruleId = config.rules[index]?.id || `idx-${index}`;
    setPendingRuleEnabled((prev) => ({ ...prev, [ruleId]: enabled }));
    const rules = config.rules.map((rule, idx) => (idx === index ? { ...rule, enabled } : rule));
    try {
      await saveConfig({ ...config, rules });
    } finally {
      setPendingRuleEnabled((prev) => {
        const next = { ...prev };
        delete next[ruleId];
        return next;
      });
    }
  };

  const removeRule = (index: number) => {
    if (mutating) return;
    const rules = config.rules.filter((_, idx) => idx !== index);
    void saveConfig({ ...config, rules }, t("已删除唤醒规则"));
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

  const copyGuidePrompt = async () => {
    try {
      const prompt = buildWakeGuidePrompt(language, spaces, connectedWorkers);
      await navigator.clipboard.writeText(prompt);
      setGuideCopied(true);
      toast.success(t("配置指引已复制，粘贴发给本机 Agent 即可协助生成配置"));
      window.setTimeout(() => setGuideCopied(false), 2200);
    } catch (err) {
      toast.error(diagnostic(err instanceof Error ? err.message : String(err)));
    }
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
    const cooldown = Number(draft.cooldownSec);
    if (!Number.isInteger(cooldown) || cooldown < 10 || cooldown > 3600) {
      setFormError(t("请选择有效的冷却时间。"));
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

    const nextRule: EnqueueHookRule = {
      id: draft.id,
      label,
      enabled: draft.enabled,
      space_ids: draft.spaceIds,
      target_workers: draft.targetWorkers,
      cooldown_sec: cooldown,
      action,
    };
    const rules =
      editingIndex === null
        ? [...config.rules, nextRule]
        : config.rules.map((item, idx) => (idx === editingIndex ? nextRule : item));

    setSavingRule(true);
    setFormError(null);
    try {
      const res = await saveConfig(
        { ...config, rules },
        t("外部唤醒设置已保存"),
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
    if (!effectiveEnabled || !rule.enabled || testingRuleId) return;
    setTestingRuleId(rule.id);
    try {
      const res: { ok: true; data: EnqueueHookRunView } | { ok: false; error: string } = isTauri()
        ? await invoke<EnqueueHookRunView>("test_enqueue_hook", { ruleId: rule.id })
            .then(async (data) => {
              await bridge.refresh();
              return { ok: true as const, data };
            })
            .catch((err) => ({
              ok: false as const,
              error: err instanceof Error ? err.message : String(err),
            }))
        : await bridge.run<EnqueueHookRunView>(
            t("正在测试唤醒规则"),
            "test_enqueue_hook",
            { ruleId: rule.id },
            undefined,
            false,
          );
      if (res.ok) {
        const resultLabel = statusText(res.data.status);
        if (res.data.status === "ok") {
          toast.success(
            t("测试通知已发送（{0} · {1}）", resultLabel, formatDurationMs(res.data.duration_ms)),
          );
        } else if (res.data.detail) {
          toast.warning(t("测试通知结果：{0}（{1}）", resultLabel, res.data.detail));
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

  const hasRules = config.rules.length > 0;
  const isExpanded = effectiveEnabled || hasRules;

  const extraDraftSpaceIds = useMemo(() => {
    const activeIds = new Set(activeSpaces.map((s) => s.space_id));
    return draft.spaceIds.filter((id) => !activeIds.has(id));
  }, [activeSpaces, draft.spaceIds]);

  const extraDraftWorkers = useMemo(() => {
    const known = new Set<string>(WORKER_CHOICES);
    return draft.targetWorkers.filter((id) => !known.has(id));
  }, [draft.targetWorkers]);

  const cooldownOptions = useMemo(() => {
    const current = Number(draft.cooldownSec);
    const list: number[] = [...COOLDOWN_PRESETS];
    if (Number.isInteger(current) && current >= 10 && current <= 3600 && !list.includes(current)) {
      list.push(current);
      list.sort((a, b) => a - b);
    }
    return list;
  }, [draft.cooldownSec]);

  return (
    <Card data-slot="enqueue-hooks-card">
      <CardHeader>
        <div className="flex flex-wrap items-center gap-2">
          <CardTitle>{t("外部工具自动唤醒")}</CardTitle>
          <Badge variant="outline" className="text-muted-foreground">
            {t("高级")}
          </Badge>
          {hasRules ? (
            <Badge variant="outline">
              {t("已创建 {0} 条", config.rules.length)}
            </Badge>
          ) : null}
        </div>
        <CardDescription>
          {t("仅在使用 DSH、WorkBuddy 等未内置自动启动的外部工具，或需要自动唤醒本机脚本接单时开启。")}
        </CardDescription>
        <CardAction>
          <Switch
            aria-label={t("开启或关闭外部工具自动唤醒")}
            checked={effectiveEnabled}
            onCheckedChange={(next) => void toggleGlobal(next)}
          />
        </CardAction>
      </CardHeader>

      {isExpanded ? (
        <CardContent className="flex flex-col gap-3">
          {!effectiveEnabled && hasRules ? (
            <p className="rounded-lg border border-border/70 bg-muted/20 px-3 py-2 text-xs text-muted-foreground">
              {t("总开关已关闭，以下规则暂不会自动触发。")}
            </p>
          ) : null}

          {hasRules ? (
            <div className="flex flex-col divide-y divide-border/70 rounded-lg border border-border/80 bg-muted/15">
              {config.rules.map((rule, index) => {
                const ruleKey = rule.id || `idx-${index}`;
                const ruleEnabled = pendingRuleEnabled[ruleKey] ?? rule.enabled;
                const canTest = effectiveEnabled && ruleEnabled && !mutating && testingRuleId === null;
                const isTestingThis = testingRuleId === rule.id;
                const listSep = language === "zh-CN" || language === "ja" ? "、" : ", ";
                const filterParts = [
                  rule.space_ids.length > 0
                    ? t("空间：{0}", rule.space_ids.map(formatSpaceLabel).join(listSep))
                    : null,
                  rule.target_workers.length > 0
                    ? t("目标：{0}", rule.target_workers.map(formatWorkerLabel).join(listSep))
                    : null,
                  t("冷却 {0}", formatCooldown(rule.cooldown_sec, t)),
                ].filter(Boolean);

                return (
                  <div
                    key={rule.id || `rule-${index}`}
                    className="flex flex-col gap-2 px-3.5 py-3 sm:flex-row sm:items-center sm:justify-between"
                  >
                    <div className="flex min-w-0 flex-1 flex-col gap-1">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="truncate text-sm font-medium text-foreground">
                          {rule.label}
                        </span>
                        <Badge variant="outline" className="h-[18px] px-1.5 py-0 text-[10px] text-muted-foreground">
                          {rule.action.kind === "loopback_webhook"
                            ? t("本地 HTTP")
                            : t("本机程序")}
                        </Badge>
                      </div>
                      <p className="truncate text-xs text-muted-foreground">
                        <span className="font-mono">{targetSummary(rule.action)}</span>
                        {" · "}
                        <span className="tabular-nums">{filterParts.join(" · ")}</span>
                      </p>
                    </div>

                    <div className="flex shrink-0 items-center gap-1">
                      <Switch
                        aria-label={t("启用规则 {0}", rule.label)}
                        checked={ruleEnabled}
                        onCheckedChange={(next) => void toggleRule(index, next)}
                        className="mr-1"
                      />
                      <AppTooltip
                        content={
                          isTestingThis
                            ? t("测试中…")
                            : !effectiveEnabled || !ruleEnabled
                              ? t("请先开启总开关并启用此规则后再测试")
                              : t("发送测试通知")
                        }
                      >
                        <span className="inline-flex">
                          <Button
                            type="button"
                            size="icon-sm"
                            variant="ghost"
                            aria-label={t("测试规则 {0}", rule.label)}
                            className="text-muted-foreground hover:text-foreground"
                            disabled={!canTest}
                            onClick={() => void testRule(rule)}
                          >
                            {isTestingThis ? (
                              <Loader2 className="size-3.5 animate-spin" />
                            ) : (
                              <Send className="size-3.5" />
                            )}
                          </Button>
                        </span>
                      </AppTooltip>
                      <AppTooltip content={t("编辑规则")}>
                        <Button
                          type="button"
                          size="icon-sm"
                          variant="ghost"
                          aria-label={t("编辑规则 {0}", rule.label)}
                          className="text-muted-foreground hover:text-foreground"
                          disabled={mutating}
                          onClick={() => openEdit(index, rule)}
                        >
                          <Settings className="size-3.5" />
                        </Button>
                      </AppTooltip>
                      <AppTooltip content={t("删除规则")}>
                        <Button
                          type="button"
                          size="icon-sm"
                          variant="ghost"
                          aria-label={t("删除规则 {0}", rule.label)}
                          className="text-muted-foreground hover:text-foreground"
                          disabled={mutating}
                          onClick={() => removeRule(index)}
                        >
                          <Trash2 className="size-3.5" />
                        </Button>
                      </AppTooltip>
                    </div>
                  </div>
                );
              })}
            </div>
          ) : (
            <p className="text-caption text-muted-foreground">
              {t("还没有规则。可手动添加，或复制指引让本机 Agent 帮你生成配置。")}
            </p>
          )}

          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-2">
              <Button
                type="button"
                size="sm"
                variant="outline"
                disabled={mutating || config.rules.length >= MAX_RULES}
                onClick={openCreate}
              >
                <Plus data-icon="inline-start" className="size-3.5" />
                {t("添加规则")}
              </Button>

              <AppTooltip
                content={t("发给本机 Agent（如 Claude Code、Codex、WorkBuddy），让它核实工具路径或编写脚本并给出逐项配置")}
              >
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  className="text-muted-foreground hover:text-foreground"
                  onClick={() => void copyGuidePrompt()}
                >
                  {guideCopied ? (
                    <Check data-icon="inline-start" className="size-3.5 text-status-success" />
                  ) : (
                    <Copy data-icon="inline-start" className="size-3.5" />
                  )}
                  {guideCopied ? t("已复制指引") : t("复制 AI 配置指引")}
                </Button>
              </AppTooltip>
            </div>

            {visibleRuns.length > 0 ? (
              <button
                type="button"
                aria-expanded={runsOpen}
                onClick={() => setRunsOpen((open) => !open)}
                className="inline-flex cursor-pointer items-center gap-1 text-xs text-muted-foreground transition-colors hover:text-foreground"
              >
                {runsOpen ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
                <span>{t("最近触发记录（{0}）", visibleRuns.length)}</span>
              </button>
            ) : null}
          </div>

          {runsOpen && visibleRuns.length > 0 ? (
            <div className="flex max-h-56 flex-col divide-y divide-border/60 overflow-y-auto rounded-lg border border-border/70 bg-muted/15">
              {visibleRuns.map((run, idx) => (
                <div
                  key={`${run.rule_id}-${run.task_id}-${run.triggered_at}-${idx}`}
                  className="flex flex-col gap-1 px-3 py-2 text-[11px]"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex min-w-0 items-center gap-2">
                      <Badge variant={statusBadgeVariant(run.status)} className="h-[18px] px-1.5 py-0 text-[10px]">
                        {statusText(run.status)}
                      </Badge>
                      <span className="truncate font-medium text-foreground">{run.rule_label}</span>
                      {run.event === "hook_test" ? (
                        <span className="shrink-0 text-muted-foreground">{t("手动测试")}</span>
                      ) : (
                        <span className="truncate font-mono text-muted-foreground">{run.task_id}</span>
                      )}
                    </div>
                    <span className="shrink-0 text-muted-foreground tabular-nums">
                      {formatDurationMs(run.duration_ms)} · {formatTime(run.triggered_at, language)}
                    </span>
                  </div>
                  {run.detail ? (
                    <p className="break-words text-[11px] text-muted-foreground">
                      {run.detail}
                    </p>
                  ) : null}
                </div>
              ))}
              <p className="px-3 py-1.5 text-[11px] text-muted-foreground/80">
                {t("仅显示本次运行最近 10 条，完整记录可在「日志」页查看。")}
              </p>
            </div>
          ) : null}
        </CardContent>
      ) : null}

      <Dialog open={dialogOpen} onOpenChange={setDialogOpen}>
        <DialogContent className="flex max-h-[88vh] flex-col gap-3.5 rounded-2xl bg-card p-6 sm:max-w-xl">
          <DialogHeader className="gap-1.5">
            <DialogTitle className="text-base font-bold">
              {editingIndex === null ? t("添加外部唤醒规则") : t("编辑外部唤醒规则")}
            </DialogTitle>
            <DialogDescription>
              {t("仅在任务已确认进入待认领队列时触发；高风险审批节点绝不会自动触发。")}
            </DialogDescription>
          </DialogHeader>

          <div className="-mr-5 flex min-h-0 flex-1 flex-col gap-3.5 overflow-y-auto pr-5">
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border/70 bg-muted/20 px-3 py-2">
              <span className="text-xs text-muted-foreground">
                {t("不知道怎么填路径或参数？可让本机 Agent 帮你查好")}
              </span>
              <Button
                type="button"
                size="xs"
                variant="outline"
                onClick={() => void copyGuidePrompt()}
              >
                {guideCopied ? (
                  <Check data-icon="inline-start" className="size-3 text-status-success" />
                ) : (
                  <Copy data-icon="inline-start" className="size-3" />
                )}
                {guideCopied ? t("已复制") : t("复制指引")}
              </Button>
            </div>

            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <Field>
                <FieldLabel htmlFor="enqueue-hook-label">{t("规则名称")}</FieldLabel>
                <Input
                  id="enqueue-hook-label"
                  value={draft.label}
                  maxLength={48}
                  placeholder={t("例如 唤醒 DSH 自动接单")}
                  onChange={(e) => {
                    setDraft((prev) => ({ ...prev, label: e.target.value }));
                    setFormError(null);
                  }}
                />
              </Field>

              <Field>
                <FieldLabel htmlFor="enqueue-hook-kind">{t("唤醒方式")}</FieldLabel>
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
                      <SelectItem value="local_command">{t("本机程序（无头 CLI）")}</SelectItem>
                      <SelectItem value="loopback_webhook">{t("本地 HTTP（Webhook）")}</SelectItem>
                    </SelectGroup>
                  </SelectContent>
                </Select>
              </Field>
            </div>

            {draft.kind === "loopback_webhook" ? (
              <Field>
                <FieldLabel htmlFor="enqueue-hook-url">{t("本地接收地址")}</FieldLabel>
                <Input
                  id="enqueue-hook-url"
                  autoComplete="off"
                  spellCheck={false}
                  value={draft.url}
                  placeholder={t("例如 http://127.0.0.1:8787/hook（仅限本机回环地址）")}
                  className="font-mono text-xs"
                  onChange={(e) => {
                    setDraft((prev) => ({ ...prev, url: e.target.value }));
                    setFormError(null);
                  }}
                />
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
                      placeholder={t("仅支持本机可执行程序（Windows 限 .exe，不支持 .bat / 终端）")}
                      className="min-w-0 flex-1 font-mono text-xs"
                      onChange={(e) => {
                        setDraft((prev) => ({ ...prev, program: e.target.value }));
                        setFormError(null);
                      }}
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
                    rows={2}
                    value={draft.argsText}
                    placeholder={t("每行填写一个参数；任务信息会自动传入，无需写进参数")}
                    onChange={(e) => setDraft((prev) => ({ ...prev, argsText: e.target.value }))}
                    className="w-full resize-none rounded-md border border-input bg-transparent px-3 py-2 font-mono text-xs text-foreground placeholder:text-muted-foreground focus-visible:outline focus-visible:outline-ring"
                  />
                </Field>
              </>
            )}

            <Field>
              <div className="flex items-center gap-1.5">
                <FieldLabel>{t("仅在选中空间触发")}</FieldLabel>
                <AppTooltip content={t("只对所选空间内的新任务触发；不选则所有空间都会触发。")}>
                  <button
                    type="button"
                    aria-label={t("说明：仅在选中空间触发")}
                    className="inline-flex cursor-help items-center text-muted-foreground transition-colors hover:text-foreground"
                  >
                    <HelpCircle className="size-3.5 translate-y-[0.5px]" />
                  </button>
                </AppTooltip>
              </div>
              <div className="flex flex-wrap gap-1.5">
                {activeSpaces.map((space) => {
                  const selected = draft.spaceIds.includes(space.space_id);
                  return (
                    <button
                      key={space.space_id}
                      type="button"
                      aria-pressed={selected}
                      onClick={() =>
                        setDraft((prev) => ({
                          ...prev,
                          spaceIds: toggleStringItem(prev.spaceIds, space.space_id),
                        }))
                      }
                      className={cn(
                        "inline-flex cursor-pointer items-center gap-1 rounded-md border px-2.5 py-1 text-xs transition-colors",
                        selected
                          ? "border-foreground/35 bg-accent font-medium text-foreground"
                          : "border-border/80 bg-transparent text-muted-foreground hover:border-foreground/20 hover:text-foreground",
                      )}
                    >
                      {space.name}
                    </button>
                  );
                })}
                {extraDraftSpaceIds.map((spaceId) => (
                  <button
                    key={spaceId}
                    type="button"
                    aria-pressed
                    onClick={() =>
                      setDraft((prev) => ({
                        ...prev,
                        spaceIds: toggleStringItem(prev.spaceIds, spaceId),
                      }))
                    }
                    className="inline-flex cursor-pointer items-center gap-1 rounded-md border border-foreground/35 bg-accent px-2.5 py-1 text-xs font-medium text-foreground transition-colors"
                  >
                    {formatSpaceLabel(spaceId)}
                  </button>
                ))}
              </div>
            </Field>

            <Field>
              <div className="flex items-center gap-1.5">
                <FieldLabel>{t("仅在指派给选中工具时触发")}</FieldLabel>
                <AppTooltip content={t("只对指派给所选工具的任务触发。未列出的其他工具或公共任务池请保持不选，改用上方空间区分。")}>
                  <button
                    type="button"
                    aria-label={t("说明：仅在指派给选中工具时触发")}
                    className="inline-flex cursor-help items-center text-muted-foreground transition-colors hover:text-foreground"
                  >
                    <HelpCircle className="size-3.5 translate-y-[0.5px]" />
                  </button>
                </AppTooltip>
              </div>
              <div className="flex flex-wrap gap-1.5">
                {WORKER_CHOICES.map((worker) => {
                  const selected = draft.targetWorkers.includes(worker);
                  const online = connectedSet.has(worker);
                  return (
                    <button
                      key={worker}
                      type="button"
                      aria-pressed={selected}
                      onClick={() =>
                        setDraft((prev) => ({
                          ...prev,
                          targetWorkers: toggleStringItem(prev.targetWorkers, worker),
                        }))
                      }
                      className={cn(
                        "inline-flex cursor-pointer items-center gap-1.5 rounded-md border px-2.5 py-1 text-xs transition-colors",
                        selected
                          ? "border-foreground/35 bg-accent font-medium text-foreground"
                          : "border-border/80 bg-transparent text-muted-foreground hover:border-foreground/20 hover:text-foreground",
                      )}
                    >
                      {online ? (
                        <span className="size-1.5 rounded-full bg-status-success" aria-hidden="true" />
                      ) : null}
                      <span>{targetWorkerMeta(worker).label}</span>
                    </button>
                  );
                })}
                {extraDraftWorkers.map((workerId) => (
                  <button
                    key={workerId}
                    type="button"
                    aria-pressed
                    onClick={() =>
                      setDraft((prev) => ({
                        ...prev,
                        targetWorkers: toggleStringItem(prev.targetWorkers, workerId),
                      }))
                    }
                    className="inline-flex cursor-pointer items-center gap-1 rounded-md border border-foreground/35 bg-accent px-2.5 py-1 font-mono text-xs font-medium text-foreground transition-colors"
                  >
                    {workerId}
                  </button>
                ))}
              </div>
              {autoRunOverlapNotice ? (
                <p className="pt-0.5 text-[11px] leading-relaxed text-status-warning">
                  {autoRunOverlapNotice}
                </p>
              ) : null}
            </Field>

            <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-border/70 bg-muted/15 px-3 py-2.5">
              <div className="flex items-center gap-1.5">
                <label htmlFor="enqueue-hook-cooldown" className="text-xs font-medium text-foreground">
                  {t("同一任务冷却时间")}
                </label>
                <AppTooltip
                  content={t("若同一任务短时间内多次回到待认领队列（如失败重排或被释放），冷却期内不会重复唤醒外部工具，防止异常任务刷屏。")}
                >
                  <button
                    type="button"
                    aria-label={t("说明：同一任务冷却时间")}
                    className="inline-flex cursor-help items-center text-muted-foreground transition-colors hover:text-foreground"
                  >
                    <HelpCircle className="size-3.5 translate-y-[0.5px]" />
                  </button>
                </AppTooltip>
              </div>
              <Select
                value={draft.cooldownSec}
                onValueChange={(value) => {
                  setDraft((prev) => ({ ...prev, cooldownSec: value }));
                  setFormError(null);
                }}
              >
                <SelectTrigger id="enqueue-hook-cooldown" className="h-8 w-36 text-xs">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectGroup>
                    {cooldownOptions.map((sec) => (
                      <SelectItem key={sec} value={String(sec)}>
                        {sec === 30 ? t("30 秒（默认）") : formatCooldown(sec, t)}
                      </SelectItem>
                    ))}
                  </SelectGroup>
                </SelectContent>
              </Select>
            </div>
          </div>

          <DialogFooter className="flex-col gap-2.5 pt-1 sm:flex-row sm:items-center sm:justify-between">
            <div className="min-h-5 flex-1">
              {formError ? (
                <p role="alert" className="text-xs leading-snug text-status-error">
                  {formError}
                </p>
              ) : null}
            </div>
            <div className="flex shrink-0 items-center justify-end gap-2">
              <Button type="button" variant="outline" onClick={() => setDialogOpen(false)}>
                {t("取消")}
              </Button>
              <Button type="button" disabled={savingRule} onClick={() => void submitRule()}>
                {savingRule ? t("保存中…") : t("保存规则")}
              </Button>
            </div>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </Card>
  );
}
