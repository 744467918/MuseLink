import { useEffect, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { useLanguage } from "@/lib/i18n";
import { Card, CardHeader, CardTitle, CardContent } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Field, FieldGroup, FieldLabel, FieldContent, FieldDescription } from "@/components/ui/field";
import { Switch } from "@/components/ui/switch";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import ClearLogsDialog, { type ClearLogsScope } from "@/components/clear-logs-dialog";
import ArchivedCollabDialog from "@/components/archived-collab-dialog";
import LogExportDialog from "@/components/log-export-dialog";
import SearchBackendSection from "@/components/search-backend-section";
import type { Confirmation } from "@/components/feedback";
import type { Language } from "@/lib/i18n";
import { formatBytes, type BridgeModel, type IndexStatus } from "@/lib/use-bridge";

const indexLabels = {
  waiting: "等待建立索引",
  indexing: "正在建立索引",
  ready: "NTFS 索引已就绪",
  directory_search: "目录索引已就绪",
  unavailable: "索引暂不可用",
  clearing: "正在清除索引",
  cleared: "索引已清除，自动建库已暂停",
  clear_failed: "索引清除失败，自动建库已暂停",
} as const satisfies Record<IndexStatus["state"], string>;

export default function Settings({
  bridge,
  confirm,
  onManageTokens,
  clearLogsRequest,
  onConsumeClearLogsRequest,
}: {
  bridge: BridgeModel;
  confirm: (value: Confirmation) => void;
  onManageTokens: () => void;
  clearLogsRequest?: { nonce: number; defaultScope: ClearLogsScope } | null;
  onConsumeClearLogsRequest?: () => void;
}) {
  const { language, t, diagnostic } = useLanguage();
  const { snapshot: s, busy, run } = bridge;
  const [exportOpen, setExportOpen] = useState(false);
  const [clearOpen, setClearOpen] = useState(false);
  const [clearScope, setClearScope] = useState<ClearLogsScope>("all");
  const [archivedOpen, setArchivedOpen] = useState(false);
  const [pendingHealthPollSec, setPendingHealthPollSec] = useState<string | null>(null);
  const [savingHealthPoll, setSavingHealthPoll] = useState(false);

  const changeHealthPollInterval = async (value: string) => {
    if (savingHealthPoll) return;
    if (!isTauri()) {
      await run(
        t("正在保存状态检查间隔"),
        "set_health_poll_interval",
        { intervalSec: Number(value) },
        t("状态检查间隔已保存"),
      );
      return;
    }
    setSavingHealthPoll(true);
    setPendingHealthPollSec(value);
    try {
      await invoke("set_health_poll_interval", { intervalSec: Number(value) });
      await bridge.refresh();
      toast.success(t("状态检查间隔已保存"));
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      toast.error(diagnostic(message));
    } finally {
      setSavingHealthPoll(false);
      setPendingHealthPollSec(null);
    }
  };

  useEffect(() => {
    if (!clearLogsRequest) return;
    setClearScope(clearLogsRequest.defaultScope);
    setClearOpen(true);
    onConsumeClearLogsRequest?.();
  }, [clearLogsRequest, onConsumeClearLogsRequest]);

  if (!s) return null;

  const development = s.profile === "development";
  const policy = s.file_access;
  const savedSearch = !!policy && policy.search !== "off";
  const showNtfsHelp = policy?.search === "all_local" && s.ntfs_search_service === false;
  const indexStatus = s.index_status;
  const canClearIndex = (savedSearch || (indexStatus.bytes ?? 0) > 0 || indexStatus.state === "clear_failed")
    && indexStatus.state !== "cleared" && indexStatus.state !== "clearing";
  const canRebuildIndex = indexStatus.state === "cleared" && savedSearch;
  const tokenCount = s.agent_tokens.length;
  const archivedSpacesCount = s.agent_tasks?.archived_spaces_count ?? 0;
  const archivedTasksCount = s.agent_tasks?.archived_tasks_count ?? 0;
  const archivedBytes = s.agent_tasks?.archived_bytes ?? 0;
  const archivedSummary =
    archivedSpacesCount > 0 && archivedTasksCount > 0
      ? t(
          "已归档 {0} 个空间、{1} 项任务 · 占用 {2}",
          archivedSpacesCount,
          archivedTasksCount,
          formatBytes(archivedBytes),
        )
      : archivedSpacesCount > 0
        ? t("已归档 {0} 个空间 · 占用 {1}", archivedSpacesCount, formatBytes(archivedBytes))
        : archivedTasksCount > 0
          ? t("已归档 {0} 项任务 · 占用 {1}", archivedTasksCount, formatBytes(archivedBytes))
          : t("暂无已归档的空间或任务");
  const legacyApiEnabled = s.legacy_api_enabled;
  const canToggleLegacyApi = legacyApiEnabled || s.legacy_api_can_enable;

  const searchBackendMode = s.desktop.search_backend?.mode ?? "auto";
  const indexDescription = `${
    !savedSearch && indexStatus.state === "waiting"
      ? t("保存搜索授权后，连接器会在后台建立索引。")
      : indexStatus.state === "ready" && searchBackendMode === "external_command"
        ? t("外部搜索命令已就绪")
        : indexStatus.state === "ready" && s.platform === "macos"
          ? t("Spotlight 索引已就绪")
          : t(indexLabels[indexStatus.state])
  }${indexStatus.bytes != null ? t(" · 占用 {0}", formatBytes(indexStatus.bytes)) : ""}`;

  return (
    <div className="page-stack">
      <Card>
        <CardHeader>
          <CardTitle>{t("常规")}</CardTitle>
        </CardHeader>
        <CardContent>
          <FieldGroup className="gap-5">
            <Field orientation="horizontal">
              <FieldLabel htmlFor="display-language">{t("界面语言")}</FieldLabel>
              <Select
                value={s.desktop.language ?? language}
                disabled={!!busy}
                onValueChange={(language: Language) => void run(t("正在切换界面语言"), "set_language", { language })}
              >
                <SelectTrigger id="display-language" className="w-40">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="zh-CN"><span lang="zh-CN">简体中文</span></SelectItem>
                  <SelectItem value="en"><span lang="en">English</span></SelectItem>
                  <SelectItem value="ja"><span lang="ja">日本語</span></SelectItem>
                  <SelectItem value="ko"><span lang="ko">한국어</span></SelectItem>
                </SelectContent>
              </Select>
            </Field>
            <Field orientation="horizontal">
              <FieldContent>
                <FieldLabel htmlFor="autostart">{t("开机自动启动")}</FieldLabel>
                <FieldDescription>
                  {development
                    ? t("开发模式不修改正式自启项。")
                    : s.autostart === null
                      ? t("无法读取系统注册状态，请稍后重试。")
                      : t("开启后 MuseLink 会在你登录电脑后自动启动")}
                </FieldDescription>
              </FieldContent>
              <Switch
                id="autostart"
                checked={s.autostart === true}
                disabled={!!busy || development || s.autostart === null}
                onCheckedChange={enable => void run(t("正在设置登录自启"), "set_autostart", { enable }, t("登录自启设置已更新"))}
              />
            </Field>
            <Field orientation="horizontal">
              <FieldContent>
                <FieldLabel htmlFor="close-to-tray">{t("关闭时最小化到托盘")}</FieldLabel>
                <FieldDescription>{t("关闭 MuseLink 时自动最小化到托盘，不会退出。")}</FieldDescription>
              </FieldContent>
              <Switch
                id="close-to-tray"
                checked={s.desktop.close_to_tray ?? true}
                disabled={!!busy}
                onCheckedChange={closeToTray => void run(t("正在保存窗口偏好"), "save_preferences", { closeToTray }, t("窗口偏好已保存"))}
              />
            </Field>
            <Field orientation="horizontal">
              <FieldContent>
                <FieldLabel htmlFor="update-notifications">{t("发现新版本时发送桌面通知")}</FieldLabel>
                <FieldDescription>{t("后台自动检查到可用更新时，通过系统通知进行提醒。")}</FieldDescription>
              </FieldContent>
              <Switch
                id="update-notifications"
                checked={s.desktop.update_notifications_enabled ?? true}
                disabled={!!busy}
                onCheckedChange={updateNotificationsEnabled => void run(t("正在保存更新提醒偏好"), "save_preferences", { updateNotificationsEnabled }, t("更新提醒偏好已保存"))}
              />
            </Field>
            <Field orientation="horizontal">
              <FieldContent>
                <FieldLabel htmlFor="task-notifications">{t("协作任务状态变更时发送桌面通知")}</FieldLabel>
                <FieldDescription>{t("窗口在后台或最小化时，当任务需要你确认、回答、验收或出现异常时发送系统通知。")}</FieldDescription>
              </FieldContent>
              <Switch
                id="task-notifications"
                checked={s.desktop.task_notifications_enabled ?? true}
                disabled={!!busy}
                onCheckedChange={taskNotificationsEnabled => void run(t("正在保存协作通知偏好"), "save_preferences", { taskNotificationsEnabled }, t("协作通知偏好已保存"))}
              />
            </Field>
            <Field orientation="horizontal">
              <FieldContent>
                <FieldLabel htmlFor="health-poll-interval">{t("状态检查间隔")}</FieldLabel>
                <FieldDescription>{t("连接稳定在线时的后台检查周期；断线或异常时会自动加快重试。")}</FieldDescription>
              </FieldContent>
              <Select
                value={pendingHealthPollSec ?? String(s.desktop.health_poll_interval_sec ?? 15)}
                disabled={!!busy || savingHealthPoll}
                onValueChange={value => void changeHealthPollInterval(value)}
              >
                <SelectTrigger id="health-poll-interval" className="w-40">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="15">{t("15 秒（默认）")}</SelectItem>
                  <SelectItem value="30">{t("30 秒")}</SelectItem>
                  <SelectItem value="60">{t("60 秒")}</SelectItem>
                  <SelectItem value="120">{t("120 秒")}</SelectItem>
                </SelectContent>
              </Select>
            </Field>
          </FieldGroup>
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>{t("数据")}</CardTitle>
        </CardHeader>
        <CardContent className="flex flex-col gap-5">
          {/* 1. 本机数据 */}
          <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
            <div className="flex min-w-0 flex-col gap-1">
              <p className="text-sm font-medium text-foreground">{t("本机数据")}</p>
              <p className="select-text break-all text-caption text-muted-foreground">{t("存放于 {0}", s.home)}</p>
            </div>
            <div className="flex shrink-0 flex-wrap items-center gap-2">
              <Button variant="outline" size="sm" disabled={!!busy} onClick={() => void run(t("正在打开数据目录"), "open_local_folder")}>
                {t("打开目录")}
              </Button>
            </div>
          </div>

          {/* 2. 本机文件索引 */}
          <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
            <div className="flex min-w-0 flex-col gap-1">
              <p className="text-sm font-medium text-foreground">{t("本机文件索引")}</p>
              <p aria-live="polite" className="text-caption text-muted-foreground">{indexDescription}</p>
            </div>
            <div className="flex shrink-0 flex-wrap items-center gap-2">
              {showNtfsHelp ? (
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={!!busy}
                  onClick={() => void run(t("正在打开快速索引设置说明"), "open_tool_setup", { tool: "everything" })}
                >
                  {t("启用说明")}
                </Button>
              ) : null}
              {canRebuildIndex ? (
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={!!busy}
                  onClick={() => void run(t("正在恢复索引"), "rebuild_search_index", undefined, t("已开始重新建立索引"))}
                >
                  {t("重新建立索引")}
                </Button>
              ) : null}
              {canClearIndex ? (
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={!!busy}
                  onClick={() => confirm({
                    title: t("清除本机索引？"),
                    description: t("将清除连接器的搜索索引。下次使用 Muse 搜索前，需要手动重新建立索引。"),
                    action: t("清除索引"),
                    execute: async () => (await run(t("正在清除本机索引"), "clear_search_index", undefined, t("本机索引已清除"))).ok,
                  })}
                >
                  {indexStatus.state === "clear_failed" ? t("重试清除索引") : t("清除本机索引")}
                </Button>
              ) : null}
              <Button variant="outline" size="sm" disabled={!!busy} onClick={() => void run(t("正在打开索引目录"), "open_index_folder")}>
                {t("打开目录")}
              </Button>
            </div>
          </div>

          {/* 2.5 搜索引擎 */}
          <SearchBackendSection bridge={bridge} confirm={confirm} />

          {/* 3. 已归档的协作 */}
          <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
            <div className="flex min-w-0 flex-col gap-1">
              <p className="text-sm font-medium text-foreground">{t("已归档的协作")}</p>
              <p className="text-caption text-muted-foreground">{archivedSummary}</p>
            </div>
            <div className="flex shrink-0 flex-wrap items-center gap-2">
              <Button
                variant="outline"
                size="sm"
                disabled={!!busy || !isTauri()}
                onClick={() => setArchivedOpen(true)}
              >
                {t("管理归档")}
              </Button>
            </div>
          </div>

          {/* 4. 日志数据 */}
          <div id="settings-logs-row" tabIndex={-1} className="flex flex-col gap-3 rounded-lg focus-visible:outline focus-visible:outline-ring sm:flex-row sm:items-center sm:justify-between">
            <div className="flex min-w-0 flex-col gap-1">
              <p className="text-sm font-medium text-foreground">{t("日志数据")}</p>
              <p className="text-caption text-muted-foreground">
                {t("保存程序运行日志 · 占用 {0}", formatBytes(s.log_bytes ?? 0))}
              </p>
            </div>
            <div className="flex shrink-0 flex-wrap items-center gap-2">
              <Button
                variant="ghost"
                size="sm"
                disabled={!!busy || !isTauri()}
                onClick={() => {
                  setClearScope("all");
                  setClearOpen(true);
                }}
              >
                {t("清除日志")}
              </Button>
              <Button variant="ghost" size="sm" disabled={!!busy || !isTauri()} onClick={() => setExportOpen(true)}>
                {t("导出日志")}
              </Button>
              <Button variant="outline" size="sm" disabled={!!busy || !isTauri()} onClick={() => void run(t("正在打开日志目录"), "open_logs_folder", { kind: "audit" })}>
                {t("打开目录")}
              </Button>
            </div>
          </div>

          {/* 4. 本机令牌 */}
          <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
            <div className="flex min-w-0 flex-col gap-1">
              <p className="text-sm font-medium text-foreground">{t("本机令牌")}</p>
              <p className="text-caption text-muted-foreground">
                {tokenCount > 0
                  ? t("已创建 {0} 个 Muse 专用令牌（本机仅保存哈希）", tokenCount)
                  : t("用于和 Muse 连接的专属密钥（尚未创建）")}
              </p>
            </div>
            <div className="flex shrink-0 flex-wrap items-center gap-2">
              <Button
                variant="ghost"
                size="sm"
                className="text-status-error hover:text-status-error"
                disabled={!!busy || tokenCount === 0}
                onClick={() => confirm({
                  title: t("撤销全部 Muse 专用令牌？"),
                  description: legacyApiEnabled
                    ? t("所有已创建的 Muse 专用令牌会立即失效。文件权限及旧版 File Bridge 连接仍可单独管理。")
                    : t("所有已创建的 Muse 专用令牌会立即失效。已保存的文件权限不会被删除。"),
                  action: t("撤销全部令牌"),
                  execute: async () => (await run(t("正在撤销全部 Muse 专用令牌"), "revoke_all_agent_tokens", undefined, t("已撤销全部 Muse 专用令牌"))).ok,
                })}
              >
                {t("撤销全部")}
              </Button>
              <Button
                variant="outline"
                size="sm"
                disabled={!!busy}
                onClick={onManageTokens}
              >
                {t("管理令牌")}
              </Button>
            </div>
          </div>
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>{t("兼容性")}</CardTitle>
        </CardHeader>
        <CardContent className="flex flex-col gap-5">
          <Field orientation="horizontal">
            <FieldContent>
              <FieldLabel htmlFor="legacy-api-enabled">{t("旧版 /api 接口")}</FieldLabel>
              <FieldDescription>
                {t("仅用于兼容早期 File Bridge（/api/*），需先在「权限」保存指定文件夹后才可开启；MuseLink v0.1.0 及以上用户无需开启。")}
              </FieldDescription>
            </FieldContent>
            <Switch
              id="legacy-api-enabled"
              checked={legacyApiEnabled}
              disabled={!!busy || !canToggleLegacyApi}
              onCheckedChange={(next) => {
                if (next) {
                  confirm({
                    title: t("开启旧版 /api 接口？"),
                    description: t("仅在仍需兼容早期 File Bridge 客户端时开启。开启后将在当前公网入口启用 /api/* 并使用独立的旧版令牌文件。"),
                    action: t("确认开启"),
                    execute: async () => (await run(t("正在开启旧版接口"), "set_legacy_api_enabled", { enabled: true }, t("旧版 /api 接口已开启"))).ok,
                  });
                } else if (!s.agent_enabled && s.desktop.desired_enabled) {
                  confirm({
                    title: t("关闭旧版 /api 接口？"),
                    description: t("关闭后旧版 /api/* 将立即停止响应并暂停当前连接；旧版令牌在关闭期间完全失效，本地文件会保留以便日后重新开启。"),
                    action: t("确认关闭"),
                    execute: async () => (await run(t("正在关闭旧版接口"), "set_legacy_api_enabled", { enabled: false }, t("旧版 /api 接口已关闭"))).ok,
                  });
                } else {
                  void run(t("正在关闭旧版接口"), "set_legacy_api_enabled", { enabled: false }, t("旧版 /api 接口已关闭"));
                }
              }}
            />
          </Field>

          {legacyApiEnabled ? (
            <div className="flex flex-col gap-3 border-t pt-4 sm:flex-row sm:items-center sm:justify-between">
              <div className="flex min-w-0 flex-col gap-1">
                <p className="text-sm font-medium text-foreground">{t("旧版文件令牌")}</p>
                <p className="text-caption text-muted-foreground">
                  {t("仅用于旧版 /api 接口，关闭上方开关后即刻失效")}
                </p>
              </div>
              <div className="flex shrink-0 flex-wrap items-center gap-2">
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={!!busy || !s.initialized}
                  onClick={() => confirm({
                    title: t("轮换旧版文件令牌？"),
                    description: t("当前旧版文件令牌会立刻失效，轮换后请更新旧版客户端配置。"),
                    action: t("轮换令牌"),
                    execute: async () => (await run(t("正在轮换旧版文件令牌"), "rotate_file_token", undefined, t("旧版文件令牌已轮换"))).ok,
                  })}
                >
                  {t("轮换令牌")}
                </Button>
                <Button
                  variant="outline"
                  size="sm"
                  disabled={!!busy || !s.initialized}
                  onClick={() => void run(t("正在定位令牌文件"), "open_legacy_token", undefined, undefined, false)}
                >
                  {t("打开目录")}
                </Button>
              </div>
            </div>
          ) : null}
        </CardContent>
      </Card>

      <ClearLogsDialog
        open={clearOpen}
        onOpenChange={setClearOpen}
        bridge={bridge}
        defaultScope={clearScope}
      />
      <ArchivedCollabDialog
        open={archivedOpen}
        onOpenChange={setArchivedOpen}
        bridge={bridge}
        confirm={confirm}
      />
      <LogExportDialog open={exportOpen} onOpenChange={setExportOpen} bridge={bridge} />
    </div>
  );
}
