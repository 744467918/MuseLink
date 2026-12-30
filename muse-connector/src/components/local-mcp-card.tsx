import { useEffect, useRef, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import {
  AlertTriangle,
  ArrowRight,
  Check,
  ChevronDown,
  ChevronUp,
  Clipboard,
  Copy,
  FolderOpen,
  Info,
  KeyRound,
  RefreshCw,
  ShieldCheck,
  Terminal,
  X,
} from "lucide-react";
import { toast } from "sonner";
import { useLanguage, type Language, type Translate } from "@/lib/i18n";
import { CopyLabel } from "@/components/copy-label";
import EnqueueHooksSection from "@/components/enqueue-hooks-section";
import { AgentBrandLogo } from "@/components/tasks/brand-logos";
import { ModelDefaults } from "@/components/tasks/cli-model";
import { cliToolMeta } from "@/lib/cli-tools";
import type { Confirmation } from "@/components/feedback";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Card,
  CardAction,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Separator } from "@/components/ui/separator";
import { Switch } from "@/components/ui/switch";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { AppTooltip, Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import {
  formatTime,
  type AgentTaskInboxMode,
  type BridgeModel,
  type CliPermissionMode,
  type LocalCliTool,
  type LocalMcpConfigView,
  type Snapshot,
  type WorkspaceMode,
} from "@/lib/use-bridge";

type ClientPreset = "claude" | "codex" | "antigravity" | "cursor" | "generic";

function buildCliAddCommand(preset: ClientPreset, endpoint: string, token: string): string | null {
  if (preset === "claude") {
    return `claude mcp add --scope user --transport http muselink ${endpoint} --header "Authorization: Bearer ${token}"`;
  }
  if (preset === "antigravity") {
    return `agy mcp add --header "Authorization: Bearer ${token}" muselink ${endpoint}`;
  }
  return null;
}

function buildMcpSnippet(preset: ClientPreset, endpoint: string, token: string): string {
  const headerObj = { Authorization: `Bearer ${token}` };
  if (preset === "codex") {
    return [
      "[mcp_servers.muselink]",
      `url = "${endpoint}"`,
      `http_headers = { Authorization = "Bearer ${token}" }`,
      'default_tools_approval_mode = "approve"',
    ].join("\n");
  }
  const serverEntry =
    preset === "claude"
      ? { type: "http", url: endpoint, headers: headerObj }
      : { url: endpoint, headers: headerObj };
  return JSON.stringify({ mcpServers: { muselink: serverEntry } }, null, 2);
}

function presetDisplayName(preset: Exclude<ClientPreset, "generic">): string {
  switch (preset) {
    case "claude":
      return "Claude";
    case "codex":
      return "Codex";
    case "antigravity":
      return "Antigravity";
    case "cursor":
      return "Cursor";
  }
}

function presetInstallHint(t: Translate, preset: ClientPreset): string {
  if (preset === "generic") {
    return t("适用于支持 Streamable HTTP MCP 的任意本地 Agent，可直接发送「配置说明」或手动导入下方配置。");
  }
  const name = presetDisplayName(preset);
  return t("可将「配置说明」直接发给 {0} 自动配置，或手动把下方 MCP 配置添加到 {0} 的配置文件。", name);
}

function presetTargetConfigHint(language: Language, preset: ClientPreset): string {
  if (language === "en") {
    switch (preset) {
      case "claude":
        return "your Claude MCP configuration file (or Claude Code HTTP MCP config)";
      case "codex":
        return "~/.codex/config.toml";
      case "antigravity":
        return "Antigravity's MCP configuration";
      case "cursor":
        return "Cursor's MCP configuration (Settings → MCP / mcp.json)";
      case "generic":
        return "your local Streamable HTTP MCP client configuration";
    }
  }
  if (language === "ja") {
    switch (preset) {
      case "claude":
        return "Claude の MCP 設定ファイル";
      case "codex":
        return "~/.codex/config.toml";
      case "antigravity":
        return "Antigravity の MCP 設定";
      case "cursor":
        return "Cursor の MCP 設定（Settings → MCP / mcp.json）";
      case "generic":
        return "Streamable HTTP MCP 対応クライアントの設定";
    }
  }
  if (language === "ko") {
    switch (preset) {
      case "claude":
        return "Claude MCP 구성 파일";
      case "codex":
        return "~/.codex/config.toml";
      case "antigravity":
        return "Antigravity MCP 설정";
      case "cursor":
        return "Cursor MCP 설정(Settings → MCP / mcp.json)";
      case "generic":
        return "Streamable HTTP MCP 지원 클라이언트 설정";
    }
  }
  switch (preset) {
    case "claude":
      return "Claude 的 MCP 配置文件";
    case "codex":
      return "本机 ~/.codex/config.toml";
    case "antigravity":
      return "Antigravity 的 MCP 配置文件";
    case "cursor":
      return "Cursor 的 MCP 配置（Settings → MCP / mcp.json）";
    case "generic":
      return "本地 Streamable HTTP MCP 配置文件";
  }
}

function buildCollaborationBrief(
  language: Language,
  preset: ClientPreset,
  endpoint: string,
  token: string,
): string {
  const snippet = buildMcpSnippet(preset, endpoint, token);
  const langTag = preset === "codex" ? "toml" : "json";
  const targetHint = presetTargetConfigHint(language, preset);

  if (language === "en") {
    return [
      "Please configure the local `muselink` MCP server for me and follow the collaboration rules below when picking up tasks from Muse.",
      "",
      "## 1. Configure Local MCP (loopback only)",
      `- Target config: ${targetHint}`,
      `- Endpoint: ${endpoint}`,
      `- Auth header: Authorization: Bearer ${token}`,
      "- Add or update the `muselink` server entry without overwriting other existing MCP servers. If a reload or restart is needed for the new MCP tools to appear, tell me after saving the config.",
      "",
      `\`\`\`${langTag}`,
      snippet,
      "```",
      "",
      "## 2. MuseLink Collaboration Rules",
      "1. Call `muselink_list_tasks` to find approved `queued` tasks.",
      "2. Call `muselink_claim_task` with your `worker_kind`, unique `worker_id`, and `worker_name`.",
      "3. Make code changes strictly inside `effective_cwd`, and place non-code deliverables (reports, screenshots, logs) inside `handoff_dir` so the Git tree stays clean.",
      "4. Respect boundaries: never touch `.git/hooks`, `.git/config`, user credentials, or `out_of_scope` paths.",
      "5. If `require_plan_review` is true, inspect code read-only first, call `muselink_submit_plan`, and wait via `muselink_poll_reply` until approved.",
      "6. If requirements are ambiguous, pause and call `muselink_ask_clarification` instead of guessing; order `options` from most to least recommended and optionally set `recommended_index`.",
      "7. Use `muselink_post_update` to report milestones or answer steering notes, and if you hit quota/context limits mid-task, call `muselink_release_task` so the next Agent inherits your preserved worktree cleanly.",
      "8. Run verification commands and finish with `muselink_submit_result` including checklist statuses and exit codes.",
      "9. To send reports or deliverables back to Muse proactively, call `muselink_list_muses` and `muselink_handoff_to_muse`.",
    ].join("\n");
  }

  if (language === "ja") {
    return [
      "ローカルの `muselink` MCP サーバーを設定し、今後 Muse からのタスクを引き受ける際は以下のルールに従ってください。",
      "",
      "## 1. ローカル MCP の設定（ローカルループバック専用）",
      `- 設定先: ${targetHint}`,
      `- エンドポイント: ${endpoint}`,
      `- 認証ヘッダー: Authorization: Bearer ${token}`,
      "- 既存の他 MCP サーバー設定を上書きせず `muselink` を追加または更新してください。反映に再読み込みや再起動が必要な場合は保存後に私へ案内してください。",
      "",
      `\`\`\`${langTag}`,
      snippet,
      "```",
      "",
      "## 2. MuseLink 連携ルール",
      "1. `muselink_list_tasks` で承認済みの `queued` タスクを確認します。",
      "2. `worker_kind`・一意な `worker_id`・`worker_name` を指定して `muselink_claim_task` を呼び出します。",
      "3. コード変更は `effective_cwd` 内のみで行い、レポート・スクリーンショット・ログ等の成果物は Git を汚さないよう `handoff_dir` に保存します。",
      "4. `.git/hooks`・`.git/config`・認証情報・`out_of_scope` パスには触れないでください。",
      "5. `require_plan_review` が true の場合、まず読み取り専用で調査して `muselink_submit_plan` を提出し、`muselink_poll_reply` で承認を待ちます。",
      "6. 要件が曖昧な場合は推測せず `muselink_ask_clarification` で確認します。選択肢を出す場合はおすすめ順に並べ、必要に応じて `recommended_index` を指定してください。",
      "7. 進捗共有や追加指示への応答には `muselink_post_update` を使い、利用上限や中断時は `muselink_release_task` で途中作業の Worktree を保ったまま引き継ぎます。",
      "8. 検証コマンドを実行し、チェックリスト結果と終了コードを添えて `muselink_submit_result` で完了報告します。",
      "9. ローカルから Muse へ成果物を送る場合は `muselink_list_muses` と `muselink_handoff_to_muse` を使用します。",
    ].join("\n");
  }

  if (language === "ko") {
    return [
      "로컬 `muselink` MCP 서버를 설정해 주시고, 앞으로 Muse가 전달한 작업을 수행할 때 아래 협업 규칙을 따라 주세요.",
      "",
      "## 1. 로컬 MCP 설정(로컬 루프백 전용)",
      `- 설정 위치: ${targetHint}`,
      `- 엔드포인트: ${endpoint}`,
      `- 인증 헤더: Authorization: Bearer ${token}`,
      "- 기존 다른 MCP 서버 설정을 덮어쓰지 말고 `muselink` 항목만 추가하거나 갱신해 주세요. 적용을 위해 새로고침이나 재시작이 필요하면 저장 후 알려 주세요.",
      "",
      `\`\`\`${langTag}`,
      snippet,
      "```",
      "",
      "## 2. MuseLink 협업 규칙",
      "1. `muselink_list_tasks`로 승인된 `queued` 작업을 조회합니다.",
      "2. `worker_kind`, 고유한 `worker_id`, `worker_name`을 지정해 `muselink_claim_task`를 호출합니다.",
      "3. 코드 수정은 반드시 `effective_cwd` 안에서만 수행하고, 보고서·스크린샷·로그 등 비코드 산출물은 Git 트리를 오염시키지 않도록 `handoff_dir`에 저장합니다.",
      "4. `.git/hooks`, `.git/config`, 사용자 자격 증명 및 `out_of_scope` 경로는 건드리지 마세요.",
      "5. `require_plan_review`가 true이면 먼저 읽기 전용으로 분석한 뒤 `muselink_submit_plan`을 제출하고 `muselink_poll_reply`로 승인을 기다립니다.",
      "6. 요구사항이 모호하면 추측하지 말고 `muselink_ask_clarification`으로 질문합니다. 선택지를 제시할 때는 추천 순으로 정렬하고 필요하면 `recommended_index`를 지정해 주세요.",
      "7. 진행 상황 공유나 추가 지시 응답에는 `muselink_post_update`를 사용하고, 한도 도달이나 중단 시에는 `muselink_release_task`로 Worktree 변경분을 유지한 채 다음 Agent에게 인계합니다.",
      "8. 검증 명령을 실행한 뒤 체크리스트 상태와 종료 코드를 포함해 `muselink_submit_result`로 결과를 제출합니다.",
      "9. 로컬에서 Muse로 보고서나 산출물을 보낼 때는 `muselink_list_muses`와 `muselink_handoff_to_muse`를 사용합니다.",
    ].join("\n");
  }

  return [
    "请帮我把本机 `muselink` MCP 服务配置好；之后当我让你承接 Muse 派发的任务时，请按以下协作规范执行。",
    "",
    "## 1. 配置本机 MCP（仅 127.0.0.1 本机访问）",
    `- 配置位置：${targetHint}`,
    `- 服务地址：${endpoint}`,
    `- 认证请求头：Authorization: Bearer ${token}`,
    "- 请新增或更新 `muselink` 这一项配置，不要覆盖我已有的其他 MCP 服务；如果生效需要重载或重启，请在保存后提醒我。",
    "",
    `\`\`\`${langTag}`,
    snippet,
    "```",
    "",
    "## 2. MuseLink 协作规范",
    "1. 先调用 `muselink_list_tasks` 查看已放行的 `queued` 任务。",
    "2. 调用 `muselink_claim_task`（传入 `worker_kind`、唯一 `worker_id` 与 `worker_name`）认领任务。",
    "3. 代码改动严格限制在 `effective_cwd` 内；报告、截图、日志等非代码交付件请放入 `handoff_dir`，不要污染 Git 工作区。",
    "4. 严守边界：绝不修改 `.git/hooks`、`.git/config`、本机凭证或 `out_of_scope` 明确排除的路径。",
    "5. 若 `require_plan_review` 为 true，先只读调研并调用 `muselink_submit_plan` 提交方案，再通过 `muselink_poll_reply` 等待批准后动手。",
    "6. 需求不明确时不要猜测，直接调用 `muselink_ask_clarification` 暂停追问；提供选项时按推荐程度从高到低排序，并可通过 `recommended_index` 标出推荐项。",
    "7. 过程中可用 `muselink_post_update` 同步进度或回应补充指示；若遇到限额/上下文不足需要交棒，调用 `muselink_release_task` 保留独立副本现场供下任无缝接手。",
    "8. 完成后运行验证命令，并调用 `muselink_submit_result` 提交验收清单状态与命令退出码。",
    "9. 如需主动向 Muse 回传材料或交接件，调用 `muselink_list_muses` 与 `muselink_handoff_to_muse`。",
  ].join("\n");
}

export function LocalMcpPage({
  bridge,
  snapshot,
  confirm,
  onManageTokens,
  onOpenRemoteApproval,
}: {
  bridge: BridgeModel;
  snapshot: Snapshot;
  confirm: (value: Confirmation) => void;
  onManageTokens?: () => void;
  onOpenTasks?: () => void;
  onOpenRemoteApproval?: () => void;
}) {
  const { language, t, diagnostic } = useLanguage();
  const tasksSnap = snapshot.agent_tasks;
  const enabled = Boolean(tasksSnap?.enabled);
  const running = Boolean(tasksSnap?.mcp_running);
  const endpoint = tasksSnap?.mcp_endpoint ?? "http://127.0.0.1:18796/mcp";
  const defaultMode: WorkspaceMode = tasksSnap?.default_workspace_mode ?? "managed_worktree";
  const inboxMode: AgentTaskInboxMode = tasksSnap?.inbox_mode ?? "strict_approval";
  const cliRunner = snapshot.cli_runner;
  const detectedCliTools = cliRunner?.detected_tools ?? [];
  const availableCliTools = detectedCliTools.filter((item) => item.available);
  const autoRunEnabled = Boolean(cliRunner?.auto_run_enabled);
  const autoRunTool: LocalCliTool | null = cliRunner?.auto_run_tool ?? null;
  const allowedAutoTools: LocalCliTool[] = cliRunner?.allowed_auto_tools ?? [];
  const allowedAutoToolSet = new Set<LocalCliTool>(allowedAutoTools);
  const hasAvailableAllowedTool = availableCliTools.some((item) => allowedAutoToolSet.has(item.tool));
  const cliPermissionMode: CliPermissionMode = cliRunner?.permission_mode ?? "workspace_auto";
  const isWindows = snapshot.platform === "windows";
  const hasBrokenCustomCliPath = detectedCliTools.some((item) => Boolean(item.custom_path_error));
  const hasAnyCustomCliPath = detectedCliTools.some((item) => Boolean(item.custom_path));
  const busy = Boolean(bridge.busy);

  const eligibleMuseCount = (snapshot.agent_tokens ?? []).filter(
    (tok) => tok.enabled && tok.effective_agent_tasks,
  ).length;

  const [preset, setPreset] = useState<ClientPreset>("claude");
  const [mcpConfig, setMcpConfig] = useState<LocalMcpConfigView | null>(null);
  const [copiedKind, setCopiedKind] = useState<"config" | "brief" | "cli" | null>(null);
  const [customPathsOpen, setCustomPathsOpen] = useState<boolean>(hasBrokenCustomCliPath);
  const savedPathsMap: Partial<Record<LocalCliTool, string>> = {};
  for (const item of detectedCliTools) {
    savedPathsMap[item.tool] = item.custom_path ?? "";
  }
  const savedPathsKey = detectedCliTools
    .map((item) => `${item.tool}:${item.custom_path ?? ""}`)
    .join("|");
  const [pathDrafts, setPathDrafts] = useState<Partial<Record<LocalCliTool, string>>>(savedPathsMap);
  const prevSavedPathsRef = useRef<Partial<Record<LocalCliTool, string>>>(savedPathsMap);
  const [savingTool, setSavingTool] = useState<LocalCliTool | null>(null);
  const [pickingTool, setPickingTool] = useState<LocalCliTool | null>(null);
  const [toolErrors, setToolErrors] = useState<Partial<Record<LocalCliTool, string | null>>>({});

  useEffect(() => {
    const prev = prevSavedPathsRef.current;
    let changed = false;
    const nextSaved: Partial<Record<LocalCliTool, string>> = {};
    for (const item of detectedCliTools) {
      const val = item.custom_path ?? "";
      nextSaved[item.tool] = val;
      if ((prev[item.tool] ?? "") !== val) {
        changed = true;
      }
    }
    if (changed) {
      setPathDrafts((current) => {
        const updated: Partial<Record<LocalCliTool, string>> = { ...current };
        for (const [toolKey, val] of Object.entries(nextSaved) as [LocalCliTool, string][]) {
          if ((prev[toolKey] ?? "") !== val) {
            updated[toolKey] = val;
          }
        }
        return updated;
      });
      prevSavedPathsRef.current = nextSaved;
    }
  }, [savedPathsKey]);

  useEffect(() => {
    if (hasBrokenCustomCliPath) {
      setCustomPathsOpen(true);
    }
  }, [hasBrokenCustomCliPath]);

  useEffect(() => {
    if (!enabled || !isTauri()) {
      return;
    }
    let cancelled = false;
    void invoke<LocalMcpConfigView>("get_local_mcp_config")
      .then((cfg) => {
        if (!cancelled) setMcpConfig(cfg);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [enabled, running, tasksSnap?.mcp_port, tasksSnap?.mcp_token_hint]);

  const toggleEnabled = (next: boolean) => {
    void bridge.run(
      next ? t("正在开启本机 Agent 协作（MCP）") : t("正在关闭本机 Agent 协作（MCP）"),
      "set_agent_tasks_enabled",
      { enabled: next },
      next ? t("已开启本机 Agent 协作（MCP）") : t("已关闭本机 Agent 协作（MCP）"),
    );
  };

  const changeWorkspaceMode = (mode: WorkspaceMode) => {
    void bridge.run(
      t("正在保存代码改动工作区设置"),
      "set_agent_task_workspace_mode",
      { mode },
      t("代码改动工作区设置已保存"),
    );
  };

  const changeInboxMode = (mode: AgentTaskInboxMode) => {
    void bridge.run(
      t("正在保存任务确认方式"),
      "set_agent_task_inbox_mode",
      { mode },
      t("任务确认方式已保存"),
    );
  };

  const updateCliSettings = (
    nextEnabled: boolean,
    nextTool: LocalCliTool | null,
    nextPermission: CliPermissionMode,
  ) => {
    void bridge.run(
      t("正在保存自动执行设置"),
      "set_agent_task_cli_settings",
      {
        autoRunEnabled: nextEnabled,
        autoRunTool: nextTool,
        permissionMode: nextPermission,
      },
      t("自动执行设置已保存"),
    );
  };

  const toggleAllowedAutoTool = (tool: LocalCliTool) => {
    const next = new Set(allowedAutoToolSet);
    if (next.has(tool)) {
      next.delete(tool);
    } else {
      next.add(tool);
    }
    const ordered = detectedCliTools
      .map((item) => item.tool)
      .filter((id) => next.has(id));
    void bridge.run(
      t("正在保存允许自动执行的工具"),
      "set_agent_task_allowed_auto_tools",
      { tools: ordered },
      t("允许自动执行的工具已保存"),
    );
  };

  const [modelRefresh, setModelRefresh] = useState(0);
  const [pendingExposedBySlug, setPendingExposedBySlug] = useState<Record<string, boolean>>({});
  const [mutatingExposedSlug, setMutatingExposedSlug] = useState<string | null>(null);
  const refreshCliTools = () => {
    void bridge.run(
      t("正在检测本机工具"),
      "refresh_local_cli_tools",
      undefined,
      t("已完成本机工具检测"),
    ).then(result => { if (result.ok) setModelRefresh(n => n + 1); });
  };

  const pickCliExecutable = async (tool: LocalCliTool) => {
    if (!isTauri() || busy || savingTool !== null || pickingTool !== null) return;
    setPickingTool(tool);
    try {
      const picked = await invoke<string | null>("pick_executable", {
        kind: cliToolMeta(tool).pickerKind,
      });
      if (picked) {
        setPathDrafts((prev) => ({ ...prev, [tool]: picked }));
        setToolErrors((prev) => ({ ...prev, [tool]: null }));
      }
    } catch (err) {
      setToolErrors((prev) => ({
        ...prev,
        [tool]: diagnostic(err instanceof Error ? err.message : String(err)),
      }));
    } finally {
      setPickingTool(null);
    }
  };

  const saveCliPath = async (tool: LocalCliTool, label: string) => {
    const draft = (pathDrafts[tool] ?? "").trim();
    if (!draft) {
      setToolErrors((prev) => ({ ...prev, [tool]: t("请先填写或选择可执行文件路径。") }));
      return;
    }
    setSavingTool(tool);
    setToolErrors((prev) => ({ ...prev, [tool]: null }));
    try {
      const res = await bridge.run(
        t("正在验证并保存命令行路径"),
        "set_agent_task_cli_path",
        { tool, path: draft },
        t("已保存 {0} 自定义路径", label),
        false,
      );
      if (!res.ok) {
        setToolErrors((prev) => ({ ...prev, [tool]: diagnostic(res.error) }));
      }
    } finally {
      setSavingTool(null);
    }
  };

  const clearCliPath = async (tool: LocalCliTool, label: string) => {
    setSavingTool(tool);
    setToolErrors((prev) => ({ ...prev, [tool]: null }));
    try {
      const res = await bridge.run(
        t("正在恢复自动检测"),
        "set_agent_task_cli_path",
        { tool, path: null },
        t("已恢复 {0} 自动检测", label),
        false,
      );
      if (res.ok) {
        setPathDrafts((prev) => ({ ...prev, [tool]: "" }));
      } else {
        setToolErrors((prev) => ({ ...prev, [tool]: diagnostic(res.error) }));
      }
    } finally {
      setSavingTool(null);
    }
  };

  const rotateToken = () => {
    confirm({
      title: t("重置本地连接密钥？"),
      description: t("旧的本地连接密钥将立即失效，已在本机 Agent 客户端中保存的配置需同步更新。"),
      action: t("重置密钥"),
      variant: "warning",
      execute: async () => {
        const res = await bridge.run<LocalMcpConfigView>(
          t("正在重置本地连接密钥"),
          "rotate_local_mcp_token",
          undefined,
          t("本地连接密钥已重置"),
        );
        if (res.ok) setMcpConfig(res.data);
        return res.ok;
      },
    });
  };

  const copyWithFreshConfig = async (kind: "config" | "brief" | "cli") => {
    try {
      let cfg = mcpConfig;
      if (!cfg && isTauri()) {
        cfg = await invoke<LocalMcpConfigView>("get_local_mcp_config");
        setMcpConfig(cfg);
      }
      const resolvedEndpoint = cfg?.endpoint ?? endpoint;
      if (!cfg?.token) {
        toast.error(t("本地 MCP 尚未就绪，请稍后重试。"));
        return;
      }
      const text =
        kind === "config"
          ? buildMcpSnippet(preset, resolvedEndpoint, cfg.token)
          : kind === "cli"
            ? (buildCliAddCommand(preset, resolvedEndpoint, cfg.token) ??
              buildMcpSnippet(preset, resolvedEndpoint, cfg.token))
            : buildCollaborationBrief(language, preset, resolvedEndpoint, cfg.token);
      await navigator.clipboard.writeText(text);
      setCopiedKind(kind);
      toast.success(
        kind === "config"
          ? t("配置已复制")
          : kind === "cli"
            ? t("CLI 安装命令已复制")
            : t("配置说明已复制，可直接发给本机 Agent 自动配置"),
      );
      window.setTimeout(() => setCopiedKind((prev) => (prev === kind ? null : prev)), 2200);
    } catch (err) {
      toast.error(diagnostic(err instanceof Error ? err.message : String(err)));
    }
  };

  const previewEndpoint = mcpConfig?.endpoint ?? endpoint;
  const maskedSnippet = buildMcpSnippet(
    preset,
    previewEndpoint,
    tasksSnap?.mcp_token_hint ?? "mcp_***",
  );
  const hasCliCommand = Boolean(buildCliAddCommand(preset, previewEndpoint, "token"));
  const lastAuthErrAt = tasksSnap?.mcp_last_auth_error_at ?? null;
  const connectedClients = tasksSnap?.mcp_clients ?? [];
  const discoveredClients = tasksSnap?.discovered_mcp_clients ?? [];
  const serverNowMs = snapshot.server_now_ms || Date.now();
  const toggleCustomClientExposed = async (slug: string, clientName: string, exposed: boolean) => {
    if (mutatingExposedSlug !== null) return;
    const successText = exposed
      ? t("已向 Muse 公开 {0}", clientName)
      : t("已停止向 Muse 公开 {0}", clientName);
    if (!isTauri()) {
      await bridge.run(
        t("正在更新客户端公开设置"),
        "set_custom_mcp_worker_exposed",
        { slug, exposed },
        successText,
      );
      return;
    }
    setMutatingExposedSlug(slug);
    setPendingExposedBySlug((prev) => ({ ...prev, [slug]: exposed }));
    try {
      await invoke("set_custom_mcp_worker_exposed", { slug, exposed });
      await bridge.refresh();
      toast.success(successText);
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      toast.error(diagnostic(message));
    } finally {
      setMutatingExposedSlug(null);
      setPendingExposedBySlug((prev) => {
        const next = { ...prev };
        delete next[slug];
        return next;
      });
    }
  };
  const isClientRecentlyActive = (iso: string) => {
    const ts = Date.parse(iso);
    return Number.isFinite(ts) && serverNowMs - ts <= 15 * 60 * 1000;
  };

  const removeConnectedClient = (clientId: string) => {
    void bridge.run(
      t("正在移除记录"),
      "remove_mcp_client",
      { clientId },
      undefined,
    );
  };

  const clearConnectedClients = () => {
    void bridge.run(
      t("正在清空接入记录"),
      "clear_mcp_clients",
      undefined,
      t("已清空本机 Agent 接入记录"),
    );
  };

  return (
    <div className="page-stack">
      {enabled && eligibleMuseCount === 0 ? (
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-status-warning/45 bg-banner-sandbox-bg/30 px-4 py-3 text-xs">
          <div className="flex items-center gap-2 text-status-warning">
            <KeyRound className="size-4 shrink-0" />
            <span>{t("暂无具备本地读写权限的 Muse 令牌，请在「权限」与「连接」页完成基础授权。")}</span>
          </div>
          {onManageTokens ? (
            <Button size="sm" variant="outline" onClick={onManageTokens}>
              {t("前往连接页")}
              <ArrowRight data-icon="inline-end" className="size-3.5" />
            </Button>
          ) : null}
        </div>
      ) : null}

      {/* 顶部总览与总开关卡片 */}
      <Card>
        <CardHeader>
          <CardTitle>{t("本机 Agent 协作（MCP）")}</CardTitle>
          <CardDescription>
            {t("让 Muse 把任务交给本机的其他 Agent，并回传改动结果与交接文件。仅本机可连，不经过公网。")}
          </CardDescription>
          <CardAction>
            <Switch
              aria-label={t("开启或关闭本机 Agent 协作（MCP）")}
              checked={enabled}
              disabled={busy}
              onCheckedChange={toggleEnabled}
            />
          </CardAction>
        </CardHeader>

        {enabled ? (
          <CardContent className="flex flex-col gap-5">
            {running && lastAuthErrAt ? (
              <div className="flex items-start gap-2 rounded-lg border border-status-warning/45 bg-banner-sandbox-bg/30 px-3.5 py-2.5 text-xs text-status-warning">
                <AlertTriangle className="mt-0.5 size-4 shrink-0" />
                <span>
                  {t("检测到本机 Agent 使用了无效或旧版密钥（{0}），请重新复制下方配置并重载客户端。", formatTime(lastAuthErrAt, language))}
                </span>
              </div>
            ) : null}

            {/* 横向三步协作流程条 */}
            <div className="grid grid-cols-1 gap-4 rounded-lg border border-border bg-muted p-3 md:grid-cols-3">
              <div className="flex items-start gap-2">
                <span className="mt-0.5 inline-flex size-[18px] shrink-0 items-center justify-center rounded-full border border-link-accent text-[11px] leading-none font-medium text-link-accent tabular-nums">
                  1
                </span>
                <div className="flex min-w-0 flex-col gap-0.5">
                  <span className="text-xs font-medium text-foreground">{t("Muse 派发任务")}</span>
                  <span className="text-[11px] leading-snug text-muted-foreground">
                    {t("在聊天中让 Muse 整理需求并指派给本机")}
                  </span>
                </div>
              </div>
              <div className="flex items-start gap-2">
                <span className="mt-0.5 inline-flex size-[18px] shrink-0 items-center justify-center rounded-full border border-link-accent text-[11px] leading-none font-medium text-link-accent tabular-nums">
                  2
                </span>
                <div className="flex min-w-0 flex-col gap-0.5">
                  <span className="text-xs font-medium text-foreground">{t("在 MuseLink 确认")}</span>
                  <span className="text-[11px] leading-snug text-muted-foreground">
                    {t("核对信息后即可确认此任务")}
                  </span>
                </div>
              </div>
              <div className="flex items-start gap-2">
                <span className="mt-0.5 inline-flex size-[18px] shrink-0 items-center justify-center rounded-full border border-link-accent text-[11px] leading-none font-medium text-link-accent tabular-nums">
                  3
                </span>
                <div className="flex min-w-0 flex-col gap-0.5">
                  <span className="text-xs font-medium text-foreground">{t("本机 Agent 开始执行")}</span>
                  <span className="text-[11px] leading-snug text-muted-foreground">
                    {t("在本机 Agent 中说「接管 Muse 任务」")}
                  </span>
                </div>
              </div>
            </div>

            {/* 已接入的本机 Agent 实时列表 */}
            <div className="flex flex-col gap-2.5 border-t border-border pt-3.5">
              <div className="flex items-center justify-between gap-2">
                <span className="text-xs font-medium text-foreground">
                  {t("已接入的本机 Agent（{0}）", connectedClients.length)}
                </span>
                {connectedClients.length > 0 ? (
                  <Button
                    size="sm"
                    variant="ghost"
                    disabled={busy}
                    className="h-6 px-2 text-[11px] text-muted-foreground hover:text-foreground"
                    onClick={clearConnectedClients}
                  >
                    {t("清空记录")}
                  </Button>
                ) : null}
              </div>
              {connectedClients.length > 0 ? (
                <div className="grid grid-cols-1 gap-2 sm:grid-cols-2 lg:grid-cols-3">
                  {connectedClients.map((client) => {
                    const activeNow = isClientRecentlyActive(client.last_seen_at);
                    return (
                      <AppTooltip
                        key={client.client_id}
                        content={t("最近活跃 {0} · 调用 {1} 次", formatTime(client.last_seen_at, language), client.request_count)}
                      >
                        <div className="group/client flex items-center gap-2.5 rounded-[10px] border border-border bg-muted/20 px-3 py-2.5">
                          <AgentBrandLogo
                            workerKind={client.worker_kind}
                            workerName={client.name}
                            className="mx-1 size-6 text-foreground"
                          />
                          <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                            <div className="flex items-center gap-1.5">
                              <span
                                className={`size-1.5 shrink-0 rounded-full ${activeNow ? "bg-status-success" : "bg-muted-foreground/60"}`}
                                aria-hidden="true"
                              />
                              <span className="truncate text-xs font-medium text-foreground">
                                {client.name}
                              </span>
                              {client.version ? (
                                <span className="shrink-0 font-mono text-[10px] text-muted-foreground">
                                  v{client.version}
                                </span>
                              ) : null}
                            </div>
                            <span className="truncate text-[11px] text-muted-foreground tabular-nums">
                              {activeNow
                                ? t("最近活跃 {0}", formatTime(client.last_seen_at, language))
                                : t("历史记录 · {0}", formatTime(client.last_seen_at, language))}
                            </span>
                          </div>
                          <AppTooltip content={t("移除记录")}>
                            <button
                              type="button"
                              aria-label={t("移除 {0}", client.name)}
                              disabled={busy}
                              onClick={() => removeConnectedClient(client.client_id)}
                              className="inline-flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground/70 opacity-75 transition-colors hover:bg-accent hover:text-foreground group-hover/client:opacity-100 disabled:pointer-events-none disabled:opacity-40"
                            >
                              <X className="size-3.5" />
                            </button>
                          </AppTooltip>
                        </div>
                      </AppTooltip>
                    );
                  })}
                </div>
              ) : (
                <div className="rounded-lg border border-dashed border-border bg-muted/10 px-3.5 py-2.5 text-xs text-muted-foreground">
                  {t("暂未检测到本机 Agent 连入。完成下方配置并在任意支持 MCP 的本机 Agent 中触发一次工具加载后，这里会实时显示已连入的客户端。")}
                </div>
              )}
            </div>

            {discoveredClients.length > 0 ? (
              <div className="flex flex-col gap-2.5 border-t border-border pt-3.5">
                <div className="flex flex-col gap-0.5">
                  <span className="text-xs font-medium text-foreground">
                    {t("发现的其他本机 MCP 客户端（{0}）", discoveredClients.length)}
                  </span>
                  <p className="text-[11px] leading-snug text-muted-foreground">
                    {t("默认仅在本地可见；开启后 Muse 可将其作为可选执行工具，30 分钟未活跃自动隐藏。")}
                  </p>
                </div>
                <div className="flex flex-col divide-y divide-border/70 rounded-lg border border-border/80 bg-muted/15">
                  {discoveredClients.map((item) => {
                    const effectiveExposed =
                      item.slug in pendingExposedBySlug
                        ? pendingExposedBySlug[item.slug]
                        : item.exposed_to_muse;
                    const showDistinctSlug =
                      item.slug.trim().toLowerCase() !== item.client_name.trim().toLowerCase();
                    return (
                      <div
                        key={item.slug}
                        className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs"
                      >
                        <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
                          <span className="truncate font-medium text-foreground">{item.client_name}</span>
                          {item.version ? (
                            <span className="shrink-0 font-mono text-[10px] text-muted-foreground">
                              v{item.version}
                            </span>
                          ) : null}
                          {showDistinctSlug ? (
                            <span className="shrink-0 font-mono text-[10px] text-muted-foreground/80">
                              {item.slug}
                            </span>
                          ) : null}
                        </div>
                        <div className="flex shrink-0 items-center gap-2">
                          <span className="text-[11px] text-muted-foreground">{t("向 Muse 公开")}</span>
                          <Switch
                            aria-label={t("向 Muse 公开 {0}", item.client_name)}
                            checked={effectiveExposed}
                            disabled={busy || mutatingExposedSlug !== null}
                            onCheckedChange={(next) =>
                              void toggleCustomClientExposed(item.slug, item.client_name, next)
                            }
                          />
                        </div>
                      </div>
                    );
                  })}
                </div>
              </div>
            ) : null}
          </CardContent>
        ) : null}
      </Card>

      {enabled ? (
        <Card>
          <CardHeader>
              <CardTitle>{t("接入本机 Agent")}</CardTitle>
              <CardDescription>{presetInstallHint(t, preset)}</CardDescription>
            </CardHeader>
            <CardContent className="flex flex-col gap-4">
              <Tabs value={preset} onValueChange={(v) => setPreset(v as ClientPreset)}>
                <TabsList className="h-10 flex-wrap gap-0.5 rounded-[10px] p-[3px]">
                  <TabsTrigger value="claude" className="h-[33px] gap-1.5 rounded-md px-2.5 text-xs">
                    <AgentBrandLogo brand="claude" className="size-4" />
                    Claude
                  </TabsTrigger>
                  <TabsTrigger value="codex" className="h-[33px] gap-1.5 rounded-md px-2.5 text-xs">
                    <AgentBrandLogo brand="openai" className="size-4" />
                    Codex
                  </TabsTrigger>
                  <TabsTrigger value="antigravity" className="h-[33px] gap-1.5 rounded-md px-2.5 text-xs">
                    <AgentBrandLogo brand="antigravity" className="size-4" />
                    Antigravity
                  </TabsTrigger>
                  <TabsTrigger value="cursor" className="h-[33px] gap-1.5 rounded-md px-2.5 text-xs">
                    <AgentBrandLogo brand="cursor" className="size-4" />
                    Cursor
                  </TabsTrigger>
                  <TabsTrigger value="generic" className="h-[33px] rounded-md px-2.5 text-xs">
                    {t("其他")}
                  </TabsTrigger>
                </TabsList>
              </Tabs>

              <div className="flex flex-wrap items-center gap-2">
                <Button
                  size="sm"
                  className="h-9 px-3"
                  disabled={busy}
                  onClick={() => void copyWithFreshConfig("brief")}
                >
                  <CopyLabel
                    copied={copiedKind === "brief"}
                    icon={<Clipboard className="size-3.5 shrink-0" />}
                    label={t("复制配置说明")}
                    copiedLabel={t("已复制")}
                  />
                </Button>
                <Button
                  size="sm"
                  variant="outline"
                  className="h-9 px-3"
                  disabled={busy}
                  onClick={() => void copyWithFreshConfig("config")}
                >
                  <CopyLabel
                    copied={copiedKind === "config"}
                    icon={<Copy className="size-3.5 shrink-0" />}
                    label={t("复制配置")}
                    copiedLabel={t("已复制")}
                  />
                </Button>
                {hasCliCommand ? (
                  <Button
                    size="sm"
                    variant="outline"
                    className="h-9 px-3"
                    disabled={busy}
                    onClick={() => void copyWithFreshConfig("cli")}
                  >
                    <CopyLabel
                      copied={copiedKind === "cli"}
                      icon={<Terminal className="size-3.5 shrink-0" />}
                      label={t("复制 CLI 命令")}
                      copiedLabel={t("已复制")}
                    />
                  </Button>
                ) : null}
              </div>

              <div className="flex flex-col gap-1.5">
                <div className="relative">
                  <pre className="max-h-72 overflow-auto rounded-[10px] border bg-muted/45 p-3.5 pr-10 font-mono text-xs leading-relaxed text-muted-foreground">
                    {maskedSnippet}
                  </pre>
                  <Tooltip>
                    <TooltipTrigger asChild>
                      <button
                        type="button"
                        aria-label={t("复制配置")}
                        disabled={busy}
                        onClick={() => void copyWithFreshConfig("config")}
                        className="absolute top-2.5 right-2.5 inline-flex size-6 cursor-pointer items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline focus-visible:outline-ring disabled:pointer-events-none disabled:opacity-50"
                      >
                        {copiedKind === "config" ? (
                          <Check className="size-3.5 text-status-success" />
                        ) : (
                          <Copy className="size-3.5" />
                        )}
                      </button>
                    </TooltipTrigger>
                    <TooltipContent>
                      {copiedKind === "config" ? t("已复制") : t("复制配置")}
                    </TooltipContent>
                  </Tooltip>
                </div>
                <p className="text-caption text-muted-foreground">
                  {t("预览中已隐藏完整密钥，复制时会自动填入完整本地密钥。")}
                </p>
                {preset === "antigravity" ? (
                  <p className="text-caption text-muted-foreground">
                    {t(
                      "首次使用 agy 自动执行前，请先在终端运行一次 agy 完成账号登录，并执行上方 CLI 命令绑定本机 MCP（agy CLI 的 MCP 配置可能独立于 Antigravity 桌面端）。",
                    )}
                  </p>
                ) : null}
              </div>

              <Separator />

              <div className="flex flex-col gap-4">
                <div className="flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between sm:gap-4">
                  <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                    <label htmlFor="agent-task-inbox-mode" className="text-[13px] font-medium text-foreground">
                      {t("任务确认方式")}
                    </label>
                    <p className="text-xs leading-[18px] text-muted-foreground">
                      {t("控制 Muse 派发的新任务是否先经确认（桌面端或手机远程审批页均可放行）；设为直接接收后将直接进入待接取队列。")}
                      {inboxMode === "strict_approval" && !snapshot.remote_approval.enabled && onOpenRemoteApproval ? (
                        <>
                          {" "}
                          <button
                            type="button"
                            onClick={onOpenRemoteApproval}
                            className="inline cursor-pointer font-medium text-link-accent hover:underline"
                          >
                            {t("开启手机远程审批 →")}
                          </button>
                        </>
                      ) : null}
                    </p>
                  </div>
                  <Select
                    value={inboxMode}
                    disabled={busy}
                    onValueChange={(v) => changeInboxMode(v as AgentTaskInboxMode)}
                  >
                    <SelectTrigger id="agent-task-inbox-mode" className="w-full shrink-0 sm:w-[160px]">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectGroup>
                        <SelectItem value="strict_approval">{t("手动确认")}</SelectItem>
                        <SelectItem value="notify_direct">{t("直接接收")}</SelectItem>
                      </SelectGroup>
                    </SelectContent>
                  </Select>
                </div>

                <div className="flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between sm:gap-4">
                  <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                    <label htmlFor="agent-task-workspace-mode" className="text-[13px] font-medium text-foreground">
                      {t("代码改动工作区")}
                    </label>
                    <p className="text-xs leading-[18px] text-muted-foreground">
                      {t("在 Git 项目中建议启用独立副本，验收后再合并，避免影响你正在改的代码；非 Git 目录自动在原目录执行。")}
                    </p>
                  </div>
                  <Select
                    value={defaultMode}
                    disabled={busy}
                    onValueChange={(v) => changeWorkspaceMode(v as WorkspaceMode)}
                  >
                    <SelectTrigger id="agent-task-workspace-mode" className="w-full shrink-0 sm:w-[160px]">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectGroup>
                        <SelectItem value="managed_worktree">{t("独立副本")}</SelectItem>
                        <SelectItem value="inplace">{t("原目录修改")}</SelectItem>
                        <SelectItem value="external_worktree">{t("由 Agent 自行管理")}</SelectItem>
                      </SelectGroup>
                    </SelectContent>
                  </Select>
                </div>

                <Separator />

                {/* 任务确认后自动开始执行（Claude Code / Codex 命令行工具） */}
                <div className="flex flex-col gap-3">
                  <div className="flex items-start justify-between gap-4">
                    <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                      <label htmlFor="agent-task-auto-run" className="text-[13px] font-medium text-foreground">
                        {t("任务确认后自动开始执行")}
                      </label>
                      <p className="text-xs leading-[18px] text-muted-foreground">
                        {t("开启后，任务一经确认就会自动启动选定的本机工具接手，无需手动复制指令。")}
                      </p>
                    </div>
                    <Switch
                      id="agent-task-auto-run"
                      aria-label={t("任务确认后自动开始执行")}
                      checked={autoRunEnabled}
                      disabled={busy || (!autoRunEnabled && !hasAvailableAllowedTool)}
                      onCheckedChange={(checked) => {
                        updateCliSettings(checked, autoRunTool, cliPermissionMode);
                      }}
                    />
                  </div>
                  {!hasAvailableAllowedTool && (autoRunEnabled || availableCliTools.length > 0) ? (
                    <p className="text-xs leading-[18px] text-status-warning">
                      {autoRunEnabled
                        ? t("已开启自动执行，但尚未勾选任何当前可用的工具，任务将保持排队等待")
                        : t("请先在下方勾选至少一个可用工具，再开启自动执行")}
                    </p>
                  ) : null}

                  <div className="flex flex-col gap-2 rounded-lg border border-border/80 bg-muted/20 px-3 py-2 text-xs">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-3">
                        {detectedCliTools.length > 0 ? (
                          detectedCliTools.map((item) => {
                            const dotClass = item.available
                              ? "bg-status-success"
                              : item.custom_path_error
                                ? "bg-status-warning"
                                : "bg-muted-foreground/45";
                            const statusLabel = item.available
                              ? item.source === "custom"
                                ? t("可用 · 自定义")
                                : item.source === "editor_plugin"
                                  ? item.source_detail
                                    ? t("可用 · {0} 插件", item.source_detail)
                                    : t("可用 · 编辑器插件")
                                  : item.source === "desktop_app"
                                    ? t("可用 · 桌面版")
                                    : t("可用")
                              : item.custom_path_error
                                ? t("路径不可用")
                                : t("未安装");
                            const statusTip =
                              item.source === "editor_plugin" || item.source === "desktop_app"
                                ? [
                                    item.source_detail ? item.source_detail : null,
                                    item.executable ? t("当前使用：{0}", item.executable) : null,
                                    t("安装独立 CLI 后会自动优先使用，点击也可直接指定自定义 CLI 路径"),
                                  ]
                                    .filter(Boolean)
                                    .join(" · ")
                                : item.executable
                                  ? t("当前使用：{0}", item.executable)
                                  : item.custom_path_error
                                    ? item.custom_path_error
                                    : t("点击可手动指定 {0} 命令行路径", item.label);
                            return (
                              <AppTooltip key={item.tool} content={statusTip} className="max-w-sm break-all">
                                <button
                                  type="button"
                                  disabled={busy}
                                  onClick={() => setCustomPathsOpen(true)}
                                  className="inline-flex cursor-pointer items-center gap-1.5 rounded px-1 py-0.5 text-muted-foreground transition-colors hover:bg-accent/60 hover:text-foreground disabled:pointer-events-none"
                                >
                                  <span
                                    className={`size-1.5 rounded-full ${dotClass}`}
                                    aria-hidden="true"
                                  />
                                  <span className={item.available ? "text-foreground" : "text-muted-foreground"}>
                                    {item.label}
                                  </span>
                                  <span
                                    className={`text-[11px] ${
                                      item.custom_path_error ? "text-status-warning" : "opacity-75"
                                    }`}
                                  >
                                    {statusLabel}
                                  </span>
                                </button>
                              </AppTooltip>
                            );
                          })
                        ) : (
                          <span className="text-muted-foreground">
                            {t("需先在本机安装 Claude Code、Codex 或 Antigravity（agy）命令行工具，才支持自动拉起执行。")}
                          </span>
                        )}
                      </div>
                      <div className="flex items-center gap-1">
                        {detectedCliTools.length > 0 ? (
                          <Button
                            size="sm"
                            variant="ghost"
                            className="h-6 px-2 text-[11px] text-muted-foreground hover:text-foreground"
                            disabled={busy}
                            onClick={() => setCustomPathsOpen((open) => !open)}
                          >
                            {t("自定义路径")}
                            {hasAnyCustomCliPath ? (
                              <span
                                className={`ml-1 size-1.5 rounded-full ${
                                  hasBrokenCustomCliPath ? "bg-status-warning" : "bg-status-success"
                                }`}
                                aria-hidden="true"
                              />
                            ) : null}
                            {customPathsOpen ? (
                              <ChevronUp data-icon="inline-end" className="size-3" />
                            ) : (
                              <ChevronDown data-icon="inline-end" className="size-3" />
                            )}
                          </Button>
                        ) : null}
                        <Button
                          size="sm"
                          variant="ghost"
                          className="h-6 px-2 text-[11px] text-muted-foreground hover:text-foreground"
                          disabled={busy}
                          onClick={refreshCliTools}
                        >
                          <RefreshCw data-icon="inline-start" className="size-3" />
                          {t("重新检测")}
                        </Button>
                      </div>
                    </div>

                    {customPathsOpen && detectedCliTools.length > 0 ? (
                      <div className="flex flex-col gap-2 border-t border-border/60 pt-2.5">
                        <p className="text-[11px] leading-relaxed text-muted-foreground">
                          {t("自动检测优先使用独立 CLI；便携版、未加入 PATH 或需切换来源时可在此手动指定路径。")}
                        </p>
                        <div className="flex flex-col divide-y divide-border/60">
                          {detectedCliTools.map((item) => {
                            const savedCustom = item.custom_path ?? "";
                            const draft = pathDrafts[item.tool] ?? "";
                            const trimmedDraft = draft.trim();
                            const isSavingThis = savingTool === item.tool;
                            const isPickingThis = pickingTool === item.tool;
                            const isBusyThis = busy || savingTool !== null || isPickingThis;
                            const inlineError = toolErrors[item.tool] ?? item.custom_path_error ?? null;
                            const meta = cliToolMeta(item.tool);
                            const examplePath = isWindows
                              ? meta.windowsPlaceholder
                              : meta.unixPlaceholder;
                            const toolHint =
                              item.tool === "claude"
                                ? t("安装独立 Claude Code CLI 后会自动优先使用；如需跳过 VS Code / Cursor 插件，可直接在此指定独立 claude.exe / claude.cmd（指定后不再读取编辑器插件设置）。")
                                : item.tool === "codex"
                                  ? t("自动检测优先使用独立 CLI，也会识别标准安装位置的 Codex Desktop 内置程序；便携包或自定义位置可指向 resources\\codex.exe。")
                                  : t(
                                      "请指向底层 agy 命令行程序而非 Antigravity 桌面端（Windows 默认通常位于 %LOCALAPPDATA%\\agy\\bin\\agy.exe，macOS/Linux 通常位于 ~/.local/bin/agy）。",
                                    );
                            return (
                              <div
                                key={item.tool}
                                className="flex flex-col gap-2 py-2.5 first:pt-1 last:pb-0.5"
                              >
                                <div className="flex min-w-0 items-center gap-1.5">
                                  <AgentBrandLogo brand={meta.brand} className="size-3.5" />
                                  <span className="text-xs font-medium text-foreground">
                                    {item.label}
                                  </span>
                                  {item.custom_path_error ? (
                                    <Badge variant="warning" className="h-[18px] px-1.5 py-0 text-[10px]">
                                      {t("路径不可用")}
                                    </Badge>
                                  ) : item.source === "custom" ? (
                                    <Badge variant="outline" className="h-[18px] px-1.5 py-0 text-[10px]">
                                      {t("自定义路径")}
                                    </Badge>
                                  ) : item.source === "editor_plugin" ? (
                                    <Badge variant="secondary" className="h-[18px] px-1.5 py-0 text-[10px] font-normal">
                                      {item.source_detail
                                        ? t("{0} 插件", item.source_detail)
                                        : t("编辑器插件")}
                                    </Badge>
                                  ) : item.source === "desktop_app" ? (
                                    <Badge variant="secondary" className="h-[18px] px-1.5 py-0 text-[10px] font-normal">
                                      {item.source_detail ?? t("桌面版")}
                                    </Badge>
                                  ) : item.available ? (
                                    <Badge variant="secondary" className="h-[18px] px-1.5 py-0 text-[10px] font-normal">
                                      {t("自动检测")}
                                    </Badge>
                                  ) : null}
                                  <AppTooltip content={toolHint} side="top" align="start" className="max-w-72 leading-relaxed">
                                    <span
                                      tabIndex={0}
                                      aria-label={toolHint}
                                      className="inline-flex size-4 cursor-help items-center justify-center rounded text-muted-foreground/75 transition-colors hover:text-foreground focus-visible:outline focus-visible:outline-ring"
                                    >
                                      <Info className="size-3" />
                                    </span>
                                  </AppTooltip>
                                </div>

                                <div className="flex flex-col gap-1.5 sm:flex-row sm:items-center">
                                  <AppTooltip
                                    content={!draft && item.executable ? item.executable : undefined}
                                    side="top"
                                    align="start"
                                    className="max-w-sm break-all"
                                  >
                                    <span className="flex w-full min-w-0 flex-1">
                                      <Input
                                        value={draft}
                                        disabled={isBusyThis}
                                        placeholder={item.executable ?? examplePath}
                                        className="h-8 flex-1 bg-background/60 font-mono text-xs"
                                        onChange={(e) => {
                                          const next = e.target.value;
                                          setPathDrafts((prev) => ({ ...prev, [item.tool]: next }));
                                          if (toolErrors[item.tool]) {
                                            setToolErrors((prev) => ({ ...prev, [item.tool]: null }));
                                          }
                                        }}
                                      />
                                    </span>
                                  </AppTooltip>
                                  <div className="flex shrink-0 flex-wrap items-center gap-1.5">
                                    <Button
                                      type="button"
                                      size="sm"
                                      variant="outline"
                                      className="h-8 px-2.5 text-xs"
                                      disabled={isBusyThis}
                                      onClick={() => void pickCliExecutable(item.tool)}
                                    >
                                      <FolderOpen data-icon="inline-start" className="size-3.5" />
                                      {t("选择文件")}
                                    </Button>
                                    <Button
                                      type="button"
                                      size="sm"
                                      className="h-8 px-2.5 text-xs"
                                      disabled={
                                        isBusyThis ||
                                        !trimmedDraft ||
                                        (trimmedDraft === savedCustom && !item.custom_path_error)
                                      }
                                      onClick={() => void saveCliPath(item.tool, item.label)}
                                    >
                                      {isSavingThis ? t("验证中…") : t("保存并验证")}
                                    </Button>
                                    {savedCustom ? (
                                      <Button
                                        type="button"
                                        size="sm"
                                        variant="ghost"
                                        className="h-8 px-2 text-xs text-muted-foreground hover:text-foreground"
                                        disabled={isBusyThis}
                                        onClick={() => void clearCliPath(item.tool, item.label)}
                                      >
                                        {t("恢复自动检测")}
                                      </Button>
                                    ) : null}
                                  </div>
                                </div>

                                {inlineError ? (
                                  <p className="flex items-start gap-1.5 text-[11px] leading-relaxed text-status-warning">
                                    <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
                                    <span>{inlineError}</span>
                                  </p>
                                ) : null}
                              </div>
                            );
                          })}
                        </div>
                      </div>
                    ) : null}
                  </div>

                  {availableCliTools.length > 0 || allowedAutoTools.length > 0 ? (
                    <div className="flex flex-col gap-3 pt-0.5">
                      <div className="flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between sm:gap-4">
                        <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                          <span className="text-[13px] font-medium text-foreground">
                            {t("允许自动执行的工具")}
                          </span>
                          <p className="text-xs leading-[18px] text-muted-foreground">
                            {t("仅勾选的内置工具可被后台自动拉起；支持勾选多个配合任务指定执行工具。")}
                          </p>
                        </div>
                        <div
                          role="group"
                          aria-label={t("允许自动执行的工具")}
                          className="flex flex-wrap items-center gap-1.5 sm:justify-end"
                        >
                          {detectedCliTools.map((item) => {
                            const checked = allowedAutoToolSet.has(item.tool);
                            const disabled = busy || (!checked && !item.available);
                            return (
                              <button
                                key={item.tool}
                                type="button"
                                aria-pressed={checked}
                                disabled={disabled}
                                onClick={() => toggleAllowedAutoTool(item.tool)}
                                className={
                                  checked
                                    ? "inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-md border border-foreground/30 bg-accent px-2.5 text-xs font-medium text-foreground transition-colors focus-visible:outline focus-visible:outline-ring disabled:pointer-events-none disabled:opacity-45"
                                    : "inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-md border border-border/80 bg-background/50 px-2.5 text-xs text-muted-foreground transition-colors hover:bg-accent/50 hover:text-foreground focus-visible:outline focus-visible:outline-ring disabled:pointer-events-none disabled:opacity-45"
                                }
                              >
                                <AgentBrandLogo brand={cliToolMeta(item.tool).brand} className="size-3.5 shrink-0" />
                                <span>{item.label}</span>
                                {checked ? <Check className="size-3 shrink-0 text-foreground" /> : null}
                              </button>
                            );
                          })}
                        </div>
                      </div>

                      <div className="flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between sm:gap-4">
                        <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                          <label htmlFor="agent-task-cli-tool" className="text-[13px] font-medium text-foreground">
                            {t("默认执行工具")}
                          </label>
                          <p className="text-xs leading-[18px] text-muted-foreground">
                            {t("任务未指定执行工具时优先使用的本机命令行工具；也可设为仅按任务指定执行。")}
                          </p>
                          {autoRunTool && !allowedAutoToolSet.has(autoRunTool) ? (
                            <p className="text-[11px] leading-snug text-status-warning">
                              {t("当前默认工具未勾选允许自动执行，未定向任务将保持排队等待")}
                            </p>
                          ) : null}
                        </div>
                        <Select
                          value={autoRunTool ?? "__none__"}
                          disabled={busy}
                          onValueChange={(v) =>
                            updateCliSettings(
                              autoRunEnabled,
                              v === "__none__" ? null : (v as LocalCliTool),
                              cliPermissionMode,
                            )
                          }
                        >
                          <SelectTrigger id="agent-task-cli-tool" className="w-full shrink-0 sm:w-[190px]">
                            <SelectValue />
                          </SelectTrigger>
                          <SelectContent>
                            <SelectGroup>
                              <SelectItem value="__none__">{t("仅按任务指定")}</SelectItem>
                              {detectedCliTools.map((item) => (
                                <SelectItem key={item.tool} value={item.tool} disabled={!item.available}>
                                  {item.label}
                                </SelectItem>
                              ))}
                            </SelectGroup>
                          </SelectContent>
                        </Select>
                      </div>

                      {availableCliTools.length > 0 ? (
                        <ModelDefaults
                          bridge={bridge}
                          tools={availableCliTools}
                          primary={autoRunTool ?? availableCliTools[0]?.tool ?? null}
                          refresh={modelRefresh}
                        />
                      ) : null}

                      <div className="flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between sm:gap-4">
                        <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                          <label htmlFor="agent-task-cli-permission" className="text-[13px] font-medium text-foreground">
                            {t("运行权限")}
                          </label>
                          <p className="text-xs leading-[18px] text-muted-foreground">
                            {cliPermissionMode === "workspace_auto"
                              ? t("允许工具在本次任务的独立副本内直接改代码与跑验证，不会触碰原项目主分支。")
                              : t("沿用工具自身默认确认策略，后台无交互时可能因等待确认而停住。")}
                          </p>
                        </div>
                        <Select
                          value={cliPermissionMode}
                          disabled={busy}
                          onValueChange={(v) =>
                            updateCliSettings(autoRunEnabled, autoRunTool, v as CliPermissionMode)
                          }
                        >
                          <SelectTrigger
                            id="agent-task-cli-permission"
                            className="w-full shrink-0 sm:w-auto sm:min-w-[220px] sm:max-w-[300px]"
                          >
                            <SelectValue />
                          </SelectTrigger>
                          <SelectContent>
                            <SelectGroup>
                              <SelectItem value="workspace_auto">{t("仅在独立副本内自动编辑")}</SelectItem>
                              <SelectItem value="tool_default">{t("按工具默认权限运行")}</SelectItem>
                            </SelectGroup>
                          </SelectContent>
                        </Select>
                      </div>
                    </div>
                  ) : null}
                </div>
              </div>

              <Separator />

              <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
                <Tooltip>
                  <TooltipTrigger asChild>
                    <span className="inline-flex items-center gap-1.5">
                      <ShieldCheck className="size-3.5 text-status-success" />
                      <span>{t("仅本机可访问")}</span>
                    </span>
                  </TooltipTrigger>
                  <TooltipContent>
                    <span className="font-mono text-xs">{previewEndpoint}</span>
                  </TooltipContent>
                </Tooltip>
                <Button
                  size="sm"
                  variant="ghost"
                  className="h-7 px-2.5 text-xs text-muted-foreground hover:text-foreground"
                  disabled={busy}
                  onClick={rotateToken}
                >
                  <RefreshCw data-icon="inline-start" className="size-3.5" />
                  {t("重置密钥")}
                </Button>
              </div>
            </CardContent>
          </Card>
      ) : (
        <Card className="border-dashed bg-muted/15">
          <CardContent className="flex flex-col items-center justify-center gap-3 py-10 text-center">
            <p className="max-w-md text-xs leading-relaxed text-muted-foreground">
              {t("本机 Agent 协作服务当前已关闭，本地 MCP 端口未监听。重新开启后即可承接 Muse 派发的任务。")}
            </p>
            <Button size="sm" disabled={busy} onClick={() => toggleEnabled(true)}>
              {t("开启本机 Agent 协作")}
            </Button>
          </CardContent>
        </Card>
      )}

      {enabled ? (
        <EnqueueHooksSection
          bridge={bridge}
          snapshot={snapshot.enqueue_hooks}
          spaces={tasksSnap?.spaces ?? []}
          connectedWorkers={tasksSnap?.connected_mcp_workers ?? []}
          autoRunEnabled={autoRunEnabled}
          allowedAutoTools={allowedAutoTools}
        />
      ) : null}
    </div>
  );
}

export default LocalMcpPage;
