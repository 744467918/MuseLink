import { useLanguage } from "@/lib/i18n";
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  AlertTriangle,
  Bot,
  Compass,
  ExternalLink,
  GitBranch,
  Info,
  LayoutDashboard,
  Link2,
  PanelLeftClose,
  PanelLeftOpen,
  Pause,
  Play,
  ScrollText,
  Settings as SettingsIcon,
  ShieldCheck,
  Smartphone,
  X,
} from "lucide-react";
import { toast } from "sonner";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Toaster } from "@/components/ui/sonner";
import { AppTooltip, Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/components/ui/tooltip";
import { Spinner } from "@/components/ui/spinner";
import { StatusBadge } from "@/components/status-badge";
import { ConfirmAction, Notice, type Confirmation } from "@/components/feedback";
import ApprovalDialog from "@/components/approval-dialog";
import ConnectionSwitchDialog from "@/components/connection-switch-dialog";
import ChangelogDialog from "@/components/changelog-dialog";
import { GrantAnnouncements, GrantTime } from "@/components/grant-time";
import LocalMcpPage from "@/components/local-mcp-card";
import RemoteApprovalPanel from "@/components/remote-approval-panel";
import RevokeTimedGrantsDialog from "@/components/revoke-timed-grants-dialog";
import UpdateNotice from "@/components/update-notice";
import { ConnectAgentButton } from "@/components/tasks/brand-logos";
import appIcon from "../src-tauri/icons/128x128.png";
import { useBridge, type BridgeModel, type TunnelStatus } from "@/lib/use-bridge";
import { useUpdater } from "@/lib/use-updater";
import { detectBrowserLanguage, LanguageProvider } from "@/lib/i18n";
import { connectionPresentation } from "@/lib/connection-presentation";
import { providerToolAvailable, readSetupVerification, setupStorageKey } from "@/lib/setup-progress";
import { hasFileGrant } from "@/lib/agent-setup";
import { useDeviceName } from "@/lib/use-device-name";
import { cn } from "@/lib/utils";
import Overview from "@/pages/overview";

const Connection = lazy(() => import("@/pages/connection"));
const Roots = lazy(() => import("@/pages/roots"));
const Tasks = lazy(() => import("@/pages/tasks"));
const Logs = lazy(() => import("@/pages/logs"));
const Settings = lazy(() => import("@/pages/settings"));
const About = lazy(() => import("@/pages/about"));
const SetupGuide = lazy(() => import("@/components/setup-guide"));

const PAGE_TITLES = {
  overview: "概览",
  tasks: "协作",
  agents: "连接 Agent",
  connection: "连接",
  roots: "权限",
  cross_device: "跨设备",
  logs: "日志",
  settings: "设置",
  about: "关于",
} as const;
type PageId = keyof typeof PAGE_TITLES;

const legacyGuidePreference = "muse-connector:setup-in-progress";
const sidebarCollapsedKey = "muselink:sidebar-collapsed";

function shouldResumeGuide(key: string, useLegacy: boolean) {
  try {
    return localStorage.getItem(key) === "1" || (useLegacy && localStorage.getItem(legacyGuidePreference) === "1");
  } catch {
    return false;
  }
}

function readSidebarPreference(): boolean | null {
  try {
    const raw = localStorage.getItem(sidebarCollapsedKey);
    if (raw === "1") return true;
    if (raw === "0") return false;
  } catch {
    // 忽略受限存储
  }
  return null;
}

export default function App() {
  const bridge = useBridge();
  const fallbackLanguage = useMemo(detectBrowserLanguage, []);
  return (
    <LanguageProvider language={bridge.snapshot?.desktop.language ?? fallbackLanguage}>
      <AppContent bridge={bridge} />
    </LanguageProvider>
  );
}

function AppContent({ bridge }: { bridge: BridgeModel }) {
  const { t, diagnostic } = useLanguage();
  const loadingPage = (
    <div className="page-stack" aria-label={t("正在加载")}>
      <Skeleton className="h-44 w-full" />
      <Skeleton className="h-36 w-full" />
    </div>
  );
  const { snapshot: s, busy, error } = bridge;
  const [page, setPage] = useState<PageId>("overview");
  const [visited, setVisited] = useState(() => new Set<PageId>());
  const [connectionDirty, setConnectionDirty] = useState(false);
  const [taskFocusRequest, setTaskFocusRequest] = useState<{ taskId: string | null; nonce: number } | null>(null);
  const [viewportWidth, setViewportWidth] = useState(() => (typeof window === "undefined" ? 1160 : window.innerWidth));
  const [sidebarPref, setSidebarPref] = useState<boolean | null>(readSidebarPreference);
  const [railAnimated, setRailAnimated] = useState(false);
  const [showInitialSkeleton, setShowInitialSkeleton] = useState(false);

  useEffect(() => {
    const onResize = () => setViewportWidth(window.innerWidth);
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  useEffect(() => {
    if (s) {
      setShowInitialSkeleton(false);
      return;
    }
    const timer = window.setTimeout(() => setShowInitialSkeleton(true), 220);
    return () => window.clearTimeout(timer);
  }, [s]);

  const forceCompactRail = viewportWidth < 760;
  const autoCompactRail = viewportWidth < 920;
  const railCollapsed = forceCompactRail ? true : (sidebarPref ?? autoCompactRail);

  const toggleSidebar = () => {
    if (forceCompactRail) return;
    setRailAnimated(true);
    const next = !railCollapsed;
    setSidebarPref(next);
    try {
      localStorage.setItem(sidebarCollapsedKey, next ? "1" : "0");
    } catch {
      // 忽略存储异常
    }
  };

  const pendingTaskApprovals = s?.agent_tasks?.pending_approvals?.length ?? 0;
  const taskAttentionCount = s?.agent_tasks?.needs_attention_count ?? pendingTaskApprovals;
  const taskQueuedCount = s?.agent_tasks?.queued_count ?? 0;
  const mcpSnap = s?.agent_tasks;
  const mcpStatusTone: "connected" | "warning" | "idle" | "off" = !mcpSnap?.enabled
    ? "off"
    : !mcpSnap.mcp_running || mcpSnap.mcp_last_auth_error_at
      ? "warning"
      : mcpSnap.mcp_last_seen_at
        ? "connected"
        : "idle";

  const [confirmation, setConfirmation] = useState<Confirmation | null>(null);
  const [focusRequest, setFocusRequest] = useState<{ page: string; target: string } | null>(null);
  const [guideOverride, setGuideMode] = useState<"hidden" | "collapsed" | "expanded" | null>(null);
  const [guideSpace, setGuideSpace] = useState(0);
  const [guideActivation, setGuideActivation] = useState(0);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [changelogModal, setChangelogModal] = useState<"all" | "release" | null>(null);
  const [revokeBannerOpen, setRevokeBannerOpen] = useState(false);
  const [revokeBannerPreselect, setRevokeBannerPreselect] = useState<string[] | null>(null);
  const [clearLogsRequest, setClearLogsRequest] = useState<{ nonce: number; defaultScope: "deleted_muses" | "all" } | null>(null);
  const openUpdatePromptRef = useRef<() => void>(() => {});
  const updater = useUpdater(s, bridge.windowVisible, () => openUpdatePromptRef.current());
  const activeTimedGrants = s?.timed_grants ?? [];
  const upcomingScheduleAlerts = s?.scheduled_grants?.upcoming_alerts ?? [];
  const scroll = useRef<HTMLDivElement>(null);
  const confirmationTrigger = useRef<HTMLElement | null>(null);
  const clearGuideTestError = useRef(false);
  const storageKey = s ? setupStorageKey(s) : "";
  const useLegacyGuide = s?.profile === "production" && s.initialized;
  const museEverConnected = Boolean(
    s && !s.fresh_setup && s.agent_ready && s.connection_configured
      && (s.agent_tokens.some((tok) => Boolean(tok.last_used_at || tok.muse_name)) || Boolean(s.stats.file_activity.last_request)),
  );
  const resumeGuide = useMemo(
    () => !!storageKey && !museEverConnected && shouldResumeGuide(storageKey, useLegacyGuide),
    [storageKey, useLegacyGuide, museEverConnected],
  );
  const guideMode = guideOverride ?? (resumeGuide ? "collapsed" : "hidden");
  const guideVisible = guideMode !== "hidden";
  const guiding = guideMode === "expanded";
  const guideSuspended = dialogOpen || confirmation !== null;
  const rememberGuide = useCallback((inProgress: boolean) => {
    if (!storageKey) return;
    try {
      if (inProgress) localStorage.setItem(storageKey, "1");
      else localStorage.removeItem(storageKey);
      if (useLegacyGuide) localStorage.removeItem(legacyGuidePreference);
    } catch {
      // 浏览器存储不可用时仍保留本次会话的进度。
    }
  }, [storageKey, useLegacyGuide]);
  useEffect(() => {
    if (museEverConnected && storageKey) rememberGuide(false);
  }, [museEverConnected, storageKey, rememberGuide]);
  const dismissGuide = useCallback(() => {
    setGuideMode("hidden");
    rememberGuide(false);
  }, [rememberGuide]);
  const handleGuideProgress = useCallback((inProgress: boolean) => {
    rememberGuide(inProgress && !museEverConnected);
  }, [rememberGuide, museEverConnected]);
  const verified = !!storageKey && readSetupVerification(storageKey + ":agent")?.read === true;
  const guideCompleted = verified || museEverConnected;
  const hasPartialSetup = Boolean(s && (s.access_configured || s.agent_ready || s.connection_configured));
  const guideCanContinue = !guideCompleted && (guideOverride === "hidden" || hasPartialSetup);
  const showSidebarGuideCard = Boolean(s && !guideCompleted && !guiding && (guideVisible || s.fresh_setup));

  const confirm = (value: Confirmation) => {
    confirmationTrigger.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    bridge.setError(null);
    setConfirmation(value);
  };
  const selectPage = useCallback((next: PageId, target?: string) => {
    setVisited((previous) => (previous.has(next) ? previous : new Set(previous).add(next)));
    setPage(next);
    setFocusRequest(target ? { page: next, target } : null);
  }, []);
  const navigate = useCallback((next: string, target?: string) => {
    const nextPage = (next in PAGE_TITLES ? next : "overview") as PageId;
    if (nextPage === page) {
      if (target) setFocusRequest({ page: nextPage, target });
      return;
    }
    if (page === "connection" && connectionDirty) {
      confirm({
        title: t("连接方式尚未应用"),
        description: t("草稿会保留。当前连接继续使用已生效的配置，返回连接页后可继续编辑。"),
        action: t("保留草稿并离开"),
        execute: async () => {
          selectPage(nextPage, target);
          return true;
        },
      });
    } else {
      selectPage(nextPage, target);
    }
  }, [page, connectionDirty, selectPage, t]);

  const lastTaskFocusNonceRef = useRef<number>(0);

  useEffect(() => {
    if (!isTauri()) return;
    let disposed = false;
    type TaskFocusPayload = { task_id?: string | null; nonce?: number } | string | null;
    const applyFocus = (payload: TaskFocusPayload) => {
      if (disposed || payload === undefined) return;
      const taskId = typeof payload === "string" || payload === null ? payload : (payload.task_id ?? null);
      const nonce = typeof payload === "object" && payload !== null && typeof payload.nonce === "number"
        ? payload.nonce
        : Date.now();
      if (nonce <= lastTaskFocusNonceRef.current) return;
      lastTaskFocusNonceRef.current = nonce;
      selectPage("tasks");
      setTaskFocusRequest({ taskId, nonce });
    };
    void invoke<{ task_id: string | null; nonce: number } | null>("take_pending_task_focus")
      .then((pending) => {
        if (pending) applyFocus(pending);
      })
      .catch(() => {});
    const sub = listen<TaskFocusPayload>("navigate-to-tasks", ({ payload }) => {
      applyFocus(payload);
      void invoke("take_pending_task_focus").catch(() => {});
    });
    return () => {
      disposed = true;
      void sub.then((stop) => stop());
    };
  }, [selectPage]);

  const deviceName = useDeviceName(
    bridge,
    verified || (!guiding && page === "connection" && !!s?.agent_ready && !!s.desktop.device_name),
    (name, copy, pending) => {
      if (!pending) {
        toast.success(t("设备名称已保存"));
        return;
      }
      toast(t("本机已改名为「{0}」", name), {
        id: "device-name-update",
        position: guiding ? "top-left" : "bottom-right",
        description: t("请在 Muse 中更新这台设备的名称。"),
        action: {
          label: t(copy ? "复制改名说明" : "查看改名状态"),
          onClick: () => {
            if (copy) {
              void copy().then((ok) => {
                if (ok) toast.success(t("改名说明已复制，请粘贴给 Muse。"));
                else navigate("connection", "connection-device-name");
              });
            } else {
              navigate("connection", "connection-device-name");
            }
          },
        },
      });
    },
  );
  useEffect(() => {
    if (!deviceName.pending) toast.dismiss("device-name-update");
  }, [deviceName.pending]);
  useEffect(() => {
    const viewport = scroll.current?.querySelector('[data-slot="scroll-area-viewport"]');
    if (!viewport) return;
    if (typeof viewport.scrollTo === "function") viewport.scrollTo(0, 0);
    else viewport.scrollTop = 0;
  }, [page]);
  useEffect(() => {
    if (!guideVisible) return;
    const checkDialogs = () => setDialogOpen(!!document.querySelector('[data-slot="dialog-content"], [data-slot="alert-dialog-content"]'));
    const observer = new MutationObserver(checkDialogs);
    observer.observe(document.body, { childList: true });
    checkDialogs();
    return () => observer.disconnect();
  }, [guideVisible]);
  useEffect(() => {
    if (!focusRequest || focusRequest.page !== page || confirmation || dialogOpen) return;
    const content = scroll.current;
    if (!content) return;
    const focusTarget = () => {
      const target = document.getElementById(focusRequest.target);
      if (!target || !content.contains(target) || !target.getClientRects().length || target.matches(":disabled")) return;
      observer.disconnect();
      target.scrollIntoView({ block: "start", inline: "nearest" });
      target.focus({ preventScroll: true });
      setFocusRequest((current) => (current === focusRequest ? null : current));
    };
    const observer = new MutationObserver(focusTarget);
    observer.observe(content, { childList: true, subtree: true, attributes: true, attributeFilter: ["hidden", "disabled"] });
    focusTarget();
    return () => observer.disconnect();
  }, [confirmation, dialogOpen, focusRequest, page]);

  openUpdatePromptRef.current = () => {
    selectPage("about");
    if (updater.phase !== "downloading" && updater.phase !== "verifying" && updater.phase !== "installing") {
      setChangelogModal("release");
    }
  };
  const expandGuide = () => {
    setGuideMode("expanded");
    setGuideActivation((value) => value + 1);
  };
  const testPublicConnection = (fromGuide = false) => {
    const address = s?.status.url;
    if (!s || !address || s.profile !== "production" || !s.status.api_up || !s.status.funnel_up || busy) return;
    const agent = fromGuide || s.agent_ready;
    if (agent && !s.agent_ready) return;
    if (!agent && !(s.legacy_api_enabled && s.initialized)) return;
    const tailnetOnly = s.desktop.provider.kind === "tailscale_serve";
    clearGuideTestError.current = fromGuide;
    confirm({
      title: tailnetOnly ? t("测试此 Tailnet 入口？") : t("测试此公网入口？"),
      description: agent
        ? t("将从本机尝试访问 {0} 的健康接口作连接参考。若本机使用代理/VPN 或路由器不支持回流，自检可能无法确认，仍可直接交由 Muse 实测。", address)
        : t("将使用文件令牌检查 {0} 的 File Bridge 健康接口。", address),
      action: tailnetOnly ? t("测试 Tailnet 连接") : t("测试公网健康"),
      execute: async () => {
        const result = await bridge.run<{ verified?: boolean; inconclusive?: boolean; message?: string }>(
          tailnetOnly ? t("正在测试 Tailnet 连接") : t("正在测试公网"),
          "test_public_connection",
          { agent },
        );
        if (!result.ok) return false;
        if (result.data?.inconclusive) {
          toast.warning(diagnostic(result.data.message || t("本机自检未能确认，请直接由 Muse 实测")));
        } else {
          toast.success(
            result.data?.message
              ? diagnostic(result.data.message)
              : (tailnetOnly ? t("Tailnet 健康接口已验证") : t("公网健康接口已验证")),
          );
        }
        return true;
      },
    });
  };
  const triggerInstallUpdate = () => {
    const targetVersion = updater.result?.version;
    if (!targetVersion || !updater.result?.can_install_in_app || updater.busy) return;
    const hasActiveService = Boolean(
      s && (s.desktop.desired_enabled || s.status.api_up || s.status.funnel_up || s.pending_approvals.length > 0),
    );
    const startInstall = () => {
      if (page !== "about") selectPage("about");
      void updater.installUpdate();
    };
    if (!hasActiveService) {
      startInstall();
      return;
    }
    confirm({
      title: t("确认安装更新 v{0}？", targetVersion),
      description: t("下载并校验通过后，将短暂暂停当前连接、停止本地索引服务并自动重启完成升级。"),
      action: t("开始更新"),
      execute: async () => {
        if (page !== "about") selectPage("about");
        void updater.installUpdate();
        return true;
      },
    });
  };

  const paused = !s?.desktop.desired_enabled;
  const toggleConnection = async () => {
    const result = await bridge.run<TunnelStatus>(
      paused ? "startConnection" : "pauseConnection",
      "toggle_connection",
      { enable: paused },
    );
    if (!paused && result.ok) toast.success(diagnostic(result.data.note));
  };
  const connectionBusy = busy === "startConnection" || busy === "pauseConnection";
  const transitional = connectionBusy || s?.status.health === "Starting" || s?.status.health === "Stopping";
  const stopping = busy === "pauseConnection" || s?.status.health === "Stopping";
  const presentation = connectionPresentation(t, s, busy);
  const needsAttention = !!s?.connection_configured && !s.setup_error && (presentation.tone === "warning" || presentation.tone === "error");
  const showConnectionControl = !!s && (!paused || (s.connection_configured && !guiding));
  const bannerGroups = (["full", "sandbox"] as const)
    .map((tier) => ({
      tier,
      grants: activeTimedGrants
        .filter((g) => g.tier === tier)
        .sort((a, b) => a.expires_at_ms - b.expires_at_ms),
    }))
    .filter((group) => group.grants.length > 0);

  const navGroups: Array<{
    groupLabel: string;
    items: Array<{
      id: PageId;
      label: string;
      icon: typeof LayoutDashboard;
      beta?: boolean;
      count?: number;
      countTone?: "warning" | "muted";
      dotTone?: "warning" | "success";
      tooltipExtra?: string;
    }>;
  }> = [
    {
      groupLabel: t("工作台"),
      items: [
        { id: "overview", label: t("概览"), icon: LayoutDashboard },
        {
          id: "tasks",
          label: t("协作"),
          icon: GitBranch,
          beta: true,
          count: taskAttentionCount > 0 ? taskAttentionCount : taskQueuedCount > 0 ? taskQueuedCount : undefined,
          countTone: taskAttentionCount > 0 ? "warning" : "muted",
          dotTone: taskAttentionCount > 0 ? "warning" : undefined,
          tooltipExtra: [
            taskAttentionCount > 0 ? t("{0} 项待处理", taskAttentionCount) : "",
            taskQueuedCount > 0 ? t("{0} 项等待本机 Agent 接取", taskQueuedCount) : "",
          ].filter(Boolean).join(" · ") || undefined,
        },
      ],
    },
    {
      groupLabel: t("连接与安全"),
      items: [
        {
          id: "connection",
          label: t("连接"),
          icon: Link2,
          dotTone: connectionDirty || needsAttention ? "warning" : undefined,
        },
        {
          id: "roots",
          label: t("权限"),
          icon: ShieldCheck,
          count: s?.pending_approvals?.length ? s.pending_approvals.length : undefined,
          countTone: "warning",
          dotTone: s?.pending_approvals?.length ? "warning" : undefined,
        },
        ...(s?.exec_supported !== false
          ? [
              {
                id: "cross_device" as PageId,
                label: t("跨设备"),
                icon: Smartphone,
                count:
                  s?.remote_approval.enabled && s.remote_approval.active_clients > 0
                    ? s.remote_approval.active_clients
                    : undefined,
                countTone: "muted" as const,
                dotTone:
                  s?.remote_approval.enabled &&
                  !s.remote_approval.has_pin &&
                  s.profile !== "development" &&
                  s.desktop.provider.kind !== "tailscale_serve"
                    ? ("warning" as const)
                    : s?.remote_approval.enabled && s.remote_approval.active_clients > 0
                      ? ("success" as const)
                      : undefined,
                tooltipExtra:
                  s?.remote_approval.enabled && s.remote_approval.active_clients > 0
                    ? t("在线 {0} 台", s.remote_approval.active_clients)
                    : undefined,
              },
            ]
          : []),
      ],
    },
    {
      groupLabel: t("观测"),
      items: [
        { id: "logs", label: t("日志"), icon: ScrollText },
      ],
    },
  ];

  const footerNavItems: Array<{
    id: PageId;
    label: string;
    icon: typeof SettingsIcon;
    dotTone?: "success";
    tooltipExtra?: string;
  }> = [
    { id: "settings", label: t("设置"), icon: SettingsIcon },
    {
      id: "about",
      label: t("关于"),
      icon: Info,
      dotTone: updater.hasUpdate ? "success" : undefined,
      tooltipExtra: updater.hasUpdate && updater.result?.version ? t("发现新版本 v{0}", updater.result.version) : undefined,
    },
  ];

  const renderNavButton = (item: {
    id: PageId;
    label: string;
    icon: typeof LayoutDashboard;
    beta?: boolean;
    count?: number;
    countTone?: "warning" | "muted";
    dotTone?: "warning" | "success";
    tooltipExtra?: string;
  }) => {
    const active = page === item.id;
    const Icon = item.icon;
    const btn = (
      <button
        key={item.id}
        type="button"
        aria-current={active ? "page" : undefined}
        onClick={() => navigate(item.id)}
        className={cn(
          "group relative flex w-full cursor-pointer items-center rounded-md text-[13px] font-medium transition-colors focus-visible:outline focus-visible:outline-ring",
          railCollapsed ? "h-[34px] justify-center px-0" : "h-[34px] justify-between gap-2 px-2.5",
          active
            ? "bg-surface-rail-active text-foreground"
            : "text-muted-foreground hover:bg-surface-rail-hover hover:text-foreground",
        )}
      >
        <span className={cn("flex min-w-0 items-center", railCollapsed ? "justify-center" : "gap-2.5")}>
          <Icon className={cn("size-4 shrink-0", active ? "text-foreground" : "text-muted-foreground group-hover:text-foreground")} />
          {!railCollapsed ? (
            <span className="inline-flex min-w-0 items-center gap-1.5">
              <span className="truncate">{item.label}</span>
              {item.beta ? (
                <span className="shrink-0 rounded-full border border-link-accent/65 px-1.5 py-0 text-[10px] leading-[15px] font-medium text-link-accent">
                  Beta
                </span>
              ) : null}
            </span>
          ) : null}
        </span>

        {!railCollapsed ? (
          <span className="flex shrink-0 items-center gap-1.5">
            {typeof item.count === "number" && item.count > 0 ? (
              <span
                className={cn(
                  "inline-flex min-w-5 items-center justify-center rounded-full px-1.5 py-0 text-[10px] leading-4 font-semibold tabular-nums",
                  item.countTone === "warning"
                    ? "bg-banner-sandbox-bg text-warning-foreground"
                    : "bg-secondary text-muted-foreground",
                )}
              >
                {item.count}
              </span>
            ) : item.dotTone ? (
              <span
                className={cn(
                  "size-1.5 shrink-0 rounded-full",
                  item.dotTone === "success" ? "bg-status-success" : "bg-status-warning",
                )}
                aria-hidden="true"
              />
            ) : null}
          </span>
        ) : item.dotTone || (typeof item.count === "number" && item.count > 0) ? (
          <span
            className={cn(
              "absolute top-1.5 right-1.5 size-1.5 rounded-full",
              item.dotTone === "success"
                ? "bg-status-success"
                : item.countTone === "muted" && !item.dotTone
                  ? "bg-muted-foreground"
                  : "bg-status-warning",
            )}
            aria-hidden="true"
          />
        ) : null}
      </button>
    );

    if (!railCollapsed && !item.tooltipExtra) return btn;
    return (
      <Tooltip key={item.id}>
        <TooltipTrigger asChild>{btn}</TooltipTrigger>
        <TooltipContent side="right">
          {item.tooltipExtra ? `${item.label} · ${item.tooltipExtra}` : item.label}
        </TooltipContent>
      </Tooltip>
    );
  };

  const globalNotices = (
    <>
      {error && !confirmation && !(needsAttention && error === s?.status.note) ? (
        <Notice title={t("操作未完成")} error>
          <p>{diagnostic(error)}</p>
          <Button variant="ghost" size="sm" onClick={() => bridge.setError(null)}>
            <X data-icon="inline-start" />
            {t("收起提示")}
          </Button>
        </Notice>
      ) : null}
      {s?.setup_error && !s.fresh_setup ? (
        <Notice title={t("配置需要修复")} tone="warning">
          {diagnostic(s.setup_error)}
        </Notice>
      ) : null}
      {needsAttention && !guiding ? (
        <Notice
          title={
            s.status.health === "Conflict" && !s.status.api_up
              ? t("本地端口冲突")
              : s.status.tailscale_out_of_sync && s.status.health === "Up"
                ? t("Tailscale 同步状态异常")
                : t("连接需要处理")
          }
          tone={presentation.tone === "error" ? "error" : "warning"}
        >
          <p>
            {s.status.tailscale_out_of_sync && s.status.health === "Up"
              ? t("检测到本机 Tailscale 可能无法连接协调服务器，可能导致连接中断。请先查看 Tailscale 同步状态，并检查本机代理/VPN 分流规则。")
              : s.agent_ready &&
                  s.status.agent_public_verified === false &&
                  !s.status.agent_probe_inconclusive &&
                  !s.status.agent_peer_verified_at &&
                  s.status.health === "Up"
                ? s.desktop.provider.kind === "tailscale_serve"
                  ? t("Muse 专用令牌的 Tailnet 验证未通过，请重试。")
                  : t("Muse 专用令牌的公网验证未通过，请重试。")
                : diagnostic(s.status.note)}
          </p>
          {s.status.note.includes("HTTPS Certificates") ? (
            <div className="mt-2 flex flex-wrap gap-2">
              <Button
                type="button"
                size="sm"
                variant="outline"
                disabled={!!busy}
                onClick={() => void bridge.run(t("正在打开 Tailscale DNS 设置"), "open_tool_setup", { tool: "tailscale_dns" })}
              >
                <ExternalLink data-icon="inline-start" />
                {t("打开 Tailscale DNS 设置")}
              </Button>
            </div>
          ) : null}
        </Notice>
      ) : null}
      {s?.log_errors?.length ? (
        <Notice title={t("日志未能完整保存")} error>
          {s.log_errors.map(diagnostic).join(" · ")}
        </Notice>
      ) : null}
    </>
  );

  const isWindowsFrameless = useMemo(
    () =>
      isTauri() &&
      (s
        ? s.platform === "windows"
        : typeof navigator !== "undefined" && /Windows/i.test(navigator.userAgent)),
    [s?.platform],
  );
  const [windowMaximized, setWindowMaximized] = useState(false);

  useEffect(() => {
    if (!isWindowsFrameless) return;
    let active = true;
    let unlisten: (() => void) | null = null;
    try {
      const appWindow = getCurrentWindow();
      const syncMaximized = () => {
        void appWindow
          .isMaximized()
          .then((value) => {
            if (active) setWindowMaximized(value);
          })
          .catch(() => {});
      };
      syncMaximized();
      void appWindow
        .onResized(() => {
          syncMaximized();
        })
        .then((fn) => {
          if (active) unlisten = fn;
          else fn();
        })
        .catch(() => {});
    } catch {
      // Ignore outside Tauri runtime (e.g. headless reliability tests).
    }
    return () => {
      active = false;
      unlisten?.();
    };
  }, [isWindowsFrameless]);

  const handleWindowMinimize = useCallback(() => {
    try {
      void getCurrentWindow().minimize();
    } catch {
      // Ignore outside Tauri runtime.
    }
  }, []);

  const handleWindowToggleMaximize = useCallback(() => {
    try {
      void getCurrentWindow().toggleMaximize();
    } catch {
      // Ignore outside Tauri runtime.
    }
  }, []);

  const handleWindowClose = useCallback(() => {
    try {
      void getCurrentWindow().close();
    } catch {
      // Ignore outside Tauri runtime.
    }
  }, []);

  const hasGlobalNotices = Boolean(
    (error && !confirmation && !(needsAttention && error === s?.status.note)) ||
      (s?.setup_error && !s.fresh_setup) ||
      (needsAttention && !guiding) ||
      s?.log_errors?.length,
  );

  return (
    <TooltipProvider>
      <main
        className="flex h-full flex-col overflow-hidden border-t border-border bg-background"
        style={{ "--setup-guide-space": `${guiding ? guideSpace : 0}px` } as CSSProperties}
      >
        <GrantAnnouncements snapshot={s} />

        {/* 顶部全宽安全横幅：限时免审批状态始终置顶不可遮挡 */}
        {bannerGroups.map(({ tier, grants }) => {
          const leadGrant = grants[0];
          const isMulti = grants.length > 1;
          const groupRunningJobs = grants.reduce((sum, g) => sum + g.running_jobs, 0);
          const groupRunningMuseCount = grants.filter((g) => g.running_jobs > 0).length;
          const multiTemplate = isMulti
            ? tier === "full"
              ? t("完全放行状态：{0} 等 {1} 个 Muse", "\u0000", grants.length)
              : t("沙箱内免审批状态：{0} 等 {1} 个 Muse", "\u0000", grants.length)
            : null;
          const [multiBefore, multiAfter] = multiTemplate ? multiTemplate.split("\u0000") : ["", ""];
          const singleTemplate = !isMulti
            ? tier === "full"
              ? t("完全放行状态：{0}", "\u0000")
              : t("沙箱内免审批状态：{0}", "\u0000")
            : null;
          const [singleBefore, singleAfter] = singleTemplate ? singleTemplate.split("\u0000") : ["", ""];
          return (
            <div
              key={tier}
              role="group"
              className={`flex shrink-0 flex-wrap items-center justify-between gap-2 border-b px-4 py-1.5 text-xs font-medium ${
                tier === "full"
                  ? "border-status-error/30 bg-banner-full-bg text-banner-full-fg"
                  : "border-status-warning/30 bg-banner-sandbox-bg text-banner-sandbox-fg"
              }`}
            >
              <div className="flex min-w-0 flex-wrap items-center gap-2">
                <AlertTriangle className="size-3.5 shrink-0" />
                <span className="inline-flex min-w-0 items-center">
                  {isMulti ? (
                    <>
                      <span className="whitespace-pre">{multiBefore}</span>
                      <Tooltip>
                        <TooltipTrigger asChild>
                          <button
                            type="button"
                            onClick={() => navigate("roots", "auto-exec-section")}
                            className="inline-block max-w-36 cursor-pointer truncate border-b border-current/80 pb-px leading-4 align-bottom transition-colors hover:border-current focus-visible:outline-none"
                          >
                            {leadGrant.token_label}
                          </button>
                        </TooltipTrigger>
                        <TooltipContent
                          side="bottom"
                          align="start"
                          sideOffset={8}
                          className="w-80 max-w-80 rounded-xl border border-tooltip-border bg-tooltip-bg p-3 text-tooltip-fg shadow-lg"
                        >
                          <div className="flex flex-col gap-2">
                            <div className="flex items-center justify-between gap-2 border-b border-border pb-2 text-xs">
                              <span className="font-medium text-muted-foreground">
                                {t("已授权的 Muse（{0}）", grants.length)}
                              </span>
                              {groupRunningMuseCount > 0 ? (
                                <span className="font-medium text-status-warning tabular-nums">
                                  {t("{0} 个执行中", groupRunningMuseCount)}
                                </span>
                              ) : null}
                            </div>
                            <div className="flex flex-col gap-1.5">
                              {grants.map((grant) => (
                                <div
                                  key={grant.grant_id}
                                  className="flex flex-col gap-1 rounded-lg border border-border/80 bg-muted/45 px-2.5 py-2"
                                >
                                  <div className="flex items-center justify-between gap-2">
                                    <div className="flex min-w-0 items-center gap-1.5">
                                      <span className="truncate text-xs font-medium text-foreground">
                                        {grant.token_label}
                                      </span>
                                      <Badge
                                        variant={grant.tier === "full" ? "danger" : "warning"}
                                        className="px-1.5 py-0 text-[10px] leading-4"
                                      >
                                        {grant.tier === "full" ? t("完全放行") : t("沙箱内免审批")}
                                      </Badge>
                                    </div>
                                    {grant.running_jobs > 0 ? (
                                      <span className="inline-flex shrink-0 items-center gap-1 text-[11px] font-medium text-status-warning tabular-nums">
                                        <span className="size-1.5 rounded-full bg-status-warning" aria-hidden="true" />
                                        {t("执行中 · {0}", grant.running_jobs)}
                                      </span>
                                    ) : (
                                      <span className="shrink-0 text-[11px] text-muted-foreground">{t("空闲")}</span>
                                    )}
                                  </div>
                                  <div className="font-mono text-[11px] tabular-nums text-muted-foreground">
                                    <GrantTime snapshot={s} expires={grant.expires_at_ms} mode="remaining" />
                                  </div>
                                  {grant.running_preview ? (
                                    <div className="truncate font-mono text-[11px] text-muted-foreground/85">
                                      {grant.running_preview}
                                    </div>
                                  ) : null}
                                </div>
                              ))}
                            </div>
                          </div>
                        </TooltipContent>
                      </Tooltip>
                      <span className="whitespace-pre">{multiAfter}</span>
                    </>
                  ) : (
                    <>
                      <span className="whitespace-pre">{singleBefore}</span>
                      <AppTooltip content={leadGrant.token_label}>
                        <button
                          type="button"
                          onClick={() => navigate("roots", "auto-exec-section")}
                          className="inline-block max-w-44 cursor-pointer truncate border-b border-current/80 pb-px leading-4 align-bottom transition-colors hover:border-current focus-visible:outline-none"
                        >
                          {leadGrant.token_label}
                        </button>
                      </AppTooltip>
                      <span className="whitespace-pre">{singleAfter}</span>
                    </>
                  )}
                </span>
                <span className="rounded-full bg-black/30 px-2 py-0.5 font-mono tabular-nums">
                  <GrantTime snapshot={s} expires={leadGrant.expires_at_ms} mode={isMulti ? "next" : undefined} />
                </span>
                {groupRunningJobs > 0 ? (
                  <span className="rounded-full bg-black/30 px-2 py-0.5 tabular-nums">
                    {t("命令执行中 · {0}", groupRunningJobs)}
                  </span>
                ) : null}
              </div>
              <Button
                size="sm"
                variant="outline"
                className="h-7 border-white/35 bg-black/30 px-2.5 text-xs text-white hover:bg-black/50 hover:text-white"
                aria-label={[t("收回授权"), tier === "full" ? t("完全放行") : t("沙箱内免审批"), ...grants.map((g) => g.token_label)].join(" · ")}
                disabled={!!busy}
                onClick={() => {
                  setRevokeBannerPreselect(grants.map((g) => g.grant_id));
                  setRevokeBannerOpen(true);
                }}
              >
                {t("收回授权")}
              </Button>
            </div>
          );
        })}

        {s && upcomingScheduleAlerts.length > 0 ? (
          <div
            role="status"
            aria-live="polite"
            className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-border bg-surface-subtle px-4 py-1.5 text-xs text-foreground"
          >
            <div className="flex min-w-0 flex-wrap items-center gap-2">
              <Badge variant={upcomingScheduleAlerts[0].tier === "full" ? "danger" : "warning"}>
                {upcomingScheduleAlerts[0].tier === "full" ? t("完全放行") : t("沙箱内免审批")}
              </Badge>
              <span className="truncate font-medium">
                {t(
                  "即将按预约自动放行 · {0}",
                  upcomingScheduleAlerts[0].label || upcomingScheduleAlerts[0].token_label,
                )}
              </span>
              <span className="rounded-full border border-border px-2 py-0.5 font-mono tabular-nums text-muted-foreground">
                <GrantTime snapshot={s} expires={upcomingScheduleAlerts[0].start_at_ms} />
              </span>
              {upcomingScheduleAlerts.length > 1 ? (
                <span className="text-muted-foreground">
                  {t("另有 {0} 项即将开始", upcomingScheduleAlerts.length - 1)}
                </span>
              ) : null}
            </div>
            <div className="flex shrink-0 items-center gap-1.5">
              <Button
                size="sm"
                variant="outline"
                className="h-7 px-2.5 text-xs"
                disabled={!!busy}
                onClick={() =>
                  void bridge.run(
                    t("正在跳过下一次预约"),
                    "skip_next_scheduled_grant",
                    {
                      ruleId: upcomingScheduleAlerts[0].rule_id,
                      expectedStartAtMs: upcomingScheduleAlerts[0].start_at_ms,
                    },
                    t("已跳过本次预约窗口"),
                  )
                }
              >
                {t("跳过本次")}
              </Button>
              <Button
                size="sm"
                variant="ghost"
                className="h-7 px-2.5 text-xs text-muted-foreground hover:text-foreground"
                disabled={!!busy}
                onClick={() =>
                  void bridge.run(
                    t("正在暂停预约规则"),
                    "set_scheduled_grant_status",
                    { ruleId: upcomingScheduleAlerts[0].rule_id, enabled: false },
                    t("预约规则已暂停"),
                  )
                }
              >
                {t("暂停规则")}
              </Button>
            </div>
          </div>
        ) : null}

        {/* 主体左右工作台壳层（Vercel Geist 暗色风格） */}
        <div className="flex min-h-0 flex-1 overflow-hidden">
          {/* 左侧导航轨：展开 216px / 折叠 56px 图标轨 */}
          <aside
            aria-label={t("主导航")}
            className={cn(
              "flex shrink-0 flex-col border-r border-border bg-surface-rail",
              railAnimated && "transition-[width] duration-150",
              railCollapsed ? "w-[56px]" : "w-[224px]",
            )}
          >
            {/* 品牌头：对齐 Figma test/123（单行 44px 高度 + 20px 图标 + 产品名/版本胶囊 + 收起按钮；Windows 无边框下支持拖拽） */}
            <div
              data-tauri-drag-region={isWindowsFrameless ? "" : undefined}
              className={cn(
                "flex h-11 shrink-0 items-center border-b border-border select-none",
                railCollapsed
                  ? "justify-center px-1.5"
                  : "justify-between gap-2 px-2.5",
              )}
            >
              {!railCollapsed ? (
                <div
                  data-tauri-drag-region={isWindowsFrameless ? "" : undefined}
                  className="flex min-w-0 items-center gap-2"
                >
                  <img
                    src={appIcon}
                    alt=""
                    width={20}
                    height={20}
                    draggable={false}
                    data-tauri-drag-region={isWindowsFrameless ? "" : undefined}
                    className="size-5 shrink-0 rounded-[4px]"
                  />
                  <div
                    data-tauri-drag-region={isWindowsFrameless ? "" : undefined}
                    className="flex min-w-0 items-center gap-1.5"
                  >
                    <span
                      data-tauri-drag-region={isWindowsFrameless ? "" : undefined}
                      className="truncate text-sm leading-5 font-semibold tracking-tight text-foreground"
                    >
                      {t("MuseLink")}
                    </span>
                    {s ? (
                      <Badge
                        variant="outline"
                        data-tauri-drag-region={isWindowsFrameless ? "" : undefined}
                        className="h-[18px] px-1.5 py-0 text-[10px] leading-4"
                      >
                        {s.profile === "development" ? t("开发隔离") : `v${s.version}`}
                      </Badge>
                    ) : null}
                  </div>
                </div>
              ) : null}

              {!forceCompactRail ? (
                <Tooltip>
                  <TooltipTrigger asChild>
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      aria-label={railCollapsed ? t("展开侧边栏") : t("收起侧边栏")}
                      onClick={toggleSidebar}
                      className="size-7 shrink-0 p-0 text-muted-foreground hover:text-foreground"
                    >
                      {railCollapsed ? <PanelLeftOpen className="size-4" /> : <PanelLeftClose className="size-4" />}
                    </Button>
                  </TooltipTrigger>
                  <TooltipContent side="right">
                    {railCollapsed ? t("展开侧边栏") : t("收起侧边栏")}
                  </TooltipContent>
                </Tooltip>
              ) : (
                <img
                  src={appIcon}
                  alt={t("MuseLink")}
                  width={24}
                  height={24}
                  className="size-6 shrink-0 rounded-[6px]"
                />
              )}
            </div>

            {/* 分组导航列表 */}
            <nav
              className={cn(
                "flex min-h-0 flex-1 flex-col overflow-y-auto px-2 py-3",
                railCollapsed ? "gap-2.5" : "gap-4",
              )}
            >
              {navGroups.map((group, groupIndex) => (
                <div key={group.groupLabel} className="flex flex-col gap-0.5">
                  {railCollapsed && groupIndex > 0 ? (
                    <div
                      className="mx-auto mb-1.5 h-px w-6 bg-border"
                      aria-hidden="true"
                    />
                  ) : null}
                  {!railCollapsed ? (
                    <span className="px-2.5 pb-1 text-xs font-medium tracking-wide text-muted-foreground/75">
                      {group.groupLabel}
                    </span>
                  ) : null}
                  {group.items.map(renderNavButton)}
                </div>
              ))}
            </nav>

            {/* 底部固定操作区：新手引导卡 + 全局连接 Agent + 设置/关于 */}
            <div className={cn("flex shrink-0 flex-col gap-2 p-2", railCollapsed && "border-t border-border")}>
              {showSidebarGuideCard ? (
                railCollapsed ? (
                  <Tooltip>
                    <TooltipTrigger asChild>
                      <button
                        type="button"
                        aria-label={guideCanContinue ? t("继续指引") : t("开始指引")}
                        onClick={expandGuide}
                        className="flex h-9 w-full cursor-pointer items-center justify-center rounded-md border border-border bg-card text-link-accent transition-colors hover:bg-muted"
                      >
                        <Compass className="size-4" />
                      </button>
                    </TooltipTrigger>
                    <TooltipContent side="right">
                      {guideCanContinue ? t("继续首次配置指引") : t("开始首次配置指引")}
                    </TooltipContent>
                  </Tooltip>
                ) : (
                  <div className="flex flex-col gap-2 rounded-lg border border-border bg-card p-2.5 text-xs">
                    <div className="flex items-center justify-between gap-1">
                      <span className="font-medium text-foreground">{t("首次配置")}</span>
                      <span className="text-[10px] text-link-accent">{t("引导")}</span>
                    </div>
                    <p className="text-[11px] leading-snug text-muted-foreground">
                      {t("按步骤完成目录授权、连接入口与 Muse 首次接入。")}
                    </p>
                    <Button size="sm" variant="secondary" className="h-7 w-full text-xs" onClick={expandGuide}>
                      {guideCanContinue ? t("继续指引") : t("开始指引")}
                    </Button>
                  </div>
                )
              ) : null}

              {s ? (
                railCollapsed ? (
                  <Tooltip>
                    <TooltipTrigger asChild>
                      <button
                        type="button"
                        aria-label={t("连接 Agent")}
                        aria-current={page === "agents" ? "page" : undefined}
                        onClick={() => navigate("agents")}
                        className={cn(
                          "relative flex h-9 w-full cursor-pointer items-center justify-center rounded-md border transition-colors",
                          page === "agents"
                            ? "border-foreground/30 bg-surface-rail-active text-foreground"
                            : "border-border bg-card/70 text-foreground hover:border-foreground/30 hover:bg-surface-rail-hover",
                        )}
                      >
                        <Bot className="size-4" />
                        <span
                          className={cn(
                            "absolute top-1.5 right-1.5 size-1.5 rounded-full",
                            mcpStatusTone === "connected"
                              ? "bg-status-success"
                              : mcpStatusTone === "warning"
                                ? "bg-status-warning"
                                : "bg-muted-foreground/60",
                          )}
                          aria-hidden="true"
                        />
                      </button>
                    </TooltipTrigger>
                    <TooltipContent side="right">
                      {mcpSnap?.mcp_last_client
                        ? `${t("连接 Agent")} · ${mcpSnap.mcp_last_client}`
                        : t("连接 Agent")}
                    </TooltipContent>
                  </Tooltip>
                ) : (
                  <ConnectAgentButton
                    active={page === "agents"}
                    statusTone={mcpStatusTone}
                    onClick={() => navigate("agents")}
                  />
                )
              ) : null}

              <div className="flex flex-col gap-0.5 pt-0.5">
                {footerNavItems.map(renderNavButton)}
              </div>
            </div>
          </aside>

          {/* 右侧主工作区：44px 顶栏 + 页面视口 */}
          <div className="flex min-w-0 flex-1 flex-col overflow-hidden bg-background">
            <header
              data-tauri-drag-region={isWindowsFrameless ? "" : undefined}
              className={cn(
                "flex h-11 shrink-0 items-center justify-between gap-3 border-b border-border bg-surface-rail select-none",
                isWindowsFrameless ? "pl-4 pr-2.5 sm:pl-5" : "px-4 sm:px-5",
              )}
            >
              <div
                data-tauri-drag-region={isWindowsFrameless ? "" : undefined}
                className="flex min-w-0 flex-1 items-center gap-2.5"
              >
                <h1
                  data-tauri-drag-region={isWindowsFrameless ? "" : undefined}
                  className="truncate text-sm font-semibold text-foreground"
                >
                  {t(PAGE_TITLES[page])}
                </h1>
                {connectionDirty ? (
                  <span
                    data-tauri-drag-region={isWindowsFrameless ? "" : undefined}
                    className="hidden truncate text-xs text-muted-foreground md:inline"
                  >
                    {t("连接草稿未应用")}
                  </span>
                ) : null}
              </div>

              <div className="flex shrink-0 items-center gap-3">
                <div
                  data-tauri-drag-region={isWindowsFrameless ? "" : undefined}
                  className="flex items-center"
                  role="status"
                  aria-atomic="true"
                >
                  <StatusBadge
                    tone={presentation.tone}
                    pending={presentation.pending}
                    className="gap-1 text-xs leading-4 [&>span:first-child]:size-1"
                  >
                    {presentation.label}
                  </StatusBadge>
                </div>
                {showConnectionControl ? (
                  <Button
                    size="sm"
                    variant={paused ? "default" : "outline"}
                    className="h-8 text-xs"
                    disabled={
                      !s ||
                      transitional ||
                      (paused && (!!s.setup_error || !!busy || (s.profile === "production" && !providerToolAvailable(s))))
                    }
                    onClick={() => void toggleConnection()}
                  >
                    {transitional ? (
                      <Spinner data-icon="inline-start" aria-hidden="true" role="presentation" />
                    ) : paused ? (
                      <Play data-icon="inline-start" className="size-3.5" />
                    ) : (
                      <Pause data-icon="inline-start" className="size-3.5" />
                    )}
                    {transitional
                      ? stopping
                        ? t("正在暂停…")
                        : t("正在开启…")
                      : paused
                        ? t("开启连接")
                        : t("暂停连接")}
                  </Button>
                ) : null}
                {isWindowsFrameless ? (
                  <>
                    <div className="h-4 w-px bg-border" aria-hidden="true" />
                    <div className="flex items-center gap-0.5">
                      <button
                        type="button"
                        aria-label={t("最小化")}
                        onClick={handleWindowMinimize}
                        className="inline-flex size-7 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline focus-visible:outline-ring"
                      >
                        <svg width="11" height="11" viewBox="0 0 11 11" fill="none" aria-hidden="true">
                          <path d="M1.5 5.5H9.5" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
                        </svg>
                      </button>
                      <button
                        type="button"
                        aria-label={windowMaximized ? t("还原窗口") : t("最大化")}
                        onClick={handleWindowToggleMaximize}
                        className="inline-flex size-7 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline focus-visible:outline-ring"
                      >
                        {windowMaximized ? (
                          <svg width="11" height="11" viewBox="0 0 11 11" fill="none" aria-hidden="true">
                            <rect x="1.75" y="3.25" width="6" height="6" rx="1" stroke="currentColor" strokeWidth="1.15" />
                            <path d="M3.5 3.25V2.25C3.5 1.84 3.84 1.5 4.25 1.5H8.5C8.91 1.5 9.25 1.84 9.25 2.25V6.5C9.25 6.91 8.91 7.25 8.5 7.25H7.75" stroke="currentColor" strokeWidth="1.15" strokeLinecap="round" />
                          </svg>
                        ) : (
                          <svg width="11" height="11" viewBox="0 0 11 11" fill="none" aria-hidden="true">
                            <rect x="1.75" y="1.75" width="7.5" height="7.5" rx="1.25" stroke="currentColor" strokeWidth="1.15" />
                          </svg>
                        )}
                      </button>
                      <button
                        type="button"
                        aria-label={t("关闭窗口")}
                        onClick={handleWindowClose}
                        className="inline-flex size-7 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-danger-surface hover:text-danger-foreground focus-visible:outline focus-visible:outline-ring"
                      >
                        <svg width="11" height="11" viewBox="0 0 11 11" fill="none" aria-hidden="true">
                          <path d="M2.25 2.25L8.75 8.75M8.75 2.25L2.25 8.75" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
                        </svg>
                      </button>
                    </div>
                  </>
                ) : null}
              </div>
            </header>

            {page === "tasks" ? (
              <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
                {hasGlobalNotices ? (
                  <div className="flex shrink-0 flex-col gap-2 border-b border-border bg-surface-rail px-4 py-3">
                    {globalNotices}
                  </div>
                ) : null}
                <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
                  {s ? (
                    <Suspense fallback={<div className="p-6">{loadingPage}</div>}>
                      <Tasks
                        bridge={bridge}
                        confirm={confirm}
                        focusTaskRequest={taskFocusRequest}
                        onConsumeFocusTask={() => setTaskFocusRequest(null)}
                        onManageTokens={() => navigate("connection", "muse-agent-connection")}
                        onOpenMcpModal={() => navigate("agents")}
                      />
                    </Suspense>
                  ) : (
                    <div className="p-6">{loadingPage}</div>
                  )}
                </div>
              </div>
            ) : (
              <>
                {s && visited.has("logs") ? (
                  <div
                    className={
                      page === "logs"
                        ? "flex min-h-0 flex-1 flex-col overflow-hidden"
                        : "hidden"
                    }
                  >
                    <div className="app-shell app-page flex min-h-0 flex-1 flex-col gap-4 overflow-hidden">
                      {hasGlobalNotices ? (
                        <div className="flex shrink-0 flex-col gap-2">{globalNotices}</div>
                      ) : null}
                      <Suspense fallback={loadingPage}>
                        <Logs
                          key={s.run_id}
                          bridge={bridge}
                          selected={page === "logs"}
                          onOpenClearLogs={() => {
                            setClearLogsRequest({ nonce: Date.now(), defaultScope: "deleted_muses" });
                            navigate("settings", "settings-logs-row");
                          }}
                        />
                      </Suspense>
                    </div>
                  </div>
                ) : null}

                <ScrollArea
                  ref={scroll}
                  className={page === "logs" ? "hidden" : "app-scroll min-h-0 flex-1"}
                  type="hover"
                  scrollHideDelay={150}
                >
                <div className="app-shell app-page flex flex-col gap-5">
                  {globalNotices}
                  {s ? (
                    <>
                      {page === "overview" ? (
                        <Overview
                          bridge={bridge}
                          confirm={confirm}
                          guideVisible={guideVisible}
                          guiding={guiding}
                          guideCanContinue={guideCanContinue}
                          onStartGuide={expandGuide}
                          onOpenTasks={() => navigate("tasks")}
                          onOpenMcpModal={() => navigate("agents")}
                          onOpenConnection={() => navigate("connection", "muse-agent-connection")}
                          onOpenRemoteApproval={() => navigate("cross_device")}
                          onTestPublicConnection={() => testPublicConnection()}
                        />
                      ) : null}
                      {page === "agents" ? (
                        <LocalMcpPage
                          bridge={bridge}
                          snapshot={s}
                          confirm={confirm}
                          onManageTokens={() => navigate("connection", "muse-agent-connection")}
                          onOpenTasks={() => navigate("tasks")}
                          onOpenRemoteApproval={() => navigate("cross_device")}
                        />
                      ) : null}
                      {visited.has("connection") ? (
                        <div className={page === "connection" ? undefined : "hidden"}>
                          <Suspense fallback={loadingPage}>
                            <Connection
                              bridge={bridge}
                              deviceName={deviceName}
                              confirm={confirm}
                              guideVisible={guideVisible}
                              guiding={guiding}
                              guideCanContinue={guideCanContinue}
                              onDirtyChange={setConnectionDirty}
                              onStartGuide={expandGuide}
                              onCollapseGuide={dismissGuide}
                              onOpenRemoteApproval={() => navigate("cross_device")}
                            />
                          </Suspense>
                        </div>
                      ) : null}
                      {page === "roots" ? (
                        <Suspense fallback={loadingPage}>
                          <Roots
                            bridge={bridge}
                            guided={guideVisible && !hasFileGrant(s.file_access)}
                            guiding={guiding}
                            onAccessSaved={expandGuide}
                            confirm={confirm}
                            onManageTokens={() => navigate("connection", "muse-agent-connection")}
                          />
                        </Suspense>
                      ) : null}
                      {page === "cross_device" ? (
                        <RemoteApprovalPanel
                          bridge={bridge}
                          confirm={confirm}
                          execEnabled={s.exec_enabled}
                          onOpenConnection={() => navigate("connection", "connection-provider-card")}
                        />
                      ) : null}
                      {visited.has("settings") ? (
                        <div className={page === "settings" ? undefined : "hidden"}>
                          <Suspense fallback={loadingPage}>
                            <Settings
                              bridge={bridge}
                              confirm={confirm}
                              onManageTokens={() => navigate("connection", "muse-agent-connection")}
                              clearLogsRequest={clearLogsRequest}
                              onConsumeClearLogsRequest={() => setClearLogsRequest(null)}
                            />
                          </Suspense>
                        </div>
                      ) : null}
                      {page === "about" ? (
                        <Suspense fallback={loadingPage}>
                          <About
                            version={s.version}
                            updater={updater}
                            onOpenChangelog={() => setChangelogModal("all")}
                            onTriggerUpdate={triggerInstallUpdate}
                            onError={bridge.setError}
                          />
                        </Suspense>
                      ) : null}
                    </>
                  ) : showInitialSkeleton ? (
                    loadingPage
                  ) : null}
                </div>
              </ScrollArea>
              </>
            )}
          </div>
        </div>

        {s ? (
          <UpdateNotice
            updater={updater}
            suspended={guideSuspended || changelogModal !== null || guiding || page === "about"}
            onOpenReleaseDetails={() => setChangelogModal("release")}
            onTriggerUpdate={triggerInstallUpdate}
          />
        ) : null}

        {s && guideVisible ? (
          <Suspense fallback={null}>
            <SetupGuide
              key={storageKey}
              snapshot={s}
              bridge={bridge}
              deviceName={deviceName}
              storageKey={storageKey}
              page={page}
              expanded={guiding}
              suspended={guideSuspended}
              hideCollapsedTrigger
              activation={guideActivation}
              onExpand={expandGuide}
              onCollapse={() => setGuideMode("collapsed")}
              onDismiss={dismissGuide}
              onNavigate={navigate}
              onHeightChange={setGuideSpace}
              onProgressChange={handleGuideProgress}
              confirm={confirm}
              onTestPublicConnection={() => testPublicConnection(true)}
            />
          </Suspense>
        ) : null}

        {s ? (
          <ChangelogDialog
            open={changelogModal !== null}
            mode={changelogModal ?? "all"}
            onOpenChange={(open) => {
              if (!open) setChangelogModal(null);
            }}
            currentVersion={s.version}
            latestVersion={updater.result?.available ? updater.result.version : null}
            releaseNotes={updater.result?.notes ?? null}
            releaseDate={updater.result?.date ?? null}
            canInstallInApp={updater.result?.can_install_in_app ?? false}
            installing={
              updater.phase === "downloading" ||
              updater.phase === "verifying" ||
              updater.phase === "installing"
            }
            onTriggerUpdate={triggerInstallUpdate}
            onOpenReleases={() => void updater.openReleases()}
            onError={bridge.setError}
          />
        ) : null}

        <ConfirmAction
          value={confirmation}
          close={() => {
            if (clearGuideTestError.current) bridge.setError(null);
            clearGuideTestError.current = false;
            setConfirmation(null);
          }}
          busy={!!busy}
          error={error}
          restoreFocus={() => {
            if (focusRequest) return;
            const target = confirmationTrigger.current;
            if (target?.isConnected && target.getClientRects().length && !target.matches(":disabled")) {
              target.focus();
            } else {
              document.querySelector<HTMLElement>('[aria-current="page"]')?.focus();
            }
          }}
        />
        <ApprovalDialog bridge={bridge} />
        <ConnectionSwitchDialog bridge={bridge} />
        <RevokeTimedGrantsDialog
          open={revokeBannerOpen}
          onOpenChange={setRevokeBannerOpen}
          bridge={bridge}
          preselectedIds={revokeBannerPreselect}
        />
      </main>
      <Toaster
        theme="dark"
        richColors={false}
        containerAriaLabel={t("通知")}
        position={guiding ? "top-left" : "bottom-right"}
        offset={guiding ? undefined : { bottom: 68, right: 16 }}
        toastOptions={{
          className: guiding ? "setup-guide-toast" : undefined,
          closeButtonAriaLabel: t("关闭"),
        }}
        closeButton
      />
    </TooltipProvider>
  );
}
