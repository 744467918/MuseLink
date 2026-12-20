import { useEffect, useState } from "react";
import { useServerTime } from "./grant-time";
import { Check, Clock, Copy, FolderOpen, KeyRound, ShieldAlert, Terminal } from "lucide-react";
import { toast } from "sonner";
import { useLanguage } from "@/lib/i18n";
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
import { Separator } from "@/components/ui/separator";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import type { ApprovalDecision, ApprovalView, BridgeModel } from "@/lib/use-bridge";

const riskTagLabels = {
  sensitive_path: "涉及敏感目录",
  unsandboxed: "跳出写受限沙箱",
  shell_powershell: "PowerShell 脚本",
  shell_cmd: "cmd 命令行",
  shell_sh: "sh 脚本",
  shell_bash: "Bash 脚本",
  shell_zsh: "Zsh 脚本",
  system_diag_readonly: "只读系统诊断",
  system_admin_tool: "系统管理工具",
  obfuscated_command: "疑似编码或混淆命令",
  download_cradle: "远程下载并直接执行",
  remote_force_push: "强制推送远端仓库",
  remote_push: "推送至远端仓库",
  remote_mutation: "修改远端配置",
  destructive_git: "高风险 Git 重置或删除",
  destructive_delete: "递归或强制删除",
  git_config_override: "覆盖 Git 配置",
  package_mutation: "安装或变更依赖包",
  inline_script: "内联脚本执行",
  path_escape_attempt: "参数含跨目录路径",
  custom_command: "白名单外命令",
} as const;

type RiskTagKey = keyof typeof riskTagLabels;

function modeLabel(mode: ApprovalView["mode"]) {
  if (mode === "powershell") return "PowerShell";
  if (mode === "cmd") return "cmd";
  if (mode === "sh") return "sh";
  if (mode === "bash") return "Bash";
  if (mode === "zsh") return "Zsh";
  return "直调程序";
}

function isMacOS() {
  return typeof navigator !== "undefined" && /mac/i.test(navigator.platform || navigator.userAgent);
}

