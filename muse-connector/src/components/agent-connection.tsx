import { useEffect, useRef, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { toast } from "sonner";
import {
  Check,
  ChevronDown,
  ChevronRight,
  Clipboard,
  Copy,
  Eye,
  EyeOff,
  FolderOpen,
  Info,
  KeyRound,
  Minus,
  Plus,
  RefreshCw,
  ShieldAlert,
  Trash2,
} from "lucide-react";
import { useLanguage } from "@/lib/i18n";
import { CopyLabel } from "@/components/copy-label";
import type { Confirmation } from "@/components/feedback";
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
import { Field, FieldDescription, FieldGroup, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectGroup, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { publicAddress } from "@/lib/setup-progress";
import { agentTrial, connectorBrief, formatTokenLabel, hasFileGrant, markCollabBriefSynced, tokenCapabilities } from "@/lib/agent-setup";
import type {
  AgentTaskRole,
  AgentTokenScopes,
  AgentTokenView,
  AuthorizedFolderNode,
  BridgeModel,
  IssuedAgentToken,
  Snapshot,
} from "@/lib/use-bridge";
import type { DeviceNameModel } from "@/lib/use-device-name";
import { cn } from "@/lib/utils";

type EditorState = {
  mode: "create" | "edit";
  token: AgentTokenView | null;
  note: string;
  enabled: boolean;
  scopes: AgentTokenScopes;
  agentTaskRole: AgentTaskRole;
  requireTaskApproval: boolean;
  rootMode: "global" | "selected";
  selectedRoots: string[];
};

type TokenPresetId = "readonly" | "assistant" | "controlled" | "full";

type RevealState = {
  mode: "created" | "rotated";
  token: AgentTokenView;
  secret: string;
  visible: boolean;
};

type CheckState = "checked" | "indeterminate" | "unchecked";

function isMacOS() {
  return typeof navigator !== "undefined" && /mac/i.test(navigator.platform || navigator.userAgent);
}

function formatTime(iso: string, language: string) {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  try {
    return new Intl.DateTimeFormat(language, {
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
    }).format(date);
  } catch {
    return iso;
  }
}

function defaultScopesFromPolicy(snapshot: Snapshot): AgentTokenScopes {
  const policy = snapshot.file_access;
  const canRead = !!policy && policy.read !== "off";
  const canWrite = !!policy && policy.write !== "off";
  return {
    search: !!policy && policy.search !== "off",
    read: canRead,
    write: canWrite,
    exec: snapshot.exec_enabled,
    agent_tasks: Boolean(snapshot.agent_tasks?.enabled && canRead && canWrite),
  };
}

function fallbackRootNodes(snapshot: Snapshot): AuthorizedFolderNode[] {
  const policy = snapshot.file_access;
  if (!policy) return [];
  if (policy.mode === "full") {
    const disks = policy.disks ?? [];
    return disks.map((alias) => ({
      name: alias,
      alias,
      relative: "",
      scope: alias,
      path: `${alias}\\`,
      has_children: false,
    }));
  }
  return Object.entries(policy.roots).map(([alias, path]) => ({
    name: alias,
    alias,
    relative: "",
    scope: alias,
    path,
    has_children: false,
  }));
}

function isScopeCovered(scope: string, selected: string[]) {
  return selected.some((item) => item === scope || scope.startsWith(`${item}/`));
}

function hasSelectedDescendant(scope: string, selected: string[]) {
  const prefix = `${scope}/`;
  return selected.some((item) => item.startsWith(prefix));
}

function getCheckState(scope: string, selected: string[]): CheckState {
  if (isScopeCovered(scope, selected)) return "checked";
  if (hasSelectedDescendant(scope, selected)) return "indeterminate";
  return "unchecked";
}

function normalizeSelection(scopes: string[]): string[] {
  const sorted = [...new Set(scopes)].sort();
  const out: string[] = [];
  for (const s of sorted) {
    if (!out.some((parent) => s === parent || s.startsWith(`${parent}/`))) {
      out.push(s);
    }
  }
  return out;
}

function parentScopeOf(scope: string): string | null {
  const idx = scope.lastIndexOf("/");
  return idx > 0 ? scope.slice(0, idx) : null;
}

export default function AgentConnection({
  bridge,
  snapshot,
  deviceName,
  onEditDeviceName,
  confirm,
}: {
  bridge: BridgeModel;
  snapshot: Snapshot;
  deviceName: DeviceNameModel;
  onEditDeviceName: () => void;
  confirm: (value: Confirmation) => void;
}) {
  const { language, t, diagnostic } = useLanguage();
  const [clipboard, setClipboard] = useState<{ tokenId: string; instructions: string; copied: boolean } | null>(null);
  const copyResetTimer = useRef<number | null>(null);
  const [copiedTokenId, setCopiedTokenId] = useState<string | null>(null);
  const tokenCopyResetTimer = useRef<number | null>(null);
  const [editor, setEditor] = useState<EditorState | null>(null);
  const [editorError, setEditorError] = useState<string | null>(null);
  const [revealed, setRevealed] = useState<RevealState | null>(null);
  const [revealCopyError, setRevealCopyError] = useState<string | null>(null);
  const [treeRoots, setTreeRoots] = useState<AuthorizedFolderNode[]>([]);
  const [treeChildren, setTreeChildren] = useState<Record<string, AuthorizedFolderNode[]>>({});
  const [expandedScopes, setExpandedScopes] = useState<Record<string, boolean>>({});
  const [loadingScopes, setLoadingScopes] = useState<Record<string, boolean>>({});
  const [treeError, setTreeError] = useState<string | null>(null);

  const policy = snapshot.file_access;
  const tokens = snapshot.agent_tokens ?? [];
  const hasPermission = hasFileGrant(policy) && !snapshot.setup_error;
  const ready = hasPermission && snapshot.agent_ready;
  const origin = ready ? publicAddress(snapshot) : null;
  const busy = !!bridge.busy;
  const canCreate = hasPermission && tokens.length < 32;
  const execSupported = !!snapshot.exec_supported;
  const execEnabled = snapshot.exec_enabled;
  const openFolderTip = isMacOS() ? t("点击在访达中打开") : t("点击在文件管理器中打开");

  const clearInstructionCopiedFeedback = () => {
    if (copyResetTimer.current !== null) {
      window.clearTimeout(copyResetTimer.current);
      copyResetTimer.current = null;
    }
    setClipboard((prev) => (prev?.copied ? null : prev));
  };

  const clearTokenCopiedFeedback = () => {
    if (tokenCopyResetTimer.current !== null) {
      window.clearTimeout(tokenCopyResetTimer.current);
      tokenCopyResetTimer.current = null;
    }
    setCopiedTokenId(null);
  };

  const clearCopiedFeedback = () => {
    clearInstructionCopiedFeedback();
    clearTokenCopiedFeedback();
  };

  const markTokenCopied = (tokenId: string) => {
    clearInstructionCopiedFeedback();
    if (tokenCopyResetTimer.current !== null) {
      window.clearTimeout(tokenCopyResetTimer.current);
      tokenCopyResetTimer.current = null;
    }
    setCopiedTokenId(tokenId);
    tokenCopyResetTimer.current = window.setTimeout(() => {
      tokenCopyResetTimer.current = null;
      setCopiedTokenId((prev) => (prev === tokenId ? null : prev));
    }, 2000);
  };

  useEffect(() => {
    if (copyResetTimer.current !== null) {
      window.clearTimeout(copyResetTimer.current);
      copyResetTimer.current = null;
    }
    setClipboard(null);
  }, [deviceName.saved, origin]);

  useEffect(() => () => {
    if (copyResetTimer.current !== null) {
      window.clearTimeout(copyResetTimer.current);
    }
    if (tokenCopyResetTimer.current !== null) {
      window.clearTimeout(tokenCopyResetTimer.current);
    }
  }, []);

  useEffect(() => {
    if (!editor) return;
    let cancelled = false;
    setTreeError(null);
    setExpandedScopes({});
    setTreeChildren({});
    setLoadingScopes({});
    const loadRoots = async () => {
      if (!isTauri()) {
        setTreeRoots(fallbackRootNodes(snapshot));
        return;
      }
      try {
        const list = await invoke<AuthorizedFolderNode[]>("list_authorized_roots");
        if (!cancelled) setTreeRoots(list);
      } catch {
        if (!cancelled) setTreeRoots(fallbackRootNodes(snapshot));
      }
    };
    void loadRoots();
    return () => {
      cancelled = true;
    };
  }, [editor?.mode, editor?.token?.id]);

  const instructionsForToken = (token: AgentTokenView, overrideOrigin?: string | null) => {
    const effectiveOrigin = overrideOrigin !== undefined ? overrideOrigin : origin;
    if (!effectiveOrigin || !deviceName.canCopy || !token.enabled || !token.has_effective_grant) return null;
    const trial = agentTrial(t, policy, null, token);
    return connectorBrief(
      language,
      effectiveOrigin,
      trial.instruction,
      deviceName.saved,
      tokenCapabilities(token, Boolean(snapshot.agent_tasks?.enabled)),
      token.note,
      snapshot.desktop.provider.kind === "tailscale_serve",
      snapshot.platform,
    );
  };

  const disabledInstructionsReason = (token: AgentTokenView, overrideOrigin?: string | null): string | null => {
    const effectiveOrigin = overrideOrigin !== undefined ? overrideOrigin : origin;
    if (!token.enabled) return t("该令牌已停用，启用后可复制接入说明");
    if (!token.has_effective_grant) return t("当前令牌没有可用权限，请检查文件权限或编辑此令牌");
    if (!effectiveOrigin) return t("请先在右上角开启连接");
    if (!deviceName.canCopy) return t(deviceName.dirty ? "请先保存或取消设备名称的更改" : "请先保存设备名称");
    return null;
  };

  const copyInstructions = async (token: AgentTokenView, overrideOrigin?: string | null) => {
    const instructions = instructionsForToken(token, overrideOrigin);
    if (!instructions || busy) return;
    let copied = false;
    try {
      await navigator.clipboard.writeText(instructions);
      copied = true;
    } catch {
      try {
        const previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
        const container = document.activeElement?.closest('[role="dialog"]') ?? document.body;
        const textarea = document.createElement("textarea");
        textarea.value = instructions;
        textarea.setAttribute("readonly", "");
        textarea.style.position = "fixed";
        textarea.style.top = "0";
        textarea.style.left = "0";
        textarea.style.opacity = "0";
        textarea.style.pointerEvents = "none";
        container.appendChild(textarea);
        textarea.focus({ preventScroll: true });
        textarea.select();
        copied = document.execCommand("copy");
        container.removeChild(textarea);
        previousFocus?.focus({ preventScroll: true });
      } catch {
        copied = false;
      }
    }
    if (copyResetTimer.current !== null) {
      window.clearTimeout(copyResetTimer.current);
      copyResetTimer.current = null;
    }
    setClipboard({ tokenId: token.id, instructions, copied });
    if (copied) {
      if (snapshot.agent_tasks?.enabled) {
        markCollabBriefSynced(snapshot.profile);
      }
      clearTokenCopiedFeedback();
      toast.success(t("说明已复制，可以发给 Muse。"));
      copyResetTimer.current = window.setTimeout(() => {
        copyResetTimer.current = null;
        setClipboard((prev) => (prev?.copied ? null : prev));
      }, 2000);
    } else {
      toast.error(t("复制失败，请手动选中复制。"));
    }
  };

  const copySecret = async (tokenId: string, secret: string) => {
    if (busy) return;
    setRevealCopyError(null);
    try {
      if (isTauri()) {
        await invoke("copy_secret_text", { secret });
      } else {
        await navigator.clipboard.writeText(secret);
      }
      toast.success(t("令牌已安全复制，请粘贴到 Muse 安全卡片"));
      markTokenCopied(tokenId);
    } catch (e) {
      setRevealCopyError(String(e));
    }
  };

  const copyPendingToken = async (token: AgentTokenView) => {
    if (busy) return;
    try {
      await invoke("copy_pending_agent_token", { id: token.id });
      toast.success(t("令牌已安全复制，请粘贴到 Muse 安全卡片"));
      markTokenCopied(token.id);
    } catch (e) {
      toast.error(diagnostic(String(e)));
    }
  };

  const openFolderInOs = (path: string) => {
    void bridge.run(
      t("正在打开目录"),
      "open_authorized_folder",
      { path },
      undefined,
      false,
    );
  };

  const globalAllows = {
    search: !!policy && policy.search !== "off",
    read: !!policy && policy.read !== "off",
    write: !!policy && policy.write !== "off",
    exec: execSupported && execEnabled,
    agent_tasks_read: Boolean(
      snapshot.agent_tasks?.enabled &&
      policy &&
      policy.read !== "off",
    ),
    agent_tasks_write: Boolean(
      snapshot.agent_tasks?.enabled &&
      policy &&
      policy.read !== "off" &&
      policy.write !== "off",
    ),
  };

  const openCreateDialog = () => {
    setEditorError(null);
    const defaults = defaultScopesFromPolicy(snapshot);
    const ensured = defaults.search || defaults.read || defaults.write || defaults.exec
      ? defaults
      : { search: true, read: true, write: false, exec: false, agent_tasks: false };
    const defaultRole: AgentTaskRole = globalAllows.agent_tasks_write ? "full_collab" : "assistant_only";
    setEditor({
      mode: "create",
      token: null,
      note: "",
      enabled: true,
      scopes: ensured,
      agentTaskRole: defaultRole,
      requireTaskApproval: false,
      rootMode: "global",
      selectedRoots: [],
    });
  };

  const openEditDialog = (token: AgentTokenView) => {
    setEditorError(null);
    const role: AgentTaskRole = token.agent_task_role ?? "full_collab";
    setEditor({
      mode: "edit",
      token,
      note: token.note,
      enabled: token.enabled,
      scopes: { ...token.scopes, agent_tasks: Boolean(token.scopes.agent_tasks) },
      agentTaskRole: role,
      requireTaskApproval: Boolean(token.require_task_approval),
      rootMode: token.roots ? "selected" : "global",
      selectedRoots: token.roots ? [...token.roots] : [],
    });
  };

  const applyTokenPreset = (preset: TokenPresetId) => {
    setEditor((prev) => {
      if (!prev) return null;
      if (preset === "readonly") {
        return {
          ...prev,
          scopes: {
            search: globalAllows.search,
            read: globalAllows.read,
            write: false,
            exec: false,
            agent_tasks: false,
          },
          agentTaskRole: "full_collab",
          requireTaskApproval: false,
        };
      }
      if (preset === "assistant") {
        return {
          ...prev,
          scopes: {
            search: globalAllows.search,
            read: globalAllows.read,
            write: false,
            exec: false,
            agent_tasks: globalAllows.agent_tasks_read,
          },
          agentTaskRole: "assistant_only",
          requireTaskApproval: false,
        };
      }
      if (preset === "controlled") {
        return {
          ...prev,
          scopes: {
            search: globalAllows.search,
            read: globalAllows.read,
            write: globalAllows.write,
            exec: false,
            agent_tasks: globalAllows.agent_tasks_write,
          },
          agentTaskRole: globalAllows.agent_tasks_write ? "dispatch_only" : "assistant_only",
          requireTaskApproval: false,
        };
      }
      return {
        ...prev,
        scopes: {
          search: globalAllows.search,
          read: globalAllows.read,
          write: globalAllows.write,
          exec: globalAllows.exec,
          agent_tasks: globalAllows.agent_tasks_write,
        },
        agentTaskRole: globalAllows.agent_tasks_write ? "full_collab" : "assistant_only",
        requireTaskApproval: false,
      };
    });
  };

  const activePreset = (ed: EditorState): TokenPresetId | null => {
    const s = ed.scopes;
    if (!s.write && !s.exec && !s.agent_tasks && (s.search || s.read)) return "readonly";
    if (!s.write && !s.exec && s.agent_tasks && ed.agentTaskRole === "assistant_only") return "assistant";
    if (s.write && !s.exec && s.agent_tasks && ed.agentTaskRole === "dispatch_only") return "controlled";
    if (s.write && s.agent_tasks && ed.agentTaskRole === "full_collab" && Boolean(s.exec) === globalAllows.exec) {
      return "full";
    }
    return null;
  };

  const toggleExpandNode = async (node: AuthorizedFolderNode) => {
    const scope = node.scope;
    const nextOpen = !expandedScopes[scope];
    setExpandedScopes((prev) => ({ ...prev, [scope]: nextOpen }));
    if (!nextOpen || treeChildren[scope] !== undefined || !isTauri()) return;
    setLoadingScopes((prev) => ({ ...prev, [scope]: true }));
    setTreeError(null);
    try {
      const children = await invoke<AuthorizedFolderNode[]>("list_authorized_subfolders", {
        alias: node.alias,
        relative: node.relative || null,
      });
      setTreeChildren((prev) => ({ ...prev, [scope]: children }));
    } catch (error) {
      setTreeError(diagnostic(error instanceof Error ? error.message : String(error)));
    } finally {
      setLoadingScopes((prev) => ({ ...prev, [scope]: false }));
    }
  };

  const toggleTreeCheck = (node: AuthorizedFolderNode) => {
    setEditor((prev) => {
      if (!prev) return null;
      const scope = node.scope;
      const state = getCheckState(scope, prev.selectedRoots);
      let next: string[];
      if (state === "unchecked" || state === "indeterminate") {
        // Select this folder and collapse any more-specific descendants under it.
        const filtered = prev.selectedRoots.filter((item) => !item.startsWith(`${scope}/`));
        next = normalizeSelection([...filtered, scope]);
      } else {
        // Currently checked: either directly selected or covered by a checked ancestor.
        if (prev.selectedRoots.includes(scope)) {
          next = prev.selectedRoots.filter((item) => item !== scope);
        } else {
          // Find the covering ancestor and split along the path using loaded children.
          const ancestor = prev.selectedRoots.find((item) => scope.startsWith(`${item}/`));
          if (!ancestor) {
            next = prev.selectedRoots;
          } else {
            const remaining = prev.selectedRoots.filter((item) => item !== ancestor);
            const splitAdditions: string[] = [];
            let cursor: string | null = scope;
            while (cursor && cursor !== ancestor) {
              const parent = parentScopeOf(cursor);
              if (!parent) break;
              const siblings = treeChildren[parent] ?? [];
              for (const sib of siblings) {
                if (sib.scope !== cursor) {
                  splitAdditions.push(sib.scope);
                }
              }
              cursor = parent;
            }
            next = normalizeSelection([...remaining, ...splitAdditions]);
          }
        }
      }
      return { ...prev, selectedRoots: next };
    });
  };

  const submitEditor = async () => {
    if (!editor || busy) return;
    const requestedWrite = globalAllows.write ? editor.scopes.write : false;
    const requestedRead = globalAllows.read ? editor.scopes.read : false;
    const resolvedRole: AgentTaskRole =
      editor.agentTaskRole === "assistant_only" || !requestedWrite || !globalAllows.agent_tasks_write
        ? "assistant_only"
        : editor.agentTaskRole;
    const agentTasksAllowed =
      resolvedRole === "assistant_only"
        ? globalAllows.agent_tasks_read && requestedRead
        : globalAllows.agent_tasks_write && requestedRead && requestedWrite;
    const effectiveSubmittedScopes: AgentTokenScopes = {
      search: globalAllows.search ? editor.scopes.search : false,
      read: requestedRead,
      write: requestedWrite,
      exec: globalAllows.exec ? editor.scopes.exec
        : snapshot.sandbox_backend === "unsupported" && !!editor.token?.scopes.exec,
      agent_tasks: globalAllows.agent_tasks_read
        ? Boolean(editor.scopes.agent_tasks && agentTasksAllowed)
        : Boolean(editor.token?.scopes.agent_tasks),
    };
    const submittedRole: AgentTaskRole = effectiveSubmittedScopes.agent_tasks
      ? resolvedRole
      : editor.agentTaskRole;
    const submittedRequireApproval =
      effectiveSubmittedScopes.agent_tasks && submittedRole !== "assistant_only"
        ? editor.requireTaskApproval
        : false;
    if (
      !effectiveSubmittedScopes.search &&
      !effectiveSubmittedScopes.read &&
      !effectiveSubmittedScopes.write &&
      !effectiveSubmittedScopes.exec
    ) {
      setEditorError(t("请至少勾选一项令牌权限"));
      return;
    }
    if (editor.rootMode === "selected" && editor.selectedRoots.length === 0) {
      setEditorError(t("请至少选择一个授权目录，或设为跟随全局授权"));
      return;
    }
    setEditorError(null);
    const roots = editor.rootMode === "selected" ? normalizeSelection(editor.selectedRoots) : null;
    if (editor.mode === "create") {
      const result = await bridge.run<IssuedAgentToken>(
        t("正在创建 Muse 专用令牌"),
        "create_agent_token",
        {
          draft: {
            note: editor.note.trim(),
            scopes: effectiveSubmittedScopes,
            agent_task_inbox_mode: "strict_approval",
            agent_task_role: submittedRole,
            require_task_approval: submittedRequireApproval,
            roots,
          },
        },
        t("Muse 专用令牌已创建"),
        false,
      );
      if (result.ok) {
        setEditor(null);
        setRevealCopyError(null);
        setRevealed({ mode: "created", token: result.data.token, secret: result.data.secret, visible: false });
      } else {
        setEditorError(diagnostic(result.error));
      }
      return;
    }
    if (!editor.token) return;
    const result = await bridge.run<AgentTokenView>(
      t("正在保存令牌配置"),
      "update_agent_token",
      {
        id: editor.token.id,
        update: {
          note: editor.note.trim(),
          enabled: editor.enabled,
          scopes: effectiveSubmittedScopes,
          agent_task_inbox_mode: editor.token.agent_task_inbox_mode ?? "strict_approval",
          agent_task_role: submittedRole,
          require_task_approval: submittedRequireApproval,
          roots,
        },
      },
      t("令牌配置已保存"),
      false,
    );
    if (result.ok) {
      setEditor(null);
    } else {
      setEditorError(diagnostic(result.error));
    }
  };

  const toggleTokenEnabled = (token: AgentTokenView, nextEnabled: boolean) => {
    void bridge.run<AgentTokenView>(
      nextEnabled ? t("正在启用令牌") : t("正在停用令牌"),
      "update_agent_token",
      {
        id: token.id,
        update: {
          note: token.note,
          enabled: nextEnabled,
          scopes: token.scopes,
          agent_task_inbox_mode: token.agent_task_inbox_mode ?? "strict_approval",
          agent_task_role: token.agent_task_role ?? "full_collab",
          require_task_approval: Boolean(token.require_task_approval),
          roots: token.roots,
        },
      },
      nextEnabled ? t("已启用该 Muse 令牌") : t("已停用该 Muse 令牌"),
    );
  };

  const requestRotate = (token: AgentTokenView) => {
    const label = formatTokenLabel(token);
    confirm({
      title: t("轮换「{0}」的专用令牌？", label),
      description: t("旧令牌会立即失效，且仅中止该 Muse 名下的命令作业与会话，不影响其他已接入的 Muse。轮换后需在对应 Muse 安全卡片中更新新令牌。"),
      action: t("轮换令牌"),
      execute: async () => {
        const result = await bridge.run<IssuedAgentToken>(
          t("正在轮换专用令牌"),
          "rotate_agent_token",
          { id: token.id },
          t("专用令牌已轮换"),
        );
        if (result.ok) {
          setRevealCopyError(null);
          setRevealed({ mode: "rotated", token: result.data.token, secret: result.data.secret, visible: false });
        }
        return result.ok;
      },
    });
  };

  const requestRevoke = (token: AgentTokenView) => {
    const label = formatTokenLabel(token);
    confirm({
      title: t("撤销「{0}」的专用令牌？", label),
      description: t("该令牌将立即失效并从列表移除，仅影响使用此令牌的 Muse，其他已接入的 Muse 不受影响。"),
      action: t("撤销令牌"),
      execute: async () => (await bridge.run(
        t("正在撤销专用令牌"),
        "revoke_agent_token",
        { id: token.id },
        t("已撤销该 Muse 专用令牌"),
      )).ok,
    });
  };

  const description = tokens.length === 0
    ? !policy
      ? t("在「权限」保存授权后，即可为不同的 Muse 分别创建独立专用令牌。")
      : !hasPermission
        ? t("保存至少一项访问权限后，即可创建 Muse 专用令牌。")
        : t("为不同的 Muse 创建独立令牌，分别设置操作权限和可访问的目录。")
    : !ready
      ? t("请检查「权限」授权，或至少启用一个有效令牌。")
      : t("为不同的 Muse 创建独立令牌，分别设置操作权限和可访问的目录。");

  const renderTreeNodes = (nodes: AuthorizedFolderNode[], depth: number) =>
    nodes.map((node) => {
      const state = getCheckState(node.scope, editor?.selectedRoots ?? []);
      const isExpanded = !!expandedScopes[node.scope];
      const isLoading = !!loadingScopes[node.scope];
      const children = treeChildren[node.scope] ?? [];
      const unchecked = state === "unchecked";

      return (
        <div key={node.scope} className="flex flex-col">
          <div
            className="flex items-center gap-2 rounded-sm px-2 py-1.5 text-sm transition-colors hover:bg-accent/40"
            style={{ paddingLeft: `${8 + depth * 22}px` }}
          >
            {node.has_children ? (
              <button
                type="button"
                aria-label={isExpanded ? t("收起子目录") : t("展开子目录")}
                onClick={() => void toggleExpandNode(node)}
                className="inline-flex size-4 shrink-0 cursor-pointer items-center justify-center rounded-xs text-muted-foreground hover:text-foreground"
              >
                {isExpanded ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
              </button>
            ) : (
              <span className="inline-block size-4 shrink-0" />
            )}

            <button
              type="button"
              role="checkbox"
              aria-checked={state === "indeterminate" ? "mixed" : state === "checked"}
              aria-label={node.name}
              onClick={() => toggleTreeCheck(node)}
              className={cn(
                "inline-flex size-4 shrink-0 cursor-pointer items-center justify-center rounded-[4px] border transition-colors",
                state === "unchecked"
                  ? "border-input bg-transparent"
                  : "border-primary bg-primary text-primary-foreground",
              )}
            >
              {state === "checked" ? (
                <Check className="size-3 stroke-[3]" />
              ) : state === "indeterminate" ? (
                <Minus className="size-3 stroke-[3]" />
              ) : null}
            </button>

            <FolderOpen
              className={cn(
                "size-3.5 shrink-0",
                unchecked ? "text-muted-foreground" : "text-foreground",
              )}
            />

            <button
              type="button"
              onClick={() => toggleTreeCheck(node)}
              className={cn(
                "shrink-0 cursor-pointer text-left text-sm",
                depth === 0 ? "font-medium" : "font-normal",
                unchecked ? "text-muted-foreground" : "text-foreground",
              )}
            >
              {node.name}
            </button>

            {depth === 0 ? (
              <Tooltip>
                <TooltipTrigger asChild>
                  <button
                    type="button"
                    onClick={() => openFolderInOs(node.path)}
                    className="min-w-0 truncate cursor-pointer text-left text-caption text-muted-foreground underline decoration-muted-foreground/50 underline-offset-4 transition-colors hover:text-foreground hover:decoration-foreground"
                  >
                    {node.path}
                  </button>
                </TooltipTrigger>
                <TooltipContent>{openFolderTip}</TooltipContent>
              </Tooltip>
            ) : null}
          </div>

          {isExpanded ? (
            isLoading ? (
              <div
                className="py-1 text-caption text-muted-foreground"
                style={{ paddingLeft: `${30 + (depth + 1) * 22}px` }}
              >
                {t("正在加载子目录…")}
              </div>
            ) : children.length > 0 ? (
              renderTreeNodes(children, depth + 1)
            ) : (
              <div
                className="py-1 text-caption text-muted-foreground"
                style={{ paddingLeft: `${30 + (depth + 1) * 22}px` }}
              >
                {t("无可用子目录")}
              </div>
            )
          ) : null}
        </div>
      );
    });

  return (
    <>
      <Card id="muse-agent-connection" tabIndex={-1} className="gap-4 focus-visible:outline focus-visible:outline-ring">
        <CardHeader>
          <div className="flex min-w-0 flex-wrap items-center gap-2">
            <CardTitle>{t("Muse 接入与令牌")}</CardTitle>
            <Badge variant="outline" role="status">
              {tokens.length > 0 ? t("已创建 {0} 个", tokens.length) : t("未创建令牌")}
            </Badge>
          </div>
          <CardDescription>{description}</CardDescription>
          {tokens.length > 0 ? (
            <CardAction>
              <Button size="sm" disabled={busy || !canCreate} onClick={openCreateDialog}>
                <Plus data-icon="inline-start" />
                {t("新建令牌")}
              </Button>
            </CardAction>
          ) : null}
        </CardHeader>
        <CardContent className="flex flex-col gap-3">
          {tokens.length === 0 ? (
            <div className="flex flex-wrap gap-2">
              <Button size="sm" disabled={busy || !canCreate} onClick={openCreateDialog}>
                <Plus data-icon="inline-start" />
                {t("新建 Muse 专用令牌")}
              </Button>
            </div>
          ) : (
            <>
              {ready && origin && !deviceName.canCopy ? (
                <div className="flex flex-wrap items-center gap-2">
                  <Button size="sm" variant="outline" onClick={onEditDeviceName}>
                    {t("设置设备名称")}
                  </Button>
                </div>
              ) : null}
              <div className="divide-y rounded-md border">
                {tokens.map((token) => {
                  const tokenInstructions = instructionsForToken(token);
                  const copyDisabledTip = !tokenInstructions ? disabledInstructionsReason(token) : null;
                  const rowCopy = clipboard && clipboard.tokenId === token.id && clipboard.instructions === tokenInstructions
                    ? clipboard
                    : null;
                  const caps: string[] = [];
                  if (token.effective_search) caps.push(t("搜索"));
                  if (token.effective_read) caps.push(t("读取"));
                  if (token.effective_write) caps.push(t("写入"));
                  if (token.effective_exec) caps.push(t("命令"));
                  if (token.effective_agent_tasks && snapshot.agent_tasks?.enabled) caps.push(t("协作"));

                  const copyInstrButton = (
                    <Button
                      size="sm"
                      variant="outline"
                      className="px-2.5"
                      disabled={busy || !tokenInstructions}
                      onClick={() => void copyInstructions(token)}
                    >
                      <CopyLabel
                        copied={!!rowCopy?.copied}
                        icon={<Clipboard className="size-4 shrink-0" />}
                        label={t("复制接入说明")}
                        copiedLabel={t("说明已复制")}
                      />
                    </Button>
                  );

                  return (
                    <div key={token.id} className="flex flex-col gap-3 p-3.5">
                      <div className="flex items-start justify-between gap-3">
                        <div className="flex min-w-0 flex-col gap-1">
                          <div className="flex flex-wrap items-center gap-2">
                            <KeyRound className="size-3.5 shrink-0 text-muted-foreground" />
                            <span className={token.muse_name || token.last_used_at ? "text-sm font-medium text-foreground" : "text-sm text-muted-foreground"}>
                              {token.muse_name
                                ? token.muse_name
                                : token.last_used_at
                                  ? t("已接入 · 未同步名称")
                                  : t("未命名 Muse")}
                            </span>
                            {!token.muse_name && token.last_used_at ? (
                              <Tooltip>
                                <TooltipTrigger asChild>
                                  <span
                                    tabIndex={0}
                                    className="inline-flex cursor-help items-center text-muted-foreground hover:text-foreground"
                                    aria-label={t("名称同步说明")}
                                  >
                                    <Info className="size-3.5" />
                                  </span>
                                </TooltipTrigger>
                                <TooltipContent className="max-w-64">
                                  {t("该令牌已正常接入使用；如需显示 Muse 名称，由 Muse 调用名称同步后会自动更新，不影响正常使用。")}
                                </TooltipContent>
                              </Tooltip>
                            ) : null}
                            {token.note ? (
                              <Badge variant="secondary">{token.note}</Badge>
                            ) : null}
                            {token.effective_agent_tasks && snapshot.agent_tasks?.enabled && token.agent_task_role === "assistant_only" ? (
                              <Badge variant="outline">{t("项目助理")}</Badge>
                            ) : token.effective_agent_tasks && snapshot.agent_tasks?.enabled && token.agent_task_role === "dispatch_only" ? (
                              <Badge variant="outline">{t("受控协作")}</Badge>
                            ) : null}
                            {token.effective_agent_tasks && snapshot.agent_tasks?.enabled && token.require_task_approval && token.agent_task_role !== "assistant_only" ? (
                              <Badge variant="outline">{t("逐单审批")}</Badge>
                            ) : null}
                            <code className="font-mono text-caption text-muted-foreground">{token.token_hint}</code>
                            {!token.enabled ? (
                              <Badge variant="outline">{t("已停用")}</Badge>
                            ) : !token.has_effective_grant ? (
                              <Badge variant="outline" className="text-status-warning">{t("当前无生效权限")}</Badge>
                            ) : !token.last_used_at ? (
                              <Badge variant="outline">{t("待首次接入")}</Badge>
                            ) : null}
                          </div>
                          {token.previous_muse_name ? (
                            <p className="text-caption text-muted-foreground">
                              {t("曾用名：{0}", token.previous_muse_name)}
                            </p>
                          ) : null}
                          <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-caption text-muted-foreground">
                            <span>
                              {caps.length > 0 ? caps.join(" · ") : t("无可用操作")}
                            </span>
                            <span>·</span>
                            <span>
                              {token.roots
                                ? t("限定 {0} 个目录", token.roots.length)
                                : t("跟随全局范围")}
                            </span>
                            <span>·</span>
                            <span className="tabular-nums">
                              {token.last_used_at
                                ? t("最近活跃：{0}", formatTime(token.last_used_at, language))
                                : token.has_pending_secret
                                  ? t("尚未使用（首次连入或重启前可复制令牌）")
                                  : t("尚未使用")}
                            </span>
                          </div>
                        </div>
                        <Switch
                          aria-label={t("启用或停用令牌 {0}", formatTokenLabel(token))}
                          checked={token.enabled}
                          disabled={busy}
                          onCheckedChange={(next) => toggleTokenEnabled(token, next)}
                        />
                      </div>

                      <div className="flex flex-wrap items-center gap-2">
                        {copyDisabledTip ? (
                          <Tooltip>
                            <TooltipTrigger asChild>
                              <span className="inline-flex">{copyInstrButton}</span>
                            </TooltipTrigger>
                            <TooltipContent>{copyDisabledTip}</TooltipContent>
                          </Tooltip>
                        ) : (
                          copyInstrButton
                        )}
                        {token.has_pending_secret ? (
                          <Button
                            size="sm"
                            variant="outline"
                            className="px-2.5"
                            disabled={busy}
                            onClick={() => void copyPendingToken(token)}
                          >
                            <CopyLabel
                              copied={copiedTokenId === token.id}
                              icon={<Copy className="size-4 shrink-0" />}
                              label={t("复制令牌")}
                              copiedLabel={t("令牌已复制")}
                            />
                          </Button>
                        ) : null}
                        <Button size="sm" variant="ghost" disabled={busy} onClick={() => openEditDialog(token)}>
                          {t("编辑")}
                        </Button>
                        <Button size="sm" variant="ghost" disabled={busy} onClick={() => requestRotate(token)}>
                          <RefreshCw data-icon="inline-start" />
                          {t("轮换")}
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          className="text-status-error hover:text-status-error"
                          disabled={busy}
                          onClick={() => requestRevoke(token)}
                        >
                          <Trash2 data-icon="inline-start" />
                          {t("撤销")}
                        </Button>
                      </div>

                      {rowCopy && !rowCopy.copied ? (
                        <div className="flex flex-col gap-1.5">
                          <label className="text-caption text-muted-foreground" htmlFor={`instructions-${token.id}`}>
                            {t("请手动复制这段接入说明。")}
                          </label>
                          <textarea
                            id={`instructions-${token.id}`}
                            className="max-h-48 min-h-24 w-full resize-y rounded-md border border-input bg-transparent p-2 text-caption"
                            value={rowCopy.instructions}
                            readOnly
                            onFocus={event => event.currentTarget.select()}
                          />
                        </div>
                      ) : null}
                    </div>
                  );
                })}
              </div>
            </>
          )}
        </CardContent>
      </Card>

      {/* 新建 / 编辑令牌弹窗 */}
      <Dialog open={editor !== null} onOpenChange={(open) => { if (!open && !busy) setEditor(null); }}>
        <DialogContent className="max-h-[90vh] max-w-2xl gap-4 overflow-y-auto rounded-xl">
          <DialogHeader className="gap-1.5">
            <DialogTitle className="text-base font-bold">
              {editor?.mode === "edit" ? t("编辑 Muse 令牌") : t("新建 Muse 专用令牌")}
            </DialogTitle>
            <DialogDescription className="text-caption">
              {editor?.mode === "edit"
                ? t("可调整此令牌的 Muse 备注、允许的操作以及可访问的目录子集；实际权限受全局授权上限约束。")
                : t("令牌明文仅在创建成功时展示一次，本机仅保存 SHA-256 哈希。")}
            </DialogDescription>
          </DialogHeader>

          {editor ? (
            <FieldGroup className="gap-4">
              {editor.mode === "edit" && editor.token ? (
                <div className="flex items-center justify-between gap-2 rounded-md border bg-muted/40 px-3 py-2.5">
                  <div className="flex min-w-0 items-center gap-2">
                    <span className="shrink-0 text-caption text-muted-foreground">{t("Muse 名称")}</span>
                    <span className="truncate text-sm font-medium text-foreground">
                      {editor.token.muse_name ?? (editor.token.last_used_at ? t("未同步（已接入）") : t("等待 Muse 首次接入同步"))}
                    </span>
                  </div>
                  <Tooltip>
                    <TooltipTrigger asChild>
                      <span className="inline-flex shrink-0 cursor-help items-center gap-1 text-caption text-muted-foreground">
                        <span>{t("随 Muse 同步")}</span>
                        <Info className="size-3.5" />
                      </span>
                    </TooltipTrigger>
                    <TooltipContent className="max-w-64">
                      {t("由对应 Muse 首次接入或经你同意改名后自动同步，本机不可手动修改。")}
                    </TooltipContent>
                  </Tooltip>
                </div>
              ) : null}

              <Field className="gap-1.5">
                <FieldLabel htmlFor="token-note-input">{t("Muse 备注（选填）")}</FieldLabel>
                <Input
                  id="token-note-input"
                  value={editor.note}
                  maxLength={48}
                  autoComplete="off"
                  placeholder={t("例如：后端开发、只读审阅")}
                  onChange={(event) => setEditor(prev => prev ? { ...prev, note: event.target.value } : null)}
                />
                <FieldDescription>
                  {t("仅保存在本机且 AI 无法修改，用于列表、日志和审批弹窗中快速辨认。")}
                </FieldDescription>
              </Field>

              <div className="flex flex-col gap-2">
                <span className="text-sm font-medium text-foreground">{t("快捷权限档位")}</span>
                <div className="grid grid-cols-2 gap-2">
                  {([
                    {
                      id: "readonly" as const,
                      title: t("只读观察"),
                      desc: t("仅搜索与读取，不改文件"),
                      disabled: !globalAllows.search && !globalAllows.read,
                    },
                    {
                      id: "assistant" as const,
                      title: t("项目助理"),
                      desc: t("零写权限，看进度与提建议"),
                      disabled: !globalAllows.agent_tasks_read,
                    },
                    {
                      id: "controlled" as const,
                      title: t("受控协作"),
                      desc: t("可派单与答复，审方案/验收由你拍板"),
                      disabled: !globalAllows.agent_tasks_write,
                    },
                    {
                      id: "full" as const,
                      title: t("全能开发"),
                      desc: t("完整协作与沙箱命令，高风险仍需审批"),
                      disabled: !globalAllows.agent_tasks_write,
                    },
                  ]).map((preset) => {
                    const isCurrent = activePreset(editor) === preset.id;
                    return (
                      <button
                        key={preset.id}
                        type="button"
                        disabled={preset.disabled}
                        onClick={() => applyTokenPreset(preset.id)}
                        className={cn(
                          "flex flex-col gap-0.5 rounded-md border px-3 py-2 text-left transition-colors",
                          preset.disabled
                            ? "cursor-not-allowed opacity-50"
                            : "cursor-pointer hover:bg-accent/50",
                          isCurrent
                            ? "border-primary bg-primary/8"
                            : "border-border bg-transparent",
                        )}
                      >
                        <span className="text-xs font-medium text-foreground">{preset.title}</span>
                        <span className="text-[11px] leading-[15px] text-muted-foreground">
                          {preset.desc}
                        </span>
                      </button>
                    );
                  })}
                </div>
              </div>

              <div className="flex flex-col gap-2">
                <span className="text-sm font-medium text-foreground">{t("允许的操作（受控全局权限）")}</span>
                <div className="grid grid-cols-2 gap-2.5">
                  {([
                    ["search", t("搜索文件"), globalAllows.search],
                    ["read", t("读取与列目录"), globalAllows.read],
                    ["write", t("写入与建目录"), globalAllows.write],
                    ...(execSupported ? [["exec", t("执行本机命令"), globalAllows.exec] as const] : []),
                    ["agent_tasks", t("Agent 任务协作"), globalAllows.agent_tasks_read],
                  ] as const).map(([key, label, globalOn]) => {
                    const checkedValue = Boolean(editor.scopes[key]);
                    const rowContent = (
                      <label
                        key={key}
                        className={cn(
                          "flex items-center justify-between gap-2 rounded-md border px-3 py-2.5 text-sm",
                          globalOn ? "cursor-pointer" : "cursor-not-allowed",
                        )}
                      >
                        <span className={cn("truncate", globalOn ? "text-foreground" : "text-muted-foreground/70")}>
                          {label}
                        </span>
                        <Switch
                          checked={globalOn ? checkedValue : false}
                          disabled={!globalOn}
                          onCheckedChange={(checked) => {
                            if (!globalOn) return;
                            setEditor((prev) => {
                              if (!prev) return null;
                              const nextScopes = { ...prev.scopes, [key]: checked };
                              let nextRole = prev.agentTaskRole;
                              let nextRequireApproval = prev.requireTaskApproval;
                              if (key === "agent_tasks" && checked) {
                                if (globalAllows.read) nextScopes.read = true;
                                if (!nextScopes.write || !globalAllows.agent_tasks_write) {
                                  nextRole = "assistant_only";
                                  nextRequireApproval = false;
                                }
                              }
                              if (key === "write" && !checked && nextScopes.agent_tasks && nextRole !== "assistant_only") {
                                nextRole = "assistant_only";
                                nextRequireApproval = false;
                              }
                              if (key === "read" && !checked && nextScopes.agent_tasks) {
                                nextScopes.agent_tasks = false;
                              }
                              return {
                                ...prev,
                                scopes: nextScopes,
                                agentTaskRole: nextRole,
                                requireTaskApproval: nextRequireApproval,
                              };
                            });
                          }}
                        />
                      </label>
                    );

                    if (!globalOn) {
                      return (
                        <Tooltip key={key}>
                          <TooltipTrigger asChild>{rowContent}</TooltipTrigger>
                          <TooltipContent>
                            {key === "agent_tasks"
                              ? t("需先开启本地读取权限，并保持本机 Agent 协作处于开启状态")
                              : t("需先在「权限」开启总开关")}
                          </TooltipContent>
                        </Tooltip>
                      );
                    }
                    return rowContent;
                  })}
                </div>

                {globalAllows.agent_tasks_read && editor.scopes.agent_tasks ? (
                  <div className="flex flex-col gap-3 rounded-md border bg-muted/25 p-3">
                    <Field className="gap-1.5">
                      <FieldLabel htmlFor="token-collab-role">{t("协作角色")}</FieldLabel>
                      <Select
                        value={editor.agentTaskRole}
                        onValueChange={(value) => {
                          const role = value as AgentTaskRole;
                          setEditor((prev) => {
                            if (!prev) return null;
                            const nextScopes = { ...prev.scopes };
                            if (role !== "assistant_only") {
                              if (globalAllows.read) nextScopes.read = true;
                              if (globalAllows.write) nextScopes.write = true;
                            }
                            return {
                              ...prev,
                              scopes: nextScopes,
                              agentTaskRole: role,
                              requireTaskApproval: role === "assistant_only" ? false : prev.requireTaskApproval,
                            };
                          });
                        }}
                      >
                        <SelectTrigger id="token-collab-role" className="w-full">
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectGroup>
                            <SelectItem value="assistant_only">
                              {t("项目助理 · 仅查看、巡检与提建议（无需写权限）")}
                            </SelectItem>
                            <SelectItem value="dispatch_only" disabled={!globalAllows.agent_tasks_write}>
                              {t("受控派单 · 可派单与答复，审方案与验收需本机确认")}
                            </SelectItem>
                            <SelectItem value="full_collab" disabled={!globalAllows.agent_tasks_write}>
                              {t("完整协作 · 可派单、审方案、验收与更换执行者")}
                            </SelectItem>
                          </SelectGroup>
                        </SelectContent>
                      </Select>
                    </Field>

                    {editor.agentTaskRole !== "assistant_only" ? (
                      <label className="flex cursor-pointer items-center justify-between gap-3 rounded-md border bg-background/60 px-3 py-2 text-sm">
                        <div className="flex min-w-0 flex-col gap-0.5">
                          <span className="text-xs font-medium text-foreground">
                            {t("强制此令牌派单逐单审批入箱")}
                          </span>
                          <span className="text-[11px] text-muted-foreground">
                            {t("即使全局设为直接入箱，此令牌发来的任务仍需你逐单确认。")}
                          </span>
                        </div>
                        <Switch
                          checked={editor.requireTaskApproval}
                          onCheckedChange={(checked) =>
                            setEditor((prev) => (prev ? { ...prev, requireTaskApproval: checked } : null))
                          }
                        />
                      </label>
                    ) : null}
                  </div>
                ) : null}
              </div>

              <Field className="gap-2">
                <FieldLabel htmlFor="token-root-scope">{t("目录范围")}</FieldLabel>
                <Select
                  value={editor.rootMode}
                  onValueChange={(value) => {
                    const nextMode = value as "global" | "selected";
                    setEditor(prev => prev ? {
                      ...prev,
                      rootMode: nextMode,
                      selectedRoots: nextMode === "selected" && prev.selectedRoots.length === 0
                        ? treeRoots.slice(0, 1).map(n => n.scope)
                        : prev.selectedRoots,
                    } : null);
                  }}
                >
                  <SelectTrigger id="token-root-scope" className="w-full">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectGroup>
                      <SelectItem value="global">{t("跟随全局已授权目录")}</SelectItem>
                      <SelectItem value="selected" disabled={treeRoots.length === 0}>
                        {t("仅限部分已授权目录")}
                      </SelectItem>
                    </SelectGroup>
                  </SelectContent>
                </Select>
                {editor.rootMode === "selected" ? (
                  <>
                    <div className="flex max-h-52 flex-col gap-0.5 overflow-y-auto rounded-md border bg-muted/20 p-2">
                      {treeRoots.length > 0 ? (
                        renderTreeNodes(treeRoots, 0)
                      ) : (
                        <p className="px-2 py-1 text-caption text-muted-foreground">
                          {t("暂无已授权目录")}
                        </p>
                      )}
                    </div>
                    {treeError ? (
                      <p className="text-caption text-status-error" role="alert">{treeError}</p>
                    ) : null}
                    <p className="text-caption text-muted-foreground">
                      {t("仅可从「权限」已授权的目录及其子目录中勾选")}
                    </p>
                  </>
                ) : null}
              </Field>

              {editorError ? (
                <p className="text-caption text-status-error" role="alert">{editorError}</p>
              ) : null}
            </FieldGroup>
          ) : null}

          <DialogFooter className="gap-2">
            <Button type="button" variant="outline" disabled={busy} onClick={() => setEditor(null)}>
              {t("取消")}
            </Button>
            <Button type="button" disabled={busy} onClick={() => void submitEditor()}>
              {editor?.mode === "edit" ? t("保存修改") : t("生成专用令牌")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 一次性明文展示弹窗 */}
      <Dialog open={revealed !== null} onOpenChange={(open) => { if (!open) { setRevealed(null); setRevealCopyError(null); clearCopiedFeedback(); } }}>
        <DialogContent
          className="max-w-2xl gap-4 rounded-xl"
          onPointerDownOutside={(event) => event.preventDefault()}
        >
          <DialogHeader className="gap-1.5">
            <div className="flex items-center gap-2">
              <ShieldAlert className="size-4 shrink-0 text-status-warning" />
              <DialogTitle className="text-base font-bold">
                {revealed?.mode === "rotated" ? t("请立即保存新专用令牌") : t("请立即保存 Muse 专用令牌")}
              </DialogTitle>
            </div>
            <DialogDescription className="text-caption">
              {t("本机仅保存令牌哈希，不落盘明文。关闭此窗口后，在 Muse 首次连接成功或软件重启前，仍可在列表中直接点击「复制令牌」。")}
            </DialogDescription>
          </DialogHeader>

          {revealed ? (() => {
            const revealedOrigin = hasPermission ? publicAddress(snapshot) : null;
            const revealedInstructions = instructionsForToken(revealed.token, revealedOrigin);
            const revealedDisabledTip = !revealedInstructions ? disabledInstructionsReason(revealed.token, revealedOrigin) : null;
            const revealedCopied =
              !!revealedInstructions &&
              clipboard?.tokenId === revealed.token.id &&
              clipboard.instructions === revealedInstructions &&
              clipboard.copied;
            const revealedTokenCopied = copiedTokenId === revealed.token.id;
            const revealedCopyInstrButton = (
              <Button
                type="button"
                size="sm"
                variant={revealedInstructions ? "default" : "outline"}
                className="px-2.5"
                disabled={busy || !revealedInstructions}
                onClick={() => void copyInstructions(revealed.token, revealedOrigin)}
              >
                <CopyLabel
                  copied={revealedCopied}
                  icon={<Clipboard className="size-4 shrink-0" />}
                  label={t("复制接入说明")}
                  copiedLabel={t("说明已复制")}
                />
              </Button>
            );
            return (
              <div className="flex flex-col gap-3">
                <div className="flex items-center gap-2 rounded-md border bg-muted/40 p-3">
                  <code className="min-w-0 flex-1 select-text break-all font-mono text-caption text-foreground">
                    {revealed.visible ? revealed.secret : `${revealed.token.token_hint}  (••••••••••••••••••••)`}
                  </code>
                  <Button
                    type="button"
                    size="icon-sm"
                    variant="ghost"
                    aria-label={revealed.visible ? t("隐藏明文") : t("显示明文")}
                    onClick={() => setRevealed(prev => prev ? { ...prev, visible: !prev.visible } : null)}
                  >
                    {revealed.visible ? <EyeOff className="size-4" /> : <Eye className="size-4" />}
                  </Button>
                </div>

                <div className="flex flex-wrap gap-2">
                  {revealedDisabledTip ? (
                    <Tooltip>
                      <TooltipTrigger asChild>
                        <span className="inline-flex">{revealedCopyInstrButton}</span>
                      </TooltipTrigger>
                      <TooltipContent>{revealedDisabledTip}</TooltipContent>
                    </Tooltip>
                  ) : (
                    revealedCopyInstrButton
                  )}
                  <Button
                    type="button"
                    size="sm"
                    variant={revealedInstructions ? "outline" : "default"}
                    className="px-2.5"
                    disabled={busy}
                    onClick={() => void copySecret(revealed.token.id, revealed.secret)}
                  >
                    <CopyLabel
                      copied={revealedTokenCopied}
                      icon={<Copy className="size-4 shrink-0" />}
                      label={t("安全复制令牌")}
                      copiedLabel={t("令牌已复制")}
                    />
                  </Button>
                </div>

                {revealedDisabledTip ? (
                  <p className="text-caption text-muted-foreground" role="status">
                    {t("当前暂不可复制接入说明：{0}；就绪后可在下方令牌列表随时复制。", revealedDisabledTip)}
                  </p>
                ) : null}

                {revealCopyError ? (
                  <p className="text-caption text-status-error" role="alert">
                    {diagnostic(revealCopyError)}
                  </p>
                ) : null}
              </div>
            );
          })() : null}

          <DialogFooter className="gap-2">
            <Button type="button" onClick={() => { setRevealed(null); setRevealCopyError(null); clearCopiedFeedback(); }}>
              {t("我已妥善保存")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
