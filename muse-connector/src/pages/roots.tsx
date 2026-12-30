import { useEffect, useState } from "react";
import { toast } from "sonner";
import { useLanguage } from "@/lib/i18n";
import FileAccessPanel from "@/components/file-access-panel";
import { GrantTime } from "@/components/grant-time";
import RevokeTimedGrantsDialog, { reportRevocation } from "@/components/revoke-timed-grants-dialog";
import RunningJobsPopover from "@/components/running-jobs-popover";
import ScheduledGrantsSection from "@/components/scheduled-grants-section";
import TimedGrantDialog from "@/components/timed-grant-dialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Separator } from "@/components/ui/separator";
import { Switch } from "@/components/ui/switch";
import { Notice, type Confirmation } from "@/components/feedback";
import type { BridgeModel, RevokeTimedOutcome, TimedGrantTier } from "@/lib/use-bridge";

const SESSIONS_PAGE_SIZE = 6;

export default function Roots({
  bridge,
  guided,
  guiding,
  onAccessSaved,
  confirm,
  onManageTokens,
}: {
  bridge: BridgeModel;
  guided: boolean;
  guiding: boolean;
  onAccessSaved: () => void;
  confirm: (value: Confirmation) => void;
  onManageTokens: () => void;
}) {
  const { t } = useLanguage();
  const [timedOpen, setTimedOpen] = useState(false);
  const [timedInitial, setTimedInitial] = useState<{ tokenId: string; tier: TimedGrantTier } | null>(null);
  const [revokeOpen, setRevokeOpen] = useState(false);
  const [revokePreselect, setRevokePreselect] = useState<string[] | null>(null);
  const [sessionPage, setSessionPage] = useState(1);
  const snapshot = bridge.snapshot;
  const timedGrants = snapshot?.timed_grants ?? [];
  const totalSessionPages = Math.max(1, Math.ceil((snapshot?.exec_sessions.length ?? 0) / SESSIONS_PAGE_SIZE));

  useEffect(() => {
    setSessionPage((prev) => Math.min(Math.max(1, prev), totalSessionPages));
  }, [totalSessionPages]);

  if (!snapshot) return null;

  const busy = !!bridge.busy;
  const execEnabled = snapshot.exec_enabled;
  const sandboxMissing = snapshot.sandbox_backend === "unsupported";
  const paused = sandboxMissing && snapshot.desktop.exec_enabled;
  const recheckSandbox = async () => {
    const result = await bridge.run<boolean>(t("正在检测沙箱"), "recheck_sandbox");
    if (!result.ok) return;
    if (result.data) toast.success(t("沙箱可用"));
    else toast.warning(t("沙箱仍不可用，请检查系统沙箱环境。"));
  };
  const execAvailable = snapshot.exec_available;
  const execSessions = snapshot.exec_sessions;
  const safeSessionPage = Math.min(Math.max(1, sessionPage), totalSessionPages);
  const pagedExecSessions = execSessions.slice(
    (safeSessionPage - 1) * SESSIONS_PAGE_SIZE,
    safeSessionPage * SESSIONS_PAGE_SIZE,
  );
  const execTokens = snapshot.agent_tokens.filter((tok) => tok.enabled && tok.effective_exec);
  const hasExecTokens = execTokens.length > 0;
  const allTokensDisabled = snapshot.agent_tokens.length > 0 && snapshot.agent_tokens.every((tok) => !tok.enabled);
  const hasActiveTimedGrants = timedGrants.length > 0;
  const activeGrantTokenIds = new Set(timedGrants.map((g) => g.token_id));
  const hasRemainingUngrantedTokens = hasActiveTimedGrants && execTokens.some((tok) => !activeGrantTokenIds.has(tok.id));

  return (
    <div className="page-stack">
      <Card>
        <CardContent className="flex flex-col gap-5">
          <FileAccessPanel bridge={bridge} snapshot={snapshot} guided={guided} onSaved={onAccessSaved} confirm={confirm} />
        </CardContent>
      </Card>

      {!guided && !guiding && snapshot.exec_supported ? (
        <>
          <Card id="exec-and-remote-approval" tabIndex={-1} className="focus-visible:outline focus-visible:outline-ring">
            <CardHeader>
              <CardTitle>{t("命令授权")}</CardTitle>
            </CardHeader>
            <CardContent className="flex flex-col gap-5">
              {/* 1. Master command execution switch */}
              <div className="flex flex-col gap-3">
                <div className="flex items-start justify-between gap-3">
                  <div className="flex min-w-0 flex-1 flex-col gap-1.5">
                    <div className="flex flex-wrap items-center gap-2">
                      <label htmlFor="exec-enabled-switch" className="text-sm font-medium text-foreground">
                        {t("允许 Muse 执行本机命令")}
                      </label>
                      <Badge
                        variant={paused ? "warning" : sandboxMissing ? "warning" : "outline"}
                        className={execEnabled ? "border-status-success text-status-success" : undefined}
                      >
                        {execEnabled ? t("写受限沙箱") : paused ? t("已暂停") : sandboxMissing ? t("沙箱不可用") : t("已关闭")}
                      </Badge>
                    </div>
                    <p className="text-caption text-muted-foreground">
                      {t("开启后，Muse 可在已授权的非敏感项目文件夹内调用常见开发工具（如 git、cargo、pnpm、python）以及受控 Shell。命令默认运行在写受限沙箱中；首次使用 Shell、安装依赖或请求跳出沙箱时将弹出审批窗确认。")}
                    </p>
                    {snapshot.file_access?.mode === "full" && execEnabled ? (
                      <p className="text-caption text-muted-foreground">
                        {t("整机磁盘授权下，命令沙箱仅在具体子文件夹内运行，不可直接以盘符根目录作为工作目录。")}
                      </p>
                    ) : null}
                    {!snapshot.agent_enabled ? (
                      <div className="flex flex-wrap items-center gap-2 pt-0.5">
                        <span className="text-caption text-status-warning">
                          {t("尚未创建 Muse 专用令牌，请先前往「连接」页创建令牌。")}
                        </span>
                        <Button type="button" size="sm" variant="outline" onClick={onManageTokens}>
                          {t("前往连接页")}
                        </Button>
                      </div>
                    ) : allTokensDisabled ? (
                      <div className="flex flex-wrap items-center gap-2 pt-0.5">
                        <span className="text-caption text-status-warning">
                          {t("当前所有 Muse 令牌均已停用，请先前往「连接」页启用令牌。")}
                        </span>
                        <Button type="button" size="sm" variant="outline" onClick={onManageTokens}>
                          {t("前往连接页")}
                        </Button>
                      </div>
                    ) : execEnabled && !execAvailable ? (
                      <p className="text-caption text-status-warning" role="status">
                        {t("需要授权可读写的项目目录")}
                      </p>
                    ) : null}
                  </div>
                  <Switch
                    id="exec-enabled-switch"
                    checked={execEnabled || paused}
                    disabled={busy || (!execEnabled && !paused && (!snapshot.agent_enabled || sandboxMissing))}
                    onCheckedChange={(next) => {
                      if (next) {
                        confirm({
                          title: t("开启 Muse 本机命令执行？"),
                          description: t("开启后，持有当前 Muse 专用令牌的请求可在授权项目文件夹内运行开发工具与受控 Shell（默认限制于系统写受限沙箱）。高风险与敏感目录操作仍需本机弹窗确认。开启后请重新复制接入说明发给 Muse。"),
                          action: t("开启命令执行"),
                          execute: async () =>
                            (
                              await bridge.run(
                                t("正在开启命令执行"),
                                "set_exec_enabled",
                                { enabled: true },
                                t("命令执行已开启，可重新复制接入说明发给 Muse"),
                              )
                            ).ok,
                        });
                      } else {
                        void bridge.run(t("正在关闭命令执行"), "set_exec_enabled", { enabled: false }, t("命令执行已关闭"));
                      }
                    }}
                  />
                </div>
                {sandboxMissing ? (
                  <Notice
                    title={paused ? t("系统沙箱不可用，命令执行已暂停") : t("系统沙箱不可用")}
                    tone="warning"
                  >
                    <p>
                      {paused
                        ? t("修复系统沙箱后点击「重新检测」或重启应用即可自动恢复；如不再使用，可直接关闭上方开关。")
                        : t("当前无法启动系统写受限沙箱，暂时无法开启命令执行。")}
                    </p>
                    <p>
                      {snapshot.platform === "macos"
                        ? t("请检查系统的 Seatbelt 沙箱工具 /usr/bin/sandbox-exec 是否可用。")
                        : snapshot.platform === "linux"
                          ? t("请安装 bubblewrap 或启用 Landlock。")
                          : t("请检查系统沙箱是否可用。")}
                    </p>
                    <div className="flex flex-wrap gap-2 pt-1">
                      <Button type="button" size="sm" variant="outline" disabled={busy} onClick={() => void recheckSandbox()}>
                        {t("重新检测")}
                      </Button>
                    </div>
                  </Notice>
                ) : null}
              </div>

              {/* Active 4h directory sessions */}
              {execEnabled && execSessions.length > 0 ? (
                <>
                  <Separator />
                  <div className="flex flex-col gap-2">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="text-caption text-muted-foreground">
                        {t("本会话已免打扰放行 {0} 项（按 Muse 令牌隔离）", execSessions.length)}
                      </span>
                      <Button
                        size="sm"
                        variant="ghost"
                        className="text-status-error hover:text-status-error"
                        disabled={busy}
                        onClick={() =>
                          void bridge.run(
                            t("正在收回会话授权"),
                            "revoke_exec_sessions",
                            undefined,
                            t("已收回所有项目会话执行授权"),
                          )
                        }
                      >
                        {t("收回会话授权")}
                      </Button>
                    </div>
                    <div className="flex flex-wrap gap-1.5">
                      {pagedExecSessions.map((session) => (
                        <Badge
                          key={`${session.token_id}:${session.workspace_path}`}
                          variant="outline"
                          className={`max-w-full truncate ${session.expired ? "opacity-60" : ""}`}
                        >
                          {session.token_label} · {session.workspace_path}
                          {session.expired ? ` · ${t("已过期")}` : ""}
                        </Badge>
                      ))}
                    </div>
                    {totalSessionPages > 1 ? (
                      <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
                        <span className="text-caption text-muted-foreground">
                          {t("第 {0}/{1} 页", safeSessionPage, totalSessionPages)}
                        </span>
                        <div className="flex items-center gap-1.5">
                          <Button
                            type="button"
                            size="sm"
                            variant="outline"
                            disabled={safeSessionPage <= 1}
                            onClick={() => setSessionPage((p) => Math.max(1, p - 1))}
                          >
                            {t("上一页")}
                          </Button>
                          <Button
                            type="button"
                            size="sm"
                            variant="outline"
                            disabled={safeSessionPage >= totalSessionPages}
                            onClick={() => setSessionPage((p) => Math.min(totalSessionPages, p + 1))}
                          >
                            {t("下一页")}
                          </Button>
                        </div>
                      </div>
                    ) : null}
                  </div>
                </>
              ) : null}

              {/* 2. Tiered timed auto-approve (only shown when command execution is enabled) */}
              {execEnabled ? (
                <>
                  <Separator />
                  <div id="auto-exec-section" tabIndex={-1} className="flex scroll-mt-4 flex-col gap-5 focus-visible:outline-none">
                    <div className="flex items-start justify-between gap-3">
                      <div className="flex min-w-0 flex-1 flex-col gap-1.5">
                        <div className="flex flex-wrap items-center gap-2">
                          <label htmlFor="auto-exec-switch" className="text-sm font-medium text-foreground">
                            {t("允许 Muse 自动执行命令")}
                          </label>
                          <Badge variant="outline" className="border-status-warning text-status-warning">
                            {t("无需审批")}
                          </Badge>
                        </div>
                        <p className="text-caption text-muted-foreground">
                          {t("开启后，指定 Muse 可在限定时间内按档位自动执行受控命令，无需审批（到期自动收回，不影响协作任务）")}
                        </p>
                      </div>
                      <Switch
                        id="auto-exec-switch"
                        checked={hasActiveTimedGrants}
                        disabled={busy || (!hasActiveTimedGrants && (!execAvailable || !hasExecTokens))}
                        onCheckedChange={(next) => {
                          if (next) {
                            setTimedInitial(null);
                            setTimedOpen(true);
                          } else {
                            setRevokePreselect(timedGrants.map(g => g.grant_id));
                            setRevokeOpen(true);
                          }
                        }}
                      />
                    </div>

                    {!hasActiveTimedGrants && allTokensDisabled ? (
                      <div className="flex flex-wrap items-center justify-between gap-3 rounded-md border border-status-warning/40 bg-transparent px-3 py-2.5">
                        <div className="flex min-w-0 flex-1 flex-col gap-0.5 text-caption">
                          <span className="font-medium text-status-warning">{t("当前没有已启用的 Muse 令牌")}</span>
                          <span className="text-muted-foreground">
                            {t("请先前往「连接」页启用或创建具备命令权限的 Muse 令牌。")}
                          </span>
                        </div>
                        <Button type="button" size="sm" variant="outline" onClick={onManageTokens}>
                          {t("前往连接页")}
                        </Button>
                      </div>
                    ) : !hasActiveTimedGrants && !execAvailable ? (
                      <div className="rounded-md border border-status-warning/40 bg-transparent px-3 py-2 text-caption text-status-warning">
                        {t("当前还没有同时允许「读取」和「写入」的文件夹，命令执行暂不可用。请先在上方启用搜索、读取和写入权限。")}
                      </div>
                    ) : !hasActiveTimedGrants && !hasExecTokens ? (
                      <div className="flex flex-wrap items-center justify-between gap-3 rounded-md border border-status-warning/40 bg-transparent px-3 py-2.5">
                        <div className="flex min-w-0 flex-1 flex-col gap-0.5 text-caption">
                          <span className="font-medium text-status-warning">{t("尚未为 Muse 令牌开启命令权限")}</span>
                          <span className="text-muted-foreground">
                            {t("请前往「连接」页，点对应 Muse 令牌的「编辑」，勾选「命令执行」并保存，回到这里即可开启。")}
                          </span>
                        </div>
                        <Button type="button" size="sm" variant="outline" onClick={onManageTokens}>
                          {t("前往连接页")}
                        </Button>
                      </div>
                    ) : null}

                    {hasActiveTimedGrants ? (
                      <div className="flex flex-col gap-2">
                        {timedGrants.map((grant) => (
                          <div
                            key={grant.grant_id}
                            className="flex min-h-11 flex-wrap items-center justify-between gap-2 rounded-md border border-border py-2 pl-3 pr-2"
                          >
                            <div className="flex flex-wrap items-center gap-2 font-mono">
                              <span className="text-caption text-foreground">{grant.token_label}</span>
                              {grant.schedule_rule_id ? (
                                <Badge variant="outline">{t("预约")}</Badge>
                              ) : null}
                              <span className="text-xs text-foreground/90">
                                {grant.tier === "full" ? t("完全放行") : t("沙箱内免审批")}
                              </span>
                              <span className="text-xs text-foreground/90">·</span>
                              <span className="text-xs tabular-nums text-foreground/90">
                                <GrantTime snapshot={snapshot} expires={grant.expires_at_ms} mode="remaining" />
                              </span>
                            </div>
                            <div className="flex shrink-0 items-center gap-2">
                              {grant.running_jobs > 0 ? (
                                <RunningJobsPopover grant={grant} busy={busy} bridge={bridge} />
                              ) : null}
                              {execAvailable && execTokens.some((tok) => tok.id === grant.token_id) ? (
                                <Button
                                  size="sm"
                                  variant="outline"
                                  disabled={busy}
                                  onClick={() => {
                                    setTimedInitial({ tokenId: grant.token_id, tier: grant.tier });
                                    setTimedOpen(true);
                                  }}
                                >
                                  {t("调整")}
                                </Button>
                              ) : null}
                              <Button
                                size="sm"
                                variant="ghost"
                                disabled={busy}
                                onClick={() => {
                                  if (grant.running_jobs > 0 || grant.active_sessions > 0) {
                                    setRevokePreselect([grant.grant_id]);
                                    setRevokeOpen(true);
                                  } else {
                                    void bridge
                                      .run<RevokeTimedOutcome>(
                                        t("正在收回限时免审批"),
                                        "revoke_timed_auto_approve_batch",
                                        {
                                          grantIds: [grant.grant_id],
                                          abortRunning: false,
                                          clearSessions: false,
                                        },
                                      )
                                      .then((res) => {
                                        if (res.ok) {
                                          reportRevocation(res.data, t);
                                        }
                                      });
                                  }
                                }}
                              >
                                {t("收回授权")}
                              </Button>
                            </div>
                          </div>
                        ))}
                        {hasRemainingUngrantedTokens ? (
                          <Button
                            type="button"
                            size="sm"
                            variant="outline"
                            disabled={busy}
                            className="w-full border-dashed"
                            onClick={() => {
                              setTimedInitial(null);
                              setTimedOpen(true);
                            }}
                          >
                            {t("+ 为其他 Muse 开启")}
                          </Button>
                        ) : null}
                      </div>
                    ) : null}
                  </div>

                  <Separator />
                  <ScheduledGrantsSection
                    bridge={bridge}
                    execAvailable={execAvailable}
                    hasExecTokens={hasExecTokens}
                    confirm={confirm}
                  />
                </>
              ) : null}
            </CardContent>
          </Card>
        </>
      ) : null}

      <TimedGrantDialog
        open={timedOpen}
        onOpenChange={(next) => {
          setTimedOpen(next);
          if (!next) setTimedInitial(null);
        }}
        bridge={bridge}
        initialTokenId={timedInitial?.tokenId ?? null}
        initialTier={timedInitial?.tier ?? null}
      />
      <RevokeTimedGrantsDialog
        open={revokeOpen}
        onOpenChange={setRevokeOpen}
        bridge={bridge}
        preselectedIds={revokePreselect}
      />
    </div>
  );
}
