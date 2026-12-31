(function () {
  "use strict";

  const I18N = {
    "zh-CN": {
      subtitle: "跨设备远程审批控制台",
      hostPrefix: "被控电脑：",
      controllerPrefix: "主控方：",
      renamePrompt: "修改这台审批设备（当前浏览器）在被控电脑列表里的显示名称：",
      renameSaved: "当前审批设备名称已同步刷新到被控电脑。",
      connLive: "监听中",
      connRetry: "重连中...",
      expTailnet: "Tailnet 内网",
      expPublic: "公网 HTTPS",
      expLocal: "本地连接",
      notifyOff: "开启提醒",
      notifyOn: "提醒已开",
      logout: "退出并解绑",
      pairTitle: "配对审批设备",
      pairDesc: "在目标受控电脑的 MuseLink「权限 → 远程审批」中生成一次性配对码并输入（3分钟有效）。",
      pairCodeLabel: "配对码",
      pairDeviceLabel: "本机设备名",
      pairSubmit: "验证并绑定此浏览器",
      pairNote: "安全提示：本页面与 Muse 令牌完全隔离，仅用于人工审批与紧急停用，Muse 无法访问或篡改。",
      pendingTitle: "待审批命令",
      pendingSub: "命中高风险或需会话确认的命令会实时推送到此处，先确认的一端立即生效。",
      pendingEmpty: "暂无待审批命令或协作任务，正在实时监听中。",
      recentTitle: "最近命令执行",
      recentSub: "展示最近 30 条本机命令执行状态与审批来源（仅内存留存）。",
      recentEmpty: "暂无命令执行记录。",
      pagePrev: "上一页",
      pageNext: "下一页",
      pageSummary: "第 {0}/{1} 页 · 共 {2} 条",
      timedTitle: "允许 Muse 自动执行命令",
      timedBadge: "无需审批",
      timedSub: "远程期间可为指定 Muse 令牌临时放宽审批（支持多令牌并发）。",
      timedEmpty: "当前未开启任何自动执行授权。",
      timedAddOther: "+ 为其他 Muse 开启",
      timedRunningBadge: "运行中 · {0}",
      timedIdleBadge: "空闲",
      timedDaysShort: "{0}天",
      bannerMultiSuffix: "等 {0} 个令牌",
      bannerMixedSandboxSuffix: "另含 {0} 个沙箱免审批",
      bannerKillBtn: "收回授权",
      tmLeadMultiSandbox: "已选的 {0} 个 Muse 令牌将在限定时间内同时自动放行沙箱内的中低风险命令；高风险与非沙箱命令仍需人工审批。",
      tmSelectUngranted: "全选未授权",
      tmSelectAll: "全选",
      tmClearSelection: "清空",
      tmSelectedCount: "已选 {0}/{1}",
      tmActiveTag: "已开启 · {0}",
      tmFullSingleHint: "完全放行仅支持逐个 Muse 令牌单独开启。",
      tmFullSingleChoose: "请选择一个 Muse 完全放行。",
      tmOverwriteHint: "其中 {0} 个 Muse 已有授权，确认后将按本次设置更新。",
      tmCustomDaysBtn: "自定义天数",
      tmDaysUnit: "天（1–7，上限 7 天）",
      tmDaysUnitFull: "天（1–3，上限 72 小时）",
      tmLongDaysConfirmLabel: "超过 24 小时的沙箱免审批需二次确认：请输入天数数字「{0}」",
      tmLongFullDaysConfirmLabel: "超过 24 小时的完全放行需二次确认：请输入天数数字「{0}」",
      tmExposurePublicTitle: "当前连接暴露面：公网 HTTPS",
      tmExposureCloudflareTitle: "当前连接暴露面：Cloudflare 命名隧道（公网）",
      tmExposureFunnelTitle: "当前连接暴露面：Tailscale Funnel（公网）",
      tmExposurePublicDesc: "完全放行将在公网可达通道下开放无沙箱远程命令执行。授权仅存内存（重启或暂停即清空），请勿长时间无人值守开启。",
      tmExposureFunnelDesc: "完全放行将在公网可达通道下开放无沙箱远程命令执行，且本机处于 Tailnet 组网中（建议核对本机共享或远程桌面开关）。授权仅存内存（重启或暂停即清空），请勿长时间无人值守开启。",
      tmExposureTailnetTitle: "当前连接暴露面：Tailnet 内网",
      tmExposureTailnetDesc: "当前仅同 Tailnet 内网设备可达，但云端提示词注入与同网段设备互访风险依然存在（建议确认未对外开放多余的文件共享或远程桌面）；授权仅存内存（重启或暂停即清空）。",
      tmExposureLocalTitle: "当前连接暴露面：本机连接",
      tmExposureLocalDesc: "授权仅存内存（重启或暂停即清空），开启后命令将跳过写受限沙箱与高风险确认。",
      tmPinMissingExtendedFull: "远程开启超过 24 小时的完全放行前，请先在目标电脑的 MuseLink「权限 → 远程审批」中设置高风险确认密码。",
      rmTitle: "收回限时免审批",
      rmLead: "勾选要收回免审批权限的 Muse；正在运行的命令可按需一并中止。",
      rmListLabel: "活跃的限时免审批",
      rmToggleAll: "全选",
      rmUnselectAll: "取消全选",
      rmSelectRunning: "仅选运行中",
      rmAbortLabel: "同时中止所选 Muse 正在运行的所有命令（{0} 个）",
      rmSessionsLabel: "同时清空关联的 4 小时项目会话的临时授权（{0} 项）",
      rmWarnAllAbort: "将收回全部 {0} 个 Muse 的限时免审批，并立即中止其 {1} 个运行中命令。",
      rmWarnAllIdle: "将收回全部 {0} 个 Muse 的限时免审批，当前无运行中命令受影响。",
      rmWarnPartialAbort: "将收回所选 {0} 个 Muse 的限时免审批，并立即中止其 {1} 个运行中命令。",
      rmPickAllBtn: "一键收回全部",
      rmConfirmSelected: "收回 {0} 项授权",
      rmConfirmSelectedAbort: "收回并中止 {0} 个命令",
      sessionsTitle: "允许目录 4 小时授权",
      sessionsSub: "曾点击「允许此目录 4 小时」的沙箱内会话授权。",
      sessionsRevokeAll: "全部撤销",
      sessionsEmpty: "暂无活跃的 4 小时目录授权。",
      tokensTitle: "紧急停用 Muse",
      tokensSub: "发现异常时可一键停用 Muse 并中止其全部命令；停用后需在被控电脑的 MuseLink「连接」页重新启用。",
      tokensEmpty: "暂无 Muse 专用令牌。",
      btnDeny: "拒绝",
      btnAllowOnce: "仅允许本次",
      btnAllowSession: "允许此目录 4 小时",
      btnAdjust: "调整",
      btnRevoke: "收回授权",
      btnDisableToken: "停用",
      tokenDisabled: "已停用",
      riskAlways: "高风险",
      riskSession: "中风险",
      riskAuto: "低风险",
      tagUnsandboxed: "非沙箱",
      tagSandboxed: "沙箱内",
      modeDirect: "直调程序",
      pinPlaceholder: "请输入高风险确认密码",
      expiresIn: "剩余",
      museLabel: "发起请求的 Muse",
      cwdLabel: "工作目录",
      cmdLabel: "执行命令",
      copiedCmd: "命令已复制。",
      copyFailed: "复制失败，请手动选中复制。",
      bannerFull: "高风险完全免审批进行中",
      bannerSandbox: "沙箱内免审批进行中",
      tierFullShort: "完全放行",
      tierSandboxShort: "沙箱内免审批",
      tmTitleFull: "要开启完全放行吗？",
      tmTitleSandbox: "要开启沙箱内限时免审批吗？",
      tmLeadFull: "选定的 Muse 令牌将在限定时间内直接运行高风险与非沙箱命令。",
      tmLeadSandbox: "选定的 Muse 令牌将在限定时间内自动放行沙箱内的中低风险命令；高风险与非沙箱命令仍需人工审批。",
      tmTokenLabel: "Muse 令牌",
      tmTierLabel: "自动执行档位",
      tmTierSandbox: "沙箱内免审批",
      tmTierFull: "完全放行",
      tmDurationLabel: "限时时长",
      tmPreset15: "15 分钟",
      tmPreset30: "30 分钟",
      tmPreset60: "60 分钟",
      tmCustomBtn: "自定义小时",
      tmHoursUnit: "小时（1–24，上限 24 小时）",
      tmCap1TitleFull: "跳出写受限沙箱",
      tmCap1TitleSandbox: "限定在写受限沙箱内",
      tmCap1DescFull: "允许命令突破项目目录限制，以当前系统账户权限修改或删除本机任意可写位置的文件",
      tmCap1DescSandbox: "写入仍被锁死在当前授权项目目录与临时目录内；跳出沙箱或触碰敏感目录依然会弹窗确认",
      tmCap2TitleFull: "高危命令与系统变更",
      tmCap2TitleSandbox: "开发工具与只读系统诊断",
      tmCap2DescFull: "无需逐次确认即可执行受控 Shell 脚本、修改系统配置与服务、强制删除或推送代码",
      tmCap2DescSandbox: "自动放行沙箱内的脚本、依赖安装及只读诊断（查事件日志、驱动、服务状态），高危修改仍需确认",
      tmCap3TitleFull: "网络访问与本机数据读取",
      tmCap3TitleSandbox: "网络请求与高危拦截",
      tmCap3DescFull: "命令可访问外部网络、下载并运行远端脚本，且可读取当前系统账户有权限查看的本机文件",
      tmCap3DescSandbox: "可在沙箱内发起常规依赖下载或联网请求，但远端下载即执行等高危行为仍会拦截确认",
      tmDisclaimer: "风险与免责声明：这会带来敏感数据丢失或泄露、提示注入（Prompt Injection）被利用等高危风险。官方强烈不建议设定长时间无人值守免审批；授权仅存内存且随时可一键收回，开启后产生的一切后果由您自行承担。",
      tmDisclaimerLink: "风险与免责声明",
      tmAckFull: "我已充分理解 {0}，并愿意自行承担后果",
      tmAckSandbox: "我已了解沙箱免审批范围，确认开启",
      tmPinLabel: "高风险确认密码",
      tmLongConfirmLabel: "超过 4 小时的完全放行需二次确认：请输入时长数字「{0}」",
      tmLongConfirmPlaceholder: "输入 {0}",
      tmCancel: "取消",
      tmConfirm: "确认开启",
      tmConfirmCountdown: "确认（{0}s）",
      tmNoExecToken: "暂无具备命令执行权限的已启用 Muse 令牌",
      sessionExpired: "已过期",
      btnDismiss: "清除",
      errInvalidCode: "配对码无效或已过期，请在目标电脑重新生成。",
      errPairingLocked: "连续尝试失败过多，配对已锁定（剩余 {0} 秒）且原配对码已作废。",
      errRateLimited: "请求过于频繁，请稍后再试。",
      errDeviceLimit: "已达最大绑定设备数量（16 台），请先在目标电脑移除旧设备。",
      errPinRequired: "此高风险操作需要输入高风险确认密码。",
      errPinInvalid: "高风险确认密码不正确。",
      errPinLocked: "密码连续错误过多，已临时锁定 5 分钟。",
      errSaveFailed: "本机保存失败，会话仍有效，请重试。",
      errTaskNotFound: "该协作任务不存在或已被移除。",
      errTaskNotAwaitingApproval: "该协作任务已不在待确认状态（可能已在其他设备处理）。",
      errTaskBeingDeleted: "该协作任务正在移除，请稍后刷新。",
      errTaskApprovalExpired: "该协作任务确认已超时失效。",
      errAgentTasksUnavailable: "目标电脑未开启本机 Agent 协作功能。",
      errTaskOrSpaceArchived: "该任务或所属空间已归档，无法继续确认。",
      errTaskApprovalConflict: "任务状态已变化，请刷新后重试。",
      errFullSingleTokenOnly: "完全放行仅支持逐个 Muse 令牌单独开启。",
      errFullGrantConflict: "已有其他 Muse 开启了完全放行，请先撤销后再开启。",
      errTaskBusy: "任务正忙，请稍后重试。",
      errInternalError: "目标电脑处理失败，请在桌面端查看日志后重试。",
      errInvalidRequest: "请求参数无效，请刷新页面后重试。",
      errForbidden: "当前设备无权执行此操作。",
      errGenericFallback: "操作未完成，请稍后重试。",
      errGeneric: "操作失败：",
      toastApproved: "已处理审批决定。",
      rmRevoked: "已收回 {0} 项授权",
      rmSkipped: "已跳过 {0} 项已变更或失效的授权",
      rmStopped: "已中止 {0} 个运行中命令",
      rmCleared: "已清除 {0} 个会话",
      rmEmpty: "没有可收回的授权",
      tmGrantChanged: "授权对象或权限已变化，请重新确认。",
      tmInvalidDuration: "请填写范围内的整数时长。",
      tmChoose: "请选择 Muse",
      tmMultiCount: "等 {0} 个 Muse",
      grantActive: "授权已生效",
      grantEnding: "授权将在一分钟内结束",
      grantEnded: "授权已结束",
      closeDialog: "关闭",

      tmHoursShort: "{0} 小时",
      tmEnds: "预计结束时间 {0}",
      toastTimedOn: "已开启限时免审批窗口。",
      toastSessionsOff: "已撤销目录 4 小时授权。",
      toastTokenDisabled: "已停用该 Muse 并中止其命令。",
      toastRevoked: "当前审批设备会话已被撤销，请重新配对。",
      notifyTitle: "MuseLink 待审批命令",
      taskPendingTitle: "待确认协作任务",
      taskPendingSub: "待确认的双向协作任务与反向交接需经确认后才会生效，先确认的一端立即生效。",
      taskGoalLabel: "任务目标",
      taskHandoffLabel: "反向交接",
      taskBtnApprove: "同意接收",
      taskBtnApproveSend: "同意发送",
      taskWorkspaceCopy: "独立副本",
      taskWorkspaceInplace: "原目录修改",
      taskWorkspaceExternal: "外部工具管理",
      taskReviewTitle: "待拍板协作节点",
      taskReviewSub: "可在此批准执行计划或验收交付结果，与电脑端实时同步。",
      taskReviewPlanBadge: "计划待批",
      taskReviewResultBadge: "结果待验",
      taskReviewFilesCount: "涉及 {0} 个文件",
      taskReviewCommittedBadge: "已本地提交",
      taskReviewUncommittedBadge: "含未提交改动",
      taskReviewNotePlaceholder: "补充意见（打回或退回修改时必填）",
      taskReviewNoteRequired: "请先填写退回原因或修改说明。",
      taskReviewBtnApprovePlan: "批准计划",
      taskReviewBtnRejectPlan: "打回计划",
      taskReviewBtnAccept: "确认验收",
      taskReviewBtnRevision: "退回修改",
      taskReviewToastDone: "已同步决策到电脑端。",
      errReviewVersionChanged: "方案或结果已更新，请先核对最新提交后再决定。",
      errScheduleWindowStarted: "该预约窗口已开始生效，无法再跳过本次，请直接暂停或紧急停止。",
      errScheduleResumeDesktop: "该规则因权限变更、闲置或已完成而停止，请回到电脑端核对后再启用。",
      errScheduleScopeChanged: "该预约绑定的令牌或目录权限已变化，请回到电脑端核对后再启用。",
      schedTitle: "定时预约放行",
      schedSub: "可查看状态并免 PIN 跳过、暂停或急停；仅可恢复从此处手动暂停且权限未变的规则（完全放行需已设 PIN；急停或电脑端暂停需回电脑恢复）。",
      schedHostTzHint: "（电脑时区 {0}）",
      schedEmpty: "当前未配置定时预约规则。",
      schedEmergencyBtn: "紧急停止全部",
      schedBtnSkip: "跳过下次",
      schedBtnPause: "暂停",
      schedBtnResume: "恢复",
      schedBannerLead: "即将按预约自动放行 · {0}",
      schedBannerMore: "另有 {0} 项",
      schedBannerSkip: "跳过本次",
      schedBannerPause: "暂停规则",
      schedStatusPaused: "已暂停",
      schedStatusIdle: "闲置已暂停",
      schedStatusGrantChanged: "权限变更已暂停",
      schedStatusDone: "已完成",
      schedStatusSkipped: "已跳过下次",
      schedOnce: "单次",
      schedDaily: "每天",
      schedWorkdays: "工作日",
      schedWeekends: "周末",
      schedWeekdays: ["周一", "周二", "周三", "周四", "周五", "周六", "周日"],
      schedHoursUnit: "{0} 小时",
      schedMinsUnit: "{0} 分钟",
      schedToastSkipped: "已跳过下一次预约窗口。",
      schedToastPaused: "已暂停该预约规则。",
      schedToastResumed: "已恢复该预约规则。",
      schedToastStopped: "已紧急停止全部预约规则并收回预约授权。",
      taskPlanFirst: "先审方案",
      taskCriteriaCount: "验收 {0} 条",
      taskBoundaryCount: "边界 {0} 条",
      taskNotifyTitle: "MuseLink 协作任务待确认",
      taskToastApproved: "已放行该协作任务至本地任务箱。",
      taskToastApprovedSend: "已确认发送该反向交接。",
      taskToastDenied: "已拒绝该协作任务。",
      handoffNoticeTitle: "等待 Muse 查收的反向交接",
      handoffNoticeSub: "Muse 只有在对话中被提醒或正在等待时才会处理。如未在等待，请复制下面的提醒发到 Muse 的对话中。",
      handoffNoticeText: "MuseLink 收到了反向交接{2}「{0}」（task_id: {1}）。请用 GET /agent/v1/agent-tasks/{1} 读取正文并处理，完成后用 POST /agent/v1/agent-tasks/{1}/muse-result 交回结果。",
      handoffNoticeCopy: "复制提醒",
      handoffNoticeCopied: "提醒已复制，可粘贴到 Muse 的对话中。",
      handoffNoticeDismiss: "关闭",
      tags: {
        sensitive_path: "涉及敏感目录",
        unsandboxed: "跳出写受限沙箱",
        shell_powershell: "PowerShell 脚本",
        shell_cmd: "cmd 命令行",
        shell_sh: "sh 脚本",
        shell_bash: "Bash 脚本",
        shell_zsh: "Zsh 脚本",
        system_diag_readonly: "只读系统诊断",
        system_admin_tool: "系统管理工具",
        obfuscated_command: "混淆命令",
        download_cradle: "下载即执行",
        remote_force_push: "强制推送远端",
        remote_push: "推送远端",
        remote_mutation: "修改远端配置",
        destructive_git: "高风险 Git 操作",
        destructive_delete: "递归或强制删除",
        git_config_override: "覆盖 Git 配置",
        package_mutation: "变更依赖包",
        inline_script: "内联脚本",
        path_escape_attempt: "跨目录路径",
        custom_command: "白名单外命令",
      },
      statuses: {
        awaiting_approval: "待审批",
        running: "运行中",
        completed: "成功",
        exited_nonzero: "异常退出",
        failed: "失败",
        denied: "已拒绝",
        timed_out: "超时",
        cancelled: "已取消",
        expired: "已过期",
      },
    },
    en: {
      subtitle: "Cross-Device Remote Approval Console",
      hostPrefix: "Target PC: ",
      controllerPrefix: "Controller: ",
      renamePrompt: "Rename this approval device (shown in the target PC's device list):",
      renameSaved: "Device name synced to the target PC.",
      connLive: "Listening",
      connRetry: "Reconnecting...",
      expTailnet: "Tailnet Private",
      expPublic: "Public HTTPS",
      expLocal: "Local",
      notifyOff: "Enable Alerts",
      notifyOn: "Alerts On",
      logout: "Sign Out & Unbind",
      pairTitle: "Pair Approval Device",
      pairDesc: "Generate a one-time pairing code in MuseLink on the target PC (Permissions → Remote Approval) and enter it below (valid for 3 minutes).",
      pairCodeLabel: "Pairing Code",
      pairDeviceLabel: "Device Name",
      pairSubmit: "Verify & Bind Browser",
      pairNote: "Security notice: This page is isolated from Muse tokens and can only approve commands or trigger emergency stops. Muse cannot access or tamper with it.",
      pendingTitle: "Pending Approvals",
      pendingSub: "Commands requiring confirmation appear here in real time. First decision takes effect immediately.",
      pendingEmpty: "No pending command or task approvals. Listening in real time.",
      recentTitle: "Recent Executions",
      recentSub: "Shows the last 30 local command executions and approval sources (memory-only).",
      recentEmpty: "No recent command executions.",
      pagePrev: "Prev",
      pageNext: "Next",
      pageSummary: "Page {0}/{1} · {2} total",
      timedTitle: "Allow Muse Auto-Execute Commands",
      timedBadge: "No Approval",
      timedSub: "Temporarily relax approval for selected Muse tokens while remote (concurrent per token).",
      timedEmpty: "No active auto-execution grants.",
      timedAddOther: "+ Add Another Muse",
      timedRunningBadge: "Running · {0}",
      timedIdleBadge: "Idle",
      timedDaysShort: "{0}d",
      bannerMultiSuffix: "+{0} more",
      bannerMixedSandboxSuffix: "+{0} sandbox",
      bannerKillBtn: "Revoke",
      tmLeadMultiSandbox: "The {0} selected Muse tokens will auto-approve low/medium sandboxed commands for the selected duration; high-risk and unsandboxed commands still require manual approval.",
      tmSelectUngranted: "Select ungranted",
      tmSelectAll: "Select all",
      tmClearSelection: "Clear",
      tmSelectedCount: "{0}/{1} selected",
      tmActiveTag: "Active · {0}",
      tmFullSingleHint: "Full auto-approve can only be enabled for one Muse token at a time.",
      tmFullSingleChoose: "Select one Muse for full auto-approval.",
      tmOverwriteHint: "{0} selected Muse(s) already have active grants and will be updated.",
      tmCustomDaysBtn: "Custom Days",
      tmDaysUnit: "days (1–7 max)",
      tmDaysUnitFull: "days (1–3, max 72 hours)",
      tmLongDaysConfirmLabel: "Sandbox auto-approve over 24h requires confirmation: type \"{0}\"",
      tmLongFullDaysConfirmLabel: "Full auto-approve over 24h requires confirmation: type \"{0}\"",
      tmExposurePublicTitle: "Current exposure: Public HTTPS",
      tmExposureCloudflareTitle: "Current exposure: Cloudflare Named Tunnel (Public)",
      tmExposureFunnelTitle: "Current exposure: Tailscale Funnel (Public)",
      tmExposurePublicDesc: "Full auto-approve enables unsandboxed remote command execution over a public endpoint. Grants remain memory-only (cleared on restart or pause); avoid leaving them unattended.",
      tmExposureFunnelDesc: "Full auto-approve enables unsandboxed remote command execution over a public endpoint while this host is also on your Tailnet (review local file sharing and remote desktop settings as needed). Grants remain memory-only (cleared on restart or pause); avoid leaving them unattended.",
      tmExposureTailnetTitle: "Current exposure: Tailnet Private",
      tmExposureTailnetDesc: "Reachable only within your Tailnet, though prompt-injection and peer-device access risks still apply (check that unneeded file sharing or remote desktop services are off). Grants remain memory-only (cleared on restart or pause).",
      tmExposureLocalTitle: "Current exposure: Local",
      tmExposureLocalDesc: "Grants remain memory-only (cleared on restart or pause) and bypass the write-restricted sandbox and high-risk prompts.",
      tmPinMissingExtendedFull: "Set a high-risk confirmation password in MuseLink (Permissions → Remote Approval) on the target PC before enabling remote Full auto-approve beyond 24 hours.",
      rmTitle: "Revoke Timed Auto-Approve",
      rmLead: "Select the Muse tokens to revoke. Running commands can optionally be aborted together.",
      rmListLabel: "Active Timed Grants",
      rmToggleAll: "Select all",
      rmUnselectAll: "Unselect all",
      rmSelectRunning: "Running only",
      rmAbortLabel: "Also stop all running commands for the selected Muse tokens ({0})",
      rmSessionsLabel: "Also clear 4-hour project sessions ({0})",
      rmWarnAllAbort: "This will revoke all {0} timed grants and immediately abort {1} running command(s).",
      rmWarnAllIdle: "This will revoke all {0} timed grants. No running commands are affected.",
      rmWarnPartialAbort: "This will revoke {0} selected timed grant(s) and immediately abort {1} running command(s).",
      rmPickAllBtn: "Revoke All",
      rmConfirmSelected: "Revoke ({0})",
      rmConfirmSelectedAbort: "Revoke and stop ({0})",
      sessionsTitle: "4-Hour Folder Grants",
      sessionsSub: "Sandboxed directory sessions approved via \"Allow Folder 4h\".",
      sessionsRevokeAll: "Revoke All",
      sessionsEmpty: "No active 4-hour folder grants.",
      tokensTitle: "Emergency Disable Muse",
      tokensSub: "Disable a Muse token and abort its commands immediately. Re-enable it in MuseLink's Connection page on the target PC.",
      tokensEmpty: "No Muse tokens found.",
      btnDeny: "Deny",
      btnAllowOnce: "Allow Once",
      btnAllowSession: "Allow Folder 4h",
      btnAdjust: "Adjust",
      btnRevoke: "Revoke",
      btnDisableToken: "Disable",
      tokenDisabled: "Disabled",
      riskAlways: "High Risk",
      riskSession: "Medium Risk",
      riskAuto: "Low Risk",
      tagUnsandboxed: "Unsandboxed",
      tagSandboxed: "Sandboxed",
      modeDirect: "Direct",
      pinPlaceholder: "Enter high-risk password",
      expiresIn: "Left",
      museLabel: "Requesting Muse",
      cwdLabel: "Working Directory",
      cmdLabel: "Command",
      copiedCmd: "Command copied.",
      copyFailed: "Copy failed. Please copy manually.",
      bannerFull: "Full Auto-Approve Active",
      bannerSandbox: "Sandbox Auto-Approve Active",
      tierFullShort: "Full Access",
      tierSandboxShort: "Sandbox Auto",
      tmTitleFull: "Enable Full Auto-Approve?",
      tmTitleSandbox: "Enable Sandbox Auto-Approve?",
      tmLeadFull: "The selected Muse token will directly run high-risk and unsandboxed commands for the selected duration.",
      tmLeadSandbox: "The selected Muse token will auto-approve low/medium sandboxed commands; high-risk and unsandboxed commands still require manual approval.",
      tmTokenLabel: "Muse Token",
      tmTierLabel: "Auto-Execution Tier",
      tmTierSandbox: "Sandbox Auto",
      tmTierFull: "Full Access",
      tmDurationLabel: "Duration",
      tmPreset15: "15 min",
      tmPreset30: "30 min",
      tmPreset60: "60 min",
      tmCustomBtn: "Custom Hours",
      tmHoursUnit: "hours (1–24 max)",
      tmCap1TitleFull: "Escape write-restricted sandbox",
      tmCap1TitleSandbox: "Stays inside write-restricted sandbox",
      tmCap1DescFull: "Commands may leave the project folder and modify or delete any file writable by your OS user account",
      tmCap1DescSandbox: "Writes remain locked to the authorized project folder and temp dir; unsandboxed or sensitive-path requests still prompt",
      tmCap2TitleFull: "High-risk commands & system changes",
      tmCap2TitleSandbox: "Dev tools & read-only diagnostics",
      tmCap2DescFull: "Run shell scripts, modify system configuration/services, force-delete files, or push code without per-command prompts",
      tmCap2DescSandbox: "Auto-approve sandboxed scripts, package installs, and read-only diagnostics (event logs, drivers, services); high-risk changes still prompt",
      tmCap3TitleFull: "Network access & host file reads",
      tmCap3TitleSandbox: "Network requests & high-risk checks",
      tmCap3DescFull: "Commands can reach external networks, download and run remote scripts, and read any local files accessible to your OS user account",
      tmCap3DescSandbox: "Standard package downloads and network requests run inside the sandbox, while remote download-and-execute chains still prompt",
      tmDisclaimer: "Disclaimer: This introduces serious risks including sensitive data loss/exposure and prompt injection abuse. Unattended long-duration auto-approve is strongly discouraged; grants are memory-only and you assume full responsibility for any consequences.",
      tmDisclaimerLink: "Risks & Disclaimer",
      tmAckFull: "I fully understand the {0} and accept all consequences",
      tmAckSandbox: "I understand the sandbox auto-approve scope and confirm",
      tmPinLabel: "High-Risk Confirmation Password",
      tmLongConfirmLabel: "Full auto-approve over 4h requires confirmation: type \"{0}\"",
      tmLongConfirmPlaceholder: "Type {0}",
      tmCancel: "Cancel",
      tmConfirm: "Confirm",
      tmConfirmCountdown: "Confirm ({0}s)",
      tmNoExecToken: "No enabled Muse token with command execution permission",
      sessionExpired: "Expired",
      btnDismiss: "Dismiss",
      errInvalidCode: "Invalid or expired pairing code. Generate a new one on the target host.",
      errPairingLocked: "Too many failed attempts. Pairing is locked ({0}s remaining) and the code was invalidated.",
      errRateLimited: "Too many requests. Please try again shortly.",
      errDeviceLimit: "Device limit (16) reached. Remove an old device on the target host first.",
      errPinRequired: "High-risk confirmation password is required.",
      errPinInvalid: "Incorrect confirmation password.",
      errPinLocked: "Too many invalid password attempts. Locked for 5 minutes.",
      errSaveFailed: "Could not save changes on the host; session is still active. Please retry.",
      errTaskNotFound: "This collaboration task was not found or has been removed.",
      errTaskNotAwaitingApproval: "This task is no longer awaiting approval (it may have been handled on another device).",
      errTaskBeingDeleted: "This task is being removed. Refresh in a moment.",
      errTaskApprovalExpired: "This task approval request has expired.",
      errAgentTasksUnavailable: "Local Agent collaboration is turned off on the target PC.",
      errTaskOrSpaceArchived: "This task or its space is archived and can no longer be confirmed.",
      errTaskApprovalConflict: "The task state changed. Refresh and try again.",
      errFullSingleTokenOnly: "Full auto-approve can only be enabled for one Muse token at a time.",
      errFullGrantConflict: "Another Muse already has an active Full grant. Revoke it first.",
      errTaskBusy: "The task is busy. Try again shortly.",
      errInternalError: "Could not complete this action on the target PC. Check desktop logs and retry.",
      errInvalidRequest: "The request was invalid. Refresh the page and try again.",
      errForbidden: "This device is not permitted to perform that action.",
      errGenericFallback: "Action could not be completed. Please try again.",
      errGeneric: "Action failed: ",
      toastApproved: "Approval decision submitted.",
      rmRevoked: "Grants revoked: {0}",
      rmSkipped: "Changed or expired grants skipped: {0}",
      rmStopped: "Commands stopped: {0}",
      rmCleared: "Sessions cleared: {0}",
      rmEmpty: "No grants to revoke",
      tmGrantChanged: "The selected Muse or its permissions changed. Review and confirm again.",
      tmInvalidDuration: "Enter a whole number within the allowed range.",
      tmChoose: "Select a Muse",
      tmMultiCount: "({0} Muses)",
      grantActive: "Grant active",
      grantEnding: "Grant ends within a minute",
      grantEnded: "Grant ended",
      closeDialog: "Close",

      tmHoursShort: "{0} h",
      tmEnds: "Ends around {0}",
      toastTimedOn: "Timed auto-approve enabled.",
      toastSessionsOff: "4-hour folder grant revoked.",
      toastTokenDisabled: "Muse disabled and running commands aborted.",
      toastRevoked: "This browser session was revoked. Please pair again.",
      notifyTitle: "MuseLink Command Approval Needed",
      taskPendingTitle: "Pending Collaboration Tasks",
      taskPendingSub: "Pending collaboration tasks and reverse handoffs take effect only after approval. First decision applies immediately.",
      taskGoalLabel: "Task Goal",
      taskHandoffLabel: "Reverse Handoff",
      taskBtnApprove: "Accept",
      taskBtnApproveSend: "Approve Send",
      taskWorkspaceCopy: "Isolated Copy",
      taskWorkspaceInplace: "Edit In Place",
      taskWorkspaceExternal: "External Workspace",
      taskReviewTitle: "Collaboration Decisions",
      taskReviewSub: "Approve execution plans or accept completed task results, synced live with the desktop app.",
      taskReviewPlanBadge: "Plan Review",
      taskReviewResultBadge: "Result Review",
      taskReviewFilesCount: "{0} file(s)",
      taskReviewCommittedBadge: "Committed",
      taskReviewUncommittedBadge: "Uncommitted changes",
      taskReviewNotePlaceholder: "Note (required when rejecting or requesting revision)",
      taskReviewNoteRequired: "Please enter a reason or revision feedback first.",
      taskReviewBtnApprovePlan: "Approve Plan",
      taskReviewBtnRejectPlan: "Reject Plan",
      taskReviewBtnAccept: "Accept Result",
      taskReviewBtnRevision: "Request Revision",
      taskReviewToastDone: "Decision synced to desktop.",
      errReviewVersionChanged: "This plan or result was updated. Refresh and inspect the latest submission first.",
      errScheduleWindowStarted: "This scheduled window already started. Pause or emergency-stop instead.",
      errScheduleResumeDesktop: "This rule stopped due to scope changes, idle pause, or completion. Review and re-enable it on desktop.",
      errScheduleScopeChanged: "The token or folder scope bound to this rule changed. Review and re-enable it on desktop.",
      schedTitle: "Scheduled Auto-Approve",
      schedSub: "View status and skip/pause/stop PIN-free; only rules paused here with unchanged scope can be resumed remotely (Full tier requires a desktop PIN; emergency-stopped or desktop-paused rules require desktop).",
      schedHostTzHint: " (Host {0})",
      schedEmpty: "No scheduled rules configured.",
      schedEmergencyBtn: "Emergency Stop All",
      schedBtnSkip: "Skip Next",
      schedBtnPause: "Pause",
      schedBtnResume: "Resume",
      schedBannerLead: "Scheduled grant starting soon · {0}",
      schedBannerMore: "+{0} more",
      schedBannerSkip: "Skip Once",
      schedBannerPause: "Pause Rule",
      schedStatusPaused: "Paused",
      schedStatusIdle: "Paused (Idle)",
      schedStatusGrantChanged: "Paused (Scope Changed)",
      schedStatusDone: "Completed",
      schedStatusSkipped: "Next Skipped",
      schedOnce: "Once",
      schedDaily: "Daily",
      schedWorkdays: "Weekdays",
      schedWeekends: "Weekends",
      schedWeekdays: ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"],
      schedHoursUnit: "{0}h",
      schedMinsUnit: "{0}m",
      schedToastSkipped: "Skipped the next scheduled window.",
      schedToastPaused: "Scheduled rule paused.",
      schedToastResumed: "Scheduled rule resumed.",
      schedToastStopped: "Paused all schedules and revoked scheduled grants.",
      taskPlanFirst: "Plan First",
      taskCriteriaCount: "{0} criteria",
      taskBoundaryCount: "{0} boundaries",
      taskNotifyTitle: "MuseLink Task Confirmation Needed",
      taskToastApproved: "Task approved into the local inbox.",
      taskToastApprovedSend: "Reverse handoff approved for delivery.",
      taskToastDenied: "Task denied.",
      handoffNoticeTitle: "Reverse handoffs waiting for Muse",
      handoffNoticeSub: "Muse only picks up a handoff when reminded in chat or while it is waiting for handoffs. If it is not waiting, copy this reminder into your chat with Muse.",
      handoffNoticeText: "A reverse handoff{2} \"{0}\" (task_id: {1}) has arrived in MuseLink. Read it with GET /agent/v1/agent-tasks/{1}, do the work, and return the result with POST /agent/v1/agent-tasks/{1}/muse-result.",
      handoffNoticeCopy: "Copy reminder",
      handoffNoticeCopied: "Reminder copied. Paste it into your chat with Muse.",
      handoffNoticeDismiss: "Close",
      tags: {
        sensitive_path: "Sensitive Path",
        unsandboxed: "Unsandboxed",
        shell_powershell: "PowerShell Script",
        shell_cmd: "cmd Shell",
        shell_sh: "sh Script",
        shell_bash: "Bash Script",
        shell_zsh: "Zsh Script",
        system_diag_readonly: "Read-only Diagnostics",
        system_admin_tool: "Admin Tool",
        obfuscated_command: "Obfuscated",
        download_cradle: "Download & Execute",
        remote_force_push: "Force Push",
        remote_push: "Remote Push",
        remote_mutation: "Remote Config",
        destructive_git: "Destructive Git",
        destructive_delete: "Force Delete",
        git_config_override: "Git Config Override",
        package_mutation: "Package Install",
        inline_script: "Inline Script",
        path_escape_attempt: "Cross-Folder Path",
        custom_command: "Custom Command",
      },
      statuses: {
        awaiting_approval: "Pending",
        running: "Running",
        completed: "Success",
        exited_nonzero: "Exited",
        failed: "Failed",
        denied: "Denied",
        timed_out: "Timed out",
        cancelled: "Cancelled",
        expired: "Expired",
      },
    },
    ja: {
      subtitle: "クロスデバイス遠隔承認コンソール",
      hostPrefix: "対象 PC：",
      controllerPrefix: "操作端末：",
      renamePrompt: "この承認端末の表示名を変更（対象 PC の一覧に即時反映されます）：",
      renameSaved: "承認端末名を対象 PC へ同期しました。",
      connLive: "監視中",
      connRetry: "再接続中...",
      expTailnet: "Tailnet 内網",
      expPublic: "パブリック HTTPS",
      expLocal: "ローカル接続",
      notifyOff: "通知を有効化",
      notifyOn: "通知オン",
      logout: "終了して解除",
      pairTitle: "承認デバイスをペアリング",
      pairDesc: "対象 PC の MuseLink「権限 → リモート承認」でワンタイムペアリングコードを生成して入力してください（3 分間有効）。",
      pairCodeLabel: "ペアリングコード",
      pairDeviceLabel: "この端末の名前",
      pairSubmit: "検証してこのブラウザをバインド",
      pairNote: "セキュリティ案内：この画面は Muse トークンと完全に分離されており、手動承認と緊急停止のみに使用されます。Muse からアクセスや改ざんはできません。",
      pendingTitle: "承認待ちコマンド",
      pendingSub: "高リスクやセッション確認が必要なコマンドがリアルタイムに表示されます。先に操作した側が即時反映されます。",
      pendingEmpty: "承認待ちのコマンドや連携タスクはありません。監視中です。",
      recentTitle: "最近のコマンド実行",
      recentSub: "直近 30 件の実行状態と承認元を表示します（メモリ内のみ保持）。",
      recentEmpty: "実行履歴はありません。",
      pagePrev: "前へ",
      pageNext: "次へ",
      pageSummary: "{0}/{1} ページ · 全 {2} 件",
      timedTitle: "Muse のコマンド自動実行を許可",
      timedBadge: "承認不要",
      timedSub: "リモート操作中、指定した Muse トークンごとに一時的に承認を緩和できます（複数同時対応）。",
      timedEmpty: "現在有効な自動実行許可はありません。",
      timedAddOther: "+ 他の Muse に追加",
      timedRunningBadge: "実行中 · {0}",
      timedIdleBadge: "待機中",
      timedDaysShort: "{0}日",
      bannerMultiSuffix: "ほか {0} 件",
      bannerMixedSandboxSuffix: "ほかサンドボックス {0} 件",
      bannerKillBtn: "許可を取り消す",
      tmLeadMultiSandbox: "選択した {0} 件の Muse トークンは指定時間内、サンドボックス内の中低リスクコマンドを自動許可します。高リスク・非サンドボックスは引き続き手動確認が必要です。",
      tmSelectUngranted: "未許可を全選択",
      tmSelectAll: "すべて選択",
      tmClearSelection: "クリア",
      tmSelectedCount: "{0}/{1} 選択",
      tmActiveTag: "有効 · {0}",
      tmFullSingleHint: "完全許可は Muse トークンごとに 1 つずつ有効にする必要があります。",
      tmFullSingleChoose: "完全許可する Muse を 1 つ選択してください。",
      tmOverwriteHint: "選択中の {0} 件は既に有効で、この設定で更新されます。",
      tmCustomDaysBtn: "日数指定",
      tmDaysUnit: "日（1–7、上限 7 日）",
      tmDaysUnitFull: "日（1–3、上限 72 時間）",
      tmLongDaysConfirmLabel: "24 時間を超えるサンドボックス自動承認は追加確認が必要です：日数「{0}」を入力してください",
      tmLongFullDaysConfirmLabel: "24 時間を超える完全自動承認は追加確認が必要です：日数「{0}」を入力してください",
      tmExposurePublicTitle: "現在の公開範囲：パブリック HTTPS",
      tmExposureCloudflareTitle: "現在の公開範囲：Cloudflare 名前付きトンネル（公開）",
      tmExposureFunnelTitle: "現在の公開範囲：Tailscale Funnel（公開）",
      tmExposurePublicDesc: "完全自動承認は、公開エンドポイント経由でサンドボックス外のコマンド実行を許可します。許可はメモリのみ（再起動・一時停止で消去）です。",
      tmExposureFunnelDesc: "完全自動承認は、公開エンドポイント経由でサンドボックス外のコマンド実行を許可します。本機は Tailnet 内にもあるため、ファイル共有やリモートデスクトップの設定も確認してください。許可はメモリのみ（再起動・一時停止で消去）です。",
      tmExposureTailnetTitle: "現在の公開範囲：Tailnet 内網",
      tmExposureTailnetDesc: "同一 Tailnet 内のみ到達可能ですが、プロンプトインジェクションや同一網端末からのアクセスリスクは残ります（不要なファイル共有やリモートデスクトップがオフか確認してください）。許可はメモリのみ（再起動・一時停止で消去）です。",
      tmExposureLocalTitle: "現在の公開範囲：ローカル接続",
      tmExposureLocalDesc: "許可はメモリのみ（再起動・一時停止で消去）で、書き込み制限サンドボックスと高リスク確認をスキップします。",
      tmPinMissingExtendedFull: "24 時間を超えるリモート完全自動承認を有効にする前に、対象 PC の MuseLink「権限 → リモート承認」で高リスク確認パスワードを設定してください。",
      rmTitle: "期限付き自動承認を取り消す",
      rmLead: "自動承認を取り消す Muse を選択してください。実行中のコマンドもまとめて中断できます。",
      rmListLabel: "有効な期限付き自動承認",
      rmToggleAll: "すべて選択",
      rmUnselectAll: "選択解除",
      rmSelectRunning: "実行中のみ",
      rmAbortLabel: "選択した Muse の実行中のコマンドをすべて中断する（{0} 件）",
      rmSessionsLabel: "4 時間のプロジェクトセッション許可も解除する（{0} 件）",
      rmWarnAllAbort: "全 {0} 件の自動承認を取り消し、実行中のコマンド {1} 件を直ちに中断します。",
      rmWarnAllIdle: "全 {0} 件の自動承認を取り消します。実行中のコマンドはありません。",
      rmWarnPartialAbort: "選択した {0} 件の自動承認を取り消し、実行中のコマンド {1} 件を直ちに中断します。",
      rmPickAllBtn: "すべて取り消す",
      rmConfirmSelected: "{0} 件取り消す",
      rmConfirmSelectedAbort: "取り消して {0} 件中断",
      sessionsTitle: "フォルダ 4 時間許可",
      sessionsSub: "「このフォルダを 4 時間許可」で付与されたサンドボックス内セッションです。",
      sessionsRevokeAll: "すべて取消",
      sessionsEmpty: "有効な 4 時間フォルダ許可はありません。",
      tokensTitle: "Muse 緊急停止",
      tokensSub: "異常時はワンクリックで Muse を無効化し実行中コマンドを中断できます。再有効化は対象 PC の「接続」ページから行います。",
      tokensEmpty: "Muse トークンがありません。",
      btnDeny: "拒否",
      btnAllowOnce: "今回のみ許可",
      btnAllowSession: "このフォルダを 4 時間許可",
      btnAdjust: "調整",
      btnRevoke: "許可を取り消す",
      btnDisableToken: "停止",
      tokenDisabled: "停止済み",
      riskAlways: "高リスク",
      riskSession: "中リスク",
      riskAuto: "低リスク",
      tagUnsandboxed: "非サンドボックス",
      tagSandboxed: "サンドボックス内",
      modeDirect: "直接実行",
      pinPlaceholder: "高リスク確認パスワードを入力",
      expiresIn: "残り",
      museLabel: "要求元の Muse",
      cwdLabel: "作業ディレクトリ",
      cmdLabel: "実行コマンド",
      copiedCmd: "コマンドをコピーしました。",
      copyFailed: "コピーに失敗しました。手動でコピーしてください。",
      bannerFull: "完全許可が有効です",
      bannerSandbox: "サンドボックス自動承認が有効です",
      tierFullShort: "完全許可",
      tierSandboxShort: "サンドボックス自動",
      tmTitleFull: "完全許可を有効にしますか？",
      tmTitleSandbox: "サンドボックス内一時自動承認を有効にしますか？",
      tmLeadFull: "選択した Muse トークンは指定時間内、高リスクおよび非サンドボックスコマンドを直接実行します。",
      tmLeadSandbox: "選択した Muse トークンは指定時間内、サンドボックス内の中低リスクコマンドを自動許可します。高リスク・非サンドボックスは引き続き手動確認が必要です。",
      tmTokenLabel: "Muse トークン",
      tmTierLabel: "自動実行レベル",
      tmTierSandbox: "サンドボックス自動",
      tmTierFull: "完全許可",
      tmDurationLabel: "有効時間",
      tmPreset15: "15 分",
      tmPreset30: "30 分",
      tmPreset60: "60 分",
      tmCustomBtn: "時間指定",
      tmHoursUnit: "時間（1–24、上限 24 時間）",
      tmCap1TitleFull: "書き込み制限サンドボックス外での実行",
      tmCap1TitleSandbox: "書き込み制限サンドボックス内に限定",
      tmCap1DescFull: "プロジェクトフォルダー外のファイルも、現在の OS アカウント権限で変更・削除できます",
      tmCap1DescSandbox: "書き込みは許可済みプロジェクトと一時フォルダーに限定され、非サンドボックスや機密領域は引き続き確認が出ます",
      tmCap2TitleFull: "高リスクコマンドとシステム変更",
      tmCap2TitleSandbox: "開発ツールと読み取り専用診断",
      tmCap2DescFull: "シェルスクリプト、システム設定・サービス変更、強制削除やコードプッシュを確認なしで実行します",
      tmCap2DescSandbox: "サンドボックス内のスクリプト・依存関係導入・読み取り専用診断を自動許可し、高リスク変更は引き続き確認します",
      tmCap3TitleFull: "外部通信とローカルデータ読み取り",
      tmCap3TitleSandbox: "通常のネットワーク通信と高リスク確認",
      tmCap3DescFull: "外部ネットワークへの接続やリモートスクリプト実行ができ、現在の OS アカウントが読めるローカルファイルにもアクセスできます",
      tmCap3DescSandbox: "通常のパッケージ取得や通信はサンドボックス内で許可し、ダウンロード即実行などの高リスク操作は引き続き確認します",
      tmDisclaimer: "免責事項：機密データの消失・漏えいやプロンプトインジェクション悪用のリスクがあります。長時間の無人自動承認は非推奨であり、有効化に伴う一切の結果はご自身の責任となります。",
      tmDisclaimerLink: "リスクと免責事項",
      tmAckFull: "{0}を十分に理解し、自己責任で有効化します",
      tmAckSandbox: "サンドボックス自動承認の範囲を理解し、有効化します",
      tmPinLabel: "高リスク確認パスワード",
      tmLongConfirmLabel: "4 時間を超える完全許可は追加確認が必要です：時間数「{0}」を入力してください",
      tmLongConfirmPlaceholder: "{0} を入力",
      tmCancel: "キャンセル",
      tmConfirm: "有効化",
      tmConfirmCountdown: "確認（{0}s）",
      tmNoExecToken: "コマンド実行権限を持つ有効な Muse トークンがありません",
      sessionExpired: "期限切れ",
      btnDismiss: "クリア",
      errInvalidCode: "ペアリングコードが無効または期限切れです。",
      errPairingLocked: "失敗回数が上限に達しました。あと {0} 秒間ロックされコードは無効化されました。",
      errRateLimited: "リクエストが多すぎます。しばらく待ってから再試行してください。",
      errDeviceLimit: "最大登録端末数（16 台）に達しています。",
      errPinRequired: "この高リスク操作には高リスク確認パスワードが必要です。",
      errPinInvalid: "確認パスワードが正しくありません。",
      errPinLocked: "パスワード誤入力が多すぎるため 5 分間ロックされました。",
      errSaveFailed: "ホスト側で保存できなかったためセッションは有効なままです。再試行してください。",
      errTaskNotFound: "この連携タスクは見つからないか、既に削除されています。",
      errTaskNotAwaitingApproval: "この連携タスクは既に確認待ちではありません（別端末で処理済みの可能性があります）。",
      errTaskBeingDeleted: "この連携タスクは削除処理中です。少し待って更新してください。",
      errTaskApprovalExpired: "この連携タスクの確認期限が切れました。",
      errAgentTasksUnavailable: "対象 PC でローカル Agent 連携が無効になっています。",
      errTaskOrSpaceArchived: "このタスクまたはスペースはアーカイブ済みのため確認できません。",
      errTaskApprovalConflict: "タスクの状態が変更されました。更新してから再試行してください。",
      errFullSingleTokenOnly: "完全自動承認は Muse トークンごとに 1 つずつ有効にしてください。",
      errFullGrantConflict: "別の Muse で完全自動承認が有効です。先に取り消してください。",
      errTaskBusy: "タスクを処理中です。しばらくしてから再試行してください。",
      errInternalError: "対象 PC で処理できませんでした。デスクトップのログを確認して再試行してください。",
      errInvalidRequest: "リクエストが無効です。ページを更新して再試行してください。",
      errForbidden: "この端末にはこの操作を行う権限がありません。",
      errGenericFallback: "操作を完了できませんでした。しばらくしてから再試行してください。",
      errGeneric: "操作に失敗しました：",
      toastApproved: "承認結果を送信しました。",
      rmRevoked: "許可を {0} 件取り消しました",
      rmSkipped: "変更または失効した許可を {0} 件スキップしました",
      rmStopped: "実行中のコマンドを {0} 件中断しました",
      rmCleared: "セッションを {0} 件解除しました",
      rmEmpty: "取り消せる許可はありません",
      tmGrantChanged: "対象の Muse または権限が変更されました。もう一度確認してください。",
      tmInvalidDuration: "範囲内の整数を入力してください。",
      tmChoose: "Muse を選択してください",
      tmMultiCount: "ほか計 {0} 件",
      grantActive: "許可が有効になりました",
      grantEnding: "許可は 1 分以内に終了します",
      grantEnded: "許可が終了しました",
      closeDialog: "閉じる",

      tmHoursShort: "{0} 時間",
      tmEnds: "終了予定 {0}",
      toastTimedOn: "期限付き自動承認を開始しました。",
      toastSessionsOff: "4 時間フォルダ許可を取り消しました。",
      toastTokenDisabled: "Muse を停止し実行中コマンドを中断しました。",
      toastRevoked: "このブラウザの承認セッションは取り消されました。",
      notifyTitle: "MuseLink コマンド承認が必要です",
      taskPendingTitle: "確認待ちの連携タスク",
      taskPendingSub: "確認待ちの連携タスクと逆引き継ぎは承認後に反映されます。先に処理した側が即座に有効になります。",
      taskGoalLabel: "タスク目標",
      taskHandoffLabel: "逆引き継ぎ",
      taskBtnApprove: "受け入れる",
      taskBtnApproveSend: "送信を承認",
      taskWorkspaceCopy: "独立コピー",
      taskWorkspaceInplace: "元ディレクトリ編集",
      taskWorkspaceExternal: "外部ツール管理",
      taskReviewTitle: "コラボ確認待ち",
      taskReviewSub: "実行計画の承認や成果物の検収をここから行えます（デスクトップと即時同期）。",
      taskReviewPlanBadge: "計画承認待ち",
      taskReviewResultBadge: "検収待ち",
      taskReviewFilesCount: "{0} 件のファイル",
      taskReviewCommittedBadge: "ローカルコミット済",
      taskReviewUncommittedBadge: "未コミット変更あり",
      taskReviewNotePlaceholder: "補足メモ（差し戻し・修正依頼時は必須）",
      taskReviewNoteRequired: "差し戻し理由または修正内容を入力してください。",
      taskReviewBtnApprovePlan: "計画を承認",
      taskReviewBtnRejectPlan: "計画を差し戻す",
      taskReviewBtnAccept: "検収して完了",
      taskReviewBtnRevision: "修正を依頼",
      taskReviewToastDone: "判断をデスクトップへ同期しました。",
      errReviewVersionChanged: "計画または成果物が更新されました。最新の提出内容を確認してから再度決定してください。",
      errScheduleWindowStarted: "この予約ウィンドウはすでに開始しています。一時停止または緊急停止してください。",
      errScheduleResumeDesktop: "権限変更・未使用・完了により停止したルールです。PC で確認してから再開してください。",
      errScheduleScopeChanged: "このルールに紐づくトークンまたはフォルダー権限が変更されました。PC で確認してから再開してください。",
      schedTitle: "予約自動許可",
      schedSub: "状態の確認と PIN 不要のスキップ・一時停止・緊急停止に対応。ここで一時停止し権限未変更のルールのみ再開できます（完全許可は PIN 必須・緊急停止や PC 側停止はデスクトップで再開）。",
      schedHostTzHint: "（PC タイムゾーン {0}）",
      schedEmpty: "予約ルールは設定されていません。",
      schedEmergencyBtn: "すべて緊急停止",
      schedBtnSkip: "次回スキップ",
      schedBtnPause: "一時停止",
      schedBtnResume: "再開",
      schedBannerLead: "まもなく予約許可が開始 · {0}",
      schedBannerMore: "ほか {0} 件",
      schedBannerSkip: "今回をスキップ",
      schedBannerPause: "ルール停止",
      schedStatusPaused: "一時停止中",
      schedStatusIdle: "未使用で自動停止",
      schedStatusGrantChanged: "権限変更で自動停止",
      schedStatusDone: "完了済み",
      schedStatusSkipped: "次回スキップ済",
      schedOnce: "単発",
      schedDaily: "毎日",
      schedWorkdays: "平日",
      schedWeekends: "週末",
      schedWeekdays: ["月", "火", "水", "木", "金", "土", "日"],
      schedHoursUnit: "{0} 時間",
      schedMinsUnit: "{0} 分",
      schedToastSkipped: "次回の予約ウィンドウをスキップしました。",
      schedToastPaused: "予約ルールを一時停止しました。",
      schedToastResumed: "予約ルールを再開しました。",
      schedToastStopped: "全予約を一時停止し、予約許可を取り消しました。",
      taskPlanFirst: "方針レビューあり",
      taskCriteriaCount: "検収 {0} 件",
      taskBoundaryCount: "境界 {0} 件",
      taskNotifyTitle: "MuseLink 連携タスクの確認が必要です",
      taskToastApproved: "連携タスクをローカル受信箱へ承認しました。",
      taskToastApprovedSend: "この逆引き継ぎの送信を承認しました。",
      taskToastDenied: "連携タスクを拒否しました。",
      handoffNoticeTitle: "Muse の受領待ちの逆引き継ぎ",
      handoffNoticeSub: "Muse は、会話で声をかけられたときか待ち受け中にだけ処理します。待ち受けていなければ、この一言をコピーして Muse との会話に送ってください。",
      handoffNoticeText: "MuseLink に逆引き継ぎ{2}「{0}」（task_id: {1}）が届いています。GET /agent/v1/agent-tasks/{1} で本文を読んで対応し、終わったら POST /agent/v1/agent-tasks/{1}/muse-result で結果を返してください。",
      handoffNoticeCopy: "一言をコピー",
      handoffNoticeCopied: "一言をコピーしました。Muse との会話に貼り付けてください。",
      handoffNoticeDismiss: "閉じる",
      tags: {
        sensitive_path: "機密ディレクトリ",
        unsandboxed: "非サンドボックス",
        shell_powershell: "PowerShell スクリプト",
        shell_cmd: "cmd コマンド",
        shell_sh: "sh スクリプト",
        shell_bash: "Bash スクリプト",
        shell_zsh: "Zsh スクリプト",
        system_diag_readonly: "読み取り専用診断",
        system_admin_tool: "システム管理ツール",
        obfuscated_command: "難読化コマンド",
        download_cradle: "ダウンロード即実行",
        remote_force_push: "強制プッシュ",
        remote_push: "リモートプッシュ",
        remote_mutation: "リモート設定変更",
        destructive_git: "高リスク Git 操作",
        destructive_delete: "再帰・強制削除",
        git_config_override: "Git 設定上書き",
        package_mutation: "パッケージ変更",
        inline_script: "インラインスクリプト",
        path_escape_attempt: "フォルダ横断パス",
        custom_command: "許可外コマンド",
      },
      statuses: {
        awaiting_approval: "承認待ち",
        running: "実行中",
        completed: "成功",
        exited_nonzero: "異常終了",
        failed: "失敗",
        denied: "拒否",
        timed_out: "タイムアウト",
        cancelled: "中断",
        expired: "期限切れ",
      },
    },
    ko: {
      subtitle: "크로스 디바이스 원격 승인 콘솔",
      hostPrefix: "대상 PC: ",
      controllerPrefix: "제어 기기: ",
      renamePrompt: "이 승인 기기의 표시 이름을 변경합니다(대상 PC 목록에 즉시 반영됨):",
      renameSaved: "승인 기기 이름이 대상 PC에 동기화되었습니다.",
      connLive: "대기 중",
      connRetry: "재연결 중...",
      expTailnet: "Tailnet 사설망",
      expPublic: "공용 HTTPS",
      expLocal: "로컬 연결",
      notifyOff: "알림 켜기",
      notifyOn: "알림 켜짐",
      logout: "종료 및 해제",
      pairTitle: "승인 기기 페어링",
      pairDesc: "대상 PC의 MuseLink「권한 → 원격 승인」에서 일회용 페어링 코드를 생성해 입력하세요(3분 유효).",
      pairCodeLabel: "페어링 코드",
      pairDeviceLabel: "이 기기 이름",
      pairSubmit: "인증 및 브라우저 연결",
      pairNote: "보안 안내: 이 페이지는 Muse 토큰과 완전히 격리되어 수동 승인 및 긴급 중지에만 사용되며 Muse가 접근하거나 변조할 수 없습니다.",
      pendingTitle: "승인 대기 명령",
      pendingSub: "고위험 또는 세션 확인이 필요한 명령이 실시간으로 표시됩니다. 먼저 결정한 쪽이 즉시 적용됩니다.",
      pendingEmpty: "승인 대기 중인 명령이나 협업 작업이 없습니다. 실시간 대기 중입니다.",
      recentTitle: "최근 명령 실행",
      recentSub: "최근 30건의 로컬 명령 실행 상태와 승인 출처를 표시합니다(메모리 전용).",
      recentEmpty: "최근 실행 기록이 없습니다.",
      pagePrev: "이전",
      pageNext: "다음",
      pageSummary: "{0}/{1} 페이지 · 총 {2}건",
      timedTitle: "Muse 명령 자동 실행 허용",
      timedBadge: "승인 불필요",
      timedSub: "원격 작업 중 지정한 Muse 토큰별로 승인을 일시 완화할 수 있습니다(다중 동시 지원).",
      timedEmpty: "활성화된 자동 실행 권한이 없습니다.",
      timedAddOther: "+ 다른 Muse 추가",
      timedRunningBadge: "실행 중 · {0}",
      timedIdleBadge: "유휴",
      timedDaysShort: "{0}일",
      bannerMultiSuffix: "외 {0}개",
      bannerMixedSandboxSuffix: "샌드박스 {0}개 포함",
      bannerKillBtn: "권한 회수",
      tmLeadMultiSandbox: "선택한 {0}개의 Muse 토큰이 지정 시간 동안 샌드박스 내 중·저위험 명령을 동시에 자동 승인합니다. 고위험·비샌드박스는 계속 수동 확인이 필요합니다.",
      tmSelectUngranted: "미허용 전체 선택",
      tmSelectAll: "전체 선택",
      tmClearSelection: "선택 해제",
      tmSelectedCount: "{0}/{1} 선택됨",
      tmActiveTag: "활성 · {0}",
      tmFullSingleHint: "전체 허용은 Muse 토큰마다 하나씩만 활성화할 수 있습니다.",
      tmFullSingleChoose: "전체 허용할 Muse를 하나 선택하세요.",
      tmOverwriteHint: "선택한 항목 중 {0}개는 이미 활성 상태이며 이번 설정으로 갱신됩니다.",
      tmCustomDaysBtn: "직접 입력(일)",
      tmDaysUnit: "일 (1–7, 최대 7일)",
      tmDaysUnitFull: "일 (1–3, 최대 72시간)",
      tmLongDaysConfirmLabel: "24시간 초과 샌드박스 자동 승인은 추가 확인이 필요합니다: 일수 숫자 \"{0}\" 입력",
      tmLongFullDaysConfirmLabel: "24시간 초과 전체 허용은 추가 확인이 필요합니다: 일수 숫자 \"{0}\" 입력",
      tmExposurePublicTitle: "현재 노출 범위: 공용 HTTPS",
      tmExposureCloudflareTitle: "현재 노출 범위: Cloudflare 명명된 터널(공개)",
      tmExposureFunnelTitle: "현재 노출 범위: Tailscale Funnel(공개)",
      tmExposurePublicDesc: "전체 허용은 공용 엔드포인트에서 샌드박스 없는 원격 명령 실행을 허용합니다. 권한은 메모리에만 유지(재시작/일시 중지 시 초기화)됩니다.",
      tmExposureFunnelDesc: "전체 허용은 공용 엔드포인트에서 샌드박스 없는 원격 명령 실행을 허용하며, 이 PC는 Tailnet에도 연결되어 있습니다(필요 시 파일 공유·원격 데스크톱 설정 점검). 권한은 메모리에만 유지(재시작/일시 중지 시 초기화)됩니다.",
      tmExposureTailnetTitle: "현재 노출 범위: Tailnet 사설망",
      tmExposureTailnetDesc: "같은 Tailnet 내 기기에서만 접근 가능하지만 프롬프트 인젝션과 동일 망 기기 접근 위험은 여전히 존재합니다(불필요한 파일 공유나 원격 데스크톱이 꺼져 있는지 확인하세요). 권한은 메모리에만 유지(재시작/일시 중지 시 초기화)됩니다.",
      tmExposureLocalTitle: "현재 노출 범위: 로컬 연결",
      tmExposureLocalDesc: "권한은 메모리에만 유지(재시작/일시 중지 시 초기화)되며 쓰기 제한 샌드박스와 고위험 확인을 건너뜁니다.",
      tmPinMissingExtendedFull: "24시간을 초과하는 원격 전체 허용을 켜기 전에 대상 PC의 MuseLink「권한 → 원격 승인」에서 고위험 확인 비밀번호를 먼저 설정해 주세요.",
      rmTitle: "시간 제한 자동 승인 회수",
      rmLead: "자동 승인을 회수할 Muse를 선택하세요. 실행 중인 명령도 함께 중단할 수 있습니다.",
      rmListLabel: "활성 시간 제한 자동 승인",
      rmToggleAll: "전체 선택",
      rmUnselectAll: "선택 해제",
      rmSelectRunning: "실행 중만 선택",
      rmAbortLabel: "선택한 Muse에서 실행 중인 모든 명령도 중단({0}개)",
      rmSessionsLabel: "4시간 프로젝트 세션 권한도 삭제({0}개)",
      rmWarnAllAbort: "전체 {0}개 Muse의 자동 승인을 회수하고 실행 중인 명령 {1}건을 즉시 중단합니다.",
      rmWarnAllIdle: "전체 {0}개 Muse의 자동 승인을 회수합니다. 실행 중인 명령은 없습니다.",
      rmWarnPartialAbort: "선택한 {0}개 Muse의 자동 승인을 회수하고 실행 중인 명령 {1}건을 즉시 중단합니다.",
      rmPickAllBtn: "모두 회수",
      rmConfirmSelected: "권한 {0}개 회수",
      rmConfirmSelectedAbort: "회수 및 명령 {0}개 중단",
      sessionsTitle: "폴더 4시간 허용",
      sessionsSub: "「이 폴더 4시간 허용」으로 부여된 샌드박스 내 세션 권한입니다.",
      sessionsRevokeAll: "모두 철회",
      sessionsEmpty: "활성 4시간 폴더 권한이 없습니다.",
      tokensTitle: "Muse 긴급 비활성화",
      tokensSub: "이상 징후 시 원클릭으로 Muse를 비활성화하고 모든 명령을 중단합니다. 다시 켜려면 대상 PC의「연결」페이지에서 재활성화하세요.",
      tokensEmpty: "Muse 전용 토큰이 없습니다.",
      btnDeny: "거부",
      btnAllowOnce: "이번만 허용",
      btnAllowSession: "이 폴더 4시간 허용",
      btnAdjust: "조정",
      btnRevoke: "권한 회수",
      btnDisableToken: "비활성화",
      tokenDisabled: "비활성화됨",
      riskAlways: "고위험",
      riskSession: "중위험",
      riskAuto: "저위험",
      tagUnsandboxed: "비샌드박스",
      tagSandboxed: "샌드박스 내",
      modeDirect: "직접 실행",
      pinPlaceholder: "고위험 확인 비밀번호 입력",
      expiresIn: "남은 시간",
      museLabel: "요청한 Muse",
      cwdLabel: "작업 디렉터리",
      cmdLabel: "실행 명령",
      copiedCmd: "명령을 복사했습니다.",
      copyFailed: "복사에 실패했습니다. 직접 복사해 주세요.",
      bannerFull: "전체 자동 허용 활성 중",
      bannerSandbox: "샌드박스 자동 허용 활성 중",
      tierFullShort: "전체 허용",
      tierSandboxShort: "샌드박스 자동",
      tmTitleFull: "전체 허용을 켜시겠습니까?",
      tmTitleSandbox: "샌드박스 내 시간 제한 자동 승인을 켜시겠습니까?",
      tmLeadFull: "선택한 Muse 토큰이 지정 시간 동안 고위험 및 비샌드박스 명령을 바로 실행합니다.",
      tmLeadSandbox: "선택한 Muse 토큰이 지정 시간 동안 샌드박스 내 중·저위험 명령을 자동 승인합니다. 고위험·비샌드박스는 계속 수동 확인이 필요합니다.",
      tmTokenLabel: "Muse 토큰",
      tmTierLabel: "자동 실행 단계",
      tmTierSandbox: "샌드박스 자동",
      tmTierFull: "전체 허용",
      tmDurationLabel: "제한 시간",
      tmPreset15: "15분",
      tmPreset30: "30분",
      tmPreset60: "60분",
      tmCustomBtn: "직접 입력(시간)",
      tmHoursUnit: "시간 (1–24, 최대 24시간)",
      tmCap1TitleFull: "쓰기 제한 샌드박스 해제",
      tmCap1TitleSandbox: "쓰기 제한 샌드박스 내부로 제한",
      tmCap1DescFull: "프로젝트 폴더 제한을 벗어나 현재 시스템 계정이 쓸 수 있는 모든 위치의 파일을 수정·삭제할 수 있습니다",
      tmCap1DescSandbox: "쓰기는 허용된 프로젝트 폴더와 임시 폴더로 고정되며, 비샌드박스나 민감 경로 접근은 계속 확인 팝업이 뜹니다",
      tmCap2TitleFull: "고위험 명령 및 시스템 변경",
      tmCap2TitleSandbox: "개발 도구 및 읽기 전용 진단",
      tmCap2DescFull: "매번 확인 없이 셸 스크립트 실행, 시스템 설정·서비스 변경, 강제 삭제 및 코드 푸시를 수행합니다",
      tmCap2DescSandbox: "샌드박스 내 스크립트, 패키지 설치, 읽기 전용 진단을 자동 허용하며 고위험 변경은 계속 확인합니다",
      tmCap3TitleFull: "네트워크 접근 및 로컬 데이터 읽기",
      tmCap3TitleSandbox: "일반 네트워크 요청 및 고위험 차단",
      tmCap3DescFull: "외부 네트워크에 접속해 원격 스크립트를 다운로드·실행할 수 있으며, 현재 시스템 계정이 읽을 수 있는 로컬 파일에 접근할 수 있습니다",
      tmCap3DescSandbox: "샌드박스 내 일반 패키지 다운로드나 네트워크 요청은 허용하되 원격 다운로드 즉시 실행 등 고위험 동작은 계속 확인합니다",
      tmDisclaimer: "면책 고지: 민감 데이터 유실·유출 및 프롬프트 인젝션 악용 위험이 있습니다. 장시간 무인 자동 승인은 공식적으로 권장하지 않으며, 활성화로 인한 모든 결과는 사용자 책임입니다.",
      tmDisclaimerLink: "위험 및 면책 고지",
      tmAckFull: "{0}를 충분히 이해했으며 모든 결과를 스스로 감수합니다",
      tmAckSandbox: "샌드박스 자동 승인 범위를 이해했으며 켜기를 확인합니다",
      tmPinLabel: "고위험 확인 비밀번호",
      tmLongConfirmLabel: "4시간 초과 전체 허용은 추가 확인이 필요합니다: 시간 숫자 \"{0}\" 입력",
      tmLongConfirmPlaceholder: "{0} 입력",
      tmCancel: "취소",
      tmConfirm: "켜기 확인",
      tmConfirmCountdown: "확인 ({0}s)",
      tmNoExecToken: "명령 실행 권한이 있는 활성 Muse 토큰이 없습니다",
      sessionExpired: "만료됨",
      btnDismiss: "지우기",
      errInvalidCode: "페어링 코드가 잘못되었거나 만료되었습니다.",
      errPairingLocked: "실패 횟수 초과로 {0}초간 잠겼으며 기존 코드는 폐기되었습니다.",
      errRateLimited: "요청이 너무 많습니다. 잠시 후 다시 시도하세요.",
      errDeviceLimit: "최대 등록 기기 수(16대)에 도달했습니다.",
      errPinRequired: "이 고위험 작업에는 고위험 확인 비밀번호가 필요합니다.",
      errPinInvalid: "확인 비밀번호가 올바르지 않습니다.",
      errPinLocked: "비밀번호 오류 횟수 초과로 5분간 잠겼습니다.",
      errSaveFailed: "호스트에 저장하지 못해 세션이 유지되고 있습니다. 다시 시도하세요.",
      errTaskNotFound: "해당 협업 작업을 찾을 수 없거나 이미 삭제되었습니다.",
      errTaskNotAwaitingApproval: "해당 협업 작업은 더 이상 확인 대기 상태가 아닙니다(다른 기기에서 처리되었을 수 있습니다).",
      errTaskBeingDeleted: "해당 협업 작업을 삭제하는 중입니다. 잠시 후 새로고침하세요.",
      errTaskApprovalExpired: "해당 협업 작업의 확인 요청이 만료되었습니다.",
      errAgentTasksUnavailable: "대상 PC에서 로컬 Agent 협업 기능이 꺼져 있습니다.",
      errTaskOrSpaceArchived: "이 작업 또는 스페이스가 보관되어 확인할 수 없습니다.",
      errTaskApprovalConflict: "작업 상태가 변경되었습니다. 새로고침 후 다시 시도하세요.",
      errFullSingleTokenOnly: "전체 허용은 Muse 토큰 하나씩만 활성화할 수 있습니다.",
      errFullGrantConflict: "다른 Muse에 전체 허용이 이미 활성화되어 있습니다. 먼저 회수하세요.",
      errTaskBusy: "작업이 처리 중입니다. 잠시 후 다시 시도하세요.",
      errInternalError: "대상 PC에서 처리하지 못했습니다. 데스크톱 로그를 확인한 뒤 다시 시도하세요.",
      errInvalidRequest: "요청이 올바르지 않습니다. 페이지를 새로고침한 뒤 다시 시도하세요.",
      errForbidden: "이 기기에는 해당 작업을 수행할 권한이 없습니다.",
      errGenericFallback: "작업을 완료하지 못했습니다. 잠시 후 다시 시도하세요.",
      errGeneric: "작업 실패: ",
      toastApproved: "승인 결정을 전송했습니다.",
      rmRevoked: "권한 {0}개 회수",
      rmSkipped: "변경되거나 만료된 권한 {0}개 건너뜀",
      rmStopped: "실행 중인 명령 {0}개 중단",
      rmCleared: "세션 {0}개 삭제",
      rmEmpty: "회수할 권한이 없습니다",
      tmGrantChanged: "선택한 Muse 또는 권한이 변경되었습니다. 다시 확인하세요.",
      tmInvalidDuration: "허용 범위 안의 정수를 입력하세요.",
      tmChoose: "Muse를 선택하세요",
      tmMultiCount: "외 총 {0}개",
      grantActive: "권한이 활성화되었습니다",
      grantEnding: "1분 이내에 권한이 만료됩니다",
      grantEnded: "권한이 종료되었습니다",
      closeDialog: "닫기",

      tmHoursShort: "{0}시간",
      tmEnds: "종료 예정 {0}",
      toastTimedOn: "시간 제한 자동 승인이 켜졌습니다.",
      toastSessionsOff: "4시간 폴더 권한을 철회했습니다.",
      toastTokenDisabled: "Muse를 비활성화하고 명령을 중단했습니다.",
      toastRevoked: "이 브라우저의 승인 세션이 회수되었습니다. 다시 페어링하세요.",
      notifyTitle: "MuseLink 명령 승인 필요",
      taskPendingTitle: "확인 대기 협업 작업",
      taskPendingSub: "확인 대기 중인 협업 작업과 역방향 인계는 승인 후 반영됩니다. 먼저 결정한 쪽이 즉시 적용됩니다.",
      taskGoalLabel: "작업 목표",
      taskHandoffLabel: "역방향 인계",
      taskBtnApprove: "수락",
      taskBtnApproveSend: "전송 승인",
      taskWorkspaceCopy: "독립 사본",
      taskWorkspaceInplace: "원본 폴더 수정",
      taskWorkspaceExternal: "외부 도구 관리",
      taskReviewTitle: "협업 결정 대기",
      taskReviewSub: "실행 계획 승인이나 완료 결과 검수를 여기서 처리할 수 있습니다(데스크톱과 실시간 동기화).",
      taskReviewPlanBadge: "계획 승인 대기",
      taskReviewResultBadge: "결과 검수 대기",
      taskReviewFilesCount: "파일 {0}개",
      taskReviewCommittedBadge: "로컬 커밋됨",
      taskReviewUncommittedBadge: "미커밋 변경 있음",
      taskReviewNotePlaceholder: "메모(반려 또는 수정 요청 시 필수)",
      taskReviewNoteRequired: "반려 사유나 수정 요청 내용을 먼저 입력하세요.",
      taskReviewBtnApprovePlan: "계획 승인",
      taskReviewBtnRejectPlan: "계획 반려",
      taskReviewBtnAccept: "검수 완료",
      taskReviewBtnRevision: "수정 요청",
      taskReviewToastDone: "결정이 데스크톱에 동기화되었습니다.",
      errReviewVersionChanged: "계획이나 결과가 새로 제출되었습니다. 최신 내용을 확인한 뒤 다시 결정하세요.",
      errScheduleWindowStarted: "해당 예약 창이 이미 시작되었습니다. 일시 중지하거나 긴급 중지해 주세요.",
      errScheduleResumeDesktop: "권한 변경·미사용·완료로 중지된 규칙입니다. PC에서 확인한 뒤 다시 활성화해 주세요.",
      errScheduleScopeChanged: "이 규칙에 연결된 토큰이나 폴더 권한이 변경되었습니다. PC에서 확인한 뒤 다시 활성화해 주세요.",
      schedTitle: "예약 자동 허용",
      schedSub: "상태 조회 및 PIN 없는 건너뛰기/일시 중지/긴급 중지를 지원합니다. 여기서 일시 중지했고 권한이 변하지 않은 규칙만 원격 재개할 수 있습니다(전체 허용은 PIN 필수·긴급 중지나 PC 중지는 PC에서 재개).",
      schedHostTzHint: " (대상 PC 시간대 {0})",
      schedEmpty: "설정된 예약 규칙이 없습니다.",
      schedEmergencyBtn: "전체 긴급 중지",
      schedBtnSkip: "다음 건너뛰기",
      schedBtnPause: "일시 중지",
      schedBtnResume: "재개",
      schedBannerLead: "예약 자동 허용 곧 시작 · {0}",
      schedBannerMore: "외 {0}건",
      schedBannerSkip: "이번 건너뛰기",
      schedBannerPause: "규칙 중지",
      schedStatusPaused: "일시 중지됨",
      schedStatusIdle: "미사용 자동 중지",
      schedStatusGrantChanged: "권한 변경으로 중지",
      schedStatusDone: "완료됨",
      schedStatusSkipped: "다음 건너뜀",
      schedOnce: "1회",
      schedDaily: "매일",
      schedWorkdays: "평일",
      schedWeekends: "주말",
      schedWeekdays: ["월", "화", "수", "목", "금", "토", "일"],
      schedHoursUnit: "{0}시간",
      schedMinsUnit: "{0}분",
      schedToastSkipped: "다음 예약 창을 건너뛰었습니다.",
      schedToastPaused: "예약 규칙을 일시 중지했습니다.",
      schedToastResumed: "예약 규칙을 재개했습니다.",
      schedToastStopped: "모든 예약을 중지하고 예약 허용을 회수했습니다.",
      taskPlanFirst: "계획 먼저 검토",
      taskCriteriaCount: "검수 {0}개",
      taskBoundaryCount: "경계 {0}개",
      taskNotifyTitle: "MuseLink 협업 작업 확인 필요",
      taskToastApproved: "협업 작업을 로컬 작업함에 승인했습니다.",
      taskToastApprovedSend: "이 역방향 인계 전송을 승인했습니다.",
      taskToastDenied: "협업 작업을 거부했습니다.",
      handoffNoticeTitle: "Muse 수령 대기 중인 역방향 인계",
      handoffNoticeSub: "Muse는 대화에서 알려 주거나 대기 중일 때만 처리합니다. 대기 중이 아니라면 아래 알림 문구를 복사해 Muse와의 대화에 보내 주세요.",
      handoffNoticeText: "MuseLink에 역방향 인계{2} 「{0}」(task_id: {1})가 도착했습니다. GET /agent/v1/agent-tasks/{1}로 본문을 읽고 처리한 뒤, POST /agent/v1/agent-tasks/{1}/muse-result로 결과를 돌려주세요.",
      handoffNoticeCopy: "알림 복사",
      handoffNoticeCopied: "알림 문구를 복사했습니다. Muse와의 대화에 붙여 넣으세요.",
      handoffNoticeDismiss: "닫기",
      tags: {
        sensitive_path: "민감 디렉터리",
        unsandboxed: "비샌드박스",
        shell_powershell: "PowerShell 스크립트",
        shell_cmd: "cmd 명령줄",
        shell_sh: "sh 스크립트",
        shell_bash: "Bash 스크립트",
        shell_zsh: "Zsh 스크립트",
        system_diag_readonly: "읽기 전용 진단",
        system_admin_tool: "시스템 관리 도구",
        obfuscated_command: "난독화 명령",
        download_cradle: "다운로드 즉시 실행",
        remote_force_push: "강제 푸시",
        remote_push: "원격 푸시",
        remote_mutation: "원격 설정 변경",
        destructive_git: "고위험 Git 작업",
        destructive_delete: "재귀/강제 삭제",
        git_config_override: "Git 설정 덮어쓰기",
        package_mutation: "패키지 변경",
        inline_script: "인라인 스크립트",
        path_escape_attempt: "폴더 이탈 경로",
        custom_command: "사용자 지정 명령",
      },
      statuses: {
        awaiting_approval: "승인 대기",
        running: "실행 중",
        completed: "성공",
        exited_nonzero: "비정상 종료",
        failed: "실패",
        denied: "거부됨",
        timed_out: "시간 초과",
        cancelled: "중단됨",
        expired: "만료됨",
      },
    },
  };

  function detectBrowserLang() {
    const candidates = Array.isArray(navigator && navigator.languages) && navigator.languages.length > 0
      ? navigator.languages
      : [(navigator && navigator.language) || ""];
    for (const item of candidates) {
      const raw = String(item || "").toLowerCase();
      if (raw.startsWith("zh")) return "zh-CN";
      if (raw.startsWith("ja")) return "ja";
      if (raw.startsWith("ko")) return "ko";
      if (raw.startsWith("en")) return "en";
    }
    return "en";
  }

  const DISMISSED_HANDOFFS_STORAGE_KEY = "ml_approval_dismissed_handoffs";
  let lang = localStorage.getItem("ml_approval_lang") || detectBrowserLang();
  let appState = null;
  const dismissedHandoffNotices = new Set();
  let dismissedHandoffScope = "";
  let lastHandoffNoticeSig = "";

  function handoffDismissScope(state) {
    if (!state || !state.authenticated) return "";
    const deviceId = state.device && state.device.id ? String(state.device.id) : "";
    const runId = state.run_id != null ? String(state.run_id) : "";
    return `${deviceId}::${runId}`;
  }

  function clearDismissedHandoffNotices(clearStorage = true) {
    dismissedHandoffNotices.clear();
    dismissedHandoffScope = "";
    lastHandoffNoticeSig = "";
    if (clearStorage) {
      try {
        sessionStorage.removeItem(DISMISSED_HANDOFFS_STORAGE_KEY);
      } catch (_) {}
    }
  }

  function saveDismissedHandoffNotices() {
    if (!dismissedHandoffScope) return;
    try {
      if (dismissedHandoffNotices.size === 0) {
        sessionStorage.removeItem(DISMISSED_HANDOFFS_STORAGE_KEY);
      } else {
        sessionStorage.setItem(
          DISMISSED_HANDOFFS_STORAGE_KEY,
          JSON.stringify({
            scope: dismissedHandoffScope,
            ids: Array.from(dismissedHandoffNotices),
          }),
        );
      }
    } catch (_) {}
  }

  function syncDismissedHandoffNotices(next, activeHandoffIds) {
    const nextScope = handoffDismissScope(next);
    if (!nextScope) {
      clearDismissedHandoffNotices(true);
      return;
    }
    let changed = false;
    if (dismissedHandoffScope !== nextScope) {
      dismissedHandoffNotices.clear();
      lastHandoffNoticeSig = "";
      dismissedHandoffScope = nextScope;
      try {
        const raw = sessionStorage.getItem(DISMISSED_HANDOFFS_STORAGE_KEY);
        if (raw) {
          const parsed = JSON.parse(raw);
          if (parsed && parsed.scope === nextScope && Array.isArray(parsed.ids)) {
            for (const id of parsed.ids) {
              if (typeof id === "string" && activeHandoffIds.has(id)) {
                dismissedHandoffNotices.add(id);
              } else {
                changed = true;
              }
            }
          } else {
            sessionStorage.removeItem(DISMISSED_HANDOFFS_STORAGE_KEY);
          }
        }
      } catch (_) {
        try {
          sessionStorage.removeItem(DISMISSED_HANDOFFS_STORAGE_KEY);
        } catch (_) {}
      }
    } else {
      for (const id of Array.from(dismissedHandoffNotices)) {
        if (!activeHandoffIds.has(id)) {
          dismissedHandoffNotices.delete(id);
          changed = true;
        }
      }
    }
    if (changed) {
      saveDismissedHandoffNotices();
    }
  }
  let timeAnchor = null;
  function serverTime() {
    return timeAnchor
      ? timeAnchor.server + Math.max(0, performance.now() - timeAnchor.tick, Date.now() - timeAnchor.received)
      : Date.now();
  }

  let announced = new Map();
  function announceGrants(now) {
    const active = new Map();
    const changes = [];
    for (const grant of (appState && appState.timed_grants) || []) {
      const old = announced.get(grant.grant_id);
      const ending = grant.expires_at_ms - now <= 60000;
      const label = `${grant.token_label} · ${grant.tier === "full" ? t().tmTierFull : t().tmTierSandbox}`;
      if (!old || (ending && !old.ending)) {
        changes.push(`${label} · ${ending ? t().grantEnding : t().grantActive}`);
      }
      active.set(grant.grant_id, { label, ending: ending || !!(old && old.ending) });
    }
    for (const [id, old] of announced) {
      if (!active.has(id)) changes.push(`${old.label} · ${t().grantEnded}`);
    }
    announced = active;
    if (changes.length) $("grant-announcement").textContent = changes.join(", ");
  }

  let session = 0;
  let captureRevision = 0;
  const retiredRuns = new Set();
  let csrfToken = "";
  let currentSeq = 0;
  let pollController = null;
  let pollRunning = false;
  let alertsEnabled = localStorage.getItem("ml_approval_alerts") === "1";
  let knownPendingIds = new Set();
  let knownTaskPendingIds = new Set();
  let toastTimer = null;
  const RECENT_PAGE_SIZE = 5;
  const SESSIONS_PAGE_SIZE = 5;
  let recentPage = 1;
  let sessionsPage = 1;

  // Timed modal state
  let modalTier = "sandbox";
  let modalPreset = "1800";
  let modalCountdownTimer = null;
  let modalCountdownLeft = 0;
  let modalSelectedTokens = new Set();

  // Revoke modal state
  let revokeSelectedGrants = new Set();
  let revokeSubmitting = false;

  const $ = (id) => document.getElementById(id);

  function t() {
    return I18N[lang] || I18N["zh-CN"];
  }

  function svgEl(tag, attrs, children) {
    const el = document.createElementNS("http://www.w3.org/2000/svg", tag);
    for (const [k, v] of Object.entries(attrs || {})) {
      el.setAttribute(k, v);
    }
    for (const child of children || []) {
      el.append(child);
    }
    return el;
  }

  function createClockIcon() {
    return svgEl("svg", { viewBox: "0 0 24 24", width: "14", height: "14", fill: "none", stroke: "currentColor", "stroke-width": "2", "stroke-linecap": "round", "stroke-linejoin": "round", "aria-hidden": "true" }, [
      svgEl("circle", { cx: "12", cy: "12", r: "10" }),
      svgEl("polyline", { points: "12 6 12 12 16 14" }),
    ]);
  }

  function createCopyIcon() {
    return svgEl("svg", { viewBox: "0 0 24 24", width: "14", height: "14", fill: "none", stroke: "currentColor", "stroke-width": "2", "stroke-linecap": "round", "stroke-linejoin": "round", "aria-hidden": "true" }, [
      svgEl("rect", { width: "14", height: "14", x: "8", y: "8", rx: "2", ry: "2" }),
      svgEl("path", { d: "M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2" }),
    ]);
  }

  function createCheckIcon() {
    return svgEl("svg", { viewBox: "0 0 24 24", width: "14", height: "14", fill: "none", stroke: "#4ade80", "stroke-width": "2.2", "stroke-linecap": "round", "stroke-linejoin": "round", "aria-hidden": "true" }, [
      svgEl("path", { d: "M20 6 9 17l-5-5" }),
    ]);
  }

  function createWarnIcon() {
    return svgEl("svg", { viewBox: "0 0 24 24", width: "16", height: "16", fill: "none", stroke: "currentColor", "stroke-width": "2", "stroke-linecap": "round", "stroke-linejoin": "round", "aria-hidden": "true" }, [
      svgEl("path", { d: "m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3" }),
      svgEl("path", { d: "M12 9v4" }),
      svgEl("path", { d: "M12 17h.01" }),
    ]);
  }

  function createShieldIcon(isFull) {
    if (isFull) {
      return svgEl("svg", { viewBox: "0 0 24 24", width: "16", height: "16", fill: "none", stroke: "currentColor", "stroke-width": "2", "stroke-linecap": "round", "stroke-linejoin": "round", "aria-hidden": "true" }, [
        svgEl("path", { d: "m2 2 20 20" }),
        svgEl("path", { d: "M5 5a1 1 0 0 0-1 1v7c0 5 3.5 7.5 7.67 8.94a1 1 0 0 0 .67.01c2.35-.82 4.48-1.97 5.9-3.71" }),
        svgEl("path", { d: "M9.309 3.652A12.252 12.252 0 0 0 11.24 2.28a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1v7a9.784 9.784 0 0 1-.08 1.264" }),
      ]);
    }
    return svgEl("svg", { viewBox: "0 0 24 24", width: "16", height: "16", fill: "none", stroke: "currentColor", "stroke-width": "2", "stroke-linecap": "round", "stroke-linejoin": "round", "aria-hidden": "true" }, [
      svgEl("path", { d: "M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z" }),
      svgEl("path", { d: "m9 12 2 2 4-4" }),
    ]);
  }

  function formatDuration(msLeft, forceHours) {
    const totalSec = Math.max(0, Math.ceil(msLeft / 1000));
    const days = Math.floor(totalSec / 86400);
    const remSec = totalSec % 86400;
    const h = Math.floor(remSec / 3600);
    const m = Math.floor((remSec % 3600) / 60);
    const s = remSec % 60;
    const pad = (n) => String(n).padStart(2, "0");
    if (days > 0) {
      return `${t().timedDaysShort.replace("{0}", String(days))} ${pad(h)}:${pad(m)}:${pad(s)}`;
    }
    return forceHours || h > 0 ? `${pad(h)}:${pad(m)}:${pad(s)}` : `${pad(m)}:${pad(s)}`;
  }

  function guessPlatformTag() {
    const ua = navigator.userAgent || "";
    const os = /iPhone/i.test(ua)
      ? "iOS"
      : /iPad/i.test(ua)
      ? "iPadOS"
      : /Android/i.test(ua)
      ? "Android"
      : /Macintosh|Mac OS/i.test(ua)
      ? "macOS"
      : /Windows/i.test(ua)
      ? "Windows"
      : /Linux/i.test(ua)
      ? "Linux"
      : "Web";
    const br = /Edg\//i.test(ua)
      ? "Edge"
      : /Chrome\//i.test(ua)
      ? "Chrome"
      : /Firefox\//i.test(ua)
      ? "Firefox"
      : /Safari\//i.test(ua)
      ? "Safari"
      : "Browser";
    return `${os} · ${br}`;
  }

  function guessDeviceName() {
    const ua = navigator.userAgent || "";
    if (/iPhone/i.test(ua)) return "iPhone Safari";
    if (/iPad/i.test(ua)) return "iPad Safari";
    return guessPlatformTag().replace(" · ", " ");
  }

  function showToast(message) {
    const el = $("toast");
    el.textContent = message;
    el.classList.remove("hidden");
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.classList.add("hidden"), 4500);
  }

  function errorMessage(code, retryAfterSec) {
    const d = t();
    switch (code) {
      case "grant_changed":
        return d.tmGrantChanged;
      case "invalid_duration":
        return d.tmInvalidDuration;
      case "exec_disabled":
        return d.tmNoExecToken;
      case "invalid_code":
        return d.errInvalidCode;
      case "pairing_locked":
        return d.errPairingLocked.replace("{0}", String(retryAfterSec || 60));
      case "rate_limited":
        return d.errRateLimited;
      case "device_limit":
        return d.errDeviceLimit;
      case "pin_required":
        return !(appState && appState.has_pin) && modalTier === "full" && getSelectedDurationSec() > 24 * 3600
          ? d.tmPinMissingExtendedFull
          : d.errPinRequired;
      case "pin_invalid":
        return d.errPinInvalid;
      case "pin_locked":
        return d.errPinLocked;
      case "save_failed":
        return d.errSaveFailed;
      case "task_not_found":
      case "task not found":
        return d.errTaskNotFound;
      case "task_not_awaiting_approval":
      case "task is not awaiting approval":
        return d.errTaskNotAwaitingApproval;
      case "task_being_deleted":
      case "task is being deleted":
      case "task is already being deleted":
        return d.errTaskBeingDeleted;
      case "task_approval_expired":
      case "approval expired":
      case "task approval expired":
        return d.errTaskApprovalExpired;
      case "agent_tasks_unavailable":
      case "agent tasks are disabled":
        return d.errAgentTasksUnavailable;
      case "task_or_space_archived":
      case "task or space is archived":
        return d.errTaskOrSpaceArchived;
      case "task_approval_conflict":
        return d.errTaskApprovalConflict;
      case "full_single_token_only":
        return d.errFullSingleTokenOnly;
      case "full_grant_conflict":
        return d.errFullGrantConflict;
      case "task_busy":
        return d.errTaskBusy;
      case "internal_error":
        return d.errInternalError;
      case "invalid_request":
        return d.errInvalidRequest;
      case "review_version_required":
      case "review_version_changed":
      case "review version changed; refresh to inspect the latest submission":
        return d.errReviewVersionChanged;
      case "schedule_window_started":
      case "schedule_no_future":
        return d.errScheduleWindowStarted;
      case "schedule_resume_requires_desktop":
        return d.errScheduleResumeDesktop;
      case "schedule_scope_changed":
        return d.errScheduleScopeChanged;
      case "forbidden":
        return d.errForbidden;
      default:
        return d.errGenericFallback;
    }
  }

  // One shared AudioContext: browsers allow only a few per page, and creating
  // one per beep leaks them when several approvals arrive together.
  let beepContext = null;
  function playBeep() {
    try {
      const Ctx = window.AudioContext || window.webkitAudioContext;
      if (!Ctx) return;
      if (!beepContext || beepContext.state === "closed") beepContext = new Ctx();
      const ctx = beepContext;
      if (ctx.state === "suspended") ctx.resume().catch(() => {});
      const osc = ctx.createOscillator();
      const gain = ctx.createGain();
      osc.type = "sine";
      osc.frequency.value = 880;
      gain.gain.value = 0.08;
      osc.connect(gain);
      gain.connect(ctx.destination);
      osc.onended = () => {
        osc.disconnect();
        gain.disconnect();
      };
      osc.start();
      osc.stop(ctx.currentTime + 0.18);
    } catch (_) {}
  }

  function approvalTokenLabel(item) {
    return item.muse_name || item.token_note || item.token_hint || item.token_id;
  }

  function modeLabel(mode) {
    if (mode === "powershell") return "PowerShell";
    if (mode === "cmd") return "cmd";
    if (mode === "sh") return "sh";
    if (mode === "bash") return "Bash";
    if (mode === "zsh") return "Zsh";
    return t().modeDirect;
  }

  function notifyNewPending(item) {
    if (!alertsEnabled) return;
    playBeep();
    if ("Notification" in window && Notification.permission === "granted") {
      try {
        new Notification(t().notifyTitle, {
          body: `${approvalTokenLabel(item)}: ${item.command}`,
          tag: item.id,
        });
      } catch (_) {}
    }
  }

  function notifyNewTaskPending(item) {
    if (!alertsEnabled) return;
    playBeep();
    if ("Notification" in window && Notification.permission === "granted") {
      try {
        new Notification(t().taskNotifyTitle, {
          body: `${item.token_label || "Muse"}: ${item.title}`,
          tag: `task-${item.task_id}`,
        });
      } catch (_) {}
    }
  }

  async function apiPost(path, payload) {
    const generation = session;
    const resp = await fetch(path, {
      method: "POST",
      credentials: "same-origin",
      headers: {
        "Content-Type": "application/json",
        "X-MuseLink-CSRF": csrfToken,
      },
      body: JSON.stringify(payload || {}),
    });
    const data = await resp.json().catch(() => ({}));
    if (generation !== session) throw new DOMException("Session changed", "AbortError");
    if (resp.status === 401) applyState({ authenticated: false });
    if (!resp.ok) {
      const err = new Error(data.error || `HTTP ${resp.status}`);
      err.code = data.error || `HTTP ${resp.status}`;
      err.status = resp.status;
      err.data = data;
      throw err;
    }
    return data;
  }

  function syncLangMenuUI() {
    document.documentElement.lang = lang;
    document.querySelectorAll("#lang-menu .lang-option").forEach((btn) => {
      const active = btn.dataset.lang === lang;
      btn.classList.toggle("active", active);
      btn.setAttribute("aria-checked", active ? "true" : "false");
    });
  }

  function applyStaticCopy() {
    const d = t();
    syncLangMenuUI();
    $("subtitle-text").textContent = d.subtitle;
    $("logout-btn").textContent = d.logout;
    $("notify-btn").textContent = alertsEnabled ? d.notifyOn : d.notifyOff;
    $("pair-title").textContent = d.pairTitle;
    $("pair-desc").textContent = d.pairDesc;
    $("pair-code-label").textContent = d.pairCodeLabel;
    $("pair-device-label").textContent = d.pairDeviceLabel;
    $("pair-submit-btn").textContent = d.pairSubmit;
    $("pair-security-note").textContent = d.pairNote;
    $("task-pending-sub").textContent = d.taskPendingSub;
    $("task-review-sub").textContent = d.taskReviewSub;
    renderHandoffNotice();
    $("pending-sub").textContent = d.pendingSub;
    $("recent-title").textContent = d.recentTitle;
    $("recent-sub").textContent = d.recentSub;
    $("timed-title").textContent = d.timedTitle;
    $("timed-badge").textContent = d.timedBadge;
    $("timed-sub").textContent = d.timedSub;
    $("scheduled-title").textContent = d.schedTitle;
    $("scheduled-sub").textContent = d.schedSub;
    $("scheduled-emergency-btn").textContent = d.schedEmergencyBtn;
    $("sessions-title").textContent = d.sessionsTitle;
    $("sessions-sub").textContent = d.sessionsSub;
    $("revoke-sessions-btn").textContent = d.sessionsRevokeAll;
    $("tokens-title").textContent = d.tokensTitle;
    $("tokens-sub").textContent = d.tokensSub;
    $("timed-add-btn").textContent = d.timedAddOther;
    if (lastConnStatus) {
      setConnBadge(lastConnStatus);
    }
    updateModalCopy();
    if (!$("revoke-modal-backdrop").classList.contains("hidden")) {
      renderRevokeModal();
    }
  }

  let lastConnStatus = null;
  function setConnBadge(status) {
    lastConnStatus = status;
    const d = t();
    const el = $("conn-badge");
    if (status === "offline") {
      el.classList.add("hidden");
      return;
    }
    el.classList.remove("hidden");
    el.className = "pill";
    if (status === "live") {
      el.classList.add("pill-ok");
      el.textContent = d.connLive;
    } else {
      el.classList.add("pill-warn");
      el.textContent = d.connRetry;
    }
  }

  function renderExposure(exposure) {
    const d = t();
    const el = $("exposure-badge");
    if (!exposure) {
      el.classList.add("hidden");
      return;
    }
    el.classList.remove("hidden");
    el.className = "pill pill-outline";
    if (exposure === "tailnet") {
      el.textContent = d.expTailnet;
    } else if (exposure === "public") {
      el.textContent = d.expPublic;
    } else {
      el.textContent = d.expLocal;
    }
  }

  function renderBanner() {
    const banner = $("timed-banner");
    const grants = (appState && appState.authenticated && appState.timed_grants) || [];
    if (grants.length === 0) {
      banner.classList.add("hidden");
      banner.textContent = "";
      return;
    }
    const d = t();
    const hasFull = grants.some((g) => g.tier === "full");
    const leadGrant = grants.find((g) => g.tier === "full") || grants[0];
    banner.className = `timed-banner ${hasFull ? "tier-full" : "tier-sandbox"}`;
    banner.textContent = "";

    const info = document.createElement("div");
    info.className = "timed-banner-info";
    const title = document.createElement("span");
    const sandboxCount = grants.filter((g) => g.tier !== "full").length;
    const fullCount = grants.length - sandboxCount;
    let extraSuffix = "";
    if (hasFull && sandboxCount > 0 && fullCount === 1) {
      extraSuffix = ` · ${d.bannerMixedSandboxSuffix.replace("{0}", String(sandboxCount))}`;
    } else if (grants.length > 1) {
      extraSuffix = ` · ${d.bannerMultiSuffix.replace("{0}", String(lang === "zh-CN" ? grants.length : grants.length - 1))}`;
    }
    title.textContent = `⚠ ${hasFull ? d.bannerFull : d.bannerSandbox} · ${leadGrant.token_label}${extraSuffix}`;
    const timer = document.createElement("span");
    timer.className = "banner-timer";
    timer.dataset.expiresAt = String(leadGrant.expires_at_ms);
    timer.dataset.forceHours = "1";
    timer.textContent = formatDuration(leadGrant.expires_at_ms - serverTime(), true);
    info.append(title, timer);

    const killBtn = document.createElement("button");
    killBtn.type = "button";
    killBtn.className = "btn-banner-kill";
    killBtn.textContent = d.bannerKillBtn;
    killBtn.addEventListener("click", () => openRevokeModal(null));

    banner.append(info, killBtn);
  }

  async function refreshStateNow() {
    const generation = session;
    try {
      const resp = await fetch("/approval/api/state", { credentials: "same-origin" });
      if (generation !== session) return;
      if (resp.ok) {
        const data = await resp.json().catch(() => null);
        if (data && generation === session) applyState(data);
      }
    } catch (_) {}
  }

  function formatScheduleDuration(sec) {
    const d = t();
    if (sec % 3600 === 0) return d.schedHoursUnit.replace("{0}", String(sec / 3600));
    if (sec >= 3600) {
      const h = Math.floor(sec / 3600);
      const m = Math.round((sec % 3600) / 60);
      return `${d.schedHoursUnit.replace("{0}", String(h))} ${d.schedMinsUnit.replace("{0}", String(m))}`;
    }
    return d.schedMinsUnit.replace("{0}", String(Math.max(1, Math.round(sec / 60))));
  }

  function formatSchedulePattern(rule) {
    const d = t();
    const p = rule && rule.pattern;
    if (!p) return "";
    const dur = formatScheduleDuration(p.duration_sec || 0);
    const pad = (n) => String(n).padStart(2, "0");
    if (p.kind === "once") {
      const dt = new Date(p.start_at_ms);
      const stamp = `${pad(dt.getMonth() + 1)}-${pad(dt.getDate())} ${pad(dt.getHours())}:${pad(dt.getMinutes())}`;
      return `${d.schedOnce} · ${stamp} · ${dur}`;
    }
    const days = Array.isArray(p.weekdays) ? p.weekdays : [];
    const h = Math.floor((p.start_minute_of_day || 0) / 60);
    const m = (p.start_minute_of_day || 0) % 60;
    let dayText;
    if (days.length === 7) dayText = d.schedDaily;
    else if (days.length === 5 && days.every((v, i) => v === i + 1)) dayText = d.schedWorkdays;
    else if (days.length === 2 && days[0] === 6 && days[1] === 7) dayText = d.schedWeekends;
    else dayText = days.map((v) => (d.schedWeekdays && d.schedWeekdays[v - 1]) || String(v)).join("/");
    return `${dayText} ${pad(h)}:${pad(m)} · ${dur}`;
  }

  function renderScheduleAlertBanner() {
    const banner = $("schedule-alert-banner");
    const alerts = (appState && appState.authenticated && appState.upcoming_alerts) || [];
    if (alerts.length === 0) {
      banner.classList.add("hidden");
      banner.textContent = "";
      return;
    }
    const d = t();
    const lead = alerts[0];
    banner.classList.remove("hidden");
    banner.textContent = "";

    const info = document.createElement("div");
    info.className = "schedule-alert-info";

    const pill = document.createElement("span");
    pill.className = lead.tier === "full" ? "pill pill-risk-high" : "pill pill-outline-warn";
    pill.textContent = lead.tier === "full" ? d.tierFullShort : d.tierSandboxShort;

    const text = document.createElement("span");
    text.textContent = d.schedBannerLead.replace("{0}", lead.label || lead.token_label || "");

    const timer = document.createElement("span");
    timer.className = "folder-row-meta";
    timer.dataset.expiresAt = String(lead.start_at_ms);
    timer.textContent = formatDuration(lead.start_at_ms - serverTime(), false);

    info.append(pill, text, timer);
    if (alerts.length > 1) {
      const more = document.createElement("span");
      more.className = "muted small";
      more.textContent = d.schedBannerMore.replace("{0}", String(alerts.length - 1));
      info.append(more);
    }

    const actions = document.createElement("div");
    actions.className = "schedule-alert-actions";

    const skipBtn = document.createElement("button");
    skipBtn.type = "button";
    skipBtn.className = "btn btn-outline btn-sm";
    skipBtn.textContent = d.schedBannerSkip;
    skipBtn.addEventListener("click", () => void handleScheduleAction(lead.rule_id, "skip-next", skipBtn, lead.start_at_ms));

    const pauseBtn = document.createElement("button");
    pauseBtn.type = "button";
    pauseBtn.className = "btn btn-ghost btn-sm";
    pauseBtn.textContent = d.schedBannerPause;
    pauseBtn.addEventListener("click", () => void handleScheduleAction(lead.rule_id, "pause", pauseBtn));

    actions.append(skipBtn, pauseBtn);
    banner.append(info, actions);
  }

  let emergencyStopping = false;

  function formatUtcOffset(offsetMin) {
    const sign = offsetMin >= 0 ? "+" : "-";
    const abs = Math.abs(Math.trunc(offsetMin));
    const pad = (n) => String(n).padStart(2, "0");
    return `UTC${sign}${pad(Math.floor(abs / 60))}:${pad(abs % 60)}`;
  }

  function renderScheduledGrants() {
    const d = t();
    const rules = (appState && appState.scheduled_grants) || [];
    const tampered = (appState && appState.scheduled_grants_tampered) || null;
    const activeScheduled = ((appState && appState.timed_grants) || []).some((g) => Boolean(g.schedule_rule_id));
    const hasEnabled = rules.some((r) => r.status === "enabled");
    const hostOffset = appState && typeof appState.host_utc_offset_min === "number"
      ? appState.host_utc_offset_min
      : null;
    const browserOffset = -new Date().getTimezoneOffset();
    const tzHint = hostOffset !== null && hostOffset !== browserOffset && rules.length > 0 && d.schedHostTzHint
      ? d.schedHostTzHint.replace("{0}", formatUtcOffset(hostOffset))
      : "";
    $("scheduled-sub").textContent = `${d.schedSub}${tzHint}`;

    const emergencyBtn = $("scheduled-emergency-btn");
    emergencyBtn.classList.toggle("hidden", !hasEnabled && !activeScheduled);
    emergencyBtn.disabled = emergencyStopping;

    const tamperedBox = $("scheduled-tampered-alert");
    if (tampered) {
      tamperedBox.textContent = tampered;
      tamperedBox.classList.remove("hidden");
    } else {
      tamperedBox.textContent = "";
      tamperedBox.classList.add("hidden");
    }

    const container = $("scheduled-list");
    const preservedPins = new Map();
    const activeEl = document.activeElement;
    const focusedPinId =
      activeEl && container.contains(activeEl) && activeEl.dataset && activeEl.dataset.schedulePinId
        ? activeEl.dataset.schedulePinId
        : null;
    for (const input of container.querySelectorAll("input[data-schedule-pin-id]")) {
      if (input.value) preservedPins.set(input.dataset.schedulePinId, input.value);
    }
    container.textContent = "";
    if (rules.length === 0) {
      const empty = document.createElement("div");
      empty.className = "empty-state";
      empty.textContent = d.schedEmpty;
      container.append(empty);
      return;
    }

    const tokenLabels = new Map(
      ((appState && appState.tokens) || []).map((tok) => [tok.id, tok.display_label || tok.muse_name || tok.note || tok.id]),
    );

    for (const rule of rules) {
      const row = document.createElement("div");
      row.className = "folder-row";

      const left = document.createElement("div");
      left.className = "folder-row-left";

      const top = document.createElement("div");
      top.className = "folder-row-inline";
      const primary = document.createElement("span");
      primary.className = "folder-row-primary";
      primary.textContent = rule.label || tokenLabels.get(rule.token_id) || rule.token_id;
      const tierPill = document.createElement("span");
      tierPill.className = rule.tier === "full" ? "pill pill-risk-high" : "pill pill-outline-warn";
      tierPill.textContent = rule.tier === "full" ? d.tierFullShort : d.tierSandboxShort;
      top.append(primary, tierPill);

      const statusLabel =
        rule.status === "paused_user"
          ? d.schedStatusPaused
          : rule.status === "paused_idle"
            ? d.schedStatusIdle
            : rule.status === "paused_grant_changed"
              ? d.schedStatusGrantChanged
              : rule.status === "completed_once"
                ? d.schedStatusDone
                : null;
      if (statusLabel) {
        const stPill = document.createElement("span");
        stPill.className = "pill pill-outline";
        stPill.textContent = statusLabel;
        top.append(stPill);
      } else if (rule.skip_next_start_ms) {
        const skipPill = document.createElement("span");
        skipPill.className = "pill pill-outline";
        skipPill.textContent = d.schedStatusSkipped;
        top.append(skipPill);
      }

      const meta = document.createElement("div");
      meta.className = "meta-line";
      const tokName = tokenLabels.get(rule.token_id);
      meta.textContent = rule.label && tokName
        ? `${tokName} · ${formatSchedulePattern(rule)}`
        : formatSchedulePattern(rule);

      left.append(top, meta);
      row.append(left);

      if (rule.status === "enabled") {
        const actions = document.createElement("div");
        actions.className = "schedule-alert-actions";
        if (!rule.skip_next_start_ms) {
          const skipBtn = document.createElement("button");
          skipBtn.type = "button";
          skipBtn.className = "btn btn-outline btn-sm";
          skipBtn.textContent = d.schedBtnSkip;
          skipBtn.addEventListener("click", () => void handleScheduleAction(rule.id, "skip-next", skipBtn));
          actions.append(skipBtn);
        }
        const pauseBtn = document.createElement("button");
        pauseBtn.type = "button";
        pauseBtn.className = "btn btn-ghost btn-sm";
        pauseBtn.textContent = d.schedBtnPause;
        pauseBtn.addEventListener("click", () => void handleScheduleAction(rule.id, "pause", pauseBtn));
        actions.append(pauseBtn);
        row.append(actions);
      } else if (rule.status === "paused_user" && rule.paused_remotely) {
        const actions = document.createElement("div");
        actions.className = "schedule-alert-actions";
        const needsConfiguredPin = rule.tier === "full" && !(appState && appState.has_pin);
        let pinInput = null;
        if (appState && appState.has_pin) {
          pinInput = document.createElement("input");
          pinInput.type = "password";
          pinInput.className = "input";
          pinInput.style.width = "136px";
          pinInput.style.height = "30px";
          pinInput.style.fontSize = "12px";
          pinInput.placeholder = d.pinPlaceholder;
          pinInput.autocomplete = "off";
          pinInput.dataset.schedulePinId = rule.id;
          if (preservedPins.has(rule.id)) pinInput.value = preservedPins.get(rule.id);
          actions.append(pinInput);
        }
        const resumeBtn = document.createElement("button");
        resumeBtn.type = "button";
        resumeBtn.className = "btn btn-outline btn-sm";
        resumeBtn.textContent = d.schedBtnResume;
        if (needsConfiguredPin) {
          resumeBtn.disabled = true;
          resumeBtn.title = d.errPinMissing || "";
        }
        const doResume = () =>
          void handleScheduleAction(rule.id, "resume", resumeBtn, undefined, pinInput ? pinInput.value : undefined);
        resumeBtn.addEventListener("click", doResume);
        if (pinInput) {
          pinInput.addEventListener("keydown", (ev) => {
            if (ev.key === "Enter") {
              ev.preventDefault();
              doResume();
            }
          });
        }
        actions.append(resumeBtn);
        row.append(actions);
      }
      container.append(row);
    }
    if (focusedPinId) {
      for (const input of container.querySelectorAll("input[data-schedule-pin-id]")) {
        if (input.dataset.schedulePinId === focusedPinId) {
          input.focus();
          break;
        }
      }
    }
  }

  async function handleScheduleAction(ruleId, action, btn, expectedStartAtMs, pin) {
    if (btn) btn.disabled = true;
    try {
      let body = {};
      if (action === "skip-next" && typeof expectedStartAtMs === "number") {
        body = { expected_start_at_ms: expectedStartAtMs };
      } else if (action === "resume" && pin) {
        body = { pin: pin };
      }
      await apiPost(`/approval/api/scheduled-grants/${encodeURIComponent(ruleId)}/${action}`, body);
      await refreshStateNow();
      const d = t();
      showToast(
        action === "skip-next"
          ? d.schedToastSkipped
          : action === "resume"
            ? d.schedToastResumed
            : d.schedToastPaused,
      );
    } catch (err) {
      if (btn) btn.disabled = false;
      showToast(errorMessage(err && err.code));
    }
  }

  async function handleEmergencyStopSchedules(btn) {
    if (emergencyStopping) return;
    emergencyStopping = true;
    if (btn) btn.disabled = true;
    try {
      await apiPost("/approval/api/scheduled-grants/emergency-stop", { abort_running: false });
      await refreshStateNow();
      showToast(t().schedToastStopped);
    } catch (err) {
      showToast(errorMessage(err && err.code));
    } finally {
      emergencyStopping = false;
      renderScheduledGrants();
    }
  }

  function renderPendingTaskReviews() {
    const d = t();
    const list = (appState && appState.pending_task_reviews) || [];
    const section = $("task-review-section");
    const container = $("task-review-list");

    if (list.length === 0) {
      container.textContent = "";
      section.classList.add("hidden");
      return;
    }

    section.classList.remove("hidden");
    $("task-review-title").textContent = `${d.taskReviewTitle}（${list.length}）`;
    const needsPin = Boolean(appState && appState.has_pin);
    const existingCards = new Map();
    container.querySelectorAll("article.approval-card[data-review-key]").forEach((el) => {
      if (el.dataset.reviewKey) existingCards.set(el.dataset.reviewKey, el);
    });
    const nextKeys = new Set();
    const orderedCards = [];

    const runId = (appState && appState.run_id != null) ? String(appState.run_id) : "";
    for (const item of list) {
      const reviewSeq = typeof item.review_seq === "number" ? item.review_seq : 0;
      const reviewKey = `${runId}:${item.task_id}:${reviewSeq}:${needsPin ? "pin" : "nopin"}:${lang}`;
      nextKeys.add(reviewKey);
      const reused = existingCards.get(reviewKey);
      if (reused) {
        orderedCards.push(reused);
        continue;
      }

      const card = document.createElement("article");
      card.className = "approval-card";
      card.dataset.reviewKey = reviewKey;

      const metaRow = document.createElement("div");
      metaRow.className = "approval-meta-row";

      const metaLeft = document.createElement("div");
      metaLeft.className = "approval-meta-left";
      const whoCol = document.createElement("div");
      whoCol.className = "meta-col";
      const whoLbl = document.createElement("span");
      whoLbl.className = "meta-label";
      whoLbl.textContent = d.museLabel;
      const whoVal = document.createElement("span");
      whoVal.className = "meta-value";
      const worker = formatTargetWorkerLabel(item.worker_label) || item.worker_label || "";
      whoVal.textContent = worker ? `${item.token_label || "Muse"} → ${worker}` : (item.token_label || "Muse");
      whoCol.append(whoLbl, whoVal);

      const cwdCol = document.createElement("div");
      cwdCol.className = "meta-col";
      const cwdLbl = document.createElement("span");
      cwdLbl.className = "meta-label";
      cwdLbl.textContent = d.cwdLabel;
      const cwdVal = document.createElement("span");
      cwdVal.className = "meta-value";
      cwdVal.textContent = item.cwd ? `${item.root}/${item.cwd}` : item.root;
      cwdCol.append(cwdLbl, cwdVal);
      metaLeft.append(whoCol, cwdCol);

      const badge = document.createElement("span");
      badge.className = item.kind === "plan" ? "pill pill-risk-medium" : "pill pill-outline-warn";
      badge.textContent = item.kind === "plan" ? d.taskReviewPlanBadge : d.taskReviewResultBadge;
      metaRow.append(metaLeft, badge);
      card.append(metaRow);

      const cmdBlock = document.createElement("div");
      cmdBlock.className = "approval-cmd-block";
      const titleLbl = document.createElement("span");
      titleLbl.className = "meta-label";
      titleLbl.textContent = item.title;
      const box = document.createElement("div");
      box.className = "cmd-box";
      const pre = document.createElement("pre");
      pre.className = "cmd-text";
      pre.textContent = item.summary || "";
      box.append(pre);
      cmdBlock.append(titleLbl, box);

      const tags = document.createElement("div");
      tags.className = "approval-tags";
      if ((item.changed_files_count || 0) > 0) {
        const filesPill = document.createElement("span");
        filesPill.className = "pill pill-outline";
        filesPill.textContent = d.taskReviewFilesCount.replace("{0}", String(item.changed_files_count));
        tags.append(filesPill);
      }
      if (item.server_finalized_commit) {
        const p = document.createElement("span");
        p.className = "pill pill-outline";
        p.textContent = d.taskReviewCommittedBadge;
        tags.append(p);
      } else if (item.has_uncommitted_changes) {
        const p = document.createElement("span");
        p.className = "pill pill-outline-warn";
        p.textContent = d.taskReviewUncommittedBadge;
        tags.append(p);
      }
      for (const w of item.warnings || []) {
        const wp = document.createElement("span");
        wp.className = "pill pill-risk-high";
        wp.textContent = w;
        tags.append(wp);
      }
      if (tags.childNodes.length > 0) cmdBlock.append(tags);

      if (Array.isArray(item.items) && item.items.length > 0) {
        const files = document.createElement("div");
        files.className = "review-file-list";
        for (const f of item.items) {
          const fp = document.createElement("span");
          fp.className = "item-mono";
          fp.textContent = f;
          files.append(fp);
        }
        cmdBlock.append(files);
      }
      card.append(cmdBlock);

      const noteInput = document.createElement("input");
      noteInput.type = "text";
      noteInput.className = "input review-note-input";
      noteInput.placeholder = d.taskReviewNotePlaceholder;
      noteInput.dataset.reviewNoteId = `${item.task_id}:${reviewSeq}`;
      card.append(noteInput);

      let pinInput = null;
      if (needsPin) {
        const pinRow = document.createElement("div");
        pinRow.className = "approval-pin-row";
        pinInput = document.createElement("input");
        pinInput.type = "password";
        pinInput.className = "input";
        pinInput.placeholder = d.pinPlaceholder;
        pinInput.autocomplete = "off";
        pinInput.dataset.reviewPinId = `${item.task_id}:${reviewSeq}`;
        pinRow.append(pinInput);
        card.append(pinRow);
      }

      const actions = document.createElement("div");
      actions.className = "approval-actions";

      const negativeAction = item.kind === "plan" ? "reject_plan" : "request_revision";
      const positiveAction = item.kind === "plan" ? "approve_plan" : "accept";

      const negBtn = document.createElement("button");
      negBtn.type = "button";
      negBtn.className = "btn btn-outline";
      negBtn.textContent = item.kind === "plan" ? d.taskReviewBtnRejectPlan : d.taskReviewBtnRevision;
      negBtn.addEventListener("click", () => {
        if (!noteInput.value || !noteInput.value.trim()) {
          noteInput.focus();
          showToast(t().taskReviewNoteRequired);
          return;
        }
        void handleDecideTaskReview(
          item.task_id,
          negativeAction,
          noteInput.value,
          pinInput ? pinInput.value : null,
          reviewSeq,
          card,
        );
      });

      const posBtn = document.createElement("button");
      posBtn.type = "button";
      posBtn.className = "btn btn-primary";
      posBtn.textContent = item.kind === "plan" ? d.taskReviewBtnApprovePlan : d.taskReviewBtnAccept;
      posBtn.addEventListener("click", () =>
        void handleDecideTaskReview(
          item.task_id,
          positiveAction,
          noteInput.value,
          pinInput ? pinInput.value : null,
          reviewSeq,
          card,
        ),
      );

      actions.append(negBtn, posBtn);
      card.append(actions);
      orderedCards.push(card);
    }

    existingCards.forEach((el, key) => {
      if (!nextKeys.has(key) && el.parentNode === container) {
        container.removeChild(el);
      }
    });
    for (let i = 0; i < orderedCards.length; i += 1) {
      const card = orderedCards[i];
      if (container.children[i] !== card) {
        container.insertBefore(card, container.children[i] || null);
      }
    }
  }

  async function handleDecideTaskReview(taskId, action, message, pin, expectedReviewSeq, cardEl) {
    const buttons = cardEl.querySelectorAll("button");
    buttons.forEach((b) => (b.disabled = true));
    try {
      const res = await apiPost(`/approval/api/task-reviews/${encodeURIComponent(taskId)}/decide`, {
        action,
        message: message && message.trim() ? message.trim() : undefined,
        pin: pin || undefined,
        expected_review_seq: expectedReviewSeq,
      });
      if (res.state) applyState(res.state);
      showToast(t().taskReviewToastDone);
    } catch (err) {
      buttons.forEach((b) => (b.disabled = false));
      if (err && err.data && err.data.state) applyState(err.data.state);
      showToast(errorMessage(err && err.code));
    }
  }

  function formatTargetWorkerLabel(raw) {
    if (!raw || typeof raw !== "string") return "";
    switch (raw.toLowerCase()) {
      case "claude":
        return "Claude Code";
      case "codex":
        return "Codex";
      case "antigravity":
        return "Antigravity";
      case "cursor":
        return "Cursor";
      case "workbuddy":
        return "WorkBuddy";
      case "codebuddy":
        return "CodeBuddy";
      case "dsh":
        return "DeepSeek Harness";
      case "omp":
        return "omp";
      case "opencode":
        return "OpenCode";
      case "windsurf":
        return "Windsurf";
      case "cline":
        return "Cline";
      default:
        return "";
    }
  }

  function renderPendingTasks() {
    const d = t();
    const list = (appState && appState.pending_task_approvals) || [];
    const section = $("task-pending-section");
    const container = $("task-pending-list");
    const preservedPins = new Map();
    let focusedTaskPinId = null;
    container.querySelectorAll("input[data-task-pin-id]").forEach((input) => {
      const tid = input.dataset.taskPinId;
      if (tid && input.value) preservedPins.set(tid, input.value);
      if (tid && document.activeElement === input) focusedTaskPinId = tid;
    });
    container.textContent = "";

    if (list.length === 0) {
      section.classList.add("hidden");
      return;
    }

    section.classList.remove("hidden");
    $("task-pending-title").textContent = `${d.taskPendingTitle}（${list.length}）`;
    const nowMs = serverTime();

    for (const item of list) {
      const card = document.createElement("article");
      card.className = "approval-card";

      const metaRow = document.createElement("div");
      metaRow.className = "approval-meta-row";

      const metaLeft = document.createElement("div");
      metaLeft.className = "approval-meta-left";

      const isReverseHandoff = item.direction === "agent_to_muse";
      const museCol = document.createElement("div");
      museCol.className = "meta-col";
      const museLbl = document.createElement("span");
      museLbl.className = "meta-label";
      museLbl.textContent = isReverseHandoff ? d.taskHandoffLabel : d.museLabel;
      const museVal = document.createElement("span");
      museVal.className = "meta-value";
      if (isReverseHandoff) {
        const fromLabel = (item.from && item.from.label) || "Agent";
        const toLabel = (item.to && item.to.label) || item.token_label || "Muse";
        museVal.textContent = `${fromLabel} → ${toLabel}`;
      } else {
        const targetLabel = formatTargetWorkerLabel(item.effective_target_worker || item.target_worker);
        const originLabel = item.token_label || "Muse";
        museVal.textContent = targetLabel ? `${originLabel} → ${targetLabel}` : originLabel;
      }
      museCol.append(museLbl, museVal);

      const cwdCol = document.createElement("div");
      cwdCol.className = "meta-col";
      const cwdLbl = document.createElement("span");
      cwdLbl.className = "meta-label";
      cwdLbl.textContent = d.cwdLabel;
      const cwdVal = document.createElement("span");
      cwdVal.className = "meta-value";
      cwdVal.textContent = item.cwd ? `${item.root}/${item.cwd}` : item.root;
      cwdCol.append(cwdLbl, cwdVal);

      metaLeft.append(museCol, cwdCol);

      const expiresAtMs = nowMs + Math.max(0, Number(item.expires_in_sec || 0)) * 1000;
      const countdown = document.createElement("span");
      countdown.className = "countdown-chip";
      const countdownText = document.createElement("span");
      countdownText.dataset.expiresAt = String(expiresAtMs);
      countdownText.dataset.prefix = d.expiresIn;
      countdownText.textContent = `${d.expiresIn} ${formatDuration(expiresAtMs - nowMs, false)}`;
      countdown.append(createClockIcon(), countdownText);

      metaRow.append(metaLeft, countdown);
      card.append(metaRow);

      const cmdBlock = document.createElement("div");
      cmdBlock.className = "approval-cmd-block";

      const cmdGroup = document.createElement("div");
      cmdGroup.className = "approval-cmd-group";
      const goalLbl = document.createElement("span");
      goalLbl.className = "meta-label";
      goalLbl.textContent = `${d.taskGoalLabel} · ${item.title}`;

      const goalBox = document.createElement("div");
      goalBox.className = "cmd-box";
      const goalText = document.createElement("pre");
      goalText.className = "cmd-text";
      goalText.textContent = item.goal;
      goalBox.append(goalText);
      cmdGroup.append(goalLbl, goalBox);
      cmdBlock.append(cmdGroup);

      const tagsRow = document.createElement("div");
      tagsRow.className = "approval-tags";

      const wsPill = document.createElement("span");
      wsPill.className = "pill pill-outline";
      wsPill.textContent =
        item.workspace_mode === "managed_worktree"
          ? d.taskWorkspaceCopy
          : item.workspace_mode === "external_worktree"
            ? d.taskWorkspaceExternal
            : d.taskWorkspaceInplace;
      tagsRow.append(wsPill);

      if (item.require_plan_review) {
        const planPill = document.createElement("span");
        planPill.className = "pill pill-risk-medium";
        planPill.textContent = d.taskPlanFirst;
        tagsRow.append(planPill);
      }

      const critPill = document.createElement("span");
      critPill.className = "pill pill-outline";
      critPill.textContent = d.taskCriteriaCount.replace("{0}", String(item.acceptance_count || 0));
      tagsRow.append(critPill);

      const boundPill = document.createElement("span");
      boundPill.className = "pill pill-outline";
      boundPill.textContent = d.taskBoundaryCount.replace("{0}", String(item.out_of_scope_count || 0));
      tagsRow.append(boundPill);

      cmdBlock.append(tagsRow);
      card.append(cmdBlock);

      const needsPin = Boolean(appState && appState.has_pin);
      let pinInput = null;
      if (needsPin) {
        const pinRow = document.createElement("div");
        pinRow.className = "approval-pin-row";
        pinInput = document.createElement("input");
        pinInput.type = "password";
        pinInput.className = "input";
        pinInput.placeholder = d.pinPlaceholder;
        pinInput.autocomplete = "off";
        pinInput.dataset.taskPinId = item.task_id;
        if (preservedPins.has(item.task_id)) {
          pinInput.value = preservedPins.get(item.task_id);
        }
        pinRow.append(pinInput);
        card.append(pinRow);
      }

      const actions = document.createElement("div");
      actions.className = "approval-actions";

      const denyBtn = document.createElement("button");
      denyBtn.type = "button";
      denyBtn.className = "btn btn-outline";
      denyBtn.textContent = d.btnDeny;
      denyBtn.addEventListener("click", () => handleDecideTask(item.task_id, "deny", null, card, isReverseHandoff));
      actions.append(denyBtn);

      const approveBtn = document.createElement("button");
      approveBtn.type = "button";
      approveBtn.className = "btn btn-primary";
      approveBtn.textContent = isReverseHandoff ? d.taskBtnApproveSend : d.taskBtnApprove;
      approveBtn.addEventListener("click", () =>
        handleDecideTask(item.task_id, "approve", pinInput ? pinInput.value : null, card, isReverseHandoff)
      );
      actions.append(approveBtn);

      card.append(actions);
      container.append(card);
      if (pinInput && focusedTaskPinId === item.task_id) {
        pinInput.focus();
      }
    }
  }

  function renderPending() {
    const d = t();
    const list = (appState && appState.pending_approvals) || [];
    $("pending-title").textContent = `${d.pendingTitle}（${list.length}）`;

    const container = $("pending-list");
    const preservedPins = new Map();
    let focusedPinId = null;
    container.querySelectorAll("input[data-approval-pin-id]").forEach((input) => {
      const aid = input.dataset.approvalPinId;
      if (aid && input.value) preservedPins.set(aid, input.value);
      if (aid && document.activeElement === input) focusedPinId = aid;
    });
    container.textContent = "";
    if (list.length === 0) {
      const empty = document.createElement("div");
      empty.className = "empty-state";
      empty.textContent = d.pendingEmpty;
      container.append(empty);
      return;
    }

    for (const item of list) {
      const card = document.createElement("article");
      card.className = "approval-card";

      // Top metadata row: Muse + Working Dir + Countdown
      const metaRow = document.createElement("div");
      metaRow.className = "approval-meta-row";

      const metaLeft = document.createElement("div");
      metaLeft.className = "approval-meta-left";

      const museCol = document.createElement("div");
      museCol.className = "meta-col";
      const museLbl = document.createElement("span");
      museLbl.className = "meta-label";
      museLbl.textContent = d.museLabel;
      const museVal = document.createElement("span");
      museVal.className = "meta-value";
      museVal.textContent = approvalTokenLabel(item);
      museCol.append(museLbl, museVal);

      const cwdCol = document.createElement("div");
      cwdCol.className = "meta-col";
      const cwdLbl = document.createElement("span");
      cwdLbl.className = "meta-label";
      cwdLbl.textContent = d.cwdLabel;
      const cwdVal = document.createElement("span");
      cwdVal.className = "meta-value";
      cwdVal.textContent = item.workspace_path;
      cwdCol.append(cwdLbl, cwdVal);

      metaLeft.append(museCol, cwdCol);

      const countdown = document.createElement("span");
      countdown.className = "countdown-chip";
      const countdownText = document.createElement("span");
      countdownText.dataset.expiresAt = String(item.expires_at_ms);
      countdownText.dataset.prefix = d.expiresIn;
      countdownText.textContent = `${d.expiresIn} ${formatDuration(item.expires_at_ms - serverTime(), false)}`;
      countdown.append(createClockIcon(), countdownText);

      metaRow.append(metaLeft, countdown);
      card.append(metaRow);

      // Command box + tags
      const cmdBlock = document.createElement("div");
      cmdBlock.className = "approval-cmd-block";

      const cmdGroup = document.createElement("div");
      cmdGroup.className = "approval-cmd-group";
      const cmdLbl = document.createElement("span");
      cmdLbl.className = "meta-label";
      cmdLbl.textContent = d.cmdLabel;

      const cmdBox = document.createElement("div");
      cmdBox.className = "cmd-box";
      const cmdText = document.createElement("pre");
      cmdText.className = "cmd-text";
      cmdText.textContent = item.command;

      const copyBtn = document.createElement("button");
      copyBtn.type = "button";
      copyBtn.className = "icon-btn";
      copyBtn.append(createCopyIcon());
      copyBtn.addEventListener("click", async () => {
        try {
          await navigator.clipboard.writeText(item.command);
          copyBtn.textContent = "";
          copyBtn.append(createCheckIcon());
          showToast(d.copiedCmd);
          setTimeout(() => {
            copyBtn.textContent = "";
            copyBtn.append(createCopyIcon());
          }, 1800);
        } catch (_) {
          showToast(d.copyFailed);
        }
      });

      cmdBox.append(cmdText, copyBtn);
      cmdGroup.append(cmdLbl, cmdBox);
      cmdBlock.append(cmdGroup);

      // Risk tags row
      const tagsRow = document.createElement("div");
      tagsRow.className = "approval-tags";

      const riskPill = document.createElement("span");
      riskPill.className = `pill ${
        item.tier === "always" ? "pill-risk-high" : item.tier === "session" ? "pill-risk-medium" : "pill-outline"
      }`;
      riskPill.textContent = item.tier === "always" ? d.riskAlways : item.tier === "session" ? d.riskSession : d.riskAuto;
      tagsRow.append(riskPill);

      const sandboxPill = document.createElement("span");
      sandboxPill.className = `pill ${item.sandboxed ? "pill-outline" : "pill-risk-high"}`;
      sandboxPill.textContent = item.sandboxed ? d.tagSandboxed : d.tagUnsandboxed;
      tagsRow.append(sandboxPill);

      const modePill = document.createElement("span");
      modePill.className = "pill pill-outline";
      modePill.textContent = modeLabel(item.mode);
      tagsRow.append(modePill);

      if (item.risk_tags && item.risk_tags.length > 0) {
        for (const tag of item.risk_tags) {
          const badge = document.createElement("span");
          badge.className = "pill pill-outline";
          badge.textContent = (d.tags && d.tags[tag]) || tag;
          tagsRow.append(badge);
        }
      }
      cmdBlock.append(tagsRow);
      card.append(cmdBlock);

      // Optional right-aligned PIN input
      const needsPin = Boolean(appState.has_pin && (item.tier === "always" || !item.sandboxed));
      let pinInput = null;
      if (needsPin) {
        const pinRow = document.createElement("div");
        pinRow.className = "approval-pin-row";
        pinInput = document.createElement("input");
        pinInput.type = "password";
        pinInput.className = "input";
        pinInput.placeholder = d.pinPlaceholder;
        pinInput.autocomplete = "off";
        pinInput.dataset.approvalPinId = item.id;
        if (preservedPins.has(item.id)) {
          pinInput.value = preservedPins.get(item.id);
        }
        pinRow.append(pinInput);
        card.append(pinRow);
      }

      // Right-aligned action footer
      const actions = document.createElement("div");
      actions.className = "approval-actions";

      const denyBtn = document.createElement("button");
      denyBtn.type = "button";
      denyBtn.className = "btn btn-outline";
      denyBtn.textContent = d.btnDeny;
      denyBtn.addEventListener("click", () => handleDecide(item.id, "deny", null, card));
      actions.append(denyBtn);

      if (item.allow_session) {
        const sessBtn = document.createElement("button");
        sessBtn.type = "button";
        sessBtn.className = "btn btn-outline";
        sessBtn.textContent = d.btnAllowSession;
        sessBtn.addEventListener("click", () =>
          handleDecide(item.id, "allow_session", pinInput ? pinInput.value : null, card)
        );
        actions.append(sessBtn);
      }

      const onceBtn = document.createElement("button");
      onceBtn.type = "button";
      onceBtn.className = "btn btn-primary";
      onceBtn.textContent = d.btnAllowOnce;
      onceBtn.addEventListener("click", () =>
        handleDecide(item.id, "allow_once", pinInput ? pinInput.value : null, card)
      );
      actions.append(onceBtn);

      card.append(actions);
      container.append(card);
      if (pinInput && focusedPinId === item.id) {
        pinInput.focus();
      }
    }
  }

  function renderTimedGrants() {
    const d = t();
    const list = (appState && appState.timed_grants) || [];
    const container = $("timed-list");
    container.textContent = "";

    const sw = $("timed-switch");
    const execTokens = ((appState && appState.tokens) || []).filter((tok) => tok.enabled && tok.effective_exec);
    const hasExecTokens = execTokens.length > 0;
    const hasActive = list.length > 0;
    sw.setAttribute("aria-checked", hasActive ? "true" : "false");
    sw.disabled = !hasActive && (!appState || !appState.exec_enabled || !hasExecTokens);

    const activeIds = new Set(list.map((g) => g.token_id));
    const hasRemainingUngranted = hasActive && execTokens.some((tok) => !activeIds.has(tok.id));
    $("timed-add-row").classList.toggle("hidden", !hasRemainingUngranted);
    $("timed-add-btn").textContent = d.timedAddOther;

    if (!hasActive) {
      if (!$("revoke-modal-backdrop").classList.contains("hidden")) {
        closeRevokeModal();
      }
      return;
    }

    for (const g of list) {
      const row = document.createElement("div");
      row.className = "folder-row";

      const left = document.createElement("div");
      left.className = "folder-row-inline";

      const label = document.createElement("span");
      label.className = "folder-row-primary";
      label.textContent = g.token_label;

      const tierText = document.createElement("span");
      tierText.className = "folder-row-meta";
      tierText.textContent = g.tier === "full" ? d.tierFullShort : d.tierSandboxShort;

      const dot = document.createElement("span");
      dot.className = "folder-row-meta";
      dot.textContent = "·";

      const timer = document.createElement("span");
      timer.className = "folder-row-meta";
      timer.dataset.expiresAt = String(g.expires_at_ms);
      timer.dataset.forceHours = "1";
      timer.dataset.prefix = d.expiresIn;
      timer.textContent = `${d.expiresIn} ${formatDuration(g.expires_at_ms - serverTime(), true)}`;

      left.append(label, tierText, dot, timer);

      if ((g.running_jobs || 0) > 0) {
        const runChip = document.createElement("span");
        runChip.className = "status-chip status-chip-running";
        runChip.textContent = d.timedRunningBadge.replace("{0}", String(g.running_jobs));
        left.append(runChip);
      }

      const actions = document.createElement("div");
      actions.style.display = "flex";
      actions.style.alignItems = "center";
      actions.style.gap = "8px";
      actions.style.flexShrink = "0";

      if (appState && appState.exec_enabled && execTokens.some((tok) => tok.id === g.token_id)) {
        const adjustBtn = document.createElement("button");
        adjustBtn.type = "button";
        adjustBtn.className = "btn btn-outline btn-sm";
        adjustBtn.dataset.adjustTokenId = g.token_id;
        adjustBtn.textContent = d.btnAdjust;
        adjustBtn.addEventListener("click", () => openTimedModal(g.token_id, g.tier));
        actions.append(adjustBtn);
      }

      const revokeBtn = document.createElement("button");
      revokeBtn.type = "button";
      revokeBtn.className = "btn btn-ghost btn-sm";
      revokeBtn.textContent = d.btnRevoke;
      revokeBtn.addEventListener("click", () => {
        if ((g.running_jobs || 0) > 0 || (g.active_sessions || 0) > 0) {
          openRevokeModal([g.grant_id]);
        } else {
          void handleRevokeTimed([g.grant_id], false, false, revokeBtn);
        }
      });

      actions.append(revokeBtn);
      row.append(left, actions);
      container.append(row);
    }

    if (!$("revoke-modal-backdrop").classList.contains("hidden")) {
      renderRevokeModal();
    }
  }

  function renderSessions() {
    const d = t();
    const list = (appState && appState.sessions) || [];
    const btn = $("revoke-sessions-btn");
    btn.classList.toggle("hidden", list.length === 0);

    const container = $("sessions-list");
    const pager = $("sessions-pagination");
    container.textContent = "";
    if (pager) pager.textContent = "";
    if (list.length === 0) {
      if (pager) pager.classList.add("hidden");
      const empty = document.createElement("div");
      empty.className = "empty-state";
      empty.textContent = d.sessionsEmpty;
      container.append(empty);
      return;
    }

    const totalPages = Math.max(1, Math.ceil(list.length / SESSIONS_PAGE_SIZE));
    if (sessionsPage > totalPages) sessionsPage = totalPages;
    if (sessionsPage < 1) sessionsPage = 1;
    const start = (sessionsPage - 1) * SESSIONS_PAGE_SIZE;
    const pageItems = list.slice(start, start + SESSIONS_PAGE_SIZE);

    for (const s of pageItems) {
      const row = document.createElement("div");
      row.className = "folder-row";

      const left = document.createElement("div");
      left.className = "folder-row-left";

      const top = document.createElement("div");
      top.className = "folder-row-inline";
      const title = document.createElement("span");
      title.className = "folder-row-primary";
      title.textContent = s.token_label;
      if (s.expired) {
        const expBadge = document.createElement("span");
        expBadge.className = "pill pill-outline";
        expBadge.textContent = d.sessionExpired;
        top.append(title, expBadge);
      } else {
        const timer = document.createElement("span");
        timer.className = "folder-row-meta";
        timer.dataset.expiresAt = String(s.expires_at_ms);
        timer.dataset.forceHours = "1";
        timer.textContent = formatDuration(s.expires_at_ms - serverTime(), true);
        top.append(title, timer);
      }

      const path = document.createElement("div");
      path.className = "item-mono";
      path.textContent = s.workspace_path;

      left.append(top, path);

      const revokeBtn = document.createElement("button");
      revokeBtn.type = "button";
      revokeBtn.className = "btn btn-ghost btn-sm";
      revokeBtn.textContent = s.expired ? d.btnDismiss : d.btnRevoke;
      revokeBtn.addEventListener("click", () => handleRevokeSessions(s.token_id, s.workspace_path));

      row.append(left, revokeBtn);
      container.append(row);
    }

    if (pager) {
      if (totalPages <= 1) {
        pager.classList.add("hidden");
      } else {
        pager.classList.remove("hidden");
        const controls = document.createElement("div");
        controls.className = "pagination-controls";

        const prevBtn = document.createElement("button");
        prevBtn.type = "button";
        prevBtn.className = "page-btn";
        prevBtn.textContent = d.pagePrev;
        prevBtn.disabled = sessionsPage <= 1;
        prevBtn.addEventListener("click", () => {
          if (sessionsPage > 1) {
            sessionsPage -= 1;
            renderSessions();
          }
        });
        controls.append(prevBtn);

        for (let p = 1; p <= totalPages; p += 1) {
          const numBtn = document.createElement("button");
          numBtn.type = "button";
          numBtn.className = `page-btn${p === sessionsPage ? " is-active" : ""}`;
          numBtn.textContent = String(p);
          if (p === sessionsPage) {
            numBtn.setAttribute("aria-current", "page");
          }
          numBtn.addEventListener("click", () => {
            if (sessionsPage !== p) {
              sessionsPage = p;
              renderSessions();
            }
          });
          controls.append(numBtn);
        }

        const nextBtn = document.createElement("button");
        nextBtn.type = "button";
        nextBtn.className = "page-btn";
        nextBtn.textContent = d.pageNext;
        nextBtn.disabled = sessionsPage >= totalPages;
        nextBtn.addEventListener("click", () => {
          if (sessionsPage < totalPages) {
            sessionsPage += 1;
            renderSessions();
          }
        });
        controls.append(nextBtn);

        const summary = document.createElement("span");
        summary.className = "pagination-summary";
        summary.textContent = d.pageSummary
          .replace("{0}", String(sessionsPage))
          .replace("{1}", String(totalPages))
          .replace("{2}", String(list.length));

        pager.append(controls, summary);
      }
    }
  }

  function renderTokens() {
    const d = t();
    const list = (appState && appState.tokens) || [];
    const container = $("tokens-list");
    container.textContent = "";
    if (list.length === 0) {
      const empty = document.createElement("div");
      empty.className = "empty-state";
      empty.textContent = d.tokensEmpty;
      container.append(empty);
      return;
    }

    for (const tok of list) {
      const row = document.createElement("div");
      row.className = "folder-row";

      const left = document.createElement("div");
      left.className = "folder-row-inline";
      const title = document.createElement("span");
      title.className = "folder-row-primary";
      title.textContent = tok.display_name;
      const hint = document.createElement("span");
      hint.className = "folder-row-meta";
      hint.textContent = tok.token_hint;
      left.append(title, hint);

      row.append(left);

      if (tok.enabled) {
        const disBtn = document.createElement("button");
        disBtn.type = "button";
        disBtn.className = "btn btn-ghost-danger btn-sm";
        disBtn.textContent = d.btnDisableToken;
        disBtn.addEventListener("click", () => handleDisableToken(tok.id));
        row.append(disBtn);
      } else {
        const disabledLbl = document.createElement("span");
        disabledLbl.className = "status-text-muted";
        disabledLbl.textContent = d.tokenDisabled;
        row.append(disabledLbl);
      }

      container.append(row);
    }
  }

  function renderRecent() {
    const d = t();
    const list = (appState && appState.recent_execs) || [];
    const container = $("recent-list");
    const pager = $("recent-pagination");
    container.textContent = "";
    if (pager) pager.textContent = "";
    if (list.length === 0) {
      if (pager) pager.classList.add("hidden");
      const empty = document.createElement("div");
      empty.className = "empty-state";
      empty.textContent = d.recentEmpty;
      container.append(empty);
      return;
    }

    const totalPages = Math.max(1, Math.ceil(list.length / RECENT_PAGE_SIZE));
    if (recentPage > totalPages) recentPage = totalPages;
    if (recentPage < 1) recentPage = 1;
    const start = (recentPage - 1) * RECENT_PAGE_SIZE;
    const pageItems = list.slice(start, start + RECENT_PAGE_SIZE);

    for (const item of pageItems) {
      const row = document.createElement("div");
      row.className = "recent-row";

      const head = document.createElement("div");
      head.className = "recent-head";
      const title = document.createElement("span");
      title.className = "item-title";
      title.textContent = item.token_label;

      const pill = document.createElement("span");
      const nonzeroExit =
        item.status === "completed" && item.exit_code != null && item.exit_code !== 0;
      const ok = item.status === "completed" && !nonzeroExit;
      const bad =
        nonzeroExit ||
        item.status === "failed" ||
        item.status === "denied" ||
        item.status === "timed_out" ||
        item.status === "expired";
      pill.className = `pill ${ok ? "pill-ok" : bad ? "pill-danger" : "pill-warn"}`;
      const stKey = nonzeroExit ? "exited_nonzero" : item.status;
      const stText = (d.statuses && d.statuses[stKey]) || item.status;
      pill.textContent = item.exit_code != null ? `${stText} (${item.exit_code})` : stText;
      head.append(title, pill);

      const cmd = document.createElement("div");
      cmd.className = "item-mono";
      cmd.textContent = item.command;

      const meta = document.createElement("div");
      meta.className = "meta-line";
      const parts = [item.workspace_path];
      if (item.actor) parts.push(item.actor);
      meta.textContent = parts.join(" · ");

      row.append(head, cmd, meta);
      container.append(row);
    }

    if (pager) {
      if (totalPages <= 1) {
        pager.classList.add("hidden");
      } else {
        pager.classList.remove("hidden");
        const controls = document.createElement("div");
        controls.className = "pagination-controls";

        const prevBtn = document.createElement("button");
        prevBtn.type = "button";
        prevBtn.className = "page-btn";
        prevBtn.textContent = d.pagePrev;
        prevBtn.disabled = recentPage <= 1;
        prevBtn.addEventListener("click", () => {
          if (recentPage > 1) {
            recentPage -= 1;
            renderRecent();
          }
        });
        controls.append(prevBtn);

        for (let p = 1; p <= totalPages; p += 1) {
          const numBtn = document.createElement("button");
          numBtn.type = "button";
          numBtn.className = `page-btn${p === recentPage ? " is-active" : ""}`;
          numBtn.textContent = String(p);
          if (p === recentPage) {
            numBtn.setAttribute("aria-current", "page");
          }
          numBtn.addEventListener("click", () => {
            if (recentPage !== p) {
              recentPage = p;
              renderRecent();
            }
          });
          controls.append(numBtn);
        }

        const nextBtn = document.createElement("button");
        nextBtn.type = "button";
        nextBtn.className = "page-btn";
        nextBtn.textContent = d.pageNext;
        nextBtn.disabled = recentPage >= totalPages;
        nextBtn.addEventListener("click", () => {
          if (recentPage < totalPages) {
            recentPage += 1;
            renderRecent();
          }
        });
        controls.append(nextBtn);

        const summary = document.createElement("span");
        summary.className = "pagination-summary";
        summary.textContent = d.pageSummary
          .replace("{0}", String(recentPage))
          .replace("{1}", String(totalPages))
          .replace("{2}", String(list.length));

        pager.append(controls, summary);
      }
    }
  }

  function applyState(next) {
    if (!next) return;
    const nextRevision = next.revision != null ? next.revision : 0;
    if (next.authenticated && appState && appState.authenticated) {
      if (retiredRuns.has(next.run_id)) return;
      if (next.run_id !== appState.run_id) {
        const timedWasOpen = !$("timed-modal-backdrop").classList.contains("hidden");
        retiredRuns.add(appState.run_id);
        closeTimedModal();
        closeRevokeModal();
        if (timedWasOpen) showToast(t().tmGrantChanged);
        captureRevision = 0;
        session++;
        knownPendingIds.clear(); knownTaskPendingIds.clear();
        clearDismissedHandoffNotices(true);
      } else if (
        next.seq < currentSeq
        || (next.seq === currentSeq && nextRevision < captureRevision)
      ) {
        return;
      }
    }
    if (next !== appState) {
      timeAnchor = next.server_now_ms != null
        ? { server: next.server_now_ms, tick: performance.now(), received: Date.now() }
        : null;
    }
    appState = next;
    if (next.authenticated) {
      announceGrants(serverTime());
    } else {
      announced.clear();
      $("grant-announcement").textContent = "";
      closeRevokeModal();
    }
    captureRevision = nextRevision;

    if (!next.authenticated) {
      session++;
      retiredRuns.clear();
      csrfToken = "";
      currentSeq = 0;
      recentPage = 1;
      sessionsPage = 1;
      knownPendingIds.clear(); knownTaskPendingIds.clear();
      clearDismissedHandoffNotices(true);
      stopPolling();
      closeTimedModal();
      setConnBadge("offline");
      $("host-label").textContent = "";
      $("host-label").classList.add("hidden");
      renderExposure(null);
      $("pair-view").classList.remove("hidden");
      $("console-view").classList.add("hidden");
      $("device-rename-btn").classList.add("hidden");
      $("logout-btn").classList.add("hidden");
      $("notify-btn").classList.add("hidden");
      $("timed-banner").classList.add("hidden");
      $("schedule-alert-banner").classList.add("hidden");
      $("schedule-alert-banner").textContent = "";
      $("task-review-section").classList.add("hidden");
      $("task-review-list").textContent = "";
      $("scheduled-list").textContent = "";
      $("scheduled-emergency-btn").classList.add("hidden");
      $("scheduled-emergency-btn").disabled = false;
      emergencyStopping = false;
      document.querySelectorAll('input[type="password"]').forEach((el) => { el.value = ""; });
      renderHandoffNotice();
      return;
    }

    $("host-label").textContent = `${t().hostPrefix}${next.host_name || "MuseLink"}`;
    $("host-label").classList.remove("hidden");
    renderExposure(next.exposure);

    csrfToken = next.csrf_token || "";
    if (typeof next.seq === "number") {
      currentSeq = next.seq;
    }

    const nextPending = next.pending_approvals || [];
    for (const item of nextPending) {
      if (!knownPendingIds.has(item.id)) {
        notifyNewPending(item);
      }
    }
    knownPendingIds = new Set(nextPending.map((i) => i.id));

    const nextTaskPending = next.pending_task_approvals || [];
    for (const item of nextTaskPending) {
      if (!knownTaskPendingIds.has(item.task_id)) {
        notifyNewTaskPending(item);
      }
    }
    knownTaskPendingIds = new Set(nextTaskPending.map((i) => i.task_id));

    const activeHandoffIds = new Set(
      (next.awaiting_muse_handoffs || [])
        .map((item) => item && item.task_id)
        .filter(Boolean),
    );
    syncDismissedHandoffNotices(next, activeHandoffIds);

    $("pair-view").classList.add("hidden");
    $("console-view").classList.remove("hidden");
    $("device-rename-btn").textContent = `${t().controllerPrefix}${(next.device && next.device.label) || guessDeviceName()}`;
    $("device-rename-btn").classList.remove("hidden");
    $("logout-btn").classList.remove("hidden");
    $("notify-btn").classList.remove("hidden");

    renderBanner();
    renderScheduleAlertBanner();
    renderHandoffNotice();
    renderPendingTasks();
    renderPendingTaskReviews();
    renderPending();
    renderTimedGrants();
    renderScheduledGrants();
    if (!$("timed-modal-backdrop").classList.contains("hidden")) updateModalCopy(true);
    renderSessions();
    renderTokens();
    renderRecent();
  }

  async function handleDecide(id, decision, pin, cardEl) {
    const buttons = cardEl.querySelectorAll("button");
    buttons.forEach((b) => (b.disabled = true));
    try {
      const res = await apiPost(`/approval/api/approvals/${encodeURIComponent(id)}/decide`, {
        decision,
        pin: pin || undefined,
      });
      if (res.state) applyState(res.state);
      showToast(t().toastApproved);
    } catch (err) {
      buttons.forEach((b) => (b.disabled = false));
      if (err && err.data && err.data.state) {
        applyState(err.data.state);
      }
      showToast(errorMessage(err.code));
    }
  }

  function formatShortCode(code) {
    const trimmed = typeof code === "string" ? code.trim() : "";
    if (!trimmed) return "";
    const legacy = /^T-(\d+)$/i.exec(trimmed);
    if (legacy) return `#${legacy[1]}`;
    return trimmed;
  }

  async function copyTextToClipboard(text) {
    if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
      await navigator.clipboard.writeText(text);
      return;
    }
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.setAttribute("readonly", "");
    ta.style.position = "fixed";
    ta.style.top = "-9999px";
    ta.style.opacity = "0";
    document.body.appendChild(ta);
    try {
      ta.focus();
      ta.select();
      if (!document.execCommand("copy")) {
        throw new Error("execCommand copy failed");
      }
    } finally {
      ta.remove();
    }
  }

  function noticeTextFor(item) {
    const shortCode = formatShortCode(item.short_code);
    const codeSegment = shortCode ? ` ${shortCode}` : "";
    const rawTitle = typeof item.title === "string" ? item.title.replace(/\s+/g, " ").trim() : "";
    const title = rawTitle || item.task_id;
    return t().handoffNoticeText.replace(/\{([012])\}/g, (_, k) => {
      if (k === "0") return title;
      if (k === "1") return item.task_id;
      return codeSegment;
    });
  }

  function renderHandoffNotice() {
    const section = $("handoff-notice");
    const container = $("handoff-notice-list");
    if (!section || !container) return;
    const list = ((appState && appState.awaiting_muse_handoffs) || []).filter(
      (item) => item && item.task_id && !dismissedHandoffNotices.has(item.task_id),
    );
    if (list.length === 0) {
      if (lastHandoffNoticeSig !== "" || container.childNodes.length > 0) {
        container.textContent = "";
      }
      lastHandoffNoticeSig = "";
      section.classList.add("hidden");
      return;
    }
    const sig = JSON.stringify([
      lang,
      list.map((item) => [
        item.task_id,
        item.title || "",
        formatShortCode(item.short_code),
        item.token_label || (item.to && item.to.label) || "Muse",
      ]),
    ]);
    if (sig === lastHandoffNoticeSig && !section.classList.contains("hidden")) {
      return;
    }
    lastHandoffNoticeSig = sig;
    container.textContent = "";
    const d = t();
    $("handoff-notice-title").textContent = d.handoffNoticeTitle;
    $("handoff-notice-sub").textContent = d.handoffNoticeSub;
    for (const item of list) {
      const text = noticeTextFor(item);
      const row = document.createElement("div");
      row.className = "handoff-notice-item";

      const head = document.createElement("div");
      head.className = "handoff-notice-head";
      const meta = document.createElement("div");
      meta.className = "handoff-notice-meta";
      const targetLabel = item.token_label || (item.to && item.to.label) || "Muse";
      const targetBadge = document.createElement("span");
      targetBadge.className = "pill handoff-notice-target";
      targetBadge.textContent = targetLabel;
      meta.append(targetBadge);

      const shortCode = formatShortCode(item.short_code);
      if (shortCode) {
        const codeBadge = document.createElement("span");
        codeBadge.className = "pill handoff-notice-code";
        codeBadge.textContent = shortCode;
        meta.append(codeBadge);
      }

      const dismiss = document.createElement("button");
      dismiss.type = "button";
      dismiss.className = "btn btn-ghost btn-sm";
      dismiss.textContent = d.handoffNoticeDismiss;
      dismiss.addEventListener("click", () => {
        dismissedHandoffNotices.add(item.task_id);
        saveDismissedHandoffNotices();
        renderHandoffNotice();
      });
      head.append(meta, dismiss);

      const box = document.createElement("div");
      box.className = "cmd-box";
      const pre = document.createElement("pre");
      pre.className = "cmd-text handoff-notice-text";
      pre.textContent = text;
      const copyBtn = document.createElement("button");
      copyBtn.type = "button";
      copyBtn.className = "icon-btn";
      copyBtn.title = d.handoffNoticeCopy;
      copyBtn.setAttribute("aria-label", d.handoffNoticeCopy);
      copyBtn.append(createCopyIcon());
      let copyResetTimer = null;
      copyBtn.addEventListener("click", async () => {
        const copySession = session;
        try {
          await copyTextToClipboard(text);
          if (session !== copySession) return;
          copyBtn.textContent = "";
          copyBtn.append(createCheckIcon());
          showToast(t().handoffNoticeCopied);
          if (copyResetTimer !== null) clearTimeout(copyResetTimer);
          copyResetTimer = setTimeout(() => {
            copyResetTimer = null;
            copyBtn.textContent = "";
            copyBtn.append(createCopyIcon());
          }, 1800);
        } catch (_) {
          if (session !== copySession) return;
          showToast(t().copyFailed);
        }
      });
      box.append(pre, copyBtn);
      row.append(head, box);
      container.append(row);
    }
    section.classList.remove("hidden");
  }

  async function handleDecideTask(taskId, decision, pin, cardEl, isReverse) {
    const buttons = cardEl.querySelectorAll("button");
    buttons.forEach((b) => (b.disabled = true));
    try {
      const res = await apiPost(`/approval/api/task-approvals/${encodeURIComponent(taskId)}/decide`, {
        decision,
        pin: pin || undefined,
      });
      if (res.state) applyState(res.state);
      showToast(
        decision === "approve"
          ? isReverse
            ? t().taskToastApprovedSend
            : t().taskToastApproved
          : t().taskToastDenied,
      );
    } catch (err) {
      buttons.forEach((b) => (b.disabled = false));
      if (err && err.data && err.data.state) {
        applyState(err.data.state);
      }
      showToast(errorMessage(err.code));
    }
  }

  async function handleRevokeTimed(grantIds, abortRunning, clearSessions, triggerBtn, errorEl) {
    if (triggerBtn) triggerBtn.disabled = true;
    try {
      const payload = {
        grant_ids: grantIds,
        abort_running: Boolean(abortRunning),
        clear_sessions: Boolean(clearSessions),
      };
      const res = await apiPost("/approval/api/timed-grants/revoke", payload);
      if (res.state) applyState(res.state);
      const result = res.outcome || {};
      const d = t();
      showToast([
        result.revoked_grants && d.rmRevoked.replace("{0}", String(result.revoked_grants)),
        result.skipped_grants && d.rmSkipped.replace("{0}", String(result.skipped_grants)),
        result.aborted_jobs && d.rmStopped.replace("{0}", String(result.aborted_jobs)),
        result.cleared_sessions && d.rmCleared.replace("{0}", String(result.cleared_sessions)),
      ].filter(Boolean).join(" · ") || d.rmEmpty);
      return true;
    } catch (err) {
      const msg = errorMessage(err.code);
      if (errorEl) {
        errorEl.textContent = msg;
        errorEl.classList.remove("hidden");
      } else {
        showToast(msg);
      }
      return false;
    } finally {
      if (triggerBtn) triggerBtn.disabled = false;
    }
  }

  let revokeModalTrigger = null;
  function openRevokeModal(preselectedIds) {
    revokeModalTrigger = document.activeElement;
    const grants = (appState && appState.timed_grants) || [];
    if (grants.length === 0) return;
    if (Array.isArray(preselectedIds)) {
      revokeSelectedGrants = new Set(preselectedIds.filter((id) => grants.some((g) => g.grant_id === id)));
    } else {
      revokeSelectedGrants = new Set(grants.map((g) => g.grant_id));
    }
    $("rm-abort-checkbox").checked = true;
    $("rm-sessions-checkbox").checked = false;
    $("rm-error").classList.add("hidden");
    $("revoke-modal-backdrop").classList.remove("hidden");
    $("revoke-modal-backdrop").querySelector(".modal-body").scrollTop = 0;
    renderRevokeModal();
    const revokeCard = $("revoke-modal-backdrop").querySelector(".modal-card");
    if (revokeCard) revokeCard.focus();
  }

  function closeRevokeModal() {
    const wasOpen = !$("revoke-modal-backdrop").classList.contains("hidden");
    $("revoke-modal-backdrop").classList.add("hidden");
    if (wasOpen && revokeModalTrigger) revokeModalTrigger.focus();
    revokeModalTrigger = null;
  }

  function renderRevokeModal() {
    const d = t();
    const grants = (appState && appState.timed_grants) || [];
    const validIds = new Set(grants.map((g) => g.grant_id));
    for (const id of Array.from(revokeSelectedGrants)) {
      if (!validIds.has(id)) revokeSelectedGrants.delete(id);
    }

    $("rm-close-btn").setAttribute("aria-label", d.closeDialog);
    $("rm-title").textContent = d.rmTitle;
    $("rm-lead").textContent = d.rmLead;
    $("rm-list-label").textContent = d.rmListLabel;
    $("rm-cancel-btn").textContent = d.tmCancel;

    const allSelected = grants.length > 0 && revokeSelectedGrants.size === grants.length;
    $("rm-toggle-all-btn").textContent = allSelected ? d.rmUnselectAll : d.rmToggleAll;

    const runningGrants = grants.filter((g) => (g.running_jobs || 0) > 0);
    const hasMixedRunning = runningGrants.length > 0 && runningGrants.length < grants.length;
    $("rm-select-running-btn").classList.toggle("hidden", !hasMixedRunning);
    $("rm-select-running-btn").textContent = d.rmSelectRunning;
    $("rm-selected-count").textContent = d.tmSelectedCount
      .replace("{0}", String(revokeSelectedGrants.size))
      .replace("{1}", String(grants.length));

    const listEl = $("rm-grant-list");
    listEl.textContent = "";
    for (const g of grants) {
      const checked = revokeSelectedGrants.has(g.grant_id);
      const item = document.createElement("label");
      item.className = `check-item ${checked ? "is-selected" : ""}`;

      const cb = document.createElement("input");
      cb.type = "checkbox";
      cb.className = `ack-checkbox ${g.tier === "full" ? "tier-full" : ""}`;
      cb.checked = checked;
      cb.addEventListener("change", () => {
        if (cb.checked) revokeSelectedGrants.add(g.grant_id);
        else revokeSelectedGrants.delete(g.grant_id);
        renderRevokeModal();
      });

      const main = document.createElement("div");
      main.className = "check-item-main";

      const top = document.createElement("div");
      top.className = "check-item-top";

      const title = document.createElement("span");
      title.className = "check-item-title";
      title.textContent = g.token_label;

      const statusChip = document.createElement("span");
      if ((g.running_jobs || 0) > 0) {
        statusChip.className = "status-chip status-chip-running";
        statusChip.textContent = d.timedRunningBadge.replace("{0}", String(g.running_jobs));
      } else {
        statusChip.className = "status-chip status-chip-idle";
        statusChip.textContent = d.timedIdleBadge;
      }

      top.append(title, statusChip);

      const meta = document.createElement("div");
      meta.className = "check-item-meta";

      const tierChip = document.createElement("span");
      tierChip.className = `status-chip ${g.tier === "full" ? "status-chip-full" : "status-chip-sandbox"}`;
      tierChip.textContent = g.tier === "full" ? d.tierFullShort : d.tierSandboxShort;

      const timer = document.createElement("span");
      timer.dataset.expiresAt = String(g.expires_at_ms);
      timer.dataset.forceHours = "1";
      timer.dataset.prefix = d.expiresIn;
      timer.textContent = `${d.expiresIn} ${formatDuration(g.expires_at_ms - serverTime(), true)}`;

      meta.append(tierChip, timer);
      main.append(top, meta);

      if (g.running_preview) {
        const cmd = document.createElement("div");
        cmd.className = "check-item-cmd";
        cmd.textContent = g.running_preview;
        main.append(cmd);
      }

      item.append(cb, main);
      listEl.append(item);
    }

    const selectedGrants = grants.filter((g) => revokeSelectedGrants.has(g.grant_id));
    const selectedRunning = selectedGrants.reduce((acc, g) => acc + (g.running_jobs || 0), 0);
    const selectedSessions = selectedGrants.reduce((acc, g) => acc + (g.active_sessions || 0), 0);
    $("rm-abort-row").classList.toggle("hidden", !selectedRunning);
    $("rm-abort-label").textContent = d.rmAbortLabel.replace("{0}", String(selectedRunning));
    $("rm-sessions-row").classList.toggle("hidden", !selectedSessions);
    $("rm-sessions-label").textContent = d.rmSessionsLabel.replace("{0}", String(selectedSessions));

    const willAbort = $("rm-abort-checkbox").checked && selectedRunning > 0;
    const warnBox = $("rm-warning-box");
    if (selectedGrants.length === 0) {
      warnBox.classList.add("hidden");
    } else if (allSelected) {
      warnBox.classList.remove("hidden");
      warnBox.classList.toggle("tone-warn", !willAbort);
      warnBox.textContent = willAbort
        ? d.rmWarnAllAbort
            .replace("{0}", String(selectedGrants.length))
            .replace("{1}", String(selectedRunning))
        : d.rmWarnAllIdle.replace("{0}", String(selectedGrants.length));
    } else if (willAbort) {
      warnBox.classList.remove("hidden");
      warnBox.classList.remove("tone-warn");
      warnBox.textContent = d.rmWarnPartialAbort
        .replace("{0}", String(selectedGrants.length))
        .replace("{1}", String(selectedRunning));
    } else {
      warnBox.classList.add("hidden");
    }

    const pickAllBtn = $("rm-pick-all-btn");
    pickAllBtn.classList.toggle("hidden", grants.length <= 1 || allSelected);
    pickAllBtn.textContent = d.rmPickAllBtn;

    const confirmBtn = $("rm-confirm-btn");
    confirmBtn.disabled = selectedGrants.length === 0 || revokeSubmitting;
    confirmBtn.className = `btn ${willAbort ? "btn-danger-confirm" : "btn-warn-confirm"}`;
    confirmBtn.textContent = willAbort
      ? d.rmConfirmSelectedAbort.replace("{0}", String(selectedRunning))
      : d.rmConfirmSelected.replace("{0}", String(selectedGrants.length));
    $("rm-warn-svg").classList.toggle("warn-red", willAbort);
    $("rm-warn-svg").classList.toggle("warn-amber", !willAbort);
  }

  async function submitRevokeModal() {
    const grants = (appState && appState.timed_grants) || [];
    const selectedIds = grants.filter((g) => revokeSelectedGrants.has(g.grant_id)).map((g) => g.grant_id);
    if (selectedIds.length === 0 || revokeSubmitting) return;
    const abortRunning = $("rm-abort-checkbox").checked &&
      grants.some(g => revokeSelectedGrants.has(g.grant_id) && g.running_jobs > 0);
    const selectedSessions = grants
      .filter((g) => revokeSelectedGrants.has(g.grant_id))
      .reduce((acc, g) => acc + (g.active_sessions || 0), 0);
    const clearSessions = selectedSessions > 0 && $("rm-sessions-checkbox").checked;

    revokeSubmitting = true;
    $("rm-error").classList.add("hidden");
    renderRevokeModal();
    try {
      const ok = await handleRevokeTimed(selectedIds, abortRunning, clearSessions, null, $("rm-error"));
      if (ok) closeRevokeModal();
    } finally {
      revokeSubmitting = false;
      if (!$("revoke-modal-backdrop").classList.contains("hidden")) {
        renderRevokeModal();
      }
    }
  }

  async function handleRevokeSessions(tokenId, workspacePath) {
    try {
      const payload = tokenId && workspacePath ? { token_id: tokenId, workspace_path: workspacePath } : {};
      const res = await apiPost("/approval/api/sessions/revoke", payload);
      if (res.state) applyState(res.state);
      showToast(t().toastSessionsOff);
    } catch (err) {
      showToast(errorMessage(err.code));
    }
  }

  async function handleDisableToken(tokenId) {
    try {
      const res = await apiPost(`/approval/api/tokens/${encodeURIComponent(tokenId)}/disable`, {});
      if (res.state) applyState(res.state);
      showToast(t().toastTokenDisabled);
    } catch (err) {
      showToast(errorMessage(err.code));
    }
  }

  // ---- Timed Grant Modal (matches MuseLink desktop TimedGrantDialog) ----
  function getExecTokens() {
    return ((appState && appState.tokens) || []).filter((tok) => tok.enabled && tok.effective_exec);
  }

  function expectedGrants(ids) {
    const tokens = getExecTokens();
    const grants = (appState && appState.timed_grants) || [];
    const targets = {};
    const sorted = Array.from(ids).sort();
    for (let i = 0; i < sorted.length; i++) {
      const id = sorted[i];
      const tok = tokens.find((item) => item.id === id);
      if (!tok) continue;
      const existing = grants.find((grant) => grant.token_id === id);
      targets[id] = {
        grant_version: tok.grant_version,
        grant_id: existing && existing.grant_id != null ? existing.grant_id : null,
      };
    }
    return {
      run_id: appState ? appState.run_id : undefined,
      targets,
    };
  }

  function getSelectedGrantTokenIds() {
    const tokens = getExecTokens();
    return tokens.filter((tok) => modalSelectedTokens.has(tok.id)).map((tok) => tok.id);
  }

  function getSelectedDurationSec() {
    if (modalPreset !== "custom" && modalPreset !== "custom_days") return Number(modalPreset);
    const days = modalPreset === "custom_days";
    const maxDays = modalTier === "full" ? 3 : 7;
    const raw = $(days ? "tm-days-input" : "tm-hours-input").value;
    if (!/^[0-9]+$/.test(raw) || Number(raw) < 1 || Number(raw) > (days ? maxDays : 24)) return 0;
    return Number(raw) * (days ? 86400 : 3600);
  }

  function getLongConfirmExpected() {
    const durSec = getSelectedDurationSec();
    if (modalTier === "full" && durSec > 24 * 3600) {
      return { required: true, kind: "full_days", expected: String(Math.round(durSec / 86400)) };
    }
    if (modalTier === "full" && durSec > 4 * 3600) {
      return { required: true, kind: "hours", expected: String(Math.round(durSec / 3600)) };
    }
    if (modalTier === "sandbox" && durSec > 24 * 3600) {
      return { required: true, kind: "days", expected: String(Math.round(durSec / 86400)) };
    }
    return { required: false, kind: "none", expected: "" };
  }

  function renderModalTokenPicker() {
    const d = t();
    const tokens = getExecTokens();
    const grantsByToken = new Map(((appState && appState.timed_grants) || []).map((g) => [g.token_id, g]));
    const isMulti = tokens.length > 1;
    const isFull = modalTier === "full";

    $("tm-token-select").classList.toggle("hidden", isMulti || tokens.length === 0);
    $("tm-token-checklist").classList.toggle("hidden", !isMulti && tokens.length > 0);
    $("tm-token-toolbar").classList.toggle("hidden", !isMulti);
    $("tm-full-single-hint").classList.toggle("hidden", !(isMulti && isFull));
    $("tm-full-single-hint").textContent = modalSelectedTokens.size === 0 ? d.tmFullSingleChoose : d.tmFullSingleHint;

    if (!isMulti && tokens.length === 1) {
      const select = $("tm-token-select");
      const currentSelected = modalSelectedTokens.has(tokens[0].id) ? tokens[0].id : "";
      select.textContent = "";
      if (!currentSelected) {
        const emptyOpt = document.createElement("option");
        emptyOpt.value = "";
        emptyOpt.textContent = d.tmChoose;
        select.append(emptyOpt);
      }
      const opt = document.createElement("option");
      opt.value = tokens[0].id;
      opt.textContent = `${tokens[0].display_name} (${tokens[0].token_hint})`;
      select.append(opt);
      select.value = currentSelected;
      $("tm-overwrite-hint").classList.toggle("hidden", !(currentSelected && grantsByToken.has(currentSelected)));
      $("tm-overwrite-hint").textContent = d.tmOverwriteHint.replace("{0}", "1");
      return;
    }

    const ungranted = tokens.filter((tok) => !grantsByToken.has(tok.id));
    const toolbarBtn = $("tm-select-ungranted-btn");
    toolbarBtn.classList.toggle("hidden", isFull);
    if (!isFull) {
      if (ungranted.length > 0 && ungranted.some((tok) => !modalSelectedTokens.has(tok.id))) {
        toolbarBtn.textContent = d.tmSelectUngranted;
        toolbarBtn.dataset.mode = "ungranted";
      } else if (modalSelectedTokens.size < tokens.length) {
        toolbarBtn.textContent = d.tmSelectAll;
        toolbarBtn.dataset.mode = "all";
      } else {
        toolbarBtn.textContent = d.tmClearSelection;
        toolbarBtn.dataset.mode = "clear";
      }
    }

    $("tm-selected-count").textContent = d.tmSelectedCount
      .replace("{0}", String(modalSelectedTokens.size))
      .replace("{1}", String(tokens.length));

    const box = $("tm-token-checklist");
    const focused = box.contains(document.activeElement) ? document.activeElement.value : null;
    box.textContent = tokens.length ? "" : d.tmNoExecToken;
    for (const tok of tokens) {
      const checked = modalSelectedTokens.has(tok.id);
      const activeGrant = grantsByToken.get(tok.id);
      const row = document.createElement("label");
      row.className = `check-item ${checked ? "is-selected" : ""}`;

      const input = document.createElement("input");
      input.type = isFull ? "radio" : "checkbox";
      input.name = "tm-token-choice";
      input.value = tok.id;
      input.className = `ack-checkbox ${isFull ? "tier-full" : ""}`;
      input.checked = checked;
      input.addEventListener("change", () => {
        if (isFull) {
          modalSelectedTokens = new Set([tok.id]);
        } else if (input.checked) {
          modalSelectedTokens.add(tok.id);
        } else {
          modalSelectedTokens.delete(tok.id);
        }
        updateModalCopy();
      });

      const main = document.createElement("div");
      main.className = "check-item-main";

      const top = document.createElement("div");
      top.className = "check-item-top";

      const title = document.createElement("span");
      title.className = "check-item-title";
      title.textContent = `${tok.display_name} (${tok.token_hint})`;
      top.append(title);

      if (activeGrant) {
        const chip = document.createElement("span");
        chip.className = `status-chip ${activeGrant.tier === "full" ? "status-chip-full" : "status-chip-sandbox"}`;
        chip.textContent = d.tmActiveTag.replace(
          "{0}",
          activeGrant.tier === "full" ? d.tierFullShort : d.tierSandboxShort
        );
        top.append(chip);
      }

      main.append(top);
      row.append(input, main);
      box.append(row);
      if (focused === tok.id) input.focus({ preventScroll: true });
    }

    const overwriteCount = getSelectedGrantTokenIds().filter((id) => grantsByToken.has(id)).length;
    $("tm-overwrite-hint").classList.toggle("hidden", overwriteCount === 0);
    if (overwriteCount > 0) {
      $("tm-overwrite-hint").textContent = d.tmOverwriteHint.replace("{0}", String(overwriteCount));
    }
  }

  function renderAckLabel(isFull) {
    const d = t();
    const el = $("tm-ack-label");
    el.textContent = "";
    const cb = $("tm-ack-checkbox");
    cb.classList.toggle("tier-full", isFull);

    if (!isFull) {
      el.textContent = d.tmAckSandbox;
      return;
    }

    const parts = d.tmAckFull.split("{0}");
    if (parts[0]) el.append(document.createTextNode(parts[0]));

    const anchor = document.createElement("span");
    anchor.className = "tooltip-anchor";
    anchor.tabIndex = 0;
    anchor.textContent = d.tmDisclaimerLink;
    anchor.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      anchor.classList.toggle("is-open");
    });

    const bubble = document.createElement("span");
    bubble.className = "tooltip-bubble";
    bubble.setAttribute("role", "tooltip");
    bubble.textContent = d.tmDisclaimer;
    anchor.append(bubble);

    el.append(anchor);
    if (parts[1]) el.append(document.createTextNode(parts[1]));
  }

  let modalIntent;
  let modalPreserveConflictError = false;
  let modalSubmitting = false;
  let modalGeneration = 0;
  function resolveExposureChannel() {
    var raw = appState && appState.exposure_channel;
    if (
      raw === "cloudflare_named" ||
      raw === "tailscale_funnel" ||
      raw === "tailscale_serve" ||
      raw === "local"
    ) {
      return raw;
    }
    var exp = appState && appState.exposure;
    if (exp === "tailnet") return "tailscale_serve";
    if (exp === "local") return "local";
    return "public";
  }

  function updateModalCopy(fromPoll) {
    const d = t();
    const isFull = modalTier === "full";
    const selectedIds = getSelectedGrantTokenIds();
    if (isFull && selectedIds.length > 1) selectedIds.length = 0;
    modalSelectedTokens = new Set(selectedIds);
    const exposureChannel = resolveExposureChannel();
    const intent = JSON.stringify([
      expectedGrants(selectedIds),
      modalTier,
      modalPreset,
      $("tm-hours-input").value,
      $("tm-days-input").value,
      exposureChannel,
    ]);
    if (modalIntent !== intent) {
      modalIntent = intent;
      $("tm-pin-input").value = "";
      if (fromPoll && modalPreserveConflictError) {
        modalPreserveConflictError = false;
      } else {
        modalPreserveConflictError = false;
        $("tm-error").classList.add("hidden");
      }
      $("tm-ack-checkbox").checked = false;
      $("tm-long-confirm-input").value = "";
      startModalCountdownIfNeeded();
    }
    $("tm-title").textContent = isFull ? d.tmTitleFull : d.tmTitleSandbox;
    const names = getExecTokens().filter((tok) => selectedIds.includes(tok.id)).map((tok) => tok.display_name);
    $("tm-target").textContent = names[0] || d.tmChoose;
    $("tm-target").title = names.join(", ");
    const sec = getSelectedDurationSec();
    const duration = ({ 900: d.tmPreset15, 1800: d.tmPreset30, 3600: d.tmPreset60 })[sec]
      || (sec ? formatDuration(sec * 1000, true) : "—");
    const tierText = isFull ? d.tmTierFull : d.tmTierSandbox;
    $("tm-summary").textContent = names.length > 1
      ? `${d.tmMultiCount.replace("{0}", String(names.length))} · ${tierText} · ${duration}`
      : `· ${tierText} · ${duration}`;
    $("tm-close-btn").setAttribute("aria-label", d.closeDialog);
    $("tm-risk").textContent = isFull
      ? d.tmLeadFull
      : selectedIds.length > 1
        ? d.tmLeadMultiSandbox.replace("{0}", String(selectedIds.length))
        : d.tmLeadSandbox;
    $("tm-token-label").textContent = d.tmTokenLabel;
    $("tm-tier-label").textContent = d.tmTierLabel;
    $("tm-tier-sandbox").textContent = d.tmTierSandbox;
    $("tm-tier-full").textContent = d.tmTierFull;
    $("tm-duration-label").textContent = d.tmDurationLabel;
    $("tm-preset-900").textContent = d.tmPreset15;
    $("tm-preset-1800").textContent = d.tmPreset30;
    $("tm-preset-3600").textContent = d.tmPreset60;
    $("tm-custom-btn").textContent = d.tmCustomBtn;
    $("tm-custom-days-btn").textContent = d.tmCustomDaysBtn;
    $("tm-custom-days-btn").classList.remove("hidden");
    $("tm-hours-unit").textContent = d.tmHoursUnit;
    $("tm-days-input").max = isFull ? "3" : "7";
    $("tm-days-unit").textContent = isFull ? d.tmDaysUnitFull : d.tmDaysUnit;
    $("tm-cap1-title").textContent = isFull ? d.tmCap1TitleFull : d.tmCap1TitleSandbox;
    $("tm-cap1-desc").textContent = isFull ? d.tmCap1DescFull : d.tmCap1DescSandbox;
    $("tm-cap2-title").textContent = isFull ? d.tmCap2TitleFull : d.tmCap2TitleSandbox;
    $("tm-cap2-desc").textContent = isFull ? d.tmCap2DescFull : d.tmCap2DescSandbox;
    $("tm-cap3-title").textContent = isFull ? d.tmCap3TitleFull : d.tmCap3TitleSandbox;
    $("tm-cap3-desc").textContent = isFull ? d.tmCap3DescFull : d.tmCap3DescSandbox;
    $("tm-pin-label").textContent = d.tmPinLabel;
    $("tm-cancel-btn").textContent = d.tmCancel;

    const warnSvg = $("tm-warn-svg");
    warnSvg.classList.toggle("warn-red", isFull);
    warnSvg.classList.toggle("warn-amber", !isFull);

    const cap1Ico = $("tm-cap1-ico");
    cap1Ico.className = `risk-ico ${isFull ? "risk-ico-red" : "risk-ico-blue"}`;
    cap1Ico.textContent = "";
    cap1Ico.append(createShieldIcon(isFull));

    $("tm-tier-sandbox").className = `seg-btn ${!isFull ? "active" : ""}`;
    $("tm-tier-full").className = `seg-btn ${isFull ? "active" : ""}`;

    $("tm-custom-wrap").classList.toggle("hidden", modalPreset !== "custom");
    $("tm-custom-days-wrap").classList.toggle("hidden", modalPreset !== "custom_days");

    const exposureCallout = $("tm-exposure-callout");
    exposureCallout.classList.toggle("hidden", !isFull);
    if (isFull) {
      const channel = exposureChannel;
      const isPublic = channel === "public" || channel === "cloudflare_named" || channel === "tailscale_funnel";
      exposureCallout.className = `exposure-callout ${isPublic ? "exposure-callout-public" : "exposure-callout-tailnet"}`;
      $("tm-exposure-title").textContent = channel === "cloudflare_named"
        ? d.tmExposureCloudflareTitle
        : channel === "tailscale_funnel"
          ? d.tmExposureFunnelTitle
          : isPublic
            ? d.tmExposurePublicTitle
            : channel === "tailscale_serve"
              ? d.tmExposureTailnetTitle
              : d.tmExposureLocalTitle;
      $("tm-exposure-desc").textContent = channel === "tailscale_funnel"
        ? d.tmExposureFunnelDesc
        : isPublic
          ? d.tmExposurePublicDesc
          : channel === "tailscale_serve"
            ? d.tmExposureTailnetDesc
            : d.tmExposureLocalDesc;
    }

    const durSec = getSelectedDurationSec();
    const longConfirm = getLongConfirmExpected();
    $("tm-long-confirm-field").classList.toggle("hidden", !longConfirm.required);
    if (longConfirm.required) {
      const tpl = longConfirm.kind === "full_days"
        ? d.tmLongFullDaysConfirmLabel
        : longConfirm.kind === "days"
          ? d.tmLongDaysConfirmLabel
          : d.tmLongConfirmLabel;
      $("tm-long-confirm-label").textContent = tpl.replace("{0}", longConfirm.expected);
      $("tm-long-confirm-input").placeholder = d.tmLongConfirmPlaceholder.replace("{0}", longConfirm.expected);
    }
    const mandatoryPinMissing = isFull && durSec > 24 * 3600 && !(appState && appState.has_pin);
    const pinMissingNotice = $("tm-pin-missing-notice");
    pinMissingNotice.classList.toggle("hidden", !mandatoryPinMissing);
    pinMissingNotice.textContent = mandatoryPinMissing ? d.tmPinMissingExtendedFull : "";
    const needsPin = Boolean(appState && appState.has_pin && (isFull || durSec > 24 * 3600));
    $("tm-pin-field").classList.toggle("hidden", !needsPin);

    document.querySelectorAll("#tm-preset-row .preset-btn").forEach((btn) => {
      btn.classList.toggle("active", btn.dataset.sec === modalPreset);
    });

    renderModalTokenPicker();
    renderAckLabel(isFull);
    updateModalConfirmState();
  }

  function startModalCountdownIfNeeded() {
    clearInterval(modalCountdownTimer);
    const durSec = getSelectedDurationSec();
    modalCountdownLeft = modalTier === "full" && durSec > 24 * 3600
      ? 8
      : modalTier === "full" || durSec > 24 * 3600
        ? 5
        : durSec > 3600
          ? 3
          : 0;
    updateModalConfirmState();
    if (modalCountdownLeft > 0) {
      modalCountdownTimer = setInterval(() => {
        modalCountdownLeft = Math.max(0, modalCountdownLeft - 1);
        updateModalConfirmState();
        if (modalCountdownLeft <= 0) clearInterval(modalCountdownTimer);
      }, 1000);
    }
  }

  function updateModalConfirmState() {
    const d = t();
    const isFull = modalTier === "full";
    const ack = $("tm-ack-checkbox").checked;
    const tokenIds = getSelectedGrantTokenIds();
    const durSec = getSelectedDurationSec();
    const longConfirm = getLongConfirmExpected();
    const longConfirmOk = !longConfirm.required || $("tm-long-confirm-input").value.trim() === longConfirm.expected;
    const mandatoryPinMissing = isFull && durSec > 24 * 3600 && !(appState && appState.has_pin);
    const needsPin = Boolean(appState && appState.has_pin && (isFull || durSec > 24 * 3600));
    const pinOk = !mandatoryPinMissing && (!needsPin || $("tm-pin-input").value.trim().length > 0);
    const btn = $("tm-confirm-btn");
    btn.className = `btn ${isFull ? "btn-danger-confirm" : "btn-warn-confirm"}`;
    const isCustom = modalPreset === "custom" || modalPreset === "custom_days";
    const durErr = $("tm-duration-error");
    durErr.classList.toggle("hidden", !(isCustom && !durSec));
    durErr.textContent = d.tmInvalidDuration;
    $("tm-hours-input").setAttribute("aria-invalid", String(modalPreset === "custom" && !durSec));
    $("tm-days-input").setAttribute("aria-invalid", String(modalPreset === "custom_days" && !durSec));
    btn.disabled = modalSubmitting || !durSec || !ack || tokenIds.length === 0 || !longConfirmOk || !pinOk || modalCountdownLeft > 0;
    btn.textContent = "";
    btn.append(
      createWarnIcon(),
      document.createTextNode(
        modalCountdownLeft > 0
          ? d.tmConfirmCountdown.replace("{0}", String(modalCountdownLeft))
          : d.tmConfirm
      )
    );
  }

  let timedModalTrigger = null;
  let timedModalTriggerTokenId = null;
  function openTimedModal(presetTokenId, presetTier) {
    timedModalTrigger = document.activeElement;
    const tokens = getExecTokens();
    modalIntent = null;
    if (tokens.length === 0) {
      showToast(t().tmNoExecToken);
      return;
    }
    const targetId = typeof presetTokenId === "string" && tokens.some((tok) => tok.id === presetTokenId)
      ? presetTokenId
      : null;
    timedModalTriggerTokenId = targetId;
    if (targetId) {
      modalSelectedTokens = new Set([targetId]);
      modalTier = presetTier === "full" ? "full" : "sandbox";
    } else {
      const activeIds = new Set(((appState && appState.timed_grants) || []).map((g) => g.token_id));
      const preferred = tokens.find((tok) => !activeIds.has(tok.id)) || tokens[0];
      modalSelectedTokens = new Set([preferred.id]);
      modalTier = "sandbox";
    }
    modalPreset = "1800";
    $("tm-hours-input").value = "2";
    $("tm-days-input").value = "3";
    $("tm-long-confirm-input").value = "";
    $("tm-ack-checkbox").checked = false;
    $("tm-pin-input").value = "";
    $("tm-error").classList.add("hidden");
    modalPreserveConflictError = false;
    $("timed-modal-backdrop").classList.remove("hidden");
    $("timed-modal-backdrop").querySelector(".modal-body").scrollTop = 0;
    updateModalCopy();
    const timedCard = $("timed-modal-backdrop").querySelector(".modal-card");
    if (timedCard) timedCard.focus();
  }

  function closeTimedModal() {
    modalGeneration++;
    modalSubmitting = false;
    modalPreserveConflictError = false;
    $("tm-pin-input").value = "";
    clearInterval(modalCountdownTimer);
    const wasOpen = !$("timed-modal-backdrop").classList.contains("hidden");
    $("timed-modal-backdrop").classList.add("hidden");
    if (wasOpen) {
      if (timedModalTrigger && timedModalTrigger.isConnected) {
        timedModalTrigger.focus();
      } else if (timedModalTriggerTokenId) {
        const candidates = $("timed-list").querySelectorAll("[data-adjust-token-id]");
        let nextBtn = null;
        for (let i = 0; i < candidates.length; i++) {
          if (candidates[i].dataset.adjustTokenId === timedModalTriggerTokenId) {
            nextBtn = candidates[i];
            break;
          }
        }
        if (nextBtn) {
          nextBtn.focus();
        } else if ($("timed-switch")) {
          $("timed-switch").focus();
        }
      } else if ($("timed-switch")) {
        $("timed-switch").focus();
      }
    }
    timedModalTrigger = null;
    timedModalTriggerTokenId = null;
  }

  async function submitTimedModal() {
    updateModalConfirmState();
    if ($("tm-confirm-btn").disabled) return;
    const tokenIds = getSelectedGrantTokenIds();
    if (tokenIds.length === 0) return;
    const durationSec = getSelectedDurationSec();
    const pin = $("tm-pin-input").value.trim();
    const errEl = $("tm-error");
    errEl.classList.add("hidden");
    modalPreserveConflictError = false;
    const generation = modalGeneration;
    modalSubmitting = true;
    $("tm-confirm-btn").disabled = true;
    try {
      const res = await apiPost("/approval/api/timed-grants", {
        token_ids: tokenIds,
        expected: expectedGrants(tokenIds),
        tier: modalTier,
        duration_sec: durationSec,
        confirmed: true,
        pin: pin || undefined,
      });
      if (generation === modalGeneration) closeTimedModal();
      if (res.state) applyState(res.state);
      showToast(t().toastTimedOn);
    } catch (err) {
      if (generation !== modalGeneration || err.name === "AbortError") return;
      if (err.code === "grant_changed") {
        modalPreserveConflictError = true;
        $("tm-ack-checkbox").checked = false;
        $("tm-long-confirm-input").value = "";
        $("tm-pin-input").value = "";
        stopPolling();
        startPolling(true);
      }
      errEl.textContent = errorMessage(err.code);
      errEl.classList.remove("hidden");
      errEl.scrollIntoView({ block: "nearest" });
    } finally {
      if (generation === modalGeneration) {
        modalSubmitting = false;
        updateModalConfirmState();
      }
    }
  }

  // ---- Long-polling loop ----
  // Each start gets its own generation number. A loop that was stopped while
  // it was waiting (request or back-off) sees a newer generation when it wakes
  // up and exits, so stop + start can never leave two loops polling at once.
  let pollGeneration = 0;

  function stopPolling() {
    pollRunning = false;
    pollGeneration += 1;
    if (pollController) {
      pollController.abort();
      pollController = null;
    }
  }

  async function startPolling(refresh = false) {
    if (pollRunning) return;
    pollRunning = true;
    pollGeneration += 1;
    const generation = pollGeneration;
    const active = () => pollRunning && generation === pollGeneration;
    let backoff = 1000;
    while (active()) {
      const controller = new AbortController();
      pollController = controller;
      try {
        const resp = await fetch(`/approval/api/poll?since=${refresh ? 0 : currentSeq}&wait_ms=20000`, {
          method: "GET",
          credentials: "same-origin",
          signal: controller.signal,
        });
        if (!active()) return;
        if (resp.status === 401 || resp.status === 404) {
          stopPolling();
          applyState({ authenticated: false });
          showToast(t().toastRevoked);
          return;
        }
        if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
        const data = await resp.json();
        if (!active()) return;
        refresh = false;
        backoff = 1000;
        setConnBadge("live");
        applyState(data);
      } catch (err) {
        if (!active() || (err && err.name === "AbortError")) return;
        setConnBadge("retry");
        await new Promise((r) => setTimeout(r, backoff));
        backoff = Math.min(backoff * 2, 10000);
      }
    }
  }

  let bootstrapPrepared = false;
  let bootstrapBackoff = 3000;
  function scheduleBootstrapRetry() {
    setConnBadge("retry");
    const delay = bootstrapBackoff;
    bootstrapBackoff = Math.min(bootstrapBackoff * 2, 10000);
    const generation = session;
    setTimeout(() => { if (generation === session) bootstrap(); }, delay);
  }
  async function bootstrap() {
    const generation = session;
    if (generation !== session || (appState && appState.authenticated)) return;
    if (!bootstrapPrepared) {
      // Only once: a retry must not overwrite what the user typed meanwhile.
      bootstrapPrepared = true;
      $("pair-device-input").value = guessDeviceName();
      applyStaticCopy();
    }
    let resp;
    try {
      resp = await fetch("/approval/api/state", { credentials: "same-origin" });
    } catch (_) {
      // The first request failed (for example the tunnel was still coming
      // up). Try again instead of leaving the page stuck until a reload.
      if (generation === session && !(appState && appState.authenticated)) scheduleBootstrapRetry();
      return;
    }
    if (generation !== session || (appState && appState.authenticated)) return;
    try {
      if (resp.status === 502 || resp.status === 503 || resp.status === 504) {
        scheduleBootstrapRetry();
        return;
      }
      if (!resp.ok) {
        setConnBadge("offline");
        return;
      }
      const data = await resp.json();
      if (generation !== session || (appState && appState.authenticated)) return;
      bootstrapBackoff = 3000;
      applyState(data);
      if (data.authenticated) {
        setConnBadge("live");
        startPolling();
      }
    } catch (_) {
      if (generation === session && !(appState && appState.authenticated)) scheduleBootstrapRetry();
    }
  }

  document.addEventListener("visibilitychange", () => {
    if (!document.hidden && appState && appState.authenticated && !logoutInFlight) {
      stopPolling();
      startPolling(true);
    }
  });

  // ---- Live 1-second countdown ticker ----
  setInterval(() => {
    const now = serverTime();
    if (appState && appState.authenticated) announceGrants(now);
    document.querySelectorAll("[data-expires-at]").forEach((el) => {
      const target = Number(el.dataset.expiresAt || "0");
      if (!target) return;
      const forceHours = el.dataset.forceHours === "1";
      const formatted = formatDuration(target - now, forceHours);
      const prefix = el.dataset.prefix;
      el.textContent = prefix ? `${prefix} ${formatted}` : formatted;
    });
  }, 1000);

  // ---- Language popover menu ----
  function closeLangMenu() {
    $("lang-menu").classList.add("hidden");
    $("lang-toggle-btn").setAttribute("aria-expanded", "false");
  }

  $("lang-toggle-btn").addEventListener("click", (e) => {
    e.stopPropagation();
    const menu = $("lang-menu");
    const open = menu.classList.toggle("hidden");
    $("lang-toggle-btn").setAttribute("aria-expanded", open ? "false" : "true");
  });

  $("lang-menu").addEventListener("click", (e) => {
    const btn = e.target.closest("[data-lang]");
    if (!btn) return;
    lang = btn.dataset.lang;
    localStorage.setItem("ml_approval_lang", lang);
    closeLangMenu();
    applyStaticCopy();
    if (appState) applyState(appState);
    if (!$("timed-modal-backdrop").classList.contains("hidden")) {
      updateModalCopy();
    }
  });

  document.addEventListener("keydown", (e) => {
    const modal = document.querySelector(".modal-backdrop:not(.hidden)");
    if (e.key === "Tab" && modal) {
      const stops = [...modal.querySelectorAll("button, input, select, a[href], [tabindex]")]
        .filter((el) => !el.disabled && el.tabIndex >= 0 && el.getClientRects().length);
      if (stops.length > 0) {
        const idx = stops.indexOf(document.activeElement);
        const firstStop = stops[0];
        const lastStop = stops[stops.length - 1];
        if (idx === -1) {
          e.preventDefault();
          const targetStop = e.shiftKey ? lastStop : firstStop;
          if (targetStop) targetStop.focus();
        } else if (e.shiftKey && idx === 0) {
          e.preventDefault();
          if (lastStop) lastStop.focus();
        } else if (!e.shiftKey && idx === stops.length - 1) {
          e.preventDefault();
          if (firstStop) firstStop.focus();
        }
      }
    }
    if (e.key !== "Escape") return;
    if (modal && modal.id === "revoke-modal-backdrop") closeRevokeModal();
    closeLangMenu();
    if (!$("timed-modal-backdrop").classList.contains("hidden")) {
      closeTimedModal();
    }
  });

  document.addEventListener("click", (e) => {
    if (!$("lang-menu-wrap").contains(e.target)) {
      closeLangMenu();
    }
    document.querySelectorAll(".tooltip-anchor.is-open").forEach((el) => {
      if (!el.contains(e.target)) el.classList.remove("is-open");
    });
  });

  // ---- Event Listeners ----
  $("notify-btn").addEventListener("click", async () => {
    alertsEnabled = !alertsEnabled;
    localStorage.setItem("ml_approval_alerts", alertsEnabled ? "1" : "0");
    if (alertsEnabled && "Notification" in window && Notification.permission === "default") {
      try {
        await Notification.requestPermission();
      } catch (_) {}
    }
    applyStaticCopy();
  });

  $("device-rename-btn").addEventListener("click", async () => {
    const current = (appState && appState.device && appState.device.label) || "";
    const next = window.prompt(t().renamePrompt, current);
    if (next == null) return;
    const trimmed = next.trim();
    if (!trimmed || trimmed === current) return;
    try {
      const res = await apiPost("/approval/api/device-name", { label: trimmed });
      if (res.state) applyState(res.state);
      showToast(t().renameSaved);
    } catch (err) {
      showToast(errorMessage(err.code));
    }
  });

  let logoutInFlight = false;
  $("logout-btn").addEventListener("click", async () => {
    if (logoutInFlight) return;
    logoutInFlight = true;
    const btn = $("logout-btn");
    btn.disabled = true;
    session++;
    stopPolling();
    try {
      await apiPost("/approval/api/logout", {});
    } catch (err) {
      // 401/404 mean the session is already gone. Anything else means the
      // sign-out did not happen: say so and keep the session visible.
      if (!err || (err.status !== 401 && err.status !== 404)) {
        showToast(errorMessage(err && err.code));
        startPolling();
        return;
      }
    } finally {
      logoutInFlight = false;
      btn.disabled = false;
    }
    applyState({ authenticated: false });
  });

  $("pair-code-input").addEventListener("input", (e) => {
    const raw = e.target.value.toUpperCase().replace(/[^A-Z0-9]/g, "").slice(0, 12);
    const grouped = raw.match(/.{1,4}/g);
    e.target.value = grouped ? grouped.join("-") : raw;
  });

  $("pair-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    const errEl = $("pair-error");
    errEl.classList.add("hidden");
    $("pair-submit-btn").disabled = true;
    const generation = ++session;
    try {
      const resp = await fetch("/approval/api/pair", {
        method: "POST",
        credentials: "same-origin",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          code: $("pair-code-input").value.trim(),
          label: $("pair-device-input").value.trim() || undefined,
          platform: guessPlatformTag(),
        }),
      });
      const data = await resp.json().catch(() => ({}));
      if (generation !== session) return;
      if (!resp.ok) {
        errEl.textContent = errorMessage(data.error, data.retry_after_sec);
        errEl.classList.remove("hidden");
        return;
      }
      stopPolling();
      retiredRuns.clear();
      currentSeq = captureRevision = 0;
      $("pair-code-input").value = "";
      applyState(data);
      setConnBadge("live");
      startPolling();
    } catch (_) {
      errEl.textContent = errorMessage("network");
      errEl.classList.remove("hidden");
    } finally {
      $("pair-submit-btn").disabled = false;
    }
  });

  $("timed-switch").addEventListener("click", () => {
    const list = (appState && appState.timed_grants) || [];
    if (list.length > 0) {
      openRevokeModal(null);
    } else {
      openTimedModal();
    }
  });
  $("timed-add-btn").addEventListener("click", () => openTimedModal());

  $("revoke-sessions-btn").addEventListener("click", () => void handleRevokeSessions(null, null));
  $("tm-close-btn").addEventListener("click", closeTimedModal);
  $("tm-cancel-btn").addEventListener("click", closeTimedModal);
  $("tm-confirm-btn").addEventListener("click", submitTimedModal);
  $("timed-modal-backdrop").addEventListener("click", (e) => {
    if (e.target === $("timed-modal-backdrop")) closeTimedModal();
  });
  $("tm-select-ungranted-btn").addEventListener("click", () => {
    const tokens = getExecTokens();
    const activeIds = new Set(((appState && appState.timed_grants) || []).map((g) => g.token_id));
    const mode = $("tm-select-ungranted-btn").dataset.mode;
    if (mode === "ungranted") {
      modalSelectedTokens = new Set(tokens.filter((tok) => !activeIds.has(tok.id)).map((tok) => tok.id));
    } else if (mode === "all") {
      modalSelectedTokens = new Set(tokens.map((tok) => tok.id));
    } else {
      modalSelectedTokens = new Set();
    }
    updateModalCopy();
  });

  $("tm-tier-group").addEventListener("click", (e) => {
    const btn = e.target.closest("[data-tier]");
    if (!btn || btn.dataset.tier === modalTier) return;
    modalTier = btn.dataset.tier;
    updateModalCopy();
  });

  $("tm-preset-row").addEventListener("click", (e) => {
    const btn = e.target.closest("[data-sec]");
    if (!btn || btn.dataset.sec === modalPreset) return;
    modalPreset = btn.dataset.sec;
    updateModalCopy();
  });

  $("tm-hours-input").addEventListener("input", updateModalCopy);
  $("tm-days-input").addEventListener("input", updateModalCopy);
  $("tm-long-confirm-input").addEventListener("input", updateModalConfirmState);
  $("tm-ack-checkbox").addEventListener("change", updateModalConfirmState);
  $("tm-pin-input").addEventListener("input", updateModalConfirmState);
  $("tm-token-select").addEventListener("change", () => {
    const val = $("tm-token-select").value;
    modalSelectedTokens = val ? new Set([val]) : new Set();
    updateModalCopy();
  });

  // Revoke modal listeners
  $("rm-close-btn").addEventListener("click", closeRevokeModal);
  $("rm-cancel-btn").addEventListener("click", closeRevokeModal);
  $("rm-confirm-btn").addEventListener("click", submitRevokeModal);
  $("revoke-modal-backdrop").addEventListener("click", (e) => {
    if (e.target === $("revoke-modal-backdrop")) closeRevokeModal();
  });
  $("rm-toggle-all-btn").addEventListener("click", () => {
    const grants = (appState && appState.timed_grants) || [];
    if (revokeSelectedGrants.size === grants.length) {
      revokeSelectedGrants = new Set();
    } else {
      revokeSelectedGrants = new Set(grants.map((g) => g.grant_id));
    }
    renderRevokeModal();
  });
  $("rm-select-running-btn").addEventListener("click", () => {
    const grants = (appState && appState.timed_grants) || [];
    revokeSelectedGrants = new Set(
      grants.filter((g) => (g.running_jobs || 0) > 0).map((g) => g.grant_id)
    );
    renderRevokeModal();
  });
  $("rm-pick-all-btn").addEventListener("click", () => {
    const grants = (appState && appState.timed_grants) || [];
    revokeSelectedGrants = new Set(grants.map((g) => g.grant_id));
    renderRevokeModal();
  });
  $("rm-abort-checkbox").addEventListener("change", renderRevokeModal);
  $("rm-sessions-checkbox").addEventListener("change", renderRevokeModal);
  $("scheduled-emergency-btn").addEventListener("click", () =>
    void handleEmergencyStopSchedules($("scheduled-emergency-btn")),
  );

  bootstrap();
})();
