import { invoke, isTauri } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { useLanguage } from "@/lib/i18n";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { ArrowRight, Check, ChevronDown, ChevronUp, Clipboard, Copy, ExternalLink, RefreshCw } from "lucide-react";
import { CopyLabel } from "@/components/copy-label";
import type { Confirmation } from "@/components/feedback";
import DeviceNameField from "@/components/device-name-field";
import { Button } from "@/components/ui/button";
import { Card, CardAction, CardFooter, CardHeader, CardTitle } from "@/components/ui/card";
import { Field, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Select, SelectContent, SelectGroup, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { extractTailscaleAuthUrl, needsTailscaleAclHelp, providerToolAvailable, publicAddress, readSetupVerification, saveSetupVerification, setupRootTarget, type SetupVerification } from "@/lib/setup-progress";
import { accessPolicyKey, agentCredentialIssue, agentTrial, connectorBrief, defaultTokenScopes, hasFileGrant, tokenCapabilities, tokenTaskPermissions } from "@/lib/agent-setup";
import { providerLabels, type BridgeModel, type IssuedAgentToken, type Snapshot } from "@/lib/use-bridge";
import type { DeviceNameModel } from "@/lib/use-device-name";
import { cn } from "@/lib/utils";

const steps = ["选择文件管理方式", "准备公网连接", "接入 Muse", "确认首次试用"] as const;

type GuideProps = {
  snapshot: Snapshot;
  bridge: BridgeModel;
  deviceName: DeviceNameModel;
  storageKey: string;
  page: string;
  expanded: boolean;
  suspended: boolean;
  hideCollapsedTrigger?: boolean;
  activation: number;
  onExpand: () => void;
  onCollapse: () => void;
  onDismiss: () => void;
  onNavigate: (page: string, target?: string) => void;
  onHeightChange: (height: number) => void;
  onProgressChange: (inProgress: boolean) => void;
  confirm: (value: Confirmation) => void;
  onTestPublicConnection: () => void;
};

export default function SetupGuide({
  snapshot, bridge, deviceName, storageKey, page, expanded, suspended, hideCollapsedTrigger = false, activation, onExpand, onCollapse, onDismiss,
  onNavigate, onHeightChange, onProgressChange, confirm, onTestPublicConnection,
}: GuideProps) {
  const { language, t, diagnostic } = useLanguage();
  const container = useRef<HTMLElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const collapsedTrigger = useRef<HTMLButtonElement>(null);
  const activeRow = useRef<HTMLLIElement>(null);
  const scroll = useRef<HTMLDivElement>(null);
  const footer = useRef<HTMLDivElement>(null);
  const copyFallback = useRef<HTMLTextAreaElement>(null);
  const focusedActivation = useRef(0);
  const restoreCollapsedFocus = useRef(false);
  const focusNext = useRef(false);
  const [review, setReview] = useState<{ step: number; recommended: number } | null>(null);
  const verificationKey = storageKey + ":agent";
  const [verification, setVerification] = useState<SetupVerification | null>(() => readSetupVerification(verificationKey));
  const [selectedAlias, setSelectedAlias] = useState<string | null>(verification?.alias ?? null);
  const [copied, setCopied] = useState<{ text: string; scope: string | null; ok: boolean } | null>(null);
  const [instructionCopiedFlash, setInstructionCopiedFlash] = useState(false);
  const [tokenCopiedFlash, setTokenCopiedFlash] = useState(false);
  const instructionCopyTimer = useRef<number | null>(null);
  const tokenCopyTimer = useRef<number | null>(null);
  const [actionError, setActionError] = useState<{ step: number; message: string } | null>(null);
  const [credentialError, setCredentialError] = useState<{ scope: string | null; message: string } | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [showTailscaleHelp, setShowTailscaleHelp] = useState(false);
  const [firstTokenNote, setFirstTokenNote] = useState("");
  const [ephemeralSecret, setEphemeralSecret] = useState<{ tokenId: string; secret: string } | null>(null);
  const { desktop, status, file_access: policy, agent_token_version: tokenVersion, agent_tokens: tokens } = snapshot;
  const primaryToken = tokens.find(item => item.enabled) ?? tokens[0] ?? null;
  const activeSecret = ephemeralSecret && primaryToken && ephemeralSecret.tokenId === primaryToken.id ? ephemeralSecret.secret : null;
  const trial = agentTrial(t, policy, selectedAlias, primaryToken);
  const { aliases, alias } = trial;
  const accessReady = hasFileGrant(policy) && !snapshot.setup_error;
  const agentReady = accessReady && snapshot.agent_ready;
  const address = agentReady ? publicAddress(snapshot) : null;
  const development = snapshot.profile === "development";
  const { kind, tunnel_id, hostname, https_port } = desktop.provider;
  const tailscaleFunnel = kind === "tailscale";
  const tailscaleServe = kind === "tailscale_serve";
  const usesTailscale = tailscaleFunnel || tailscaleServe;
  const stepLabels = (development ? [steps[0], "启动本机模拟", steps[2], steps[3]] as const : tailscaleServe ? [steps[0], "准备 Tailnet 连接", steps[2], steps[3]] as const : steps).map(label => t(label));
  const localReady = development && agentReady && status.api_up && status.funnel_up;
  let scope = null;
  if (agentReady && policy && tokenVersion) {
    const scopeValues = [kind, tunnel_id, hostname, https_port ?? 443, tokenVersion, accessPolicyKey(policy), alias];
    // A rename is confirmed separately from the first file-access test.
    scope = JSON.stringify(scopeValues);
  }
  const saved = scope && verification?.scope === scope && (!address || verification.address === address) ? verification : null;
  const readConfirmed = saved?.read === true;
  const handedOff = !!saved && !!address;
  const peerVerified = !!address && !!status.agent_peer_verified_at;
  const probeInconclusive = !!address && status.agent_public_verified === false && !!status.agent_probe_inconclusive;
  const deterministicFailure = !!address && status.agent_public_verified === false && !status.agent_probe_inconclusive && !peerVerified;
  const publicReady = !!address && (status.agent_public_verified === true || peerVerified);
  const canHandoff = !!address && (!deterministicFailure || handedOff);
  const recommended = !accessReady ? 0 : readConfirmed ? 3 : !canHandoff ? 1 : handedOff ? 3 : 2;
  const selectable = [true, accessReady, canHandoff, handedOff || readConfirmed];
  const active = review?.recommended === recommended && selectable[review.step] ? review.step : recommended;
  const completed = [accessReady, canHandoff || readConfirmed || localReady, handedOff || readConfirmed, readConfirmed];
  const finished = readConfirmed || localReady;
  const guideLabel = readConfirmed ? t("首次配置已完成") : localReady ? t("本机阶段已完成")
    : t("继续配置 · {0}/{1}", recommended + 1, steps.length);
  const busy = !!bridge.busy;
  const waiting = status.health === "Starting" || status.health === "Stopping";
  const installed = providerToolAvailable(snapshot);
  const instructions = address && deviceName.canCopy
    ? connectorBrief(
      language,
      address,
      trial.instruction,
      deviceName.saved,
      primaryToken ? tokenCapabilities(primaryToken, Boolean(snapshot.agent_tasks?.enabled)) : snapshot.exec_available,
      primaryToken?.note ?? "",
      kind === "tailscale_serve",
      snapshot.platform,
    )
    : null;

  useEffect(() => {
    setCopied(null);
    setInstructionCopiedFlash(false);
  }, [deviceName.saved]);

  useEffect(() => {
    setActionError(null);
  }, [kind]);

  useEffect(() => {
    setTokenCopiedFlash(false);
  }, [primaryToken?.id]);

  useEffect(() => () => {
    if (instructionCopyTimer.current !== null) window.clearTimeout(instructionCopyTimer.current);
    if (tokenCopyTimer.current !== null) window.clearTimeout(tokenCopyTimer.current);
  }, []);

  useEffect(() => {
    if (verification && !saved) {
      saveSetupVerification(verificationKey, null);
      setVerification(null);
    }
  }, [saved, verificationKey, verification]);

  useEffect(() => onProgressChange(!readConfirmed), [onProgressChange, readConfirmed]);

  useEffect(() => {
    const element = container.current;
    if (!element) return;
    const measure = () => {
      const height = Math.ceil(element.getBoundingClientRect().height);
      onHeightChange(height > 0 ? height + 16 : 0);
    };
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    measure();
    return () => { observer.disconnect(); onHeightChange(0); };
  }, [onHeightChange]);

  useEffect(() => {
    if (suspended) return;
    if (expanded && activation > focusedActivation.current) {
      heading.current?.focus({ preventScroll: true });
      focusedActivation.current = activation;
    } else if (!expanded && restoreCollapsedFocus.current) {
      collapsedTrigger.current?.focus({ preventScroll: true });
      restoreCollapsedFocus.current = false;
    }
  }, [activation, expanded, suspended]);

  useEffect(() => {
    if (!expanded || suspended) return;
    const viewport = scroll.current?.querySelector('[data-slot="scroll-area-viewport"]');
    const row = activeRow.current;
    if (viewport && row) {
      const area = viewport.getBoundingClientRect();
      const current = row.getBoundingClientRect();
      if (current.top < area.top || current.top + 64 > area.bottom) viewport.scrollTop += current.top - area.top;
    }
    if (focusNext.current) {
      (footer.current?.querySelector("button") ?? heading.current)?.focus({ preventScroll: true });
      focusNext.current = false;
    }
  }, [active, expanded, readConfirmed, suspended]);

  useEffect(() => {
    const field = copyFallback.current;
    if (!field) return;
    field.scrollIntoView({ block: "nearest" });
    field.focus({ preventScroll: true });
    field.select();
  }, [copied]);

  useEffect(() => {
    if (!expanded || suspended || active !== 1 || development || !usesTailscale || !installed || address) return;
    void bridge.checkTailscalePreflight(false);
  }, [expanded, suspended, active, development, usesTailscale, installed, address, bridge.checkTailscalePreflight]);

  const showStep = (step: number) => {
    setReview({ step, recommended });
    setActionError(null);
  };
  const run = async (label: string, command: string, args?: Record<string, unknown>) => {
    setActionError(null);
    const result = await bridge.run(label, command, args, undefined, false);
    if (!result.ok) setActionError({ step: active, message: result.error });
  };
  const openSetup = (tool: string) => void run(t("正在打开工具说明"), "open_tool_setup", { tool });
  const openTailscaleAuth = (url: string) => void run(t("正在打开 Tailscale 授权页面"), "open_tailscale_auth_url", { url });
  const refreshTools = async () => {
    setRefreshing(true);
    setActionError(null);
    try {
      await bridge.refresh();
      if (usesTailscale && !development) await bridge.checkTailscalePreflight(true);
    }
    finally { setRefreshing(false); }
  };
  const copyInstructions = async () => {
    if (!instructions || busy) return;
    try {
      await navigator.clipboard.writeText(instructions);
      setCopied({ text: instructions, scope, ok: true });
      if (tokenCopyTimer.current !== null) {
        window.clearTimeout(tokenCopyTimer.current);
        tokenCopyTimer.current = null;
      }
      setTokenCopiedFlash(false);
      if (instructionCopyTimer.current !== null) window.clearTimeout(instructionCopyTimer.current);
      setInstructionCopiedFlash(true);
      instructionCopyTimer.current = window.setTimeout(() => {
        instructionCopyTimer.current = null;
        setInstructionCopiedFlash(false);
      }, 2000);
      toast.success(t("说明已复制，可以发给 Muse。"));
    } catch {
      setCopied({ text: instructions, scope, ok: false });
      setInstructionCopiedFlash(false);
      toast.error(t("复制失败，请手动选中复制。"));
    }
  };
  const issueToken = () => {
    const issue = agentCredentialIssue(t);
    const scopes = defaultTokenScopes(snapshot);
    confirm({
      title: issue.title,
      description: issue.description,
      action: issue.action,
      execute: async () => {
        const result = await bridge.run<IssuedAgentToken>(
          issue.busy,
          "create_agent_token",
          {
            draft: {
              note: firstTokenNote.trim(),
              scopes,
              agent_task_inbox_mode: "strict_approval",
              ...tokenTaskPermissions(scopes),
              roots: null,
            },
          },
          issue.done,
        );
        if (result.ok) {
          setFirstTokenNote("");
          setEphemeralSecret({ tokenId: result.data.token.id, secret: result.data.secret });
        }
        return result.ok;
      },
    });
  };
  const rotateGuideToken = () => {
    if (!primaryToken) return;
    confirm({
      title: t("轮换并重新获取专用令牌？"),
      description: t("本机仅保存令牌哈希。轮换后旧令牌立即失效，新明文将在本页临时保留供安全复制。"),
      action: t("轮换令牌"),
      execute: async () => {
        const result = await bridge.run<IssuedAgentToken>(
          t("正在轮换专用令牌"),
          "rotate_agent_token",
          { id: primaryToken.id },
          t("已生成新专用令牌，请立即安全复制"),
        );
        if (result.ok) {
          setEphemeralSecret({ tokenId: result.data.token.id, secret: result.data.secret });
        }
        return result.ok;
      },
    });
  };
  const canCopyToken = !!activeSecret || !!primaryToken?.has_pending_secret;
  const copyToken = async () => {
    if (!canCopyToken || !primaryToken || busy) return;
    setCredentialError(null);
    try {
      if (activeSecret) {
        if (isTauri()) {
          await invoke("copy_secret_text", { secret: activeSecret });
        } else {
          await navigator.clipboard.writeText(activeSecret);
        }
      } else {
        await invoke("copy_pending_agent_token", { id: primaryToken.id });
      }
      toast.success(t("令牌已复制，请粘贴到 Muse 安全卡片"));
      if (instructionCopyTimer.current !== null) {
        window.clearTimeout(instructionCopyTimer.current);
        instructionCopyTimer.current = null;
      }
      setInstructionCopiedFlash(false);
      if (tokenCopyTimer.current !== null) window.clearTimeout(tokenCopyTimer.current);
      setTokenCopiedFlash(true);
      tokenCopyTimer.current = window.setTimeout(() => {
        tokenCopyTimer.current = null;
        setTokenCopiedFlash(false);
      }, 2000);
    } catch (e) {
      setCredentialError({ scope, message: String(e) });
    }
  };
  const next = (read: boolean) => {
    if (!address || !scope || busy || (read ? !handedOff : !canHandoff || !instructions)) return;
    const value = { scope, alias, address, read };
    saveSetupVerification(verificationKey, value);
    setVerification(value);
    if (read) setEphemeralSecret(null);
    setReview(null);
    focusNext.current = true;
  };
  const collapse = () => {
    if (finished) {
      onDismiss();
      return;
    }
    restoreCollapsedFocus.current = true;
    onCollapse();
  };

  const aliasPicker = aliases.length > 1 ? <Field>
    <FieldLabel htmlFor="setup-guide-alias">{t("试用目录")}</FieldLabel>
    <Select value={alias} onValueChange={value => setSelectedAlias(value)}>
      <SelectTrigger id="setup-guide-alias" className="w-full"><SelectValue /></SelectTrigger>
      <SelectContent><SelectGroup>{aliases.map(name => <SelectItem key={name} value={name}>{name}</SelectItem>)}</SelectGroup></SelectContent>
    </Select>
  </Field> : null;

  let content: ReactNode;
  let action: ReactNode;
  if (active === 0) {
    content = <p>{t("选择文件夹或磁盘。Muse 可以在你保存的范围内搜索、读取和写入文件。")}</p>;
    action = accessReady ? <Button size="sm" onClick={() => showStep(1)}>{tailscaleServe ? t("继续到 Tailnet 连接") : t("继续到公网连接")}<ArrowRight data-icon="inline-end" /></Button>
      : <Button size="sm" onClick={() => { onNavigate("roots", "setup-file-access"); onCollapse(); }}>{t("去设置文件权限")}<ArrowRight data-icon="inline-end" /></Button>;
  } else if (active === 1) {
    if (!agentReady) {
      content = <>
        <p>{t("文件授权已保存。为首个 Muse 生成专用令牌后，即可准备连接；后续可在「连接」页为更多 Muse 分别创建独立令牌。")}</p>
        <Field className="gap-1.5">
          <FieldLabel htmlFor="setup-first-token-note">{t("Muse 备注（选填）")}</FieldLabel>
          <Input
            id="setup-first-token-note"
            value={firstTokenNote}
            maxLength={48}
            autoComplete="off"
            placeholder={t("例如：主力助手")}
            onChange={(event) => setFirstTokenNote(event.target.value)}
          />
        </Field>
      </>;
      action = <Button size="sm" disabled={busy} onClick={issueToken}>{t("生成 Muse 专用令牌")}</Button>;
    } else if (development) {
      content = <p>{localReady
        ? t("模拟连接已启动。本机阶段已完成，公网验证和 Muse 试用需在正式环境完成。")
        : t("此环境只启动本机模拟连接。公网验证将在正式环境完成。")}</p>;
      action = localReady ? <Button size="sm" onClick={onDismiss}>{t("关闭指引")}</Button>
        : <Button size="sm" disabled={busy || waiting} onClick={() => void run("startConnection", "toggle_connection", { enable: true })}>
          {waiting || busy ? t("正在开启…") : t("开启模拟连接")}
        </Button>;
    } else if (address) {
      content = <>
        <p className="break-all">{tailscaleServe ? t("Tailnet 地址") : t("公网地址")} <span className="select-text text-foreground">{address}</span></p>
        <p role="status">{peerVerified
          ? t("已收到 Muse 实测连接，入口已确认可达。")
          : publicReady
            ? (tailscaleServe ? t("本机 Tailnet 自检已通过。") : t("本机公网自检已通过。"))
            : probeInconclusive
              ? t("本机自检未能确认（本机代理/VPN 或路由器不支持回流时常见，不代表对端不可达），可直接继续并交由 Muse 实测。")
              : deterministicFailure
                ? (tailscaleServe ? t("Tailnet 入口响应异常，请检查设置后重试。") : t("公网入口响应异常，请检查设置后重试。"))
                : t("连接已就绪，可直接进入下一步接入 Muse，或按需先做一次本机自检。")}</p>
        {status.tailscale_out_of_sync ? (
          <p className="break-words text-status-warning" role="status">
            {t("检测到本机 Tailscale 与协调服务器同步异常，请先检查 Tailscale 状态与本机代理/VPN 分流规则。")}
          </p>
        ) : null}
      </>;
      action = <div className="flex flex-wrap gap-2">
        <Button size="sm" variant={canHandoff ? "outline" : "default"} disabled={busy} onClick={onTestPublicConnection}>
          {deterministicFailure
            ? (tailscaleServe ? t("重试 Tailnet 验证") : t("重试公网验证"))
            : probeInconclusive || publicReady
              ? t("重新自检")
              : t("本机自检（可选）")}
        </Button>
        {canHandoff ? (
          <Button size="sm" onClick={() => showStep(handedOff ? 3 : 2)}>
            {t("继续到 Muse")}<ArrowRight data-icon="inline-end" />
          </Button>
        ) : null}
      </div>;
    } else {
      const preflight = usesTailscale && installed && !development ? bridge.tailscalePreflight : null;
      const needsHttpsCert = preflight?.state === "https_disabled"
        || status.note.includes("HTTPS Certificates")
        || Boolean(actionError?.message.includes("HTTPS Certificates"));
      const tailscaleAuthUrl = usesTailscale
        ? extractTailscaleAuthUrl(actionError?.message) ?? extractTailscaleAuthUrl(status.note)
        : null;
      const needsAclHelp = tailscaleFunnel && !tailscaleAuthUrl
        && (needsTailscaleAclHelp(actionError?.message) || needsTailscaleAclHelp(status.note));
      const showSwitchProvider = page !== "connection"
        && (!usesTailscale || Boolean(actionError) || desktop.desired_enabled || preflight?.state === "out_of_sync" || preflight?.state === "https_disabled");
      content = <>
        {readConfirmed && !desktop.desired_enabled ? <p>{t("首次试用已确认，当前连接已暂停。")}</p> : null}
        <p>{tailscaleFunnel
          ? installed ? t("先登录本机 Tailscale，确认管理台已开启 MagicDNS、HTTPS Certificates 及 Access controls 中的 Funnel 权限，再开启连接。") : t("先下载安装 Tailscale，完成后重新检测。")
          : tailscaleServe
            ? installed ? t("登录本机 Tailscale，确认管理台已开启 MagicDNS 与 HTTPS Certificates，并确保 Muse 云电脑已加入同一 Tailnet。") : t("先下载安装 Tailscale，完成后重新检测。")
            : installed ? t("当前使用 {0}。请先在连接页配置域名与命名隧道。", t(providerLabels[kind])) : t("先安装 Cloudflare 的 cloudflared 工具，完成后重新检测。")}</p>
        {preflight?.state === "logged_out" ? (
          <p className="break-words text-status-warning" role="status">
            {t("Tailscale 已安装，但尚未登录或未运行。请先在 Tailscale 客户端完成登录。")}
          </p>
        ) : null}
        {preflight?.state === "out_of_sync" ? (
          <p className="break-words text-status-warning" role="status">
            {t("检测到本机 Tailscale 与协调服务器同步异常，请先检查 Tailscale 状态与本机代理/VPN 分流规则。")}
          </p>
        ) : null}
        {preflight?.state === "https_disabled" ? (
          <p className="break-words text-status-warning" role="status">
            {t("检测到 Tailnet 尚未开启 HTTPS Certificates，请先在 Tailscale 管理台 DNS 页面启用。")}
          </p>
        ) : null}
        {desktop.desired_enabled && status.note !== actionError?.message ? <p className="break-words" role="status">{diagnostic(status.note)}</p> : null}
        {status.relocated_from != null && status.effective_https_port != null ? <p className="break-words" role="status">{t("HTTPS 端口 {0} 不可用，已自动切换到端口 {1} 继续运行。", status.relocated_from, status.effective_https_port)}</p> : null}
        <div className="flex flex-wrap gap-2">
          {!installed || preflight?.state === "logged_out" || preflight?.state === "out_of_sync" || preflight?.state === "https_disabled" ? (
            <Button size="sm" variant="outline" disabled={busy || refreshing || bridge.preflightChecking} onClick={() => void refreshTools()}>
              <RefreshCw data-icon="inline-start" />{refreshing || bridge.preflightChecking ? t("正在检测…") : t("重新检测")}
            </Button>
          ) : null}
          {tailscaleAuthUrl ? (
            <Button size="sm" variant="outline" disabled={busy} onClick={() => openTailscaleAuth(tailscaleAuthUrl)}>
              {tailscaleServe ? t("打开 Tailscale 授权页") : t("打开 Funnel 授权页")}<ExternalLink data-icon="inline-end" />
            </Button>
          ) : null}
          {needsHttpsCert ? (
            <Button size="sm" variant="outline" disabled={busy} onClick={() => openSetup("tailscale_dns")}>
              {t("打开 Tailscale DNS 设置")}<ExternalLink data-icon="inline-end" />
            </Button>
          ) : null}
          {needsAclHelp ? (
            <Button size="sm" variant="outline" disabled={busy} onClick={() => openSetup("tailscale_acls")}>
              {t("打开 Tailscale ACL 设置")}<ExternalLink data-icon="inline-end" />
            </Button>
          ) : null}
          {showSwitchProvider ? (
            <Button size="sm" variant="outline" onClick={() => onNavigate("connection", "provider")}>
              {usesTailscale ? t("切换连接方式") : t("查看连接设置")}
            </Button>
          ) : null}
        </div>
        {usesTailscale && installed ? <>
          <Button className="self-start px-0" size="sm" variant="link" aria-expanded={showTailscaleHelp} aria-controls="setup-tailscale-help" onClick={() => setShowTailscaleHelp(value => !value)}>{tailscaleServe ? t("查看登录与 Tailscale Serve 说明") : t("查看登录与 Funnel 授权")}</Button>
          {showTailscaleHelp ? <div id="setup-tailscale-help" className="flex flex-wrap gap-2">
            <Button size="sm" variant="outline" disabled={busy} onClick={() => openSetup("tailscale_login")}>{t("本机登录说明")}<ExternalLink data-icon="inline-end" /></Button>
            <Button size="sm" variant="outline" disabled={busy} onClick={() => openSetup("tailscale_dns")}>{t("Tailscale DNS 设置")}<ExternalLink data-icon="inline-end" /></Button>
            {tailscaleFunnel ? <Button size="sm" variant="outline" disabled={busy} onClick={() => openSetup("tailscale_acls")}>{t("Tailscale ACL 设置")}<ExternalLink data-icon="inline-end" /></Button> : null}
            {tailscaleServe
              ? <Button size="sm" variant="outline" disabled={busy} onClick={() => openSetup("tailscale_serve")}>{t("Serve 说明")}<ExternalLink data-icon="inline-end" /></Button>
              : <Button size="sm" variant="outline" disabled={busy} onClick={() => openSetup("tailscale_funnel")}>{t("Funnel 授权说明")}<ExternalLink data-icon="inline-end" /></Button>}
          </div> : null}
        </> : null}
      </>;
      action = installed ? <Button size="sm" disabled={busy || waiting} onClick={() => void run("startConnection", "toggle_connection", { enable: true })}>
        {waiting || bridge.busy === "startConnection" ? t("正在开启…") : desktop.desired_enabled ? t("重试开启连接") : t("开启连接")}
      </Button> : <Button size="sm" disabled={busy} onClick={() => openSetup(usesTailscale ? "tailscale" : "cloudflared")}>
        {usesTailscale ? t("下载 Tailscale") : t("下载 cloudflared")}<ExternalLink data-icon="inline-end" />
      </Button>;
    }
  } else if (active === 2) {
    const copyState = copied?.text === instructions && copied.scope === scope ? copied : null;
    const showCredentialActions = !!instructions && (!!copyState || handedOff);
    content = <>
      <DeviceNameField id="setup-device-name" deviceName={deviceName} />
      <p>{t("把接入说明发给 Muse。打开 Muse 发来的安全卡片，再复制并粘贴专用令牌。Muse 首次接入后会自动同步名称到「连接」页。")}</p>
      {aliasPicker}
      <div className="flex flex-wrap items-center gap-2 pt-0.5">
        <Button
          size="sm"
          variant={showCredentialActions ? "outline" : "default"}
          className="px-2.5"
          disabled={busy || !instructions}
          onClick={() => void copyInstructions()}
        >
          <CopyLabel
            copied={!!(copyState?.ok && instructionCopiedFlash)}
            icon={<Clipboard className="size-4 shrink-0" />}
            label={showCredentialActions ? t("重新复制说明") : t("复制接入说明")}
            copiedLabel={t("说明已复制")}
          />
        </Button>
        {canCopyToken ? (
          <Button size="sm" variant="outline" className="px-2.5" disabled={busy} onClick={() => void copyToken()}>
            <CopyLabel
              copied={tokenCopiedFlash}
              icon={<Copy className="size-4 shrink-0" />}
              label={t("复制专用令牌")}
              copiedLabel={t("令牌已复制")}
            />
          </Button>
        ) : primaryToken ? (
          <Button size="sm" variant="outline" disabled={busy} onClick={rotateGuideToken}>
            <RefreshCw data-icon="inline-start" />
            {t("轮换并获取新令牌")}
          </Button>
        ) : null}
      </div>
      {!canCopyToken && primaryToken ? (
        <p className="text-caption text-muted-foreground">
          {t("本机仅保存令牌哈希，重启或首次连入后无法再复制旧明文。若尚未填写到 Muse，可点上方按钮轮换获取新令牌。")}
        </p>
      ) : null}
      {copyState ? copyState.ok
        ? <p role="status">{t("已复制，可以发给 Muse。")}</p>
        : <div className="flex flex-col gap-2">
          <p role="status">{t("复制失败，请手动复制下方说明。")}</p>
          <textarea ref={copyFallback} aria-label={t("给 Muse 的连接说明")} readOnly rows={3} value={instructions ?? ""}
            className="w-full resize-none rounded-md border border-input bg-transparent p-2 text-caption text-foreground" />
        </div> : null}
    </>;
    // 步骤正文并排提供复制说明与复制令牌，底部专注流程推进。
    action = <Button
      size="sm"
      variant={showCredentialActions ? "default" : "outline"}
      disabled={busy || !scope || (!canHandoff && !handedOff) || (!showCredentialActions)}
      onClick={() => handedOff ? showStep(3) : next(false)}
    >
      {handedOff ? t("查看试用") : t("已填写，继续")}
    </Button>;
  } else if (readConfirmed) {
    content = <p role="status" className="text-foreground">{t("已在 Muse 完成首次试用。后续可在「连接」页为更多 Muse 分别创建独立令牌与权限范围。")}</p>;
    action = <Button size="sm" onClick={onDismiss}>{t("关闭指引")}</Button>;
  } else {
    content = <>
      {deviceName.saved ? <p>{t("请在 Muse 中指定设备「{0}」。", deviceName.saved)}</p> : null}
      <p>{trial.prepare} {trial.operation === "search" ? t("让 Muse 搜索该文件名，确认返回的路径。") : trial.operation === "read" ? t("让 Muse 读取文件，核对返回内容。") : t("让 Muse 列出各操作授权的目录。")}</p>
      <details>
        <summary className="cursor-pointer text-foreground">{t("试用遇到问题？")}</summary>
        <div className="mt-2 flex flex-col gap-2">
          <p>{t("提示未授权时，检查安全卡片里的专用令牌。搜索仍在索引时，稍后用同一个文件名重试。")}</p>
          <div className="flex flex-wrap gap-2">
            <Button size="sm" variant="outline" onClick={() => showStep(2)}>{t("返回安全卡片说明")}</Button>
            <Button size="sm" variant="outline" onClick={() => { onNavigate("roots", alias ? setupRootTarget(alias) : "setup-file-access"); onCollapse(); }}>{t("检查文件权限")}</Button>
          </div>
        </div>
      </details>
    </>;
    action = <Button size="sm" disabled={busy || !address} onClick={() => next(true)}>{trial.confirm}</Button>;
  }

  if (!expanded && (finished || hideCollapsedTrigger)) return null;

  return <aside ref={container} className={cn("setup-guide", expanded && "setup-guide-expanded")} aria-label={t("首次配置指引")} hidden={suspended}>
    {expanded ? <Card id="muse-setup-guide" className="setup-guide-panel gap-0 overflow-hidden py-0 max-[600px]:py-0">
      <CardHeader className="border-b">
        <div className="flex min-w-0 flex-wrap items-baseline gap-x-2">
          <CardTitle ref={heading} tabIndex={-1}>{t("首次配置")}</CardTitle>
          <span className="text-caption tabular-nums text-muted-foreground" role="status">
            {finished ? readConfirmed ? t("已完成") : t("本机阶段已完成") : (active + 1) + " / " + steps.length}
          </span>
        </div>
        <CardAction><Button size="icon-sm" variant="ghost" aria-label={t("收起配置指引")} aria-expanded aria-controls="muse-setup-guide" onClick={collapse}><ChevronDown /></Button></CardAction>
      </CardHeader>
      <ScrollArea ref={scroll} className="min-h-0 overflow-hidden" type="auto">
        <ol className="setup-guide-steps px-3 py-2">
          {stepLabels.map((label, step) => <li key={label} ref={step === active ? activeRow : undefined} className="setup-guide-step">
            <Button className="setup-guide-step-trigger w-full justify-start gap-2.5 px-2 text-left" size="sm" variant="ghost"
              disabled={!selectable[step]} aria-current={step === active ? "step" : undefined} aria-expanded={step === active}
              aria-label={completed[step] ? t("{0}，已完成", label) : label} onClick={() => showStep(step)}>
              <span className={cn("setup-guide-marker", step === active ? "bg-primary text-primary-foreground" : "border bg-card text-muted-foreground")} aria-hidden="true">
                {completed[step] ? <Check /> : step + 1}
              </span>
              <span>{label}</span>
            </Button>
            {step === active ? <div className="flex min-w-0 flex-col gap-2 pb-2 pl-10 pr-1 text-caption text-muted-foreground">
              {content}
              {actionError?.step === step ? <p className="break-words text-foreground" role="alert">{diagnostic(actionError.message)}</p> : null}
            </div> : null}
          </li>)}
        </ol>
      </ScrollArea>
      {action ? <CardFooter ref={footer} className="setup-guide-footer flex-wrap justify-end gap-2 border-t">
        {active === 2 && scope && credentialError?.scope === scope ? <div className="flex w-full flex-wrap items-center gap-x-2 text-caption">
          <p role="alert">{credentialError.message ? diagnostic(credentialError.message) : t("复制令牌失败，请重试。")}</p>
          <Button variant="link" size="sm" className="px-0" disabled={busy} onClick={() => void run(t("正在定位令牌文件"), "open_agent_token")}>{t("定位令牌文件")}</Button>
        </div> : null}
        {action}
      </CardFooter> : null}
    </Card> : <Button ref={collapsedTrigger} variant="outline" aria-label={t("展开配置指引，{0}", guideLabel)} aria-expanded={false} className="shadow-sm" onClick={onExpand}>
      {guideLabel}<ChevronUp data-icon="inline-end" aria-hidden="true" />
    </Button>}
  </aside>;
}