export default function ApprovalDialog({ bridge }: { bridge: BridgeModel }) {
  const { t } = useLanguage();
  const approvals = bridge.snapshot?.pending_approvals ?? [];
  const current = approvals[0] ?? null;
  const now = useServerTime(bridge.snapshot, !!current);
  const [submitting, setSubmitting] = useState(false);
  const [copiedCommand, setCopiedCommand] = useState(false);

  useEffect(() => {
    if (!current) return;
    setCopiedCommand(false);
  }, [current?.id]);

  if (!current) return null;

  const remaining = Math.max(0, Math.ceil((current.expires_at_ms - now) / 1000));
  const expired = remaining <= 0;
  const highRisk = current.tier === "always" || !current.sandboxed;
  const remoteOnly =
    !!bridge.snapshot?.remote_approval?.enabled &&
    bridge.snapshot.remote_approval.mode === "remote_only";
  const disabled = submitting || !!bridge.busy || expired;
  const openFolderTip = isMacOS() ? t("点击在访达中打开") : t("点击在文件管理器中打开");

  const decide = async (decision: ApprovalDecision) => {
    if (disabled) return;
    setSubmitting(true);
    try {
      await bridge.run(
        t("正在处理命令审批"),
        "resolve_exec_approval",
        { id: current.id, decision },
        decision === "deny"
          ? t("已拒绝该命令执行")
          : decision === "allow_session"
            ? t("已临时允许此项目")
            : t("已允许本次命令执行"),
      );
    } finally {
      setSubmitting(false);
    }
  };

  const openWorkspaceFolder = () => {
    void bridge.run(
      t("正在打开项目目录"),
      "open_authorized_folder",
      { path: current.workspace_path },
      undefined,
      false,
    );
  };

  const copyCommand = async () => {
    try {
      await navigator.clipboard.writeText(current.command);
      setCopiedCommand(true);
      toast.success(t("命令已复制"));
      setTimeout(() => setCopiedCommand(false), 2000);
    } catch {
      toast.error(t("复制命令失败"));
    }
  };

  return (
    <Dialog open onOpenChange={() => undefined}>
      <DialogContent
        showCloseButton={false}
        onOpenAutoFocus={(event) => event.preventDefault()}
        onEscapeKeyDown={(event) => {
          event.preventDefault();
          if (!remoteOnly) {
            void decide("deny");
          }
        }}
        onPointerDownOutside={(event) => event.preventDefault()}
        className="max-w-xl gap-4 rounded-xl"
      >
        <DialogHeader className="gap-1.5">
          <div className="flex flex-wrap items-center gap-2">
            <ShieldAlert className="size-4 shrink-0" />
            <DialogTitle className="text-base font-bold">
              {remoteOnly
                ? t("等待远程审批此命令")
                : highRisk
                  ? t("允许执行高风险命令？")
                  : t("允许 Muse 运行此命令？")}
            </DialogTitle>
            {approvals.length > 1 ? (
              <Badge variant="outline">1 / {approvals.length}</Badge>
            ) : null}
          </div>
          <DialogDescription className="text-caption">
            {remoteOnly
              ? t("当前为「仅远程网页」模式，本机已禁用放行按钮；请在远程审批台批准，或在此处拒绝。")
              : t("以下目录、命令与风险标签由本机直接解析。请核对后再决定是否放行。")}
          </DialogDescription>
        </DialogHeader>

        <div className="flex flex-col gap-4 text-sm">
          <div className="flex flex-wrap items-center gap-2">
            <Badge variant={highRisk ? "danger" : "secondary"}>
              {current.sandboxed ? t("写受限沙箱") : t("无沙箱（高风险）")}
            </Badge>
            <Badge variant="outline">
              {current.mode === "direct" ? t("直调程序") : modeLabel(current.mode)}
            </Badge>
            <span className="ml-auto inline-flex items-center gap-1 text-caption tabular-nums text-muted-foreground">
              <Clock className="size-3.5" />
              {t("剩余 {0} 秒", remaining)}
            </span>
          </div>

          <div className="flex flex-col gap-1.5 rounded-md border bg-muted/40 p-3">
            <span className="inline-flex items-center gap-1.5 text-caption text-muted-foreground">
              <KeyRound className="size-3.5" />
              {t("发起请求的 Muse")}
            </span>
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-sm font-medium text-foreground">
                {current.muse_name ?? t("未上报名称")}
              </span>
              {current.token_note ? (
                <Badge variant="secondary">{current.token_note}</Badge>
              ) : null}
              <code className="font-mono text-caption text-muted-foreground">{current.token_hint}</code>
            </div>
            {current.previous_muse_name ? (
              <span className="text-caption text-status-warning">
                {t("提示：此令牌最近曾用名为「{0}」，请结合 Muse 备注核对身份。", current.previous_muse_name)}
              </span>
            ) : null}
          </div>

          <div className="flex flex-col gap-1 rounded-md border bg-muted/40 p-3">
            <span className="inline-flex items-center gap-1.5 text-caption text-muted-foreground">
              <FolderOpen className="size-3.5" />
              {t("目标项目目录")}
            </span>
            <Tooltip>
              <TooltipTrigger asChild>
                <button
                  type="button"
                  onClick={openWorkspaceFolder}
                  className="w-fit max-w-full cursor-pointer break-all text-left font-mono text-caption text-foreground underline decoration-foreground/50 underline-offset-4 transition-colors hover:text-primary hover:decoration-primary focus-visible:outline focus-visible:outline-ring"
                >
                  {current.workspace_path}
                </button>
              </TooltipTrigger>
              <TooltipContent>{openFolderTip}</TooltipContent>
            </Tooltip>
          </div>

          <div className="flex flex-col gap-1 rounded-md border bg-muted/40 p-3">
            <div className="flex items-center justify-between gap-2">
              <span className="inline-flex items-center gap-1.5 text-caption text-muted-foreground">
                <Terminal className="size-3.5" />
                {t("实际执行命令")}
              </span>
              <Tooltip>
                <TooltipTrigger asChild>
                  <button
                    type="button"
                    aria-label={t("复制命令")}
                    onClick={() => void copyCommand()}
                    className="inline-flex size-6 cursor-pointer items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline focus-visible:outline-ring"
                  >
                    {copiedCommand ? <Check className="size-4 text-status-success" /> : <Copy className="size-4" />}
                  </button>
                </TooltipTrigger>
                <TooltipContent>{copiedCommand ? t("已复制命令") : t("复制命令")}</TooltipContent>
              </Tooltip>
            </div>
            <pre className="max-h-36 overflow-auto whitespace-pre-wrap break-all font-mono text-caption text-foreground">
              {current.command}
            </pre>
          </div>

          {current.risk_tags.length > 0 ? (
            <div className="flex flex-wrap gap-1.5">
              {current.risk_tags.map((tag) => (
                <Badge key={tag} variant="outline">
                  {tag in riskTagLabels ? t(riskTagLabels[tag as RiskTagKey]) : tag}
                </Badge>
              ))}
            </div>
          ) : null}

          {current.reason ? (
            <>
              <Separator />
              <div className="flex flex-col gap-1 text-caption">
                <span className="text-muted-foreground">
                  {t("来自 Muse 的说明")}
                </span>
                <p className="break-words text-foreground">{current.reason}</p>
              </div>
            </>
          ) : null}
        </div>

        <DialogFooter className="flex-wrap gap-2">
          <Button
            type="button"
            variant="outline"
            disabled={disabled}
            onClick={() => void decide("deny")}
          >
            {t("拒绝")}
          </Button>
          {!remoteOnly && current.allow_session ? (
            <Tooltip>
              <TooltipTrigger asChild>
                <Button
                  type="button"
                  variant="outline"
                  disabled={disabled}
                  onClick={() => void decide("allow_session")}
                >
                  {t("临时允许此项目")}
                </Button>
              </TooltipTrigger>
              <TooltipContent className="max-w-72">
                {t("4 小时内，当前 Muse 在此项目内运行此类中风险命令时无需再次确认；高风险命令仍需单独确认")}
              </TooltipContent>
            </Tooltip>
          ) : null}
          {!remoteOnly ? (
            <Button
              type="button"
              disabled={disabled}
              onClick={() => void decide("allow_once")}
            >
              {t("仅允许本次")}
            </Button>
          ) : null}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
