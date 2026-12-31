# 更新日志

[简体中文](CHANGELOG.md) · [English](CHANGELOG.en.md) · [日本語](CHANGELOG.ja.md) · [한국어](CHANGELOG.ko.md) · [返回 README](README.md)

本文件记录 MuseLink 的功能更新、安全加固与问题修复，随版本发布与推送同步维护。

## [Unreleased]

## [v0.8.0] - 2026-12-31

### 新增功能
- **新增大文件分块 `raw` 二进制流式上传、断点续传、可选 SHA-256 校验与原子落盘**（[#85](https://github.com/Aenvo/MuseLink/issues/85)）：与读取侧 `raw=1` 对称，`/agent/v1` 现支持通过 `/agent/v1/write/uploads` 创建分块二进制上传会话（默认单块上限 `16 MiB`、单文件上限 `1 GiB`），以 `application/octet-stream` 逐块直传消除 Base64 膨胀与整包内存驻留，支持按已落盘 `offset` 查询与断点续传，提交时原子替换目标文件并返回整文件 SHA-256，仅在创建或提交时提供 `expected_sha256` 才进行比对（中断或校验失败绝不破坏原文件）。
  - 句柄暂存与全生命周期回收：`core/handle/{mod,windows,unix}.rs`、`core/raw_uploads.rs`、`core/api.rs` 与 `service.rs` 抽出跨平台 `StagedWrite`（钉住已验证目录句柄并创建独占临时文件，重命名前后复核目录与目标身份防篡改，支持 `if_version` 条件写；Linux `renameat2(RENAME_NOREPLACE)` / macOS `renameatx_np(RENAME_EXCL)` 排他新建并在网络/FUSE/WebDAV 不支持时复核回退），限制全局并发 4 会话、未提交暂存配额 `2 GiB` 与 30 分钟空闲自动回收，在令牌轮换/停用/撤销、收紧目录写授权、暂停连接、自动更新挂起或退出时即时清理未提交临时文件，并在 `GET /agent/v1/roots` 新增 `write_capabilities` 能力声明与四语 `agent-setup.ts` 接入说明。
- **新增只读协作令牌、单令牌人工审批锁与按异常聚焦的任务详情布局**：关闭文件写入权但开启协作的 Muse 令牌现会自动进入零写权「只读协作」模式（可看进度与提建议，禁止派单/审批/验收/取消），具备写入权的协作令牌以正向「审批与验收任务」能力开关控制是否允许 Muse 直接代批方案与验收（新建令牌默认关闭，即默认仅限本机桌面端或已配对远程审批台人工拍板，存量令牌保持兼容）；任务空间编辑重构为清晰的三分页弹窗，任务详情重构为轮次感知的单源预审意见卡与按异常聚焦层次。
  - 令牌角色与后端强约束：`core/agent_tokens.rs`、`core/access_runtime.rs`、`core/agent_tasks/runtime.rs` 与 `core/api.rs` 新增 `AgentTaskRole`（`assistant_only` / `dispatch_only` / `full_collab`，存量令牌默认向后兼容为 `full_collab`）与 `require_task_approval`（只收紧不放宽，同时覆盖全局直接入箱与空间自动验收），后端创建/更新强制校验 `assistant_only` 零写权与零命令权且禁止发送 `comment` 转向消息、`dispatch_only` 必须开启确认锁，令牌降级时同步收紧在途任务（且自动验收实时复查当前令牌权限）并向子任务透传确认锁，非 Worker `comment`/`advise` 不延长执行或排队超时；在 `/agent/v1/roots` 透出 `agent_task_role` 并于 `/agent/v1/agent-tasks*` 逐接口返回 HTTP 403 硬拦截越权动作；`agent-setup.ts` 四语接入简报同步按角色与确认锁生成定制说明。
  - 桌面治理界面：`agent-connection.tsx` 在 2×3 权限网格内提供联动的「审批与验收任务」开关（首次引导与新建可写令牌默认关闭，重新开启写入或协作权限时仍需单独开启该能力）；`space-edit-dialog.tsx` 重构为「基本信息 / 协作流转 / 条款与限制」三分页；`task-detail.tsx`、`task-sidebar.tsx` 与 `diff-viewer.tsx` 按 `concern > caution > support` 聚合本轮预审意见（新一轮重提后旧意见自动归档不误亮红灯，支持一键「填入打回意见」与低 Token「复制给 Muse」），拆分敏感/越界标识并补齐往轮返工记录；`approval-dialog.tsx` 修正高风险徽标使用语义 `danger` 变体。
- **完善助理机制最小闭环：子任务权限封顶、助理结构化意见、澄清选项结构化答复与托管 CLI 有界自动续跑**：拆分子任务现强制继承并收窄父任务的目录、范围、门控与配额上限，桌面端支持父子任务双向跳转；Muse 助理可通过 `advise` 动作在不改变任务状态的前提下发表结构化参考意见与对照条款（有发言权、无否决权，最终决策仍归主人），澄清提问答复同步记录选项索引；当本机托管 CLI 在审批、澄清或返工节点正常退出并收到用户放行后，支持单任务最多 10 轮有界自动续跑，验收与核验区同步展示最近接手时的仓库/引用变更提醒与空间对齐条款。
  - 子任务权限封顶与父子导航：`core/agent_tasks/{model,collaboration,runtime}.rs` 对携带 `parent_task_id` 的任务强制执行同空间、目录不越界、`scope_paths` 继承或严格收窄、合并父级 `out_of_scope`、不弱化 `require_plan_review`、超时/返工/交接上限不高于父任务，以及嵌套深度 ≤ 3 与单父任务活跃子任务 ≤ 4 的硬约束，并在 `claim_task` 注入 `SUBTASK PRIVILEGE CAP` 提示；`task-detail.tsx` 新增「父任务」与「子任务」折叠导航区块。
  - 助理非否决意见与结构化答复：`model.rs`、`runtime.rs`、`inspection.rs` 与桌面端 `task-detail.tsx` / `task-meta.ts` / `pages/tasks.tsx` 新增 `POST /agent/v1/agent-tasks/{task_id}/reply` 的 `action: "advise"`（请求使用 `message`、`stance` 与可选 `referenced_guardrails`，单任务最多保留 8 条、推送 `assistant_advised` 决策事件且永不修改主状态，桌面卡片提供「转交执行 Agent 核实」单按钮而不阻断主人拍板）及 `action: "answer"` 的 `selected_option_index` 校验与持久化。
  - 托管 CLI 有界自动续跑、桌面可见性与接入简报：`core/cli_runner.rs`、`runtime.rs` 与 `service.rs` 为托管 CLI 会话引入单任务 `MAX_AUTO_CONTINUES = 10` 有界自动续跑（仅在 `managed_cli_session` 且同代进程有正常退出 `exit_code == 0` 证据并收到 `plan_approved` / `plan_rejected` / `clarification_answered` / `revision_requested` / `advice_forwarded` 后无损排队续跑，不计入异常交接次数、绝不在异常退出/超时/升级态续跑、绝不干扰外部 IDE MCP 客户端）；`TaskDetailView` 透出 `last_claim_drift_notices`、`last_claim_stale_context_refs` 与空间 `guardrails`；四语 `agent-setup.ts` 接入简报同步补全 `decisions_only`、`spaces` 条款、`advise`、`selected_option_index` 与 `parent_task_id` 说明。
- **完善自动交接草稿、引用腐烂检测、确定性 Token 预算与空间约束地基（v0.8.0 阶段二）**：当任务中断重排或托管 CLI 异常退出未留交接摘要时，MuseLink 现会在锁外自动汇总 Git 改动、最近消息与方案摘要生成结构化交接草稿，并明确标注未经前序 Agent 确认；接手时自动校验工作区 `HEAD` 漂移与 `context_refs` 文件内容变化，并对历史膨胀字段施加确定性定长预算（硬契约与累积账本永不截断，支持按需分节拉取与助理决策事件过滤）；同时在验收面板区分「MuseLink 独立核验」与「Agent 自报」，并为任务空间新增默认边界与精简对齐条款（`guardrails`）。
  - 自动草拟与断电自愈：`core/agent_tasks/collaboration.rs`、`core/cli_runner.rs` 与 `service.rs` 在无 `progress_summary` 的 `requeue`（含超时/失败/重启恢复）及托管 CLI 对 `Planning`/`Running` 任务异常退出时，于锁外采集 Git 证据、最近 3 条 `messages` 与 `plan.summary` 自动草拟 `PreviousAttempt`（置 `auto_drafted: true`，并在 `claim_task` 的 `boundary_notice` 与桌面端卡片显式警示未经前序 Agent 确认）；`store.rs::load_all()` 启动时自动从既有任务补齐 `idempotency-index.json` 缺失条目。
  - 防旧包与确定性 Token 治理：`runtime.rs` 与 `git_ops.rs` 在 `claim_task` 锁外比对 `previous_attempt.head_commit` 及同仓/继承上游 `head_commit` 并输出 `drift_notices`，且通过 `core/handle/` 对授权范围内 ≤ 2 MiB 的 `spec.context_refs` 计算/复核 SHA-256（静默跳过受保护、敏感、重解析或超限路径，不改变 `spec_hash`）并返回 `stale_context_refs`；`McpClaimPayload` 对 `upstream_contexts[].summary`（单条 ≤ 1.5 KiB、总和 ≤ 8 KiB）、`messages`（最新 8 条）、`clarifications`（全部未答 + 最新 3 条已答）与 `previous_result_summary`（≤ 2 KiB）实施确定性封顶与计数标记；`muselink_get_task` 新增可选 `sections` 分节全文拉取（保持 11 个 MCP 工具不变）；`/agent/v1/agent-tasks/feed` 新增 `decisions_only=true` 基于 `last_decision_seq` 屏蔽普通进度杂讯。
  - 证据分档与空间约束：`model.rs`、`mcp_server.rs`、`inspection.rs`、`lib.rs` 及桌面端 `task-detail.tsx` / `pages/tasks.tsx` 为 `VerificationRun` / `ChecklistItem` 预留 `source` 档位（`self_reported` / `system_verified` / `peer_reviewed`，MCP Worker 提交强制服务端覆写为 `self_reported` 防止伪造），并在验收区清晰分层展示；`TaskSpace` 新增 `default_out_of_scope`、`default_max_handoffs`、`default_max_revisions`、`default_timeout_sec` 与 `guardrails`（硬上限 ≤ 8 条、单条 ≤ 120 字），自动注入 `claim_task`、参与越界检测并透出给 `/agent-tasks/spaces` 对账（暂不暴露 Loop 触发器 UI）。
- **新增闹钟式定时预约放行与远程审批台协作拍板**（[#68](https://github.com/Aenvo/MuseLink/issues/68)、[#74](https://github.com/Aenvo/MuseLink/issues/74)、[#77](https://github.com/Aenvo/MuseLink/issues/77)、[#80](https://github.com/Aenvo/MuseLink/issues/80)）：桌面端支持创建一次性或长期重复的限时免审批窗口（Tier 2 沙箱档支持单窗 ≤24h、长期重复；Tier 3 完全放行档限制单窗 ≤12h、预约合计任意 24h 留白 ≥12h 及连续闲置自动暂停并支持一键恢复），激活前 5 分钟显示安静预警条；跨设备远程审批台（`/approval`）同步支持查看预约、免 PIN 跳过/暂停/急停、恢复由远程单条暂停且权限未变的预约（完全放行档须已设 PIN、急停与桌面暂停仅限桌面恢复，全程记入本机日志），以及直接批准或验收协作任务方案与结果。
  - 定时规则与防篡改：`core/scheduled_grants.rs` 使用零新增依赖的 RFC 2104 HMAC-SHA256 与随机生成密钥对计划表签名并配单机防回滚锚点（密钥经 Windows DPAPI / macOS Keychain / Linux `secret-tool` 保护存储；无 Keyring 或受限创建/重置时 Unix 端回退至 `core/token/private.rs` 受保护文件），绑定确定性 `exec_scope_fingerprint`（不含进程随机盐与备注，重启与改备注不误杀闹钟；编辑保留暂停/跳过/闲置状态并校验版本防并发覆写；Tier 3 激活前先落盘已消费窗口记录与用量历史再放行，并按真实时间戳复核滑动 24h 上限以防夏令时越界与时钟回拨重启重放）；运行中窗口严格仅存内存，重启落窗或暂停连接时不补放。
  - 桌面与远程界面：新增 `scheduled-grants-section.tsx`、`scheduled-grant-dialog.tsx`（支持起止时间选择与沙箱档多令牌批量创建）与 `App.tsx` 安静预警条（带 `expected_start_at_ms` 防错跳窗口），运行期或离线切换系统时区时按本地日历日期锚点精确重算重复周期下次触发时间并保留「跳过下次」选择（遇到无日期锚点且跨区/跨日期变更线存在歧义的完全放行记录则保守暂停待人工确认）；`remote_approval_api.rs` 与 `remote_approval_assets/*` 新增免 PIN 跳过/暂停/急停路由、`POST /api/scheduled-grants/{id}/resume`（仅允许恢复经远程单条暂停 `paused_remotely` 且权限指纹未变的规则，Tier 3 强制要求桌面已配置 PIN、Tier 2 已设 PIN 时校验并写入本机审计日志，急停/桌面暂停/权限变更/闲置暂停均禁止远程恢复且严禁远程创建/编辑/删除）、跨时区浏览时的主机时区偏移轻提示，以及 `POST /api/task-reviews/{id}/decide`（带跨轮次 `expected_review_seq` 防误批、全动作 PIN 校验、本机绝对路径脱敏与 `token_id = None` 人工确认语义）。
- **新增受控本机入队通知（Hook）与空间仅认领池**（[#79](https://github.com/Aenvo/MuseLink/issues/79)）：任务空间可设为「仅等待外部认领（不自动启动 CLI）」，方便多个外部 MCP 工具自主接单；同时新增默认关闭、仅限桌面端配置的本机入队通知（支持回环 HTTP Webhook 与固定参数无 Shell 本机程序），在已批准任务进入待认领队列时仅发送脱敏元数据通知，高风险审批节点绝不自动触发。
  - 空间池与 Hook 安全边界：空间策略新增 `disable_auto_cli`；`core/enqueue_hooks.rs` 严格校验 `http://127.0.0.1:<port>` / `http://[::1]:<port>` 字面量（禁重定向与代理），本机程序禁止位于已授权可写目录内（保存与执行前双重校验）、禁止网络路径/重解析点/Shell 解释器、强制 `env_clear()`（代理环境变量严格净化为无凭据规范端点）与动态写保护独立桶（`DynamicWriteProtected.enqueue_hooks`），采用独立并发槽位并在槽满时按队列有序等待（测试结束与配置切换不补发无关通知）、按实际认领时间自适应延长超时、在最近触发记录中展示脱敏失败分类摘要，以 Windows `ChildJob` / Unix `killpg` 回收整棵子进程树并在 `suspend_for_update` / `shutdown` / 关闭总开关时即时取消排空。
- **新增 Tailscale 组网一键只读自查、稳态轮询间隔与未知 MCP 客户端按需公开**（[#75](https://github.com/Aenvo/MuseLink/issues/75)、[#76](https://github.com/Aenvo/MuseLink/issues/76)）：「连接」页新增全程只读的「一键只读自查」弹窗，检测同网设备、Tailscale 健康提示及暴露在非回环地址的高风险端口并提供可复制排查命令（不修改系统设置）；「设置 → 常规」新增稳态健康检查间隔（`15 / 30 / 60 / 120` 秒）；未知本机 MCP 客户端接入后默认仅本地显示，可在「连接 Agent」页一键开启「向 Muse 公开」（30 分钟未活跃自动隐藏）。
  - 对应 `tunnel.rs::run_tailscale_mesh_audit`、`tailscale-mesh-audit-dialog.tsx`、`service.rs::set_health_poll_interval`、`local-mcp-card.tsx` 与 `discovered_mcp_clients`。

### 优化
- **增强调用方可观测性：排队超时关注告警、字段级 400 错误提示与 `/roots` 能力摘要**（[#80](https://github.com/Aenvo/MuseLink/issues/80)、[#86](https://github.com/Aenvo/MuseLink/pull/86)，感谢 [@yuxino](https://github.com/yuxino)）：排队超过 3 分钟仍无人认领的任务会自动标记 `needs_attention`（原因 `queued_unclaimed_timeout`）并在桌面任务列表与详情中提醒；协作接口先校验令牌与协作权限再反序列化，请求体有误时返回有界、脱敏的字段级 `field_errors`（含字段名、错误码与期望类型/枚举提示，绝不回显原始值或敏感键名）与 `hint`；`GET /agent/v1/roots` 新增只读 `exec_capabilities` 与 `search_index_status` 摘要，减少调用方盲猜。
  - 在 `core/api.rs` 中将协作建单与回复反序列化置于令牌和协作权限校验之后，新增上限 16 条的脱敏字段诊断器（覆盖缺失、类型不符含数组下标、枚举非法、重复别名与 `<redacted>` 脱敏未知键）及编译期字段同步守卫；四语 `agent-setup.ts` 同步补充 `/roots` 摘要字段与 `POST /agent/v1/agent-tasks` 及 `/reply` 各动作的最小 JSON 示例。
- **收敛助理评审流并完善 Windows 托管 Worktree 未提交交付闭环**（[#78](https://github.com/Aenvo/MuseLink/issues/78)）：任务详情移除易误导的助理建议快捷按钮，改为「转交执行 Agent 核实」（独立上限 `MAX_ADVICE_EVALS = 6`，不扣减返工配额）且不阻断主人直接批准/验收；托管 Worktree 中提交未提交改动且通过完整性、敏感路径、越界与漂移校验时，可在任务分支执行窄范围服务端本地提交（不自动 merge/push）并显式标注提交/未提交状态。
  - 同步将人工确认驱动的托管 CLI 续跑上限放宽至 `MAX_AUTO_CONTINUES = 10`，并明确 `dispatch_only` / `require_task_approval` 均允许主人通过桌面端或已配对 `/approval` 确认。
- **优化 `/agent/v1/exec` 审批衔接：支持单次等待审批、结构化轮询提示与待审自动去重**：非终态 `202` 响应现附带 `poll_url` 与 `next_action: "poll_until_terminal"` 提示调用方持续轮询不中断对话；新增可选字段 `wait_for_approval: true` 允许在单次请求中等待审批与执行结果（默认 `false` 保持既有兼容），且同一令牌在原审批未过期前重复提交相同命令会自动复用原 `job_id` 与审批请求，避免反复弹窗。
  - 在 `core/exec_policy.rs`、`core/exec_runtime.rs`、`core/api.rs` 与 `service.rs` 中新增 `ExecRequest.wait_for_approval`、`ExecJobView.{poll_url,next_action}`、按令牌与完整命令负载匹配的 `AwaitingApproval` 去重（审计事件 `awaiting_approval_dedup`，不延长审批有效期），以及 `wait_exec_job_view` 共享锁外等待链路；同步更新四语 `agent-setup.ts` 轮询与封装脚本指引。

### 修复
- **区分协作权限禁用与缺少可写目录的 HTTP 403 错误提示**（[#75](https://github.com/Aenvo/MuseLink/issues/75)）：令牌开启了协作权限但缺少同时具备读写权限的本地根目录时，不再误报 `agent_tasks_disabled`，改为返回独立的 `token_missing_writable_root` 错误码与清晰提示。
- **区分 Windows 沙箱初始化失败与 Worktree Git 元数据拒写指引**（[#78](https://github.com/Aenvo/MuseLink/issues/78)）：完善受限环境下执行 `git commit` 被拒时的指引与诊断分类，避免 Worker 误释放任务或把两类 Windows 故障混为一谈。
- **修复远程审批台长文本排版溢出、配对码提示与全部令牌停用时的权限页引导**：优化移动端与 Safari `/approval` 协作方案页长风险标签换行及英文单词自然折行，修正跨设备配对码位数文案、全部 Muse 令牌停用时权限页的引导提示，以及开发隔离模式下远程审批台的本地暴露面标识。
  - 对应 `core/remote_approval_assets/app.css`、`service.rs::exposure_info`、`remote-approval-panel.tsx`、`pages/roots.tsx` 与四语 `messages.ts`。

## [v0.7.5] - 2026-12-27

### 新增功能
- **支持空间级协作治理、干净时自动验收、批量验收与可恢复结果签收**：现在可在每个任务空间独立配置默认执行工具、收件确认方式、默认工作区、验收方式（默认 / 仅桌面人工验收 / 干净时自动验收）与「强制先审方案」；「干净时自动验收」仅在 Git 证据完整且零漂移、零敏感/越界路径、无失败自检与无不可逆副作用时自动收口，任一条件不满足立即回退人工复核；同时新增桌面端批量验收弹窗（支持高对比滚动、快捷全选/仅选干净项、完整跳过明细与自动分片）以及可跨重启恢复的 `pending-results` / 幂等 `result-ack` 结果签收链路。建议现有用户在「连接」页重新复制最新接入说明发给 Muse 以启用完整巡检与签收能力。
  - 在 `core/agent_tasks/{model,runtime,inspection}.rs`、`core/api.rs`、`core/mcp_server.rs` 与 `service.rs` 中新增 `SpacePolicy`、`EffectivePolicy`、`AcceptanceMode`（`user` / `muse` / `auto_when_clean`）及原子保存接口 `update_space_with_policy`；实现五层路由优先级（`routing_override > spec.target_worker > space_default_worker`（创建时快照）`> global.auto_run_tool`（调度时动态读取）`> None`，无工具则不自动启动，仅认领目标不降级为全局 CLI）且严格遵守全局 `auto_run_enabled` / `allowed_auto_tools` 白名单不越权自动拉起；在 `evaluate_auto_accept_gate` 中强制校验 `git_available`、`evidence_complete == Some(true)`、工作区干净基线（受管隔离副本核验主仓库 `HEAD`、分支引用、暂存/工作树 diff 与经句柄校验的授权范围内未跟踪文件并做采集前后稳定性复核，主目录既有未提交草稿未变动时不误拦，检测到原地改写/回滚/新增脏文件、`HEAD`/分支变动、脏子模块、范围外未跟踪文件或快照不全/不稳定均 fail-closed 回退人工复核；原地与外部目录严格拦截脏基线）、零漂移/敏感/越界路径、零待验证项、检查清单无 `Failed`/`Blocked` 及历史与当次零不可逆副作用；持久化 `TaskRecord.result_ack_required` 与 `result_acked_at` 并提供令牌隔离的 `GET /agent/v1/agent-tasks/pending-results` 与幂等 `POST /agent/v1/agent-tasks/{task_id}/result-ack`（存量 `<= v0.7.4` 已完成任务不洪泛，同步联动 `feed`）；新增 `batch_accept_agent_tasks`（含空间与 `last_change_seq` 快照校验）及前端 `pages/tasks.tsx` 空间策略配置、批量验收（自动 50 条分片、漂移/缺失交付默认不勾选、完整跳过 ID 与原因明细）与四语 `agent-setup.ts` 接入指引更新。
- **支持将 WorkBuddy、CodeBuddy 与 DeepSeek Harness（`dsh`）作为仅认领定向派单目标**（[#75](https://github.com/Aenvo/MuseLink/issues/75)）：新增 `workbuddy`、`codebuddy`、`dsh`（兼容 `deepseek-harness` 别名与真实握手名 `dsh-mcp-client`）三个受控外部 MCP 目标，复用现有定向路由、防误抢、`connected_mcp_workers` 在线探测、空间默认执行工具、远程审批台路由标注、官方品牌图标与桌面端专属接单提示词，不做自动拉起，保持治理边界清晰。
  - 在 `core/cli_runner.rs`、`core/mcp_server.rs`、`src/lib/cli-tools.ts`、`src/components/tasks/{brand-logos.tsx,task-meta.ts}`、`src/pages/tasks.tsx` 与 `core/remote_approval_assets/app.js` 中扩展 `TargetWorker` 至 11 个标准 ID，补齐 `dsh-mcp-client` / `workbuddy-mcp-client` / `codebuddy-mcp-client` 严格客户端映射与官方 DeepSeek 鲸鱼 SVG 图标，并同步更新 MCP `muselink_list_tasks` / `muselink_claim_task` 工具 Schema 与桌面端品牌标签/接单提示词。
- **审慎放宽完全放行（Tier 3）单次上限至 72 小时并强化风险暴露面提示、组网自查提醒与逐条调整入口**（[#74](https://github.com/Aenvo/MuseLink/issues/74)）：在坚持单令牌互斥、仅内存生效（重启/更新/暂停即清空）、双时钟防休眠与完整审计的前提下，将完全放行的单次上限从 24 小时放宽至 72 小时（3 天）；开启完全放行时桌面端与远程审批台均区分并高亮当前连接暴露面（Tailscale Funnel / Cloudflare 公网 / Tailnet 内网），超过 24 小时强制等待、手输天数确认，且远程端必须已在桌面配置高风险确认密码（PIN）方可开启；同时在「连接」页为 Tailscale 组网新增默认折叠的端口与共享自查提醒（仅提示，不改动系统设置），并为每条已生效授权新增「调整」入口，所有令牌均已授权时也能直接续期或切换档位。
  - 在 `core/exec_runtime.rs`、`core/remote_approval_api.rs`、`service.rs`、`src/pages/roots.tsx`、`src/components/timed-grant-dialog.tsx` 与 `core/remote_approval_assets/app.js` 中放宽 `MAX_TIMED_GRANT_FULL_SECS` 至 72 小时，新增 `requires_configured_pin` 强制校验、跨请求单令牌互斥、单锁原子读取 `exposure_info()`、四语暴露面警示卡片与按令牌预填的「调整」入口及回归测试。

### 优化
- **新增托管 CLI 正常退出「核验中」有界握手**：托管 CLI 以退出码 0 结束且尚有在途 MCP 交付落盘时，先进入最长 3 秒的「核验中（`verifying`）」过渡态等待结果确认，避免正常完成瞬间误闪「执行中断」或被误判为权限软拒绝，并在核验过渡期间隐藏「停止执行」按钮防止误打断最终落盘。
  - 在 `core/cli_runner.rs`、`core/cli_model.rs` 与 `core/agent_tasks/runtime.rs` 中实现锁外 `verify_zero_exit` 握手、`Execution.delivered` 按次运行归属绑定（防止跨轮重排队窃取交付归属）以及紧邻 `active.insert` 后的 `RunSlotGuard` RAII 槽位保护。

### 修复
- **修复 Tailscale 就地更新或短暂重启后隧道巡检永久停止的问题**（[#76](https://github.com/Aenvo/MuseLink/issues/76)）：此前 Tailscale 客户端就地升级短暂退出或重连时，会被误判为永久配置冲突（`Health::Conflict`），导致后台巡检彻底停止、必须重启 MuseLink 才能恢复；现已将瞬态未运行/重连与永久配置冲突严格区分，Tailscale 升级恢复在线后会自动重检并恢复连接。
  - 在 `tunnel.rs` 中将 `verify_tailscale_https_ready` 返回值拆分为 `TailscaleHttpsReadyError::{Transient, ConfigurationConflict}`：仅在节点已运行且未禁用在线重连而 `CertDomains` 缺失时置 `configuration_conflict = true`；CLI 瞬时失败、状态解析失败、`BackendState != "Running"` 或节点离线重连中均保持 `Health::Degraded` 走既有指数退避自动恢复，并补充 `issue76_tailscale_transient_outage_does_not_freeze_conflict_and_recovers` 回归测试。
- **补齐远程审批台协作任务错误四语本地化并区分完全放行错误码**：跨设备远程审批页（`/approval`）现已为任务不存在、状态已变化、正在删除、已归档、确认超时、功能关闭等协作错误提供完整四语提示且绝不泄露主机路径，同时将「多令牌同选」与「已有其他 Muse 开启完全放行」拆分为独立错误码，跨语言切换时映射依然稳定。
  - 在 `core/remote_approval_api.rs`、`core/exec_runtime.rs` 与 `core/remote_approval_assets/app.js` 中统一 `task_approval_error` 静态白名单错误码映射、拆分 `400 full_single_token_only` 与 `409 full_grant_conflict`（以 `Language::text` 四语集合做与当前语言无关的分类匹配），并补充 Safari 11.1+ 兼容四语字典与端到端 Playwright/Rust 回归。
- **修复无定向任务迟到认领竞态与 MCP 客户端会话/身份登记边界问题**：无显式定向目标的托管 CLI 任务在进程先退出后不再允许凭旧 `cli_run_id` 迟到认领卡死在执行中；同时修复 Streamable HTTP MCP 客户端握手后自动发送 `GET /mcp`（405）会意外注销会话导致客户端从能力列表消失的问题，并加固了 MCP 严格 `checklist`/`verification_runs` 校验、按工具隔离的 30 分钟活跃时间戳与记录活动前的 `worker_kind` 控制字符/品牌冲突校验。
  - 在 `core/agent_tasks/{model,runtime}.rs` 与 `core/mcp_server.rs` 中将 `cli_run_id` 校验移至 `claim_with_run` Phase 1 无条件执行并保留 Phase 1 绑定、移除 `handle_mcp_get` 中对 `remove_session_from_headers` 的误调用（仅保留 `DELETE /mcp` 显式注销并补全 `WorkBuddy Connector`/`codebuddy-code` 等真实握手名）、将 `ConnectedMcpClient` 活跃时间改为按 `TargetWorker` 隔离的 `trusted_worker_seen_at`、在记录活动前经 `worker_kind_arg` 与 `infer_mcp_client_target_worker` 完成合法性与会话品牌冲突校验，并收紧 `muselink_submit_result` 结构化数组解析。

## [v0.7.4] - 2026-12-25

### 安全修复
- **加固协作任务跨令牌隔离与删除/撤销并发防护**：回复、取消或引用依赖任务时先验证令牌可见范围再检查删除预留，无权访问的任务不再透露是否正在删除或清理副本；同步消除了任务删除与交棒、外部合并同步及令牌撤销并发时的状态冲突，并在 Git 文件名无法无损解码时自动进入保守保护分支。
  - 在 `core/agent_tasks/{runtime,collaboration}.rs` 中将全部任务读写变更及 `submit_task` `depends_on` 校验调整为先执行 `visible_for` 再校验 `st.deleting` 与副本预留（非所有者统一返回 `NotFound` / 404，合法所有者冲突返回 `Conflict` / 409），为 `cancel_task` 等变更入口补齐 `st.deleting` 与 `TaskWorktreeOpGuard` 保护，离锁执行 Git 后重获状态锁复核删除预留并完善撤销补偿与逐条降级；在 `git_ops.rs` 中以 `-z` 逐项校验 UTF-8 路径，完整支持 0 commit 新建空 Git 仓的首笔提交证据采集，解码或子命令采集失败时将 `collection_complete` / 持久化 `evidence_complete` 置为 `false` 并自动写入显式 `drift_warnings` 人工复核警告。

### 新增功能
- **支持协作任务定向指定执行工具、能力查询与防误抢**（[#70](https://github.com/Aenvo/MuseLink/issues/70)、[#71](https://github.com/Aenvo/MuseLink/issues/71)）：Muse 现可在派发任务前通过 `GET /agent/v1/agent-tasks/capabilities` 查询允许自动执行的工具与已接入的本机 MCP 客户端（仅返回抽象工具标识，不暴露本机路径或配置），并在派单时通过 `target_worker`（兼容别名 `target_agent`）定向指派 Claude Code、Codex、Antigravity，或 Cursor、OMP、OpenCode、Windsurf、Cline 等外部 MCP 客户端；定向任务严格防其他工具误抢，支持按工具独立开启自动执行与独立冷却，桌面端任务顶部路由行可一键改派、恢复原定执行人、查看待确认过期倒计时并按目标工具复制接手指令。建议现有用户在「连接」页重新复制最新接入说明发给 Muse 以启用该能力。
  - 在 `core/agent_tasks/{model,runtime,handoff}.rs`、`core/api.rs`、`core/mcp_server.rs`、`core/cli_runner.rs`、`profile.rs` 与 `service.rs` 中新增 `TargetWorker`（3 个托管 CLI + 5 个外部 MCP 客户端及 `target_agent` 别名）、`GET /agent/v1/agent-tasks/capabilities`（返回 `available_workers` 与活跃 `connected_mcp_workers`，零路径泄露）、按工具粒度启停的 `allowed_auto_tools`（旧版迁移不静默扩大自动执行授权）、按工具独立冷却队列与 FIFO 先进先出自动调度（交棒后显式改派可自动拉起接力一次，单飞合并高频事件唤醒）、连接识别与认领统一的 `worker_kind` 别名校验、`/capabilities` 30 分钟活跃 MCP 窗口、桌面端 `AgentTasksSnapshot.connected_mcp_workers` 统一快照与 `override_agent_task_worker` 改派/恢复、防错窗口接手提示及跨设备远程审批台（`/approval`）定向路由展示；同步更新四语 `agent-setup.ts` 的能力查询、定向派单与 `accept` 自动收口指引。
- **自动探测 Codex Desktop 桌面版内置 CLI**：在 Windows 与 macOS 上未单独安装全局 `codex` CLI 时，MuseLink 现会自动发现 Codex Desktop 桌面应用内置的命令行程序并标注「可用 · 桌面版」，开箱即可用于一键/自动执行与模型探测，无需手动填写自定义路径。
  - 在 `core/cli_adapters.rs`、`core/cli_runner.rs` 与 `service.rs` 中新增 `DetectedCliSource::DesktopApp` 自动探测，校验二进制指纹与符号链接/重解析真实目标并在探针运行前将其纳入 `AccessRuntime` 动态写保护（解析失败或位于网络共享时 fail-closed 拒绝），前端与 VS Code / Cursor 版 Claude Code 插件保持一致的来源标注与悬停详情。
- **新增西班牙语 README 使用文档**（[#72](https://github.com/Aenvo/MuseLink/pull/72)，感谢 [@iglm](https://github.com/iglm)）：新增完整的西班牙语文档 `README.es.md`，并在各语言 README 顶部语言切换栏补充 `Español` 入口，方便西班牙语社区了解与部署 MuseLink。
  - 新增 `README.es.md` 并同步更新中、英、日、韩四语 `README*.md` 顶部导航栏；调整 `scripts/generate-release-notes.ps1` 的 `-ValidateSync` 校验逻辑，在保持中/英/日/韩 4 个官方应用语言严格 `README` + `CHANGELOG` 成对同步的同时，允许社区仅贡献单文件 `README.<locale>.md` 而不阻塞 CI。

### 优化
- **重构 Git 子进程有界超时清理与服务锁外 I/O 底座**：全部任务相关 Git 调用现均受硬超时与输出上限约束，超时或取消时立即回收整棵子进程树；同时将 CLI 探测与桌面状态写盘移出核心状态锁，显著降低大仓库或慢磁盘环境下的卡顿风险。
  - 在 `core/agent_tasks/git_ops.rs`、`core/cli_runner.rs` 与 `clipboard.rs` 中实现有界 `GitDeadline`、全路径子进程树回收（Windows `ChildJob` / Unix 正常退出与超时统一 `setsid`+`killpg` 清场、Linux 剪贴板子进程有界超时收尸）与超时副作用复核；在 `core/cli_runner.rs` 与 `service.rs` 中将 `probe_all_tools` 移出 `self.inner.lock()` 并新增 `desktop_save_lock` 串行落盘（严格维持 `cli_path_save_lock → desktop_save_lock → desktop` 锁序），并补充 `v0.7.3` `DesktopState` / `TaskRecord` / `TaskSpec::compute_hash()` 兼容快照回归测试与 `TaskEvent.status` 前向降级容错反序列化。
- **优化模型搜索短前缀精确命中与协作工作台交互体验**：在模型搜索框中输入短前缀或精确模型 ID 时，精确匹配项现优先置顶并支持直接回车选中；同步精简模型下拉列表与思考档位标签、统一任务顶部路由行与右上角菜单分层、扩大侧栏任务空间点击热区，并打磨已归档协作弹窗视觉层次。
  - 在 `src/components/tasks/cli-model.tsx` 中修复 `ModelListPanel` 短前缀排序、键盘焦点/悬停/回车与输入法组合态同步，扁平化模型列表并将已存默认项置顶标记「默认 ✓」、定向任务弹窗隐藏重复顶部工具切换栏、思考档位首项更名为「默认」并保留全部 9 档动态思考级别；在 `task-detail.tsx`、`task-sidebar.tsx`、`archived-collab-dialog.tsx`、`pages/tasks.tsx` 与四语 `messages.ts` 中统一路由行品牌图标齐平、新增待确认任务实时过期倒计时、整理「⋯」菜单为白字副本操作 → 分割线 → 归档 + 唯一红色删除项并优化归档弹窗交互。

### 修复
- **修复交棒后误重复自动拉起、子目录空仓首提漏采与归档长列表滚动截断**：重新开放的任务现严格等待人工执行、改派或外部 Agent 领取，显式改派后本代次仅自动启动一次；空 Git 仓库在子目录中创建首笔提交时完整采集全仓相对路径与敏感文件告警，并修复了归档弹窗长列表无法滚至末行的问题。
  - 在 `core/agent_tasks/{model,runtime}.rs`、`core/cli_runner.rs` 与 `service.rs` 中将 `auto_dispatch_eligible()` 校验贯通候选扫描、工作区准备、晋升守卫与派生前原子落盘（同时为自动接力补齐前任进度提示、为单飞门闩采用 `SeqCst` 与入池前 RAII 守卫、统一 MCP `worker_kind` 控制符预检）；在 `git_ops.rs` 中为首提 `ls-tree` 补齐 `--full-tree`、为有基线 `git diff` 显式加 `--no-relative` 免疫 `diff.relative=true` 配置，并在原仓失联或新增提交超 32 条时显式标记证据不完整；在 `cli_runner.rs` 中于 Unix 下通过 `waitid(..., WNOHANG | WNOWAIT)` 先清理进程组再回收组首；在 `archived-collab-dialog.tsx` 中为分组容器补齐 `shrink-0` 解除滚动裁切，并同步四语重开提示与五语 README Stars 链接。
- **根治任务确认/接取后界面刷新延迟、长时间转圈与误报 `task is not awaiting approval` 的问题**（[#73](https://github.com/Aenvo/MuseLink/issues/73)）：拆分通知与快速列表热路径以避免重复磁盘遍历与慢 Git 查询，审批操作现即时以权威结果落态并阻止延迟返回的旧列表回退状态，快速重复点击或大量任务下不再长时间转圈；同时修复打开已归档任务旧通知触发反复刷新的问题。
  - 在 `core/agent_tasks/{runtime,collaboration}.rs` 与 `service.rs` 中新增纯内存 `list_tasks_for_notifications()`、跳过归档与磁盘遍历的快速列表路径、带写操作失效的 15 秒 `worktree_unmerged_cache` 与单调递增 `AgentTasksSnapshot.change_seq`（补载旧终态任务时推进全局 `change_seq` 并推送变更通知），并补齐 `"task is not awaiting approval"` 四语本地化；前端 `pages/tasks.tsx` 与 `archived-collab-dialog.tsx` 改由 `change_seq` 驱动单飞合并刷新与失败尾部补拉、按 `last_change_seq` 合并防止旧快照覆盖、为单项与批量审批共享在途保护、按通知 `nonce` 单次补拉缺失目标、支持归档列表手动刷新与显式刷新复核外部合并结果，未实测磁盘体积前不再显示为 `0 B`。
- **修复回收站清理选择被延迟详情重置、隔离副本补丁导出缺口与非 ASCII 别名编码回归**（[#67](https://github.com/Aenvo/MuseLink/issues/67)）：移至回收站时关闭副本清理后，延迟返回的任务详情不再重新勾选它，详情加载失败时禁止危险确认并支持重试；同时彻底封堵隔离副本清理与分离 HEAD 场景下跳过补丁导出的风险，并补齐非 ASCII 根目录别名编码回归验证。
  - 在 `pages/tasks.tsx` 中以请求序号与用户显式选择守卫回收站异步详情水合（失败、空对象或过期响应均 fail-closed 禁止确认且保持取消可用）；在 `core/agent_tasks/{git_ops,runtime}.rs` 中修复分离 HEAD 补丁导出、`cleaned=true` 状态落盘及未合并改动保护；在 `core/api.rs` 补充非 ASCII 根目录别名与中文路径经 `/agent/v1/read?raw=1` 的端到端编码回归测试。

## [v0.7.3] - 2026-12-23

### 新增功能
- **支持本机 CLI 执行模型与思考档位记录、默认配置及单次下拉切换**：现在可在「连接 Agent → 管理模型」为 Claude Code、Codex 与 Antigravity 分别保存默认模型与思考档位，也可在待接取任务底部通过无边框轻交互切换器直接下拉切换本次工具、模型与档位（Codex 自动列出本机缓存模型及各模型真实支持的推理档位、Claude 汇总本机配置与常用别名、Antigravity 按需获取 `agy models` 可读标签）；派单时按各 CLI 真实优先级记录配置/自报模型与档位到本地账本（不外发），详情页头部直接展示模型与档位并支持点击就地弹层查看完整明细，缺失或旧版任务显示「未知」。
  - 新增 `core/cli_model.rs`、`DesktopState.agent_task_cli_efforts` 与桌面专用封装 `DesktopTask`（`cli_executions` 上限保留 32 条、`cli_interrupted` 与 `mcp_reported_model` 仅经桌面 IPC 展示，不进入 `AgentTaskStatusView`、`McpClaimPayload` 或 `TaskResult` 对外协议，且在写入与读取 `TaskResult.self_reported_usage` 时严格按数值指标白名单剥离模型与档位字段）；按真实优先级解析 Claude（进程 `ANTHROPIC_MODEL` > 仅补齐 `~/.claude/settings.json` 未配置项的插件白名单 env > 各层 `settings*.json` 的 `env.ANTHROPIC_MODEL`/`model` > `ANTHROPIC_DEFAULT_MODEL`，并读取 `CLAUDE_CODE_EFFORT_LEVEL`/`effortLevel` 与透传 `--effort`）、Codex（规范化 Windows 路径校验可信项目最近 `.codex/config.toml` > 0.134+ 独立 `<profile>.config.toml` > `$CODEX_HOME/config.toml`，只读 `$CODEX_HOME/models_cache.json` 生成候选与每模型 `supported_reasoning_levels`，切换模型时自动清除不兼容档位、透传 `-c model_reasoning_effort=` 并从启动头采集 `reasoning effort`）与 Antigravity（`settings.json` 非空 `model`/`effort` > Enterprise Gateway `models.defaultModelId`，按实际可执行路径缓存 `agy models` 完整 `id`/`label` 对并支持 `--effort`）；同步接入 Claude `--output-format json` `modelUsage`、Codex 框定启动头与 `model rerouted` 及 MCP `muselink_submit_result` 的 `self_reported_usage.model` 与 `cli_run_id` 精确认领绑定，前端落地单层锚定下拉 `LaunchModelPopover`、就地详情弹层 `TaskModelBar` 与 `ModelDefaults`。
- **支持 Antigravity CLI（`agy`）无头托管自动执行与专属治理**（[#66](https://github.com/Aenvo/MuseLink/issues/66)，感谢 [@LeafBanks](https://github.com/LeafBanks) 建议）：现在可在「连接 Agent」页将 Antigravity（`agy`）设为默认执行工具或在任务详情中点击「立即执行」，任务确认后即可自动拉起 `agy` 在独立副本内承接任务，并提供一键 `agy mcp add` 绑定命令与首次登录提示；托管执行使用你本机 CLI 账号与额度，MuseLink 负责确认入箱、隔离副本、超时清理与 Git 证据验收。
  - 在 `core/cli_adapters.rs` 与 `core/cli_runner.rs` 中新增 `LocalCliTool::Antigravity` 适配器：跨平台自动探测（Windows 覆盖 `%LOCALAPPDATA%\agy\bin`，Unix 覆盖 `~/.local/bin` 等目录）、离线 `agy --version` 只读探针（避免触发 OAuth 浏览器弹窗）、通过 `stdin` 传递精简提货单并显式绑定 `--mode=accept-edits`、会话级临时 `--settings {"permissions":{"allow":["mcp(muselink/*)"]}}`（仅放行本地 `muselink` MCP，不改写用户 `settings.json`，绝不默认传 `--dangerously-skip-permissions`）与显式 `--print-timeout`；在 `post_exit_check` 中同步识别未认领与已认领滞留下的无头权限软拒绝（`soft-deny` 退出码 `0`）以及未登录提示，避免静默误报成功。
- **自动检测 VS Code / Cursor 中的 Claude Code 插件版并安全继承白名单环境配置**：未安装独立 `claude` 命令、而是通过 VS Code / VS Code Insiders / Cursor 插件使用 Claude Code（如接入 DeepSeek 等自定义接口）时，MuseLink 现会自动检出扩展内置 `native-binary` 并标注插件来源；若 `~/.claude/settings.json` 未配置对应项，将在拉起进程时仅经内存继承白名单环境变量与已选模型，绝不落盘或写入日志。
  - 在 `core/cli_adapters.rs`、`core/cli_runner.rs` 与 `service.rs` 中新增 `DetectedCliSource::EditorPlugin`（跨 VS Code / VS Code Insiders / Cursor 按配置可用性、语义版本与修改时间择优检出 `resources/native-binary/claude(.exe)` 并纳入 `AccessRuntime` 动态写保护）、零依赖 JSONC 剥注释/尾逗号解析器（兼容数组与对象两种 `claudeCode.environmentVariables` 结构与过滤 `default`/`auto` 占位符后的 `claudeCode.selectedModel`）、严格白名单（仅允许 `ANTHROPIC_*`、`CLAUDE_*`、`HTTP_PROXY`、`HTTPS_PROXY`、`NO_PROXY`，拦截 `PATH`/`NODE_OPTIONS`/`LD_PRELOAD`/`DYLD_*` 等高危变量，且不覆写 `~/.claude/settings.json` 已有键）以及敏感值 `protect_secret` 与 `output_tail` 脱敏防线；同时将 `agy` 会话级 `--settings` 与用户原有 `permissions` 规则内存合并防覆盖、`soft-deny`/`auth` 诊断收紧至仅检查 `stderr` 并补齐未登录自动派发冷却与 `snapshot()` 零磁盘 I/O 缓存预热。

### 优化
- **放宽受控命令执行单次超时上限至 20 分钟并统一全应用悬浮提示样式**（[#70](https://github.com/Aenvo/MuseLink/issues/70)）：将 `/agent/v1/exec` 的 `timeout_sec` 上限由 300 秒放宽至 1200 秒（默认仍保持 60 秒）并同步更新给 Muse 的接入轮询说明，缓解慢构建、长测试等命令 5 分钟被中途终止的问题；同时统一全应用 Tooltip 为黑底白字浅白描边组件（替换全部原生 `title` 提示并补齐「复制任务指令」场景说明），精简「自定义路径」面板以占位符展示自动检测路径。
  - 在 `core/exec_policy.rs` 将 `MAX_TIMEOUT_SEC` 调整为 `1200` 并补充默认值与边界截断单测，在 `src/lib/agent-setup.ts` 同步四语接入指引中的 `timeout_sec` 上限与 `running` 连续轮询上限（`64` 次）；在 `src/index.css` 与 `src/components/ui/tooltip.tsx` 新增统一语义 token 与 `AppTooltip` 封装（开启 `disableHoverableContent` 与 `pointer-events-none` 避免相邻触发器粘滞），并同步更新 `local-mcp-card.tsx`、`task-detail.tsx`、`cli-model.tsx` 与全仓交互提示。
- **增强托管 CLI 进程硬超时回收、紧急停用联动与前端多工具展示**：为全部托管本机 CLI 补齐认领前短超时（180 秒）与联动任务时限的总运行硬超时，超时、手动停止、取消或紧急停用令牌均立即杀净整棵子进程树；同时抽离 `cliToolMeta` 清理前端二元工具硬编码并补全自定义路径提示。
  - 在 `core/cli_runner.rs` 的 `run_managed_cli` 中以独立 `tokio::select!` 分支加入认领前超时与总运行硬超时，并通过 `service.rs` 补齐紧急停用令牌杀树与已认领 `soft-deny` 退出码 `0` 集成回归测试；前端新增 `src/lib/cli-tools.ts`，统一清理 `local-mcp-card.tsx`、`task-detail.tsx`、`tasks.tsx` 与 `lib.rs::pick_executable` 中的硬编码分支，同步更新中、英、日、韩四语文案。
- **提升文件授权范围可见性并理顺远程审批主流程表述**：在「连接」页令牌列表中直接显示实际全局范围（区分具体文件夹数量或整机磁盘），首次启用整机磁盘保存时增加二次确认并在运行日志中留痕；同时将跨设备远程审批网页与桌面端「权限」「连接 Agent」页的命令/协作任务审批边界表述对齐，未开启手机远程审批时可在任务确认方式处一键直达开启。
  - 在 `agent-connection.tsx` 中将未限目录令牌的全局范围摘要直接替换为实际文件夹数或 `整机磁盘`；在 `file-access-panel.tsx` 补齐首次保存整机磁盘时的 `confirm` 确认，并在 `service.rs::save_file_access_edit` 中记录授权模式与范围变更运行日志（切入或扩大至整机磁盘记 `warn`）；在 `remote_approval_assets/app.js`、`roots.tsx`、`local-mcp-card.tsx`、`App.tsx` 与四语 `messages.ts` 同步对齐远程审批副标题、空态监听提示与「允许 Muse 自动执行命令」命名。
- **补充文件访问 403 拒绝时的 PC 端内部诊断日志**（关联排查 [#67](https://github.com/Aenvo/MuseLink/issues/67)）：保持对外 HTTP 响应仍为统一 `403 "file access denied"`（不向远端暴露路径存在性）的同时，现在会在 PC 本地日志中记录拒绝原因码、是否收到查询串及截断后的 `root`/`path` 摘要，方便快速定位跨会话或编码异常引发的 403 问题。
  - 在 `core/api.rs::resolve_file_request` 中接入 `log_file_access_denied`，经仅本机可见的 `RuntimeLogCategory::Internal` 通道记录 `endpoint`、`op`、`reason`（`unknown_root` / `not_authorized` / `protected_path` / `reparse_point` / `legacy_policy`）、`has_query`、`token_id` 与安全截断后的 `root`/`path`，确保不通过 `/agent/v1/logs` 回传给远端 Agent，并补充回归单测验证。
- **升级桌面系统通知：补齐全部协作节点提醒、按来源动态匹配品牌头像与点击直达**：现在除了新版本与入箱审批外，执行方案待确认、Agent 提问、结果待验收、异常暂停/失败及 Muse 返回反向交接结果都会在窗口处于后台或最小化时发送系统通知；Windows/Linux 通知左侧大头像会根据消息来源自动切换透明底品牌图标（更新用 MuseLink、Muse 消息用 Muse、各本机 Agent 用对应 Claude / Codex / Antigravity / Cursor 等图标，单色图标在 Windows 浅色系统外壳下自动反色），点击通知直接打开并聚焦对应任务，并在「设置」页提供「协作任务状态变更时发送桌面通知」总开关。
  - 在 `src-tauri/src/notifications.rs` 中预置 128×128 透明品牌 PNG（`icons/notifications/`）及单色深/浅两套反色资源，Windows 经 `tauri-winrt-notification` 发送含 `appLogoOverride` 的原生 Toast、按 `SystemUsesLightTheme` 自动择色并向 `HKCU\Software\Classes\AppUserModelId` 注册生产/开发隔离的顶栏名称与小图标；新增 `TaskNotificationTracker` 仅在真实状态跃迁与新结果到达时去重推送并实现主窗口聚焦免打扰，在 `lib.rs`、`profile.rs`、`service.rs`、`updater.rs`、`App.tsx`（含冷启动 `take_pending_task_focus` 防丢兜底）、`settings.tsx`、`use-bridge.ts` 及四语 `messages.ts` 完成全链路接入与单元测试。

### 修复
- **新增托管 CLI 进程异常退出后的「执行中断」识别与一键重开，并修复模型比对与侧栏换行细节**：当本机托管 CLI 认领任务后意外退出且未提交结果时，任务列表、画布与详情不再卡在「执行中」，而是明确标记为「执行中断」并支持确认后保留已有改动重新开放接手；同时优化 Antigravity 无头提示优先使用内置文件工具、消除 Claude `[1M]`/`[1m]` 大小写误报并保证侧栏「待合并」标记单行不挤压。
  - 在 `core/cli_model.rs::interrupted`、`core/agent_tasks/model.rs::needs_local_attention`、`task-meta.ts::taskStatusMeta`、`task-detail.tsx` 与 `pages/tasks.tsx` 接入基于 `cli_run_id`、当前 `worker_id` 与 `handoff_count` 精确匹配的本地中断态与重开二次确认（在确认已退出的前任托管进程场景下省略多余的外部窗口停止提醒）；修正 `cli_runner.rs` 不再清空 Claude 异常/超限 JSON 输出尾部与父进程 `ANTHROPIC_MODEL` 不被插件配置覆盖，前端在 `cli-model.tsx` 中仅对 Claude 末尾 `[1M]`/`[1m]` 做等价归一化并固定侧栏「待合并」`shrink-0 whitespace-nowrap`。
- **修复托管 CLI 在隔离副本创建前以主仓库启动导致的权限隔离失效，并新增主仓库意外改动检测**：现在在拉起 Claude Code、Codex 或 Antigravity 前会先幂等预创建本次任务的独立 Git 副本，使工具从启动起即在独立副本内执行与受限编辑，避免将写边界锁定在原项目主仓库；同时将 Claude 一键接入命令更新为用户级 `--scope user`，并在交付验收时额外比对原仓库是否出现意外写入并弹出警示，一并修复英文/韩文运行权限下拉文字截断与右下角通知提示遮挡底部操作按钮的问题。
  - 在 `core/agent_tasks/{model,git_ops,runtime}.rs`、`core/cli_runner.rs`、`core/cli_adapters.rs` 与 `service.rs` 中新增 `prepare_managed_worktree_for_cli`（拉起前幂等预建隔离副本、在 `claim_task` 无缝复用、未认领取消自动回收空副本、自动派单异步防重入并在 `check_auto_dispatch_eligible` 前置过滤；有效 Git 仓库创建副本失败时严格 fail-closed 报错，仅非 Git 目录或空仓回退原地模式）、`GitBaseline::source_preexisting_dirty_files` 与 `check_managed_source_repo_drift`（在 `ManagedWorktree` 模式交付时向 `git_evidence.drift_warnings` 报告主仓库新增改动）及 Claude 未认领 `--scope user` 排查提示；前端更新 `local-mcp-card.tsx`（`claude mcp add --scope user` 与自适应权限下拉宽度）、`messages.ts` 精简英/韩权限选项文案，以及 `App.tsx` `<Toaster>` 底部避让偏移。

## [v0.7.2] - 2026-12-22

### 新增功能
- **确认反向交接后可一键复制给 Muse 的提醒**（[#64](https://github.com/Aenvo/MuseLink/pull/64)，感谢 [@sukesan666](https://github.com/sukesan666)）：Muse 只会在对话中被提醒或正在等待时处理交接；现在确认发送后，桌面端任务详情与远程审批台都会提供一段写明短编号、`task_id`、读取与交回结果方式的提醒，复制后粘贴到 Muse 的对话即可。
  - 桌面端在 `awaiting_muse_ack` 状态的说明下方新增「复制给 Muse 的提醒」按钮（`task-meta.ts` 的 `buildMuseHandoffNotice`）；远程审批台的 `/approval/api/state` 新增 `awaiting_muse_handoffs`（已确认发送、等待 Muse 签收且未归档含空间归档的反向交接，含 `short_code` 与 `token_id`，最多保留最新 32 条），审批台据此按目标 Muse 展示可复制、可关闭的提醒卡片，在哪一端确认都会出现，同一设备与运行会话内刷新页面仍保持关闭状态，Muse 签收后自动消失并清理记录，登出解绑或切换运行会话时自动重置关闭状态；MuseDisplay 等配对客户端也可读取。提醒文案随界面语言提供中、英、日、韩四语，不含令牌或域名。
  - `/approval/api/state` 另新增 `recent_muse_results`：最近 24 小时内 Muse 已交回结果、未归档（含空间归档）的反向交接（含 `task_id`、`short_code`、`token_id`、标题、`completed` / `failed`、UTF-8 安全截断至 600 字节的摘要与交回时间，最多保留最新 30 条并按时间升序返回），供 MuseDisplay 等配对客户端准确路由并提示用户结果已返回；完整结果仍通过任务详情读取。
- **全新左右分栏更新日志弹窗与渐进滚动加载**：应用内「更新日志」改版为左侧按月分组版本导航 + 右侧无描边语义分类标签（安全 / 新增 / 优化 / 修复 / 发布）与纵向时间线版式；支持首屏渐进渲染与触底自动加载、点击旧版本自动扩容定位及滚动联动高亮，保留按版本「展开详情 / 收起详情」（二级技术细节居中落于次级时间线上）；检测到可更新版本时自动显示绿色「最新版本」徽标、可点击或滑动消除的侧栏提示圆点与右下角「立即更新」按钮，已是最新版时自动隐藏多余底栏。
  - 在 `src/components/changelog-dialog.tsx`、`src/index.css` 与四语文案 `src/lib/messages.ts` 中新增紫色优化标签语义 token（`--status-improve`、`--improve-surface`、`--improve-foreground`）与高对比度滚动条 token（`--scrollbar-thumb-strong`、`--scrollbar-thumb-strong-hover`）；以 `IntersectionObserver` 加 `scroll` 回退实现前端渐进渲染与 ScrollSpy，未读新版本状态持久化至 `localStorage`，窄屏自动切换为版本下拉选择器，单版本 `mode="release"` 保持紧凑单栏。
- **完善任务交接备忘、反复交接上限保护与协作界面体验**：协作任务现支持记录已验证的无效方案、代码库外的操作记录、待验证项与下一步建议，跨多次 Agent 接力时前序记录不再被覆盖丢失；Agent 反复交接达到上限时自动暂停并仅由桌面端人工确认放行，放行时完整保留上任交接快照与人工补充备注；同时新增任务短编号（`#1`）、过期换人弹窗版本校验、可拖拽调整宽度的任务空间侧栏、空默认空间自动沉底，以及更清晰的矢量画布点阵与锚点缩放。
  - 在 `core/agent_tasks/model.rs`、`store.rs`、`collaboration.rs`、`runtime.rs` 与 `handoff.rs` 中将任务级有界累积记录（`failed_attempts` 上限 10 条按方案去重并记录超限淘汰计数 `failed_attempts_dropped`、`side_effects` 上限 12 条按大小写敏感目标去重且超限时优先保留 `reversible == false` 项并累计淘汰警示计数、`handoff_count` / `max_handoffs` 默认 4 次在非桌面自动转手时触发熔断转 `EscalatedToUser`，仅允许桌面端 `desktop:local` 手动放行且不篡改返工上限）与最新滚动交接快照（`PreviousAttempt` 扩展 `user_note`、`next_step`、`unverified`、`pointers`、`head_commit`、`auto_drafted`，放行时整组同步 Git 证据且独立保存人工备注）分离，并在 `short-code-seq.json` 原子持久化单调递增短任务码（前后端与协议统一为 `#N` 并兼容解析历史 `T-N`，`u64::MAX` 防重号）。
  - 复用现有 `muselink_release_task` 与 `muselink_submit_result` MCP 工具扩展可选结构化参数（保持工具数量不变，前置严格校验数组上限、清洗后非空及 200 字标识长度，超限直接报错而不推进状态），在 `claim_task` 的 `boundary_notice` 中补充报告前对照 Git 核实、查验历史记录与超限淘汰警示；服务端 `requeue_agent_task` 新增 `expected_change_seq` 乐观并发校验且先过校验再停止 CLI；桌面端 `task-detail.tsx`、`task-sidebar.tsx`、`task-canvas.tsx`、`task-meta.ts`、`pages/tasks.tsx`、`index.css`、`i18n.tsx` 及四语文案同步落地默认折叠的「交接备忘」（标注 Agent 自报并仅对不可逆项警示）、过期换人弹窗同步提醒、按需触发并点名具体工具的独立窗口停止提醒、侧栏与详情抽屉 `#4D4D52` 语义分隔线拖拽、16px SVG 矢量点阵与鼠标/中心锚点缩放。

### 优化
- **优化协作任务详情头部展示与确认提问防误触交互**：任务详情（列表视图与画布抽屉）现将短任务编号（如 `#5`）直接前置显示于标题开头，与左侧任务列表和画布卡片保持一致，并移除副标题末尾常驻的「自报，未验证」后缀（悬停提示与协议字段仍完整保留）；Agent 发起的确认提问预设选项改为「单选高亮 + 确认发送」两步确认，避免单击误触发状态变更，同时提示也可在页面下方输入框自行回复。
  - 在 `src/components/tasks/task-detail.tsx` 中统一列表详情 `<h2>` 与画布抽屉 `<h3>` 的内联短编号前缀与长标题折行，清理 `src/lib/messages.ts` 冗余词条并同步更新四语 `README*.md` 中的安全边界表述；确认提问选项改用 `role="radiogroup"` / `role="radio"` 单选态（支持再次点击取消、按 `Esc` 取消、切换任务/状态/未答列表自动重置，在底部输入框键入内容时自动清除冲突选中态，提交失败时保留选中项便于重试）。

### 修复
- **修复令牌撤销/停用落盘冲突导致活跃任务残留及已归档/关停任务可被误批的问题**：当令牌撤销、停用或收回协作权限时遇到任务文件临时占用，不再静默忽略取消落盘失败，未受占用的同批任务会继续隔离取消，解锁后重试、恢复权限前与服务重启均会自动补偿清理残留活跃任务（同时保留已交回的历史结果）；此外已归档任务/空间及关闭协作开关后均禁止批准待审批任务。
  - 在 `core/agent_tokens.rs`、`core/access_runtime.rs` 与 `core/agent_tasks/model.rs` 中为令牌与任务新增持久化轮换代次 `rotation_epoch` / `token_rotation_epoch` 与 `token_task_revocation_reason_for_task`（轮换时递增并随令牌库原子落盘，即使任务元数据与账本同时被占用且异常重启也能精准识别并补偿轮换前遗留任务而不误伤轮换后新任务）；在 `core/agent_tasks/{store,runtime}.rs` 中新增持久化待补偿撤销账本 `pending-revocations.json`（每次对账、写入与恢复前均重新校验磁盘格式，严格区分不存在、暂不可读与格式损坏，运行中或启动时损坏均原样保留文件与内存待补偿项并拒绝恢复，清账写失败显式上抛）、单任务严格重载 `load_single_task` 与磁盘任务目录扫描 `list_disk_task_ids`（撤销/对账前自动发现并重载或登记启动时漏载的任务），将 `revoke_token_tasks` / `revoke_rotated_token_tasks` / `revoke_all_tasks` 改为返回 `Result<usize, TaskError>` 并在批量 `flush` 失败时降级为不跨目标传播依赖的逐任务隔离提交（避免被锁后代连带回滚可写祖先），新增全局与按令牌幂等对账入口 `reconcile_revoked_tokens` / `reconcile_revoked_token` 及关闭收尾同步 `flush_pending_revocations`；在 `service.rs` 接入启动对账、关闭/更新前刷盘、幂等重试、按目标令牌的恢复权限前置阻断、安全收尾保障及错误日志汇总；在 `collect_pending_approvals` 与 `decide_approval` 统一拦截关闭协作开关与已归档任务/空间的批准操作，并补充 Windows 文件占用故障注入回归单测。
- **加固协作任务落盘回滚、原地接力 Diff 基线与归档空间/活跃配额一致性**：修复任务元数据写入失败时内存状态与事件序号可能不同步的问题，确保原地模式下跨 Agent 接力修改同一文件不再从最终审阅 Diff 清单漏项，并统一已归档空间与活跃任务容量上限在派单、恢复、放行及自动派发中的判定口径。
  - 在 `core/agent_tasks/runtime.rs` 与 `store.rs` 中以已提交镜像（`committed_*`）和逆序补偿日志实现 `flush` 全有或全无事务落盘（跨任务 `meta.json`、`events.jsonl`、`spaces.json` 与 `idempotency-index.json` 任一写入失败均完整回滚磁盘与内存态，watch 通知与回调移至释放状态锁后执行，启动恢复同步校对 `events.jsonl` 最大序号防重号）；在 `claim_task` 与 `git_ops.rs::resolve_handoff_baseline` 中为原地及同目录外部工作区接力保留任务初始 Git 基线（历史改写时仍保留初始脏文件过滤集），并在 `collect_git_evidence` 中补齐 `rev-parse HEAD` 与 `git log` 失败时的完整性标记。
  - 统一 `RuntimeState::is_effectively_archived` 与 `ensure_active_capacity_for`：显式向已归档空间派单直接拒绝、自动派发候选与托盘计数同步复用可见性过滤，归档待领任务或整空间即释放活跃名额，从升级态放行或恢复已归档任务/空间时同样受 `max_active_tasks` / `max_inbox_handoffs` 约束。

## [v0.7.1] - 2026-12-18

### 安全修复
- **修复关闭令牌协作权限后仍可调用部分协作任务接口的授权缺口**：明确关闭某枚 Muse 令牌的「协作任务」权限（即使保留目录读写权）时，现会统一拦截派单及全部任务查询、结果读取、交接文件读取、回复与取消接口；单独收回该权限时也会立即取消该令牌的活动协作任务，并在长轮询等待返回前复核权限。
  - 在 `core/api.rs` 中新增 `ApiState::agent_tasks_for` 统一接入全部 9 个 `/agent/v1/agent-tasks*` 端点，`agent_task_status` 长轮询唤醒后在 `access_guard` 下重新校验令牌身份与 `available_for`（失败返回 401 且不回吐缓存内容）；在 `core/agent_tasks/runtime.rs` 中将 `available_for` 同步接入网络别名检查并在 `submit_task` 内增设纵深校验；在 `service.rs::update_agent_token` 中补齐单独关闭 `scopes.agent_tasks` 时按令牌调用 `revoke_token_tasks`。

### 新增与优化
- **支持为本机 CLI 执行工具手动指定可执行文件路径**（[#61](https://github.com/Aenvo/MuseLink/issues/61)，感谢 [@AiLee77](https://github.com/AiLee77) 建议）：在「连接 Agent」页的自动执行区域新增「自定义路径」面板，便携版 Codex（如 Codex Desktop 便携包中的 `resources\codex.exe`）或未加入系统 `PATH` 的 Claude Code / Codex CLI 现可直接选择并验证底层命令行文件，随时一键恢复自动检测。
  - 在 `profile.rs` 新增 `DesktopState.agent_task_cli_paths`（仅限桌面端本地配置，不暴露给 `/agent/v1` 或 `/approval`）；在 `cli_runner.rs` 新增静态安全校验（强制绝对路径、拒绝网络共享路径与非法文件类型）与 4 秒无窗口只读探针（`codex exec --help` / `claude --version`，绑定 Windows `ChildJob` / Unix `setsid`+`killpg` 进程树清理），防止误选桌面 GUI 启动器或挂起程序，且自定义路径失效时显式提示而不静默回退至 `PATH`。
  - 在 `access_runtime.rs` 与 `service.rs` 中将动态写保护按来源拆分为外部搜索与自定义 CLI 两组互不覆盖、串行化保存逻辑，并同时将自定义 CLI 原路径、Windows 长路径拼写及符号链接/重解析真实目标纳入写保护（无法解析目标或指向网络共享时一律 fail-closed 拒绝）；Windows 批处理脚本改用 `cmd.exe /D /S /C` 规范引号封装并拦截危险元字符，确保含空格批处理路径与参数稳定透传；扩展 `pick_executable` 支持对应标题与 Windows 可执行文件筛选，同步四语界面文案。
- **支持 macOS 网络挂载卷自动识别、可视化选择与安全隔离**：macOS 上通过访达或命令行挂载的 SMB / NFS / AFP / WebDAV 等网络卷现可在「权限」页直接浏览选择目录、查看实时挂载状态并按提示在访达中重连，支持可写 WebDAV 共享的新建与覆盖写入，默认禁止命令执行与常驻扫描，且卸载离线或出现同名本地目录时保持隔离而不丢失授权。
  - 在 `core/access.rs` 为 macOS 实现基于 `libc::statfs` 的有界 `f_fstypename` 与 `MNT_LOCAL` 检测（排除本地 APFS / HFS+ / ExFAT 及常见本地 FUSE 卷，且卸载后不回溯至 `/Volumes` 本地卷）；在 `core/access_runtime.rs` 中持久化并持续绑定 `network_roots` 与普通文件夹模式的 `folder_network_aliases`（卸载后即使原路径出现同名本地目录也保留网络授权、重启或保存无关目录不丢别名，实时读写/搜索/反向交接/命令执行一律 fail-closed 拦截，原路径热重挂即自动恢复），持锁路径通过非阻塞 `getfsstat(MNT_NOWAIT)` 核对最深挂载点避免断网挂载阻塞界面。
  - 在 `core/handle/unix.rs` 修复 macOS WebDAV 写入（仅当 `fstatfs` 确认目标为 WebDAV 且完整刷新返回 `ENOTTY` 时同句柄回退 `fsync`，释放写锁后经已验证父目录句柄以 `O_NOFOLLOW` 重开并复核设备/inode/大小后再执行原子替换）；在 `lib.rs` 与 `network-folders.tsx` 新增 `list_network_mounts`、`open_network_finder` 与已挂载网络存储选择弹窗。
- **修复外部手动解决合并冲突后受管副本状态未同步的问题**：当受管 Git Worktree 自动合并遇到冲突、用户在终端手动解冲突并提交后，MuseLink 现会自动识别该任务分支已并入主仓库目标分支并同步更新任务列表与详情状态，避免归档或清理时仍被误判为未合并；主动合并也会在改动工作树前核验主仓库处于目标分支。
  - 在 `core/agent_tasks/git_ops.rs` 中为 `ManagedWorktreeState` 记录 `target_branch`：`is_worktree_branch_merged` 与 `merge_managed_worktree_with_title` 均显式拦截 `MERGE_HEAD` / `REBASE_HEAD` / `CHERRY_PICK_HEAD` / `REVERT_HEAD` / `rebase-merge` / `rebase-apply` 中间态与 detached HEAD（单次 `--git-dir` 本地存在性检测），主动合并前核验当前分支与 `target_branch` 一致并在合并后复核祖先关系；列表/详情复用当次同步结果、自动派发改用内存轻量候选列表以大幅降低 Git 子进程调用次数，并同步接入前端 `pages/tasks.tsx` 选中同步流程。
- **补全入口自检连接失败（`stage=connect`）回环排查提示**（[#39](https://github.com/Aenvo/MuseLink/issues/39)）：入口健康自检在连接阶段失败时，现会明确提示先执行 `ping 127.0.0.1` 检查本机回环；Windows 端同时补充通过管理员权限关闭再重新开启 Windows 防火墙以重建 WFP 过滤表的修复建议。
  - 在 `lib.rs` 中新增 `stage_connect_error_message` 并同步中、英、日、韩四语提示及单元测试。
- **扩展本机 Agent 品牌图标库与精准识别**：在「连接 Agent」与协作任务界面新增 CodeBuddy、WorkBuddy、CommandCode、Hermes、Ollama、OMP、Pi、Qwen、ZCode、Zhipu 与 Anthropic 等 11 款品牌图标，已接入列表图标升级为 24px 无边框呈现并同步去掉侧栏图标底框，提升客户端识别准确率与暗色主题清晰度。
  - 在 `core/mcp_server.rs` 中补读 `clientInfo.title`（泛化 SDK 名称自动回退至标题）并扩展 `User-Agent` 词元识别表；前后端统一保持具体客户端/IDE 品牌优先于底层模型厂商名与词元边界匹配（防止 `copilot`/`api` 误命中 `pi` 或 `ZCode GLM` 误落入 `zhipu`），将多色/复杂 SVG（含 `antigravity.svg` 与 `hermes.svg`）以独立静态资源渲染以消除渐变 ID 冲突与滤镜重复合成开销。
- **本地 CLI 托管执行兼容性加固与状态快照性能优化**：强化 Claude Code 与 Codex CLI 在无头自动执行模式下的工具审批兼容、未认领退出校验、并发限流与终态子进程回收，同时消除状态轮询期间的重复磁盘扫描与锁内系统调用。
  - 在 `core/cli_runner.rs`、`service.rs` 与 `local-mcp-card.tsx` 中为 Claude `WorkspaceAuto` 补充 `--allowedTools mcp__muselink__*`、为 Codex `WorkspaceAuto` 与默认配置片段补充 `-c approval_policy=never` 及仅限 `muselink` 服务的 `default_tools_approval_mode = "approve"`，退出码 `0` 后复核任务认领状态（未认领则转判失败并提示审批/配置排障）；统一注入 `NO_COLOR=1`/`FORCE_COLOR=0` 并剥离 ANSI 控制序列、支持 `stdin` 取消与管道收尾超时；自动派发在单临界区内原子占槽限流（`MAX_CONCURRENT_AUTO_RUNS = 2`）且对瞬时启动失败提供有上限重试。
  - 在 `core/agent_tasks/runtime.rs` 中为 `archived_bytes` 增加目录签名 + 60 秒缓存，避免每次 `snapshot()` 同步递归统计所有已归档 Worktree；在 `core/access_runtime.rs` 中预缓存 `network_root_aliases` 消除 `snapshot_revision` 持锁区内调用 macOS `statfs` 的阻塞风险；在 `service.rs` 中为 SCM 查询与日志磁盘占用增加带失效代际号的 15 秒短缓存（清空日志时即时失效且阻止并发旧快照回填）。
- **Muse 可把反向交接的处理结果交回本机 Agent**（[#63](https://github.com/Aenvo/MuseLink/pull/63)，感谢 [@sukesan666](https://github.com/sukesan666)）：Muse 完成（或无法完成）本机 Agent 发来的反向交接后，可以把结果摘要交回同一任务；本机 Agent 可一直等待结果，桌面端任务详情也会显示。
  - 新增 `POST /agent/v1/agent-tasks/{task_id}/muse-result`（`{"summary","outcome":"completed"|"failed"}`，摘要最多 16 KiB，只能提交一次，相同内容重试幂等，未签收时一并签收）；结果以 `muse_result` 出现在状态、详情与 MCP `muselink_get_task` / `muselink_poll_reply` 中，`muselink_poll_reply` 会在签收后继续等待结果。任务状态（`muse_acked`）与依赖判定不变，令牌可见范围不变；四语 Muse 接入说明与 MCP 工具说明同步更新。尚待 Muse 处理的反向交接在列表与状态中附带 `respond_hint`，写明下一步要调用的接口，接入说明较旧的 Muse 也能照做。

### 优化与修复
- **Muse 可在任务列表中直接读取反向交接正文**（[#62](https://github.com/Aenvo/MuseLink/pull/62)，感谢 [@sukesan666](https://github.com/sukesan666)）：本机 Agent 经批准发给 Muse 的反向交接，正文与附带文件清单现在会出现在任务列表、单任务状态和签收（ack）返回中，Muse 不再误以为正文只能在审批台查看；同步更新四语 Muse 接入说明，明确「先读正文与附件、签收后再开始处理」的流程。
  - 仅对 `agent_to_muse` 方向生效：`GET /agent/v1/agent-tasks` 每项新增 `summary`（超过 4 KiB 截断并标记 `summary_truncated`）与 `handoff_files`（相对路径），`GET /agent/v1/agent-tasks/{task_id}` 与 `POST .../ack` 新增完整 `summary`、`summary_truncated` 与 `handoff_files`（含大小与 SHA-256）；Muse → Agent 方向的结果正文仍只通过 feed 的 `result_summary`（待审查时）与 `/result` 提供，可见范围与令牌判定不变。

## [v0.7.0] - 2026-12-17

### 新增功能与重构
- **云端 Muse × 本机编程 Agent 双向协作工作台（Beta）**：Muse 现可通过受控待领箱与仅限本机回环的本地 MCP 指挥本机已有的编程 Agent（Claude Code、Codex、Antigravity、Cursor 等）执行任务，内置多任务空间、交互式 DAG 依赖画布与级联熔断、独立 Git Worktree 副本与客观 Diff 审阅、方案确认/追问互动、中途换 Agent 接手、最高 10 MiB 图片/文件双向交接，以及本机 CLI 一键/自动托管执行与冲突恢复引导。
  - 新增 `core/mcp_server.rs`、`core/cli_runner.rs` 与 `core/agent_tasks/`（`runtime.rs`、`git_ops.rs`、`handoff.rs`、`collaboration.rs`、`inspection.rs`、`store.rs`、`trash.rs`）：本地 MCP 仅监听 `127.0.0.1` 并采用独立 `mcp_` 令牌，实时追踪已连入客户端并自动过滤一次性探测连接、支持移除与清空历史记录及令牌轮换会话清理；按令牌 `scopes.agent_tasks` 强制隔离权限，明确标注 Worker 身份为客户端自报未验证并以 MuseLink 独立采集的 Git 差集为验收依据。
  - 支持任务级联依赖熔断与单节点解除、重启中断（stale）状态识别与概览提示、换 Agent 接手时自动打包既有交接文件与前序摘要、反向交接（Agent → Muse）人工批准前对 Muse 严格不可见、放行任务自有工作树/交接目录作为本地只读交接源（排除 `.git`、凭证与 `record.json`），以及已验收受管工作树自动提交再合并与分类型冲突恢复引导。
- **全新左栏工作台与 Windows 无边框暗色顶栏**（[#60](https://github.com/Aenvo/MuseLink/issues/60)）：桌面端重构为可折叠左侧导航轨与 44px 紧凑顶栏，Windows 端（安装版与便携版）全面切换无边框自绘暗色标题栏，解决暗色主题下浅色原生标题栏导致窗口控制按钮不可见的问题；并在「概览」前置互斥三口径协作计数（待我处理 / 等待本机接取 / 执行中）与本地 MCP 状态。
  - 全局重构 `App.tsx`、`index.css`、`pages/overview.tsx`、`pages/tasks.tsx` 与 `components/tasks/*`：新增 `tauri.windows.conf.json` 无边框窗口配置与自定义窗口控制栏，画布右侧详情抽屉支持拖动调宽（`320px–680px` 持久化），同空间多待确认任务支持批量确认，追问选项按推荐排序并支持自然换行与一键回复，系统通知点击直达对应任务。
- **跨设备远程审批独立解耦**：即使保持「远程命令执行」关闭，也可在「权限」独立开启 `/approval` 跨设备远程审批台，在手机或其他电脑浏览器实时审批 Muse 协作任务与反向交接。

### 优化与修复
- **收紧后台托盘刷新与隐藏窗口事件推送**（[#55](https://github.com/Aenvo/MuseLink/issues/55)）：系统托盘在巡检周期内状态与文案未变化时不再重复调用平台托盘/菜单接口，主窗口未创建或隐藏至托盘期间不再向 WebView 持续推送 `bridge-log` 与 `bridge-snapshot` 事件，重新打开主窗口时立即补发最新快照并同步拉取增量日志。
  - 在 `tray.rs` 中引入 `TrayRenderState` / `TrayRenderCache` 差量比对，托盘提示词、菜单项文案、可用态与菜单结构均未变化时直接在后台跳过 `run_on_main_thread` 调度与平台控件写入，并仅在对应项调用成功后提交缓存；在 `lib.rs` 中以原子状态 `MainWindowVisibility` 追踪主窗口显隐并在 `open_main` / 隐藏恢复聚焦时即时补发 `bridge-snapshot`，避免后台 Tokio 线程周期性跨线程查询窗口可见性或向隐藏/未创建的 WebView 持续投递事件。
- **Tauri 2.13 运行时对齐与稳定性加固**：前后端依赖对齐至 Tauri `2.13`，退出应用时完整停止并回收本地 MCP 服务与托管子进程；修复文件夹授权模式下的反向交接授权校验、远程审批页双 PIN 输入刷新丢焦点与报错、以及四语时间线与状态文案。
  - 在 `service.rs` `shutdown()` 中等待 `stop_local_mcp().await` 完成清理；修复 `remote_approval_assets/app.js` `renderPending()` 变量引用并补齐 Playwright 回归测试；将 `cli_runner.rs` 中 Codex CLI 参数对齐至 `exec --sandbox workspace-write --skip-git-repo-check -`；在 `access_runtime.rs` 中按 `Operation::Read` 与托管工作树只读源边界统一解析反向交接本地文件。

## [v0.6.6] - 2026-12-15

### 新增功能
- **开放搜索引擎选择与受控外部搜索命令（JSON v1 协议）**（[#56](https://github.com/Aenvo/MuseLink/issues/56)，感谢 [@Dusk541](https://github.com/Dusk541) 建议）：在「设置 → 数据」新增搜索引擎选项，支持「自动」「仅内置索引」（切换后立即停止并回收托管 Everything 进程，释放常驻内存）与「外部搜索命令」，让已有 Arke、Listary 等全盘搜索工具的用户可直接接入本机搜索程序，并提供一键「测试搜索」与失败自动回退内置索引开关。
  - 新增 `core/external_search.rs` 实现跨平台 JSON v1 stdin/stdout 协议（`stdin` 传 `{"version":1,"query","regex":false,"case_sensitive":false,"extensions":[...],"limit","roots"}`，`stdout` 支持 `{"paths":[...],"complete":true}`、`{"entries":[{"path":...}]}`、纯路径数组及结构化错误 `{"error":{"code","message"}}`），严格以无 Shell `argv` 数组启动、复用 `env_scrub` 剥离敏感凭证与 `MUSE_*` 变量、绑定 Windows `ChildJob` / Unix `setsid`+`killpg` 进程树清理并强制 2.5 秒超时与 8 MiB 输出上限。
  - 配置仅限本机桌面端修改（不暴露任何 `/agent/v1` 或 `/approval` 写入口）；`AccessRuntime` 动态将已配置的外部可执行文件与参数中引用的本地脚本纳入 `write_protected` 写保护防 AI 篡改提权，外部返回路径统一经 `search.rs::external_entry` 完成授权根、敏感目录、子目录令牌与符号链接/重解析点二次过滤。

### 修复
- **修复 `git -C <目录>` 与子命令 `-c`/`-C` 参数被误判为配置注入并加固 Git 策略校验**（[#57](https://github.com/Aenvo/MuseLink/issues/57)，感谢 [@quinnmacro](https://github.com/quinnmacro) 反馈）：直调命令模式现严格区分大小写与全局/子命令参数位置，工作区内的 `git -C <dir> status`、`git switch -c`、`git commit -C`、`git grep -c` 等常规操作不再触发每次强制单次确认，同时补齐紧贴写法 `-c<key>=<val>`、`--config-env` 与 `--upload-pack` 等配置注入防护。
  - 在 `core/exec_policy.rs` 新增共享原始大小写解析器 `parse_git_invocation` 与工作区边界校验 `evaluate_in_workspace`（接入 `core/exec_runtime.rs`）：全局 `-C` 支持相对子路径及经 `canonicalize_direct` + `within` 确认位于当前授权工作区内的绝对路径，同时拦截 `..`、前缀碰撞、工作区外目录、符号链接/目录联结逃逸及 `.git/hooks` 等敏感目录；正确消费 `-C` 参数以防目录名伪装子命令，同步让 `is_read_only_direct` 对 `git -C <dir> status` 等只读命令走只读沙箱快路径，并拦截紧贴写法 `-c<k>=<v>`、`--config-env`、`--upload-pack`、`--receive-pack`、`clone --config`/`-c` 与 `archive --exec`。
- **启动失败退出码规范化与 Linux 图形环境前置预检**（[#55](https://github.com/Aenvo/MuseLink/issues/55)，感谢 [@julian-lin-labs](https://github.com/julian-lin-labs) 反馈）：启动配置发现失败、桌面应用初始化失败或 Linux 缺少可用图形会话 / GTK 初始化失败时，进程现会向标准错误输出与运行日志写入清晰报错并以非零状态码干净退出，避免静默返回 `0` 或反复触发 `SIGABRT` core-dump，使 systemd `Restart=on-failure` 等服务拉起机制正常工作。
  - 在 `lib.rs` 中将 `RuntimeProfile::discover()` 与 `tauri::Builder::build()` 失败改为写入运行日志与 `stderr` 后返回退出码 `1`，在 `RunEvent::ExitRequested` 中透传原始退出码而不再硬编码 `0`；在 Linux 侧进入 Tauri 之前新增 `DISPLAY` / `WAYLAND_DISPLAY` 检查及基于 `RTLD_DEFAULT` / `libgtk-3.so.0` 的 `gtk_init_check` 预检（符号不可用时静默跳过，不阻塞正常桌面启动）。

## [v0.6.5] - 2026-12-14

### 优化
- **原生流式历史日志导出与状态摘要**：开启「包含更早的历史日志」后由 Rust 后端直接流式筛选并写入目标文件，避免大归档跨越 IPC 膨胀内存，并在环境快照中附带导出范围摘要；暂停同步时列表保持冻结，导出则自动读取符合当前条件的最新记录。
  - 新增 `log_history.rs` 与 `open_log_history` / `preview_log_history` / `close_log_history` 命令，单遍解析索引元信息、支持 15 分钟会话超时与窗口关闭自动释放，在 CSV 转义前完成路径/域名脱敏并通过 `handle::write_user_export_file` 安全原子落盘（兼容 Windows OneDrive 桌面/文档等用户重解析目录且拒绝覆盖符号链接）。
- **混合搜索游标翻页与子目录令牌结果隔离**：同时搜索本机目录与 SMB/UNC 网络共享时支持稳定游标翻页，并在索引或授权范围变化时要求重新查询；限定到子目录的 Muse 令牌不再在搜索结果中看到同根下的其他兄弟目录。
  - 新增 `core/search/mixed.rs` 与 `SearchIndex` 代际计数，实现单次有效游标、每令牌并发游标配额、48 KiB 响应字节预算与未授权调用严格保持 `403 Forbidden`；在 `AgentPrincipal` 补齐 `allows_relative_path` 并在 `access_runtime.rs` 的搜索结果过滤中强制核验。
- **限时免审批确认摘要、服务端基准倒计时与无障碍播报**：桌面端与远程审批台统一以服务端时钟推进倒计时，授权弹窗顶部固定展示当前目标、档位与时长摘要（保留完整风险描述与键盘无障碍焦点管理），并将顶部状态横幅与无障碍状态播报解耦，避免每秒刷新干扰读屏软件。
  - 新增 `src/components/grant-time.tsx`（`useServerTime`、`GrantTime`、`GrantAnnouncements`），为桌面端 `use-bridge.ts` 与远程审批台 `app.js` 补齐基于 `run_id` 与递增 `revision` 的乱序快照/轮询防护，并在页面切回前台或重新配对时自动拉取最新状态、淘汰旧会话响应。

### 修复与安全加固
- **限时免审批乐观并发校验与令牌变更原子收敛**：提交限时免审批前核验服务实例 `run_id` 及各目标令牌的 `grant_version` / `grant_id`，令牌轮换、权限变更、覆盖替换或服务重启均返回 `409` 并要求重新确认；令牌更新、停用、轮换与撤销与其关联任务中止在同一锁临界区内原子完成，消除并发竞争窗口。
  - 在 `core/exec_runtime.rs`、`core/access_runtime.rs`、`service.rs` 与 `core/remote_approval_api.rs` 新增 `GrantExpectation`、`*_and_reconcile` 原子方法及 `submit()` 单临界区准入；统一审批、会话与限时授权的双时钟到期逻辑并由后台调度器按时唤醒清理。
- **Windows / Linux / macOS 沙箱运行时复检与日志清理安全修复**：修复 Windows 清理已删除 Muse 日志后偶发共享占用及清空失败误递增序列号的问题，按 Muse 清理前强制核验令牌存储并将无 `token_id` 历史记录单独归类为「未关联 Muse」予以保留；命令执行期间触发沙箱后端故障时立即释放并发槽并异步带超时重检。
  - 在 `core/audit.rs` 显式先释放暂存句柄再释放锁、为 Windows 清空预检启用独占共享模式以规避 `STATUS_DELETE_PENDING`、保留超长日志行并清理空归档；在 `core/sandbox/` 为 Windows 补齐 `WRITE_RESTRICTED` 探针、修复 Unix 包装器执行权限检查与 Linux Landlock `ENOLINK` 错报。
- **macOS 兼容性与安全加固（含旧款 Intel 设备与旧版 WebKit 支持）**（[#54](https://github.com/Aenvo/MuseLink/pull/54)）：修复静默自启动时通知器注册竞态、加强 macOS Seatbelt 对 `.git/config`、`.git/config.worktree` 及 `.git` 创建/worktree 覆写的写保护、兼容 ExFAT 写入句柄校验、改进隐私权限引导与 `EPERM`/`EACCES` 报错区分，并提升对旧款 macOS（Intel 10.13+）及旧版 WebKit 运行时的兼容性。
  - 在 `lib.rs` 调整 `spawn_supervisor` 顺序并校验待处理连接切换事件；在 `core/sandbox/macos.rs` 新增 `.git/config`、`.git/config.worktree` 及 `.git` 创建/worktree 覆写写保护规则；在 `core/handle/unix.rs` 对齐 ExFAT 实时句柄身份校验；在 `Cargo.toml` 与 `Cargo.lock` 将 `security-framework` 锁定为 `3.6.0`（`< 3.7`）并新增 `tests/mac-compat.sh` 接入 macOS 发布构建校验；前端新增最小化 `src/lib/webkit.ts` polyfill、`safari11.1` JS 编译目标与 `scrollTo` 安全回退（完整桌面界面样式推荐 macOS 13+，10.13–12.2 受旧版 WKWebView CSS 限制可能存在样式降级），文件权限面板在 macOS 磁盘模式下提供精简的「设置完全磁盘访问权限」引导入口（10.13 自动回退至系统隐私主页）。

## [v0.6.4] - 2026-12-12

### 优化
- **命令沙箱重检与平滑恢复** 支持直接重新检测系统沙箱，检测通过后按原设置平滑恢复命令执行。
  - 探针运行在带超时控制的阻塞线程池中，避免阻塞异步运行时或每次命令执行前重复探测。
- **弹窗小窗口适配** 授权与日志导出弹窗支持内容区独立滚动并将底部操作栏固定在视口内，保持原有组件与控件语义。
- **已删除 Muse 日志分组与局部清理** 日志页与导出弹窗的 Muse 筛选将「当前活跃 Muse」与「已删除（历史记录）」分段展示；选中已删除 Muse 时可一键跳转至设置页，并在「清除日志」弹窗中按需选择「仅清除已删除 Muse 的日志」或「清除所有日志」。
  - 后端 `audit.rs` 新增 `prune_deleted_muse_entries` 与 `clear_logs(scope)`，仅安全重写移除已删除令牌的访问日志及轮转归档（不跟随符号链接），保留活跃 Muse 日志、系统审计记录与全部运行日志。

### 修复
- **限时授权选择** 清空后刷新不会重新选中 Muse，原对象失效时也不会自动换人；从多选切换到完全放行时会请你重新选择一个 Muse。
- **按选择收回授权** 全选只影响勾选的授权实例，操作后显示实际收回和跳过的数量，并保留默认中止运行中命令及审计目标记录。
  - 服务端按授权 ID 核验，新增、续期、换档或过期重建的授权及其任务和会话不受旧选择影响；轮询刷新不再重置已勾选的中止/清理选项。
- **自定义时长** 桌面与远程端均拒绝空白、小数和越界值，更改对象、档位或时长后需重新确认。
- **暂停日志** 暂停后时间筛选锁定在暂停时刻，新日志不会挤走正在查看的记录，新增计数严格遵循当前筛选。
- **文件权限** 移除最后一项、切换范围未完成或保存失败时通过统一提示说明仍在生效的授权。
- **命令沙箱** 检测失败时保留设置，暂停命令执行并提示如何恢复。
- **远程优先提醒** 最后一个远程客户端断开 6 秒后，本机会为仍待处理且未提醒过的审批补发一次提醒。
- **日志导出** 支持按需开启「包含更早的历史日志」检索历史归档，遇到读取异常时支持内联重试或确认导出可用记录。
  - 默认每类仅取最近 1,000 条；重试重新读取磁盘并保留筛选，开启历史归档后读取当前文件及最多三份轮转归档（不跟随符号链接并按时间顺序合并未落盘记录），单次导出上限放宽至 32 MiB。
  - 失效的 Muse 筛选不会自动扩大范围；CSV 环境信息行与 15 列表头对齐。

## [v0.6.3] - 2026-12-10

### 新增功能
- **多 Muse 令牌并发限时免审批、多选放权 / 收回与运行中命令实时管控**（[#52](https://github.com/Aenvo/MuseLink/issues/52)）：桌面端与远程审批控制台（`/approval`）现支持多个 Muse 令牌同时持有各自独立的限时免审批（单令牌保持极简开关，多令牌自动切换为紧凑勾选列表，支持沙箱档位一键批量放权与增量追加，完全放行仍限逐个令牌单独开启）。桌面端顶部横幅按档位独立分组并支持点击跳转定位；活跃授权行支持悬停查看运行中命令详情（含完整命令复制、工作目录、已运行计时）并单独中止某条或全部运行中任务；收回时通过统一多选弹窗按需收回所选或收回全部并可选中止运行中任务与 4 小时会话。
  - 后端 `core/exec_runtime.rs`、`service.rs`、`lib.rs` 与 `core/remote_approval_api.rs` 新增原子批量放权 `grant_timed_auto_approve_batch`、选择性收回 `revoke_timed_grants`（返回 `RevokeTimedOutcome` 真实计数）以及运行中任务精准中止命令 `abort_exec_job` / `abort_running_exec_jobs`；扩展 `TimedGrantView` 实时附带 `running_jobs`、`running_preview`、`running_job_items` 与 `active_sessions` 并在任务启停时同步通知桌面端；修复全部收回时误中止未开免审批令牌的运行中任务的问题，同时补齐覆盖替换（`replaced_grant`）、自然到期（`timed_grant_expired`）与权限变更清除的完整审计记录。
  - 前端新增 `src/components/revoke-timed-grants-dialog.tsx`、`src/components/running-jobs-popover.tsx`、`src/components/ui/popover.tsx`，并同步升级 `src/components/timed-grant-dialog.tsx`、`src/pages/roots.tsx`、`src/App.tsx`、`src-tauri/src/tray.rs` 及远程审批台 `remote_approval_assets/{index.html,app.js,app.css}` 与四语文案。
- **沙箱内限时免审批（档位 2）新增自定义天数上限至 7 天，并坚守零持久化底线**（[#52](https://github.com/Aenvo/MuseLink/issues/52)）：在「自定义小时（1–24）」之后为沙箱内免审批新增「自定义天数（1–7 天）」，超过 24 小时强制 5 秒冷却、手打天数二次确认并在远程审批台已设 PIN 时同步校验 PIN；完全放行（档位 3）仍严格封顶 24 小时，全部授权仍仅存内存（重启/更新/暂停连接/停用令牌立即清空），并采用单调时钟与挂钟双校验配合到期唤醒彻底杜绝休眠延寿与倒计时归零残留。
  - 在 `core/exec_runtime.rs` 将上限拆分为 `MAX_TIMED_GRANT_SANDBOX_SECS`（7 天）与 `MAX_TIMED_GRANT_FULL_SECS`（24 小时），新增 `TimedGrantTier::requires_remote_pin` 与双时钟过期判断及异步到期唤醒器，在桌面端与远程审批台支持多天倒计时显示，并同步更新 `SECURITY.md` 与四语 `README*.md`。
- **日志页与导出弹窗新增按 Muse 来源筛选、独立导出与匹配完成状态反馈**（[#52](https://github.com/Aenvo/MuseLink/issues/52)）：在「日志」页筛选栏与重构后的「导出日志」弹窗中均支持按单个 Muse 筛选并独立导出（自动继承当前选中的 Muse 并在导出文件名中标注来源，CSV 同步附带 `token_id` 列，导出格式切换升级为 JSONL / CSV 双卡片与实时文件名预览，检索匹配未完成前导出按钮置灰且消除轮询闪烁），详情弹窗分别展示 Muse 名称与操作方并友好呈现限时免审批自然到期事件。
  - 在 `src/pages/logs.tsx` 与 `src/components/log-export-dialog.tsx` 抽出共用 `buildLogTokenOptions` 与基于 `token_id` / `token_name` 的过滤逻辑，新增 `/internal/timed-grant-expired` 摘要与审批分类归集，修复导出弹窗随后台快照轮询重复重载导致的闪烁，并新增防抖匹配状态与系统级运行日志筛选提示。

## [v0.6.2] - 2026-12-10

### 新增功能
- **Windows 本机磁盘授权现支持同时附加 SMB/UNC 网络共享文件夹**（[#46](https://github.com/Aenvo/MuseLink/issues/46)）：无需再在「管理本机磁盘」与 SMB 网络共享之间二选一；在整盘模式下可直接添加或移除局域网 UNC/映射盘共享目录（切换模式时自动保留已有网络共享路径而不误带历史本地文件夹），本机磁盘继续使用 Everything 加速索引，网络目录保持按需搜索、单根离线隔离（503）且严格禁止命令执行（403）。
  - 在 `core/access.rs`、`core/access_runtime.rs`、`service.rs` 为 `AccessPolicy` 新增独立可选字段 `network_roots`，仅在 `ScopeMode::Full` 下与已选本机磁盘合并生效，校验别名不得与保留磁盘别名（`drive-*`/`root`/`test-disk`）及既有文件夹冲突；同时在混合全局搜索中将网络根始终拆分至独立作用域按需扫描（有 Everything 时本机磁盘继续走 Everything，无 Everything 时网络目录也不再被整盘扫描饿死），并修复 `resolve_scoped_subdir` / `list_authorized_subfolders` 对 SMB 子目录的重解析点校验与无子目录 UNC 共享根（`\\server\share`）校验。
  - 在 `src/components/file-access-panel.tsx`、`src/lib/agent-setup.ts` 与 `src/lib/use-bridge.ts` 为 Windows 整盘模式提供「添加网络路径」区块、即时自动保存与模式双向切换时的网络共享承接，同步更新四语文案与 `README*.md`。

### 问题修复与体验优化
- **远程审批控制台与请求边界修复**（[#50](https://github.com/Aenvo/MuseLink/pull/50)，感谢 [@KammyAugust11](https://github.com/KammyAugust11)）：退出登录在本机保存失败时如实提示而非假装成功；修复停止后立刻重连可能出现两个并行轮询循环的问题；首次加载遇到网络失败后自动重试；提示音复用同一个 `AudioContext`；超大目录列表降低内存占用；超长相对路径直接拒绝。
  - `remote_approval_api.rs` 修正 `Host: [::1]:端口` 被误判为 HTTPS 的问题并严格校验方括号与数字端口（同时支持多级 `X-Forwarded-Proto`），退出失败时返回 `save_failed` 且不清除会话 Cookie；`remote_approval_assets/app.js` 补全 `save_failed` 四语提示、为首次加载增加指数退避与 `502`/`503`/`504`（及非 JSON 代理错误页）自动重试，并防止退出按钮重复并发提交。`api.rs` 在枚举时边选边留（内存与 5000 条返回上限成比例）、为未鉴权限流表增加过期清理与 `16384` 硬上限（满表按 fail-closed 拒绝），并在原始读取响应上增加 `X-Content-Type-Options: nosniff`。`path_guard.rs` 与 `access_runtime.rs` 对超过 32 KiB 的相对路径在规范化分配前直接返回 `invalid path`。
- **启动加载自动隔离单个失效授权目录，避免整机 API 返回 502**（[#46](https://github.com/Aenvo/MuseLink/issues/46)）：已保存配置中若出现单个目录被删除、外接卷拔出或误填入非法盘符根目录，应用启动时将仅隔离该失效条目并保留其余有效授权继续服务，同时在运行日志与「文件权限」页展示修复提醒并提供一键「清理失效条目并保存」；受保护敏感路径、开发模式越界与结构损坏仍保持严格 fail-closed 拦截。
  - 在 `core/access.rs` 新增 `AccessPolicy::sanitize_loaded`，并在 `core/access_runtime.rs` 与 `service.rs` 中将隔离原因写入运行日志和 `Snapshot.file_access_warnings`（存在加载告警时不短路保存），在 `file-access-panel.tsx` 顶部提供非阻断警告与一键清理保存按钮。
- **修复切换界面语言后既有诊断错误详情残留旧语言的问题**：补齐隧道配置校验与文件授权隔离告警的四语诊断词典，并支持跨语言双向识别，切至英/日/韩/简中任意语言时已生成的连接错误和配置告警均可实时完整切换。
  - 在 `src/lib/i18n.tsx` 为 `diagnostic()` 新增跨语言反向查找表及四语复合诊断正则（涵盖隧道不可用详情、配置需修复与失效目录跳过告警），并在 `src/lib/messages.ts` 补全 `validate_provider` 与 `access.rs` 校验错误四语条目。
- **优化命令沙箱盘符根目录的协议自描述与首次避坑引导**：保持「禁止直接对盘符或 `/` 根目录执行命令」的沙箱安全底线，在 `/agent/v1/roots` 新增结构化字段标注盘符根与网络目录，并将盘符根拒执行的 403 报错和四语接入说明升级为可直接引导 AI 选取桌面或具体子目录重试的提示，同时在整盘模式下的「命令授权」卡片补充简明说明。
  - 在 `core/api.rs` 的 `GET /agent/v1/roots` 向后兼容新增 `exec_cwd_required_roots` 与 `network_roots`；更新 `core/exec_runtime.rs` 的盘符根 403 错误信息指引调用 `/agent/v1/locations/desktop` 或 `/agent/v1/list`；同步更新四语 `connectorBrief` 与 `src/pages/roots.tsx`。

### 安全加固
- **审批 PIN 与配对码校验串行化，审计日志字段与历史加载加上限**（[#51](https://github.com/Aenvo/MuseLink/pull/51)，感谢 [@KammyAugust11](https://github.com/KammyAugust11)）：PIN 与一次性配对码校验均在「锁定检查 → 核验 → 失败计数更新」全程持有互斥锁，并行请求无法再绕过失败次数上限多猜。审计条目在落盘与写入内存缓存前对请求可控字段做长度限制（路径与端点 4096 字符、短字段 256、运行消息 8192），启动加载历史日志亦设置字节上限，超长请求值或异常旧日志无法再冲掉日志历史或撑大内存。
  - `remote_approval.rs` 为审批状态新增 `pin_verify` 互斥锁（同步串行化 `verify_pin_if_configured` / `set_pin` / `clear_pin`），并以一致锁序（`pending_pairing` → `limits`）串行化 `redeem_pairing_code` / `create_pairing_code`，附并行错误 PIN 与并行配对码回归测试。`audit.rs` 在 `Audit::record` / `runtime_entry` / `runtime_event` 处单次遍历截断并附 `...[truncated N chars]` 标记，并为 `history_tail` 增加 16 MiB 启动读取硬上限，附单元测试覆盖。

## [v0.6.1] - 2026-12-09

### 新增功能
- **Windows 支持授权 SMB/UNC 网络共享文件夹（MVP）**（[#46](https://github.com/Aenvo/MuseLink/issues/46)，[#48](https://github.com/Aenvo/MuseLink/pull/48)）：在 Windows 文件夹模式下现可直接输入 UNC 路径或选择已映射的网络盘符（自动归一化为规范 UNC 路径），开放文件读取、写入、列目录与按需搜索；单根离线时不会阻塞应用启动或影响本机磁盘，并严格禁止对网络目录执行命令及后台 Everything 监控。
  - 在 `core/access.rs`、`core/path_guard.rs`、`core/access_runtime.rs` 与 `core/api.rs` 实现 UNC 识别与映射盘归一化（`is_network_path` / `normalize_network_root`）、启动加载与保留编辑时的单根离线容错，并在运行时访问离线网络目录时返回 HTTP `503`（`network folder is currently offline or unreachable`）而非误报 400。
  - 在 `core/handle/windows.rs` 适配企业 SMB 共享顶层无访问权时的安全打开降级与 UNC 大小写规范比对，对网络根采用规范路径去重规避 SMB `DirectoryId=(0,0)` 冲突；在 `core/exec_runtime.rs` 与 `access_runtime.rs` 显式禁止网络目录执行命令（403）；在 `core/everything.rs` 与 `core/search.rs` 将网络目录排除出后台预热、Everything 持续监控与持久 `FindFirstChangeNotificationW` 监听，改用有界按需扫描，同时保留纯本地搜索走 Everything 加速。
  - 在 `lib.rs` 新增 `resolve_network_folder` 命令并在 `file-access-panel.tsx` 的 Windows 文件夹模式下提供「添加网络路径」入口与网络目录徽标提示，同步更新四语文案与 `README*.md` 权限边界说明。

### 问题修复与体验优化
- **文件管理授权变更即时自动保存**（[#48](https://github.com/Aenvo/MuseLink/pull/48)）：完成首次初始化后，在「文件权限」页添加/移除本机或网络目录、切换至指定文件夹或调整磁盘范围将立即保存并弹出结果通知，不再需要额外点击右上角「保存授权」按钮；切换至「整机磁盘授权」时通过确认弹窗二次核实后再立即生效，避免误触与遗漏保存。
  - 在 `src/components/file-access-panel.tsx` 与 `src/pages/roots.tsx` 中，对已配置授权的常态视图移除右上角手动「保存授权」按钮（首次配置引导仍保留「确认并继续」）；添加/移除目录立即提交 `save_file_access` 并展示通知，移除最后一个目录或列表为空时给出明确提示与一键「恢复已保存设置」；磁盘多选下拉菜单关闭时合并提交一次以减少索引重启，保存失败时自动回滚界面状态。
- **优化 Tailscale Funnel 授权链接提取与超时诊断，并在引导步骤 2/4 补充 ACL 与切换通道入口**（[#47](https://github.com/Aenvo/MuseLink/issues/47)）：流式捕获 `tailscale funnel` 输出，遇到一次性浏览器授权链接时立即提示并支持一键打开，不再死等 90 秒超时后丢弃输出；无输出超时时明确引导核查 Funnel ACL 与本机代理/VPN 直连规则，并支持从引导页直接跳转切换连接方式。
  - 将 `src-tauri/src/tunnel.rs` 的 CLI 执行改为异步流式管道读取（`run_cli_with_options` + `drain_cli_pipe`），对 `funnel` 写命令实时识别 `https://login.tailscale.com/f/...` 一次性授权链接并提前终止等待返回四语提示；超时时保留脱敏尾部输出，空输出超时时提示检查管理台 Access controls 及代理直连规则。
  - 在 `src-tauri/src/lib.rs` 新增 `open_tool_setup("tailscale_acls")` 与带严格白名单校验的 `open_tailscale_auth_url`，并在 `setup-guide.tsx`、`connection.tsx` 与四语 `README*.md` 补齐一键打开授权页/ACL 设置、引导步骤 2/4 快捷切换连接方式及 `tailscale-ipn` 进程直连放行说明。
- **补充沙箱拦截多进程工具时的诊断引导与接入边界说明**：不放宽沙箱安全隔离，在沙箱任务因拉起外部驱动或子进程被拒绝访问失败时自动附带 `sandbox_hint` 引导改用 `"unsandboxed": true` 申请非沙箱执行，并同步补齐四语接入说明与 README 常见问题。
  - 在 `core/exec_runtime.rs` 的 `ExecJobView` 新增可选字段 `sandbox_hint`，仅在沙箱命令非零退出且输出同时命中权限拒绝与子进程/驱动特征（如 Playwright `WinError 5` / `EACCES`）时返回四语切换提示，不干扰普通单进程命令。
  - 在 `src/lib/agent-setup.ts` 与四语 `README*.md` 常见问题中明确写受限沙箱面向单进程/工作区内命令，多进程工具应显式传 `"unsandboxed": true` 经确认后在非沙箱模式运行。
- **优化首次接入链路：解除入口自检硬门禁、拆分令牌接入与名称同步状态、常显弹窗接入说明按钮、完善指引关闭体验并增加 Tailscale 同步异常识别**：本机自检连接/超时失败现降级为非阻断参考提示，收到真实 Muse 活跃调用后自动优先显示「已确认可达」；令牌在任意已认证调用后立即切换为「已接入 · 未同步名称」而非长期停在等待同步；新建令牌弹窗始终显示「复制接入说明」并在前置条件未就绪时直出原因；首次配置完成后自动隐藏右下角指引浮窗并将「连接」页按钮改为「关闭指引」；同时自动读取 Tailscale `Health` 告警识别协调服务器失联并提示排查本机代理/VPN 分流规则。
  - 在 `src-tauri/src/lib.rs` 与 `service.rs` 中将 `.ts.net` 本机探测默认绕过系统 HTTP 代理（`.no_proxy()`），区分传输/超时类未确认结果（`agent_probe_inconclusive`）与确定性 HTTP/协议异常，并在收到真实 Muse 专用令牌调用时记录 `agent_peer_verified_at`（排除内部健康探针）且于令牌首次使用时立即推送 `bridge-snapshot` 消除 15 秒轮询延迟；前端 `setup-guide.tsx`、`connection-presentation.ts`、`overview.tsx` 与 `App.tsx` 同步取消自检对向导下一步的硬阻断、对未确认结果改用温和提示，并以真实 Muse 实测状态优先。
  - 在 `src/components/agent-connection.tsx` 将令牌主标题与「是否已使用」和「是否已同步 Muse 名称」解耦（已调用未同步时显示「已接入 · 未同步名称」并附说明），并将新建/轮换令牌弹窗的「复制接入说明」按钮由条件隐藏改为常显，未开启连接或未保存设备名时置灰并展示明确前置提示。
  - 在 `src-tauri/src/tunnel.rs`、`service.rs` 与 `src/pages/connection.tsx` 解析 `tailscale status --json` 的 `Health` 告警数组与节点在线状态，识别协调服务器失联/同步异常（`OutOfSync` / `tailscale_out_of_sync`）并记录脱敏运行日志、展示排障引导，同时在四语 `README*.md` 常见问题中补充本机代理/VPN 排查说明。
- **优化 Tailscale Serve 代理路由排障指引与命令执行参数说明**：在四语接入说明与 README 常见问题中补充 Tailscale Serve 代理路由排查顺序（避免将沙箱/代理走错端口导致的无响应断开误判为设备离线），并明确命令接口的 `timeout_sec` 与直调程序名规则。
  - 在 `src/lib/agent-setup.ts` 的四语 `tailnetOnly` 提示中补充环境无关的代理路由排查顺序（优先核对 `.ts.net` 是否走环境预留的 Tailnet 代理路由，再核对同网/证书与临时切 Funnel）；在 `POST /agent/v1/exec` 说明中补充可选 `timeout_sec`（默认 60 秒、最高 300 秒）以及 `direct` 模式 `program` 仅接受不含 `/`、`\`、`:` 的裸程序名提示。
  - 在四语 `README*.md` 的常见问题章节同步新增 Tailscale Serve「本机显示正常但 Muse 连不上/空回复断开」排查条目。

## [v0.6.0] - 2026-12-08

### 新增功能
- **Linux 与 macOS 写受限沙箱命令执行及跨设备远程审批适配**（[#45](https://github.com/Aenvo/MuseLink/pull/45)）：Linux 与 macOS 现已与 Windows 一样完整支持受控命令执行（Linux 支持 `direct`/`sh`/`bash`，macOS 支持 `direct`/`zsh`/`bash`/`sh`）、本地审批弹窗、4 小时项目会话授权、分档限时免审批及 `/approval` 跨设备远程审批台。
  - 将 `core/sandbox` 拆分为统一抽象层与三平台后端（`windows.rs` / `unix_process.rs` / `linux.rs` / `macos.rs`）：Linux 优先使用 `bubblewrap`（只读根文件系统、工作区与隔离临时目录可写、`--unshare-pid --die-with-parent`、锁定 `.git/hooks` 只读并 `--tmpfs` 遮蔽敏感目录），不可用时自动回退至内核原生 Landlock LSM（Kernel ≥ 5.13）；macOS 使用内置 `/usr/bin/sandbox-exec`（Seatbelt）动态生成写受限规则，启动前轻探针核实可用性，默认拒绝全盘写入并放行当前工作区与单任务临时目录，锁死 `.git/hooks` 不可写且禁止重命名/删除 `.git` 目录，拦截 `LaunchAgents`/`LaunchDaemons` 写入，遮蔽 `~/.muse-bridge`、`~/.ssh`、`~/Library/Keychains` 等敏感目录并对 `TMPDIR` 中间祖先目录仅放行 `file-read-metadata`；任一平台沙箱不可用时严格 fail-closed 拒绝执行。
  - 在 `unix_process.rs` 通过独立进程组（`setsid`/`setpgid` + `killpg` `SIGTERM → SIGKILL` + `RLIMIT_CORE=0`）回收整棵孙进程树，并自动为从访达/Dock 启动的 macOS 桌面应用补全 Homebrew（`/opt/homebrew/bin`）、`/usr/local/bin`、`~/.cargo/bin` 等标准开发工具 `PATH`；在 `exec_policy.rs` 扩展 POSIX Shell（`sh`/`bash`/`zsh`）及 Unix/macOS 提权与系统管理（含 `launchctl`/`security`/`spctl`/`sandbox-exec`/`osascript`）、下载摇篮、混淆、递归强删及敏感路径（含 `Library/Keychains`/`LaunchAgents`/`.git/hooks`）风险规则；在 `lib.rs` 为 macOS 审批与通道切换弹窗补充跨 Space 临时可见、未聚焦时（含全屏应用）系统通知横幅提醒与点击直达、自动收起后交还前台焦点及 Dock 点击恢复；同步更新前端、远程审批台与四语接入说明及文档。

### 问题修复与体验优化
- **加固 Windows 写受限沙箱 `.git/hooks` 与 `.git` 保护，并优化远程审批非零退出展示与 Windows 命令中文输出解码**（[#45](https://github.com/Aenvo/MuseLink/pull/45)）：Windows 沙箱现与 Linux / macOS 统一拦截对工作区 `.git/hooks` 与 `.git/config` 的写入、删除及重命名绕过；远程审批页不再将非零退出码显示为绿色「成功」，中文 Windows 下 `PowerShell`/`cmd` 输出也不再出现乱码。
  - 在 `core/sandbox/windows.rs` 为 `<cwd>/.git/hooks`（可继承及既有子项）与 `<cwd>/.git/config` 施加针对工作区专属合成 SID 的 `DENY_ACCESS` 写保护（快速路径同样无条件校验），并在子进程存活期间对 `.git`、`.git/config`、`.git/hooks` 及既有 hook 文件持有不可继承的无 `FILE_SHARE_DELETE` 数据/目录读守卫句柄，退出后自动释放且对普通宿主机进程零副作用。
  - 在 `core/remote_approval_assets/app.js` 为四语新增非零退出状态（`异常退出` / `Exited` / `異常終了` / `비정상 종료`）并以失败警示样式区分；在 `core/exec_runtime.rs` 新增 `decode_process_output`，优先 UTF-8 解码并在 Windows 上对非合法 UTF-8 字节回退按系统 OEM/ANSI 代码页（`MultiByteToWideChar`）转换。
- **修复 macOS 窗口向下滚动或聚焦输入框后顶部标题栏与导航栏被顶出视口且无法回滚的问题**（[#45](https://github.com/Aenvo/MuseLink/pull/45)）：锁定根文档与滚动容器的 `overflow` 与 `overscroll-behavior` 边界，确保长页面回滑时顶部栏始终固定可见。
  - 在 `src/index.css`、`src/App.tsx` 与 `src/components/ui/scroll-area.tsx` 为 `html`/`body`/`#root`、`<main>`、`<Tabs>` 及 `ScrollArea` 统一设置 `overflow: hidden` 与 `overscroll-behavior`，阻断 WKWebView 惯性回弹及 `scrollIntoView` 触发外层文档滚动。

## [v0.5.6] - 2026-12-07

### 问题修复与体验优化
- **修复 Windows 命令执行在重型内存场景（如 PyTorch / CUDA / 大型构建）下触发内存分配失败崩溃及崩溃弹窗阻塞任务的问题**（[#42](https://github.com/Aenvo/MuseLink/issues/42)，感谢 [@teddyztd](https://github.com/teddyztd) 反馈）：放宽并动态适配 Windows 沙箱 JobObject 内存提交与进程数上限，对显式批准的 `unsandboxed` 命令取消人为内存/进程数硬天花板，并为受控子进程继承静默错误模式，避免原生崩溃弹出系统对话框将任务挂死至超时。
  - Windows 沙箱默认内存提交上限由硬编码 `2 GiB` 调整为按主机物理内存自动推导（`总物理内存 / 2`，钳位至 `4–16 GiB`），默认进程数上限由 `64` 提升至 `256`；本地 `config.json` 新增仅本机可读写的 `exec_memory_limit_mb` 可选字段（`0` 表示不设提交上限，正数钳位至 `512 MiB–256 GiB`）。
  - 显式批准的 `unsandboxed` 命令改为仅保留 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`（确保取消、超时或退出时仍能清理整棵子进程树），不再施加 `JOB_OBJECT_LIMIT_JOB_MEMORY` 或 `JOB_OBJECT_LIMIT_ACTIVE_PROCESS`；在 `core/sandbox.rs` 启动受控子进程前启用 `SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX`，防止原生访问违规弹窗阻塞作业。

## [v0.5.5] - 2026-12-07

### 新增功能
- **Rust 后端全量四语本地化与防回归门禁**（[#35](https://github.com/Aenvo/MuseLink/pull/35)、[#36](https://github.com/Aenvo/MuseLink/pull/36)、[#37](https://github.com/Aenvo/MuseLink/pull/37)、[#38](https://github.com/Aenvo/MuseLink/pull/38)，感谢 [@andyvandaric](https://github.com/andyvandaric)）：后端全部错误提示、状态说明与运行日志现跟随应用界面语言在简体中文、英文、日文、韩文间完整切换，彻底消除非中文界面下的后端中文硬编码。
  - 在 `profile.rs` 引入 `CURRENT_LANGUAGE`、`msg`/`msgf`/`msg_for`/`msgf_for` 与两项静态守卫单测：`no_hardcoded_cjk_outside_localization_calls`（豁免列表归零）与 `no_english_placeholders_in_ja_ko_slots`（禁止日韩槽位残留英文占位）；测试构建下改用 `#[cfg(test)] thread_local!` 隔离各测试线程语言，消除并发单测串扰。
  - 全量覆盖 24 个后端生产源文件（含 `v0.5.4` 新增的 `core/everything.rs` 降级日志与 `tunnel.rs` 端口重定位提示），补齐全部日文与韩文翻译并保持占位符顺序与脱敏边界一致。

### 问题修复与体验优化
- **统一全语种产品名称为 MuseLink**：简体中文界面主标题、窗口标题、系统托盘、关于页、设置说明、更新通知与远程审批控制台现统一显示为 `MuseLink`，不再出现「Muse连接器」字样。
- **统一复制按钮反馈交互**：点击「安全复制令牌」「复制令牌」「复制专用令牌」「复制接入说明」「复制改名说明」与地址复制按钮后，图标统一短暂切换为打勾并提示「令牌已复制 / 说明已复制 / 已复制」（2 秒后自动恢复），同时弹出复制成功提示。
- **修复 Muse 安全卡片提交令牌时根路径 `GET /` 返回 404 导致接入失败的问题**（[#41](https://github.com/Aenvo/MuseLink/issues/41)，感谢 [@KenNakanaka](https://github.com/KenNakanaka) 反馈）：为公网入口根路径 `/` 增加不含敏感信息的最小连通状态响应，使 Muse 安全卡片的前置连通检查能够通过并顺利进入 `/agent/v1` 令牌校验。
  - 在 `core/api.rs` 的根路由挂载 `GET /`（Axum 同时支持 `HEAD /`），独立于旧版 `/api/*` 开关返回 `200 {"ok":true}` 与 `Cache-Control: no-store`，不暴露版本号、授权路径或令牌状态，且仍受 `allow_unauth` 未鉴权限流保护（超限返回 `429`）；`POST /` 与其余未定义路径仍回退至 `404`。
  - 公开状态探测改由 `Stats::hit_public` 单独计数（不误记为鉴权失败，也不污染文件活动统计），复用 `health_probe_audit_states` 保留首次 `200` 记录并对连续重复 `200` 去重（异常与重连后重新记录），并补充单元测试与真实 TCP 环回契约测试（`tests/tcp_contract.rs`）。
  - 在 `lib.rs` 与 `service.rs` 提前按系统语言和 `desktop-state.json` 初始化运行语言，确保冷启动早期的配置或权限存储报错同样遵循用户语言。

## [v0.5.4] - 2026-12-06

### 新增功能
- **Tailscale HTTPS 端口冲突自动重定位**（[#34](https://github.com/Aenvo/MuseLink/pull/34)，感谢 [@andyvandaric](https://github.com/andyvandaric)）：启动 Tailscale Funnel / Serve 时若配置的 HTTPS 端口已被其他服务占用，自动探测并切换到可用候选端口运行，同时在连接页、引导页与 `/agent/v1/connection` 清晰展示实际生效端口与原端口提示，不静默篡改用户持久化的端口配置。
  - Funnel 按已配置端口优先、随后依次回退 `8443` / `443` / `10000`；Serve 从已配置端口起连续探测最多 10 个候选端口（自由配置的 `443` 正常保留，回退探测自动避开 `443`）；经 `POST /agent/v1/connection/switch-request` 本机确认的切换严格锁定已确认端口，冲突时直接报错不漂移。
  - 仅在运行时 `TunnelStatus` / `TunnelObservation` 发布 `effective_https_port` 与 `relocated_from`（不改写 `desktop-state.json`），并经 `reconcile_tunnel` 在后台巡检周期持续保留，前端统一按四语渲染单条提示。
- **支持本机配置命令执行并发上限**（[#30](https://github.com/Aenvo/MuseLink/pull/30)，关联 [#28](https://github.com/Aenvo/MuseLink/issues/28)，感谢 [@andyvandaric](https://github.com/andyvandaric)）：`exec` 全局并发上限由硬编码 4 调整为可在本地 `config.json` 配置的有界参数（默认 8、有效范围 1–32），并将短等待移出文件读写槽位，提升多 Agent 并行场景下的吞吐且不阻塞文件接口。
  - 在 `core/config.rs` 的 `BridgeConfig` 新增 `exec_concurrency_limit` 字段（仅限本机配置文件读写，绝不经 `/agent/v1/*` 或远程审批修改，越界值钳位至 `1..=32`、无不限并发模式）；`core/exec_runtime.rs` 维持跨令牌全局计数，超限时仍返回 HTTP `429`。
  - 将 `agent_exec_submit` 中的 `wait_ms` 短等待移至 `file_jobs` 信号量外且仅在 `ExecJobStatus::Running && wait_ms != Some(0)` 时触发，确保 `AwaitingApproval` 立即返回 `202` 且不阻塞 `/read`、`/write` 与 `/list`。

### 问题修复与体验优化
- **优化 Tailscale 首次接入引导、前置就绪检测与状态分类**：修正未开启 `HTTPS Certificates` 或未登录 Tailscale 时被误标为「端口冲突 / 本地端口冲突」的问题；在连接页与首次引导中提前异步检测 Tailscale 登录状态与 `HTTPS Certificates` 开关，并提供一键跳转 Tailscale DNS 管理页与「重新检测」入口；明确点名缺失工具（Tailscale / cloudflared）并在切回窗口时自动刷新依赖，消除先装 MuseLink 后装 Tailscale 需等待缓存过期或重启的卡顿。
  - `src/lib/connection-presentation.ts` 与 `src/App.tsx` 仅在 `!api_up && health === "Conflict"` 时标注为「端口冲突 / 本地端口冲突」，隧道配置或前提未就绪统一归为「连接需要处理」并在涉及 `HTTPS Certificates` 时附带直达 `open_tool_setup("tailscale_dns")` 的快捷按钮。
  - `src-tauri/src/tunnel.rs`、`service.rs` 与 `lib.rs` 新增非阻塞缓存命令 `check_tailscale_preflight`（复用 `tailscale status --json` 解析 `BackendState` 与 `CertDomains`），同时在 Windows 补全 `%ProgramFiles%\Tailscale\tailscale.exe` 与 `%ProgramFiles(x86)%` 探测路径；`src/lib/use-bridge.ts` 在所需工具缺失或预检未就绪时随窗口恢复可见自动刷新依赖与预检结果。
  - `src/pages/connection.tsx`、`src/components/setup-guide.tsx`、`src/components/connection-switch-dialog.tsx` 与四语 `README*.md` 将 `MagicDNS` / `HTTPS Certificates` 说明卡片与直达入口同步覆盖至默认 Tailscale Funnel 及首次引导步骤 2，并统一以「Muse 云电脑」口径明确 Tailscale Serve 与 Funnel 的适用条件。
- **日志与排障能力 P2 升级：审计错误原因透出、红黄风险分层、排障包导出增强与 Everything 降级诊断**：请求失败时审计记录与 `GET /agent/v1/logs` 现附带脱敏后的具体错误摘要；日志页按红黄风险分层着色并展示运行日志分类标签；导出日志自动附带环境快照头并提供默认开启的「脱敏本机路径与域名」开关；Windows Everything 启动或 NTFS 模式异常不再静默吞错。
  - `core/audit.rs` / `core/api.rs` 为 `AuditEntry` 增加可选 `error` 字段（`code >= 400` 时提取并脱敏响应 `error`，截断 ≤ 160 字符，同时透出至 `GET /agent/v1/logs` 与前端列表/详情弹窗）。
  - `src/pages/logs.tsx` 复用 `Badge` 的 `danger`（`error` / `5xx` / `401` / `403`）与 `warning`（`warning` / 其余 `4xx`）变体，将常规 `info` 与 HTTP `2xx` 统一呈现为温和的「正常」结果，合并单行分类标签与独立「操作 → 详情」列，并在日志详情弹窗顶部提供结构化关键信息（类型、结果、来源、接口、路径、大小与失败原因）配合展开式 JSON 与细滚动条；`src/components/log-export-dialog.tsx` 与 `src-tauri/src/lib.rs` 在 JSONL/CSV 导出首部自动写入环境快照（版本/OS/架构/安装形态/通道/端口/依赖/索引状态），支持按需脱敏本机路径、URL、`*.ts.net`、自定义域名与隧道 ID。
  - `core/everything.rs` 接入 `RuntimeLogCategory::Index` 节流告警（60 秒去重），在目录准备失败、托管实例/NTFS 进程异常退出或启动失败、卷索引校验未就绪时记录脱敏 OS 错误码而非静默 `.ok()` 降级。
- **修复用户主目录为 Junction / 符号链接时无法保存 Agent 令牌及首次启动日志写入失败的问题**（[#40](https://github.com/Aenvo/MuseLink/issues/40)，感谢 [@applemoremore](https://github.com/applemoremore) 反馈）：当 Windows 用户主目录经 Directory Junction 迁移（或 Unix 主目录经符号链接挂载）时，不再误拦新建/保存 Agent 令牌、远程审批配置、索引缓存清理以及主目录下的常规授权目录与桌面路径识别，同时修复首次启动尚未创建数据目录时运行日志报错 `entity not found` 的问题。
  - 在 `core/config.rs`、`profile.rs`、`service.rs` 与 `core/access_runtime.rs` 中仅对操作系统返回的主目录/本地数据目录基准（`dirs::home_dir()`、`dirs::data_local_dir()`）做规范化并剥离常规 Windows 盘符 `\\?\` 前缀，且保存/加载主目录下的授权目录及识别桌面路径时仅改写匹配的主目录前缀，绝不跟随 `.muse-bridge` 自身、其内凭证文件或主目录下任意子文件夹的 Junction/符号链接（仍由 `reject_reparse_ancestors` 与底层句柄检查严格拦截）。
  - 在 `core/audit.rs` 的 `Audit::append` 写入前自动确保父目录存在（与 `storage::atomic_write` 一致），消除 Windows 首次安装启动时 `server.log` 报 `entity not found` 的现象，并补齐 Windows Junction 与目录自动创建的单元测试。

## [v0.5.3] - 2026-12-06

### 新增功能
- **受控隔离的 Muse 排障诊断日志（`GET /agent/v1/logs`）**：在严守 `~/.muse-bridge` 原始日志文件保护的前提下，任意已认证 Muse 均可直接查询自身脱敏后的访问审计与连接/索引/健康事件（无需额外配置），大幅提升远程排障效率。
  - `GET /agent/v1/logs` 仅放行已认证且启用中的 Agent 令牌（拒绝未认证、旧令牌与健康探针）；审计日志严格按当前 `token_id` 过滤并剔除其他令牌、`/approval/*`、旧版 `/api/*` 与 `/internal/timed-grant`，同时剥离 `actor` 中的远程审批设备 ID 与昵称。
  - `Audit` 新增结构化 `RuntimeLogCategory` 白名单（`tunnel` / `index` / `health` / `service`），默认未分类或内部管理事件一律不可见；对外返回进一步脱敏 URL、本地端口、宿主机绝对路径与令牌，默认限 30 条（上限 50 条）且整包硬截断 ≤ 32 KiB（附 `truncated` 标记）。
- **由 Muse 发起、本机确认的受控通道切换与 Cloudflare 分步引导**：已认证的 Muse 现可通过 `GET /agent/v1/connection` 读取 `tailscale_cli_ready` / `cloudflare_configured` 可用性标记（不泄露域名或凭据），并通过 `POST /agent/v1/connection/switch-request` 请求切换 Serve / Funnel / Cloudflare；严禁 AI 静默切换，全部方向（含 Funnel → Serve）均在电脑端弹出专用本机确认窗，确认后延迟约 500ms 执行切换。
  - `POST /agent/v1/connection/switch-request` 合法请求返回 `202 Accepted` 且不立即断开现有连接，并支持同令牌通过 `GET /agent/v1/connection/switch-request/{id}` 查询切换结果；本机确认弹窗清晰展示发起 Muse（含曾用名与备注）、当前→目标方式、暴露面变化与旧地址失效提示，且仅限本机桌面确认（不经远程 `/approval` 代点）。
  - 目标为 Cloudflare 且本机尚未配置时，直接返回 `409 cloudflare_not_configured` 及结构化分步指引，引导用户在本机「连接」页使用命名隧道向导配置（绝不经 AI 传递凭据）；`DesktopState` 同步保留已填写过的 `saved_cloudflare` 命名隧道参数，避免切回 Tailscale 后丢失配置。

### 问题修复与体验优化
- **加固内置 API 启动健康探针并输出精确失败诊断日志**（[#39](https://github.com/Aenvo/MuseLink/issues/39)，感谢 [@zzahng87-cell](https://github.com/zzahng87-cell) 反馈）：本机启动与巡检健康检查不再强依赖对端关闭 TCP 连接（按 `Content-Length` / `chunked` 读完即返回，兼容 `HTTP/1.0` 与透明回环代理），并在失败时于 `server.log` 记录具体失败阶段、错误码与脱敏状态行，大幅降低本地启动异常排查成本。
  - 重构 `service.rs` 中的 `probe_owned_api` / `probe_owned_agent_api` 为统一 `probe_local_http_health`，使用 `Host: 127.0.0.1:<port>` 与 5 秒超时；失败时通过 `RuntimeLogCategory::Health` 记录脱敏的 `stage`（`connect` / `write` / `read` / `status` / `body`）、`ErrorKind`、OS 错误码、已读字节数与截断状态行（绝不记录令牌或第三方响应正文），并补齐 6 场景跨平台单元测试。
- **补齐连接测试、隧道退出与服务启动的失败诊断日志，并修复更新告警筛选漏显**：点按「测试连接」失败、Cloudflare 隧道子进程意外退出、内置 API 后台任务异常中断或端口绑定/启动配置出错时，现都会在 `server.log` 留下脱敏后的阶段与错误码；同时统一更新模块日志级别，修复「错误与警告」筛选漏掉更新告警的问题。
  - `lib.rs` / `service.rs` 在 `test_public_connection` 失败时通过 `RuntimeLogCategory::Health` 记录脱敏失败阶段、HTTP 状态码与底层 IO 错误码（不记录公网 URL 与响应体）；`service.rs` 同步补记 `api_task` 退出原因、`TcpListener::bind` OS 错误码及启动配置错误，并按 `Health` 状态映射 `publish()` 日志级别（`Down`/`Conflict` 为 `error`、`Degraded` 为 `warning`）。
  - `tunnel.rs` 捕获 `cloudflared` 退出码与脱敏错误尾行（屏蔽 URL、本机路径与令牌），并将 `edge_ready` 改为 `Host: 127.0.0.1:<port>` 且按 HTTP 响应边界读取；`updater.rs` 统一将 9 处 `"warn"` 改为 `"warning"`，`audit.rs` 消除锁的裸 `.unwrap()` 并在前后端兼容历史 `"warn"` 记录。

### 工程与测试优化
- **命令待审批队列防洪泛上限加固**：为 `POST /agent/v1/exec` 的待审批队列增设单令牌与全局硬上限，防止失控或循环重试的客户端刷爆桌面审批弹窗与内存，并避免单个令牌挤占其他 Muse 的审批通道。
  - 在 `core/exec_runtime.rs` 强制执行单令牌最多 8 条（`MAX_PENDING_APPROVALS_PER_TOKEN`）、全局最多 24 条（`MAX_PENDING_APPROVALS`）待审批上限，超限时直接返回 HTTP `429`（`too many pending approvals; wait for approval or expiry`）并补齐单元测试。
- **补齐 Agent 令牌存储直接单元测试**（[#31](https://github.com/Aenvo/MuseLink/pull/31)，感谢 [@andyvandaric](https://github.com/andyvandaric)）：为 `core/agent_tokens.rs` 补充哈希存储、认证校验、旧令牌迁移幂等性与存储加载守卫（版本、32 令牌上限、重复 ID、文件大小上限）直接单测覆盖。
- **新增前端多语词表纯度构建校验**（[#27](https://github.com/Aenvo/MuseLink/pull/27)，感谢 [@andyvandaric](https://github.com/andyvandaric)）：在 `pnpm build` 前置检查 `messages.ts` 英文/日文/韩文词表是否存在跨语种字符错贴，并接入 CI 单测，避免翻译串表流入发布包。
  - 合入 `muse-connector/scripts/check-en-purity.mjs` 与 `check-en-purity.test.mjs`，扩展校验 `japanese` 禁含韩文、`korean` 禁含假名及 0 条目解析防呆，并在 `.github/workflows/windows.yml` 运行 `node --test` 用例。
- **补齐 Tailscale Serve/Funnel 超时与借用映射回归测试**（[#25](https://github.com/Aenvo/MuseLink/pull/25)，关联 [#24](https://github.com/Aenvo/MuseLink/issues/24)，感谢 [@KammyAugust11](https://github.com/KammyAugust11)）：固化借用映射跳过 HTTPS 预检、空白 `CertDomains` 与剩余超时提示等边界回归覆盖。
- **清理 GitHub Actions Node.js 20 弃用警告**：将工作流中触发 Node.js 20 弃用告警的官方与 pnpm Actions 升级至原生 Node.js 24 版本。
  - 同步更新 `.github/workflows/windows.yml`、`release.yml` 与 `signpath-test.yml` 至 `actions/checkout@v6`、`actions/setup-node@v6`、`pnpm/action-setup@v6`、`actions/upload-artifact@v7` 与 `actions/download-artifact@v8`。

## [v0.5.2] - 2026-12-05

### 新增功能
- **后台静默更新检查、三端原生桌面通知与托盘新版本直达入口**：即使主窗口隐藏在系统托盘，MuseLink 也会在后台定期检查更新；发现新版本时通过 Windows / macOS / Linux 系统原生通知进行提醒（单次运行驻留期间不重复刷屏，重启软件或次日开机后仍会再次提醒，可在「设置 → 常规」开关），并在托盘菜单展示「发现新版本 vX.Y.Z」，点击通知或托盘入口即可直接打开「关于 → 更新详情」弹窗。
  - Rust 侧 `updater.rs` 新增后台调度器（启动延迟 15 秒首查，成功后每 8 小时复查，失败后 30 分钟重试），接入 `tauri-plugin-notification` 与托盘菜单动态项 `tray.rs`（仅在可见性变化时主线程重建菜单以兼容 Linux AppIndicator）。
  - `DesktopState` 新增 `update_notifications_enabled`（默认开启）并接入「设置 → 常规」与四语界面；前端 `use-updater.ts` 改为订阅后端事件与状态快照，点击通知或托盘项时唤醒主窗口并直达发布说明弹窗。
- **`/agent/v1/connection` 只读连接姿态接口**：已认证的 Muse 现可查询当前连接方式与暴露面（如 `tailnet` vs `public`）以及远程审批/PIN 开启状态，便于准确判断连接安全姿态并提醒用户检查设置。
  - 在 `core/api.rs` 与 `service.rs` 新增 `GET /agent/v1/connection`（仅放行已认证的 Agent 令牌，拒绝未认证、旧令牌与健康探针凭证），返回 `version`、`provider`、`exposure`、`tailnet_only`、`https_port`、`tunnel_enabled`、`desired_enabled` 与 `remote_approval`（`enabled` / `mode` / `pin_configured`），绝不泄露域名、隧道 ID 或本机路径；四语接入说明（`agent-setup.ts`）同步补充该只读接口。

### 问题修复与体验优化
- **修复 Tailscale 1.106.4+ 报「Tailscale 配置结构未知，未改变转发」的问题**（[#23](https://github.com/Aenvo/MuseLink/issues/23)，感谢 [@pansy023](https://github.com/pansy023) 反馈）：兼容 Tailscale 新版 `ServeConfig` 顶层字段，避免启用或切换连接时误判拦截，并在未来出现未知配置字段时仅输出脱敏后的顶层键名。
  - `tunnel.rs` 识别全部 6 个官方 `ServeConfig` 顶层键（`Web`、`TCP`、`AllowFunnel`、`Services`、`Foreground`、`ETag`），安全放行 `ETag` 与 `Services` 并对 `Foreground` 嵌套子配置递归检查目标 `https_port` 冲突；若仍遇到未知顶层键，错误仅列出排序后的顶层键名而不泄露域名或路径；同步更新 `i18n.tsx` / `messages.ts` 四语诊断并补齐单元测试。
- **修复 Tailscale Serve/Funnel 首次启用报「命令超时」并新增 HTTPS Certificates 前置检测**（[#24](https://github.com/Aenvo/MuseLink/issues/24)，感谢 [@duyulo](https://github.com/duyulo) 反馈）：新建 Serve/Funnel 映射前自动检查 Tailnet 是否已启用 HTTPS Certificates，未启用时直接给出明确操作提示；同时将写操作超时放宽至 90 秒并在超时报错中附带具体子命令，避免首次签发证书耗时较长时被 12 秒短超时强杀。
  - `tunnel.rs` 在新建映射前通过 `tailscale status --json` 校验 `BackendState == "Running"` 与非空 `CertDomains`（缺失时标记 `configuration_conflict` 暂停无意义重试）；将 `run_cli` 拆分为查询 15 秒 / Cloudflare 写操作 30 秒 / Tailscale `serve`/`funnel` 写操作 90 秒，超时错误仅包含脱敏子命令与等待秒数（绝不泄露隧道 ID、域名或本机端口），并补齐四语诊断与单元测试。
- **日志页体验升级：默认合并视图、健康探测降噪折叠、排障时间档位与分页器、审批事件统一可见**：日志页默认展示「全部类型」合并时间线并在搜索框右侧提供带提示的健康探测折叠图标开关，时间筛选扩展为「全部时间 / 最近 5 分钟 / 15 分钟 / 1 小时 / 6 小时 / 今天 / 24 小时 / 7 天」且跨天条目自动显示月日，新增 20/50/100 条每页分页器，将命令审批与审批超时过期事件统一纳入「命令执行」与「审批记录」，日志详情弹窗改为代码块右上角快捷复制图标并统一全应用复制成功右下角提示，同时移除概览页在已生成专用令牌并连接后仍常驻的「本机文件授权已保存」冗余卡片。
  - 后端 `core/api.rs` 对 `/agent/v1/health` 与 `/api/health?compact=1` 的稳态连续 200 探测抑制重复落盘（状态切换、异常与恢复均正常记录），减少每 15 秒刷屏；前端 `logs.tsx` 与 `log-export-dialog.tsx` 新增 `all` / `approvals` 范围、`访问` / `运行` / `审批` 来源标签及连续 `health 200` 折叠计数（`×N`），并将 `/internal/approval-expired`（408）、限时免审批与双端审批决策统一呈现。
- **预置 SignPath Windows 代码签名发布门禁与独立测试工作流**：在 `.github/workflows/release.yml` 接入按仓库变量门控的 SignPath Authenticode 签名与 Tauri `.sig` 重签链路（正式证书到位前默认保持关闭、不阻塞发版，且禁止 `test-signing` 流入正式发布），并新增手动触发的 `.github/workflows/signpath-test.yml` 用于独立验证 `test-signing` 签名与验签流程。
  - 启用 SignPath 后，Windows 构建仅上传未签名 `MuseLink-<version>-windows-x64-setup.exe` 提交签名，校验 Authenticode 签名与 SHA256 变更后，使用 `tauri signer sign --app-version` 对签名后的安装包重新生成 Minisign `.sig`，再统一上传 `windows-assets` 并执行构建来源证明（Attestation）。

## [v0.5.1] - 2026-12-04

### 安全加固
- **最小化未认证审批台状态响应、强化「仅远程网页」边界并补齐公网无 PIN 告警**：未登录调用 `/approval/api/state` 现仅返回 `{"authenticated": false}`，配对前不再暴露电脑名与模式；「仅远程网页」模式现真正禁止本机桌面端放行命令（本机仅可查看或拒绝），避免远程排障时误点放行；当远程审批开启、隧道为公网 HTTPS 且未设置高风险确认密码（PIN）时，在「连接」与「文件权限 → 远程审批」页面展示告警横幅，提供「开启 PIN」与「切换 Serve」直达操作。
  - 配对连续失败触发锁定时在 HTTP 429 响应中返回精确 `retry_after_sec`，网页端同步展示剩余锁定秒数；`POST /approval/api/approvals/{id}/decide` 被 404 拒绝（重放、过期或未知审批 ID）以及审批卡片超时过期均写入完整审计日志（过期记录显式标注 `actor = "expired"` 并附创建与过期时间），对外仍统一返回 404 不泄露原因。
  - 档位 3（高风险完全免审批）自定义时长超过 4 小时时，桌面端与网页端均需输入时长数字进行二次确认；四语 README 同步强化「Tailscale Serve 内网 + PIN」推荐组合说明；`service.rs` 与 `approval-dialog.tsx` 在 `remote_only` 激活时同步拦截本机 `allow_once` / `allow_session`（保留本机紧急拒绝）。
- **升级传递依赖 `cookie` 至 `0.18.3` 修复已知安全公告**（[#22](https://github.com/Aenvo/MuseLink/issues/22)，感谢 [@ujjwalD16](https://github.com/ujjwalD16) 反馈）：在 `Cargo.lock` 中将 Tauri 传递依赖 `cookie` 从 `0.18.2` 升级至 `0.18.3`，修复 GHSA-8wcq-xq25-7fhm / RUSTSEC-2026-0594。
  - 同步评估了同报告中的 Linux GTK3 传递依赖 `glib 0.18.5`（RUSTSEC-2024-0429）：受 Tauri 2.x 上游 GTK3 绑定（`gtk 0.18` / `webkit2gtk 2.0`）约束暂无法独立升级至 `0.20`；该依赖仅编入 Linux 构建，且 MuseLink 不直接调用受影响的 `glib::VariantStrIter`。
- **补充开源代码签名政策文档**（[#21](https://github.com/Aenvo/MuseLink/pull/21)）：新增 `CODE_SIGNING_POLICY.md` 并在四语 README 同步关联代码签名与发布验证说明。

### 问题修复与体验优化
- **修复新建令牌弹窗按钮与复制反馈、设备列表间距并完善会话分页与接入说明**：将新建令牌弹窗主按钮调整为「复制接入说明」、次级按钮为「安全复制令牌」，修复弹窗内点击复制接入说明无反馈以及复制令牌后按钮仍残留「说明已复制」的问题；修复「我的远程设备」列表顶部内边距缺失；远程审批网页按浏览器语言自动适配四语（其余语种默认英文）；为 4 小时目录会话新增过期标记与双端分页，并优化多令牌防撞名与 Tailscale Serve 接入指引。
  - `agent-connection.tsx` 为复制接入说明新增右下角 toast、适配 Dialog 焦点锁定的剪贴板兜底、2 秒自动复位，以及复制令牌或关闭弹窗时互斥清理瞬态复制反馈；`agent-setup.ts` 四语接入说明新增多令牌防覆盖规则（同名连接器已绑定另一枚令牌时先询问并用备注做后缀区分）及 Tailscale Serve 内网模式首次验证指引。
  - `remote-approval-panel.tsx` 统一设备列表分割线与 `py-4` 间距；`remote_approval_api.rs` 非法决定值返回 `400 {"error":"invalid_decision","allowed":["deny","allow_once","allow_session"]}`；补齐 R7 关闭 404 / `remote_only` 禁止本机放行、R8 跨令牌紧急停用隔离与远程批准路径环境变量剥离回归测试。

## [v0.5.0] - 2026-12-03

### 新增功能
- **跨设备远程命令审批控制台**：在 Windows「文件权限」按需开启后，可通过另一台电脑或手机浏览器打开独立的 `/approval` 审批台确认命令，支持「远程优先 / 仅远程 / 双端提醒」弹窗路由、3 分钟一次性配对码与可选独立审批 PIN，避免远程排障时只在本机抢焦点弹窗。
  - 复用既有 HTTPS 隧道（兼容 Tailscale Serve 仅内网、Tailscale Funnel 与 Cloudflare 命名隧道）挂载 `/approval`，默认关闭并返回 404；拒绝携带 `Authorization` 头的请求，仅使用独立 `HttpOnly; SameSite=Strict` 会话 Cookie（`mas_`）与 `X-MuseLink-CSRF` 防跨站校验，磁盘文件 `remote-approval.json` 仅存加盐哈希与 10 万次迭代 PIN 哈希（纳入敏感路径保护与 `mas_` 日志脱敏）。
  - 实时长轮询（`/approval/api/poll` + 6 秒重连宽限租约）自动同步待审批队列、最近 30 条命令执行记录（网页端每页 5 条分页展示）、4 小时目录会话与限时免审批窗口，并提供 L1 级单个 Muse 令牌紧急停用（严禁远程修改或扩大本机 `AccessPolicy` 授权文件夹范围）；桌面端与网页端审批超时统一为 3 分钟（180 秒），并同步更新四语接入说明。
- **分档限时免审批与只读系统诊断降档**：新增「档位 2 · 沙箱内限时免审批」与「档位 3 · 高风险完全免审批」（支持 15/30/60 分钟预设及 1–24 小时自定义上限），配强风险提醒与免责确认弹窗、双端常驻倒计时警告横幅和一键「收回并中止」，同时将纯只读 Windows 诊断命令降档至会话确认以减少远程排障重复弹窗。
  - `exec_policy.rs` 将纯只读 `sc query`/`qc`、`reg query`、`wevtutil qe`/`gl`/`el`、`driverquery`、`systeminfo` 及只读 PowerShell 注册表查询调整为 `RiskTier::Session`（新增 `system_diag_readonly` 风险标签），写入/变更/导出与多命令拼接仍保持 `Always`。
  - 限时免审批按单个 Muse 令牌隔离且严格仅存于内存（重启、暂停连接、关闭命令执行或停用令牌立即清空），档位 2 下高危/非沙箱及混淆/下载即执行命令仍强制人工确认，档位 3 在限时内自动放行该令牌全部命令并保留完整审计记录；桌面端与远程审批台同步四语（简中 / EN / 日本語 / 한국어）并联动托盘提示。

### 问题修复与体验优化
- **修复「首次配置」指引在更新后重复弹出且收起未隐藏右下角的问题**：在「连接」页点击「收起指引」现可彻底隐藏右下角悬浮指引并清除恢复标记；若配置尚未完成，按钮自动切换为「继续指引」，已完成接入的设备在升级重启后不再弹出首次配置引导。
  - `App.tsx` 新增 `"hidden"` 状态与 `dismissGuide()`，并依据已有令牌使用记录或文件访问记录自动清理遗留的 `localStorage` 引导标记；`connection.tsx` 与 `overview.tsx` 同步支持「继续指引」四语按钮状态。
- **日语本地化质量改善**（[#20](https://github.com/Aenvo/MuseLink/pull/20)，感谢 [@ozekimasaki](https://github.com/ozekimasaki)）：日语界面字体栈改为按语言区分的回退栈，修正中文直译的「本機」措辞与连接器名「Muse 本機ファイル」为自然日语，并补齐 README.ja.md 相对英文版与实现缺失的技术细节。
  - `index.css` 新增 `:lang(ja)` / `:lang(ko)` 字体栈，修复 Windows 上日语・韩语以 Microsoft YaHei 中文字形显示的问题。
  - `agent-setup.ts` 连接器显示名统一为「Muse ローカルファイル」（英文 Muse Local Files）；`messages.ts` 日语目录 7 处「本機」改为「このコンピューター」，调整翻译腔表述，Tailscale 登录用语统一为「サインイン」。
  - `README.ja.md` 补回 SHA-256 派生工作区 SID、Windows JobObject 回收托管子进程、4 MiB 分片建议的隧道稳定性理由。

## [v0.4.1] - 2026-12-01

### 新增功能
- **新增韩语（한국어）界面与文档支持**（[#19](https://github.com/Aenvo/MuseLink/pull/19)，感谢 [@mingyu_wtf](https://x.com/mingyu_wtf) 母语校对）：支持在「设置 → 常规 → 界面语言」切换韩语，系统语言为韩语时自动匹配，并同步补齐韩语 README 与更新日志。
  - 韩语母语审校覆盖全部 911 条界面文案与 7 个主要界面截图，润色 266 条：统一说明与提示用 `~합니다`、请求用 `~해 주세요`、确认用 `~하시겠습니까?`，替换 91 处偏公文腔的 `~하십시오`，修正「无法打开所选文件夹」「已连接 Cloudflare 边缘」等误译，并统一 `메인 창`、`일시 중지`、`데스크톱`、`인덱스` 等用词。
  - 前端 `i18n.tsx`、`messages.ts`、`agent-setup.ts`、`settings.tsx`、`logs.tsx`、`changelog-dialog.tsx` 与 Rust 侧 `profile.rs`、`tray.rs`、`lib.rs`、`updater.rs` 均接入 `ko` 语言，新增 `README.ko.md` 与 `CHANGELOG.ko.md`，并在 `generate-release-notes.ps1` 中补齐韩语发版说明优先级与 macOS 提示。

### 问题修复与体验优化
- **Linux AppImage 命名规范化并支持 AppImageUpdate 增量更新**：发布文件名从 `MuseLink-<version>-linux-x64.AppImage` 调整为 `MuseLink-<version>-x86_64.AppImage`，嵌入标准 `gh-releases-zsync` 更新信息并同步发布 `.zsync` 文件。
  - 更新 `.github/workflows/release.yml`、`generate-updater-manifest.ps1`、`generate-release-notes.ps1` 与全部语言 `README*.md`，在构建后校验/写入 AppImage `.upd_info` 段并同步重签 Minisign `.sig`，随后生成 `MuseLink-<version>-x86_64.AppImage.zsync` 纳入 `SHA256SUMS.txt` 与 Release 附件。

## [v0.4.0] - 2026-11-30

### 新增功能
- **多 Muse 独立专用令牌、细粒度分权与名称自动同步**（解决 [#5](https://github.com/Aenvo/MuseLink/issues/5)）：单台设备现可为多个 Muse 分别创建独立专用令牌，支持单独限定操作与目录范围、按令牌启停/轮换/撤销而不连坐，并通过 `POST /agent/v1/client/identity` 自动同步 Muse 名称（本机保留不可被 AI 修改的备注用于审批与审计核对）。
  - **仅哈希落盘与待接入内存暂存**：新增 `core/agent_tokens.rs` 与 `agent-tokens.json`（纳入敏感路径保护与 Unix `0600` 权限加固），磁盘仅保存 SHA-256 哈希与脱敏短提示（如 `mfa_ab12…xy89`）；新建或单令牌轮换后，明文仅在进程内存中临时保留（绝不落盘），在 Muse 首次连接成功或软件重启前均可直接点击列表行的「复制令牌」并通过隐私剪贴板复制；升级启动时自动将存量明文 `agent-token` 迁移为哈希存储并移除旧明文文件，已有 Muse 连接无缝保持有效；健康自检与本地归属探测改为使用 30 秒内存态单次探针凭证（仅放行 `GET /agent/v1/health`）。
  - **细粒度权限交集、树形目录子集与跨令牌隔离**：每个令牌在全局文件权限上界内独立配置 `search` / `read` / `write` / `exec` 开关（全局未开启项自动置灰禁用并提供悬停提示）及已授权目录/子目录的树形复选范围（支持直接点击路径在系统文件管理器/访达中打开）；`/agent/v1/roots`、`locations/desktop`、文件读写与搜索均按当前调用令牌取交集（受限搜索自动隔离缓存）；命令执行的作业归属、审批弹窗（展示 Muse 名称、不可被 AI 篡改的本机备注、曾用名提醒、可点击打开的项目目录、一键复制命令按钮与「临时允许此项目」悬停说明）与项目会话免打扰均按 `token_id` 隔离，单令牌停用/轮换/撤销仅中止该令牌名下的任务与会话。
  - **Muse 名称同步与审计溯源**：新增 `POST /agent/v1/client/identity`（带控制符/BiDi 字符清洗与每分钟 5 次限频），接入说明动态按令牌生效能力裁剪并指引 Muse 首次上报名称、后续改名先征得主人同意再同步；审计日志与 CSV 导出新增 `token_name` / `token_id` 与审批主体预留字段，并在「连接」页提供多令牌列表管理与「设置 → 数据」管理入口（同步中 / 英 / 日三语）。

## [v0.3.4] - 2026-11-29

### 新增功能
- **macOS Spotlight 快速文件搜索与自动回退**（[#17](https://github.com/Aenvo/MuseLink/pull/17)，感谢 [@Acrabxie](https://github.com/Acrabxie)）：macOS 现优先通过系统 Spotlight（`/usr/bin/mdfind`）在已授权目录内快速检索文件，对 Spotlight 未索引或超出候选上限的目录自动回退内置目录遍历索引。
  - 新增 `core/spotlight.rs` 并在 `search.rs`、`access_runtime.rs` 接入 `search_spotlight`（游标前缀 `sp-`）：并发读取输出避免管道阻塞、支持请求取消与超时终止、转义引号与通配符、按 `OsStr` 零损解析路径并在大小写敏感卷上保留精确文件名去重；未命中结果时对根目录执行轻量样本覆盖探测并缓存，防止未索引目录静默返回空结果。
  - 设置页在 macOS 下将就绪状态展示为「Spotlight 索引已就绪」（同步中 / 英 / 日三语），并将 `open_tool_setup("everything")` 调整为平台提示。
- **Agent 条件写入前置版本校验**：整文件读取与写入接口现在返回基于内容哈希的 `edit_version`，写入时传入 `if_version` 可避免同一实例内的并发编辑静默覆盖。
  - `/agent/v1/read` 整文件 JSON 响应与 `/agent/v1/write` 成功响应均返回 `sha256-...` 格式的 `edit_version`；写入请求传入 `if_version` 时通过实例内 `file_commits` 独占锁校验当前文件内容哈希，不一致或目标缺失时返回 HTTP 412 提示先重读再合并，显式传 `null` 视作无条件写入，非法格式返回 HTTP 400；已同步更新中 / 英 / 日三语 Muse 接入说明。

### 问题修复与体验优化
- **Tailscale 诊断信息增强、Unix 路径语义与 macOS CI 覆盖完善**（[#17](https://github.com/Aenvo/MuseLink/pull/17)，感谢 [@Acrabxie](https://github.com/Acrabxie)）：Tailscale 配置解析与命令错误现在会附带工具路径、输出摘要及多行授权提示（含 Funnel 一次性授权链接），macOS / Linux 允许合法 Unix 文件名并补齐符号链接逃逸测试与 macOS Universal 双架构 CI 检查。
  - `tunnel.rs` 的 `run_cli` 在命令失败时保留最多 3 行非空 stderr（或 stdout 兜底），JSON 解析失败时附带工具路径与截断后的原始输出摘要，同时保留对官方 `Tailscale.app` 与 Homebrew CLI 的发现并新增 `~/.local/bin` 兜底候选。
  - `path_guard.rs` 将反斜杠分隔符、盘符/UNC、ADS 冒号、尾部点空格与 Windows 保留设备名限定为 Windows 专属检查，并在 `api.rs` 为 macOS / Linux 启用无提权 `symlink_escape` 逃逸回归测试；`build.rs` 补充监听 `icons/icon.icns`，CI（`.github/workflows/windows.yml`）的 macOS 任务同步增加 `aarch64-apple-darwin` 与 `x86_64-apple-darwin` 目标校验。
- **连接断网持续退避恢复与 Cloudflare 边缘就绪诊断**：临时网络故障不再在重试 5 次后永久停摆，端口或映射冲突支持处理后一键「立即重试」，Cloudflare 命名隧道可真实反映边缘连接状态与错误类别。
  - 移除 supervisor 的 5 次重试硬上限，按 `15s → 30s → 60s → 120s` 退避持续恢复，并区分配置/端口冲突（`Health::Conflict` 暂停自动重试）与临时故障；`toggle(true)` 在维护或退出阶段返回明确提示。
  - 托管的 `cloudflared` 显式启用 `--loglevel info --metrics 127.0.0.1:0`，启动后给予短暂就绪等待并探测本地 `/ready`（`readyConnections > 0`），仅保留脱敏后的 DNS / 边缘 / 本地回源错误分类与时间戳，且在异常退出自动重启期间保留最近一次诊断直至边缘恢复就绪；连接页新增统一风格的进程、边缘连接、本机验证时间与「立即重试」状态区。
- **独立轻量鉴权健康探测**：本机归属探测与入口连接验证改为使用固定体积的鉴权健康接口，不再因授权目录数量庞大而触发响应大小上限误判。
  - 新增 `GET /agent/v1/health`（返回 `{"ok": true, "version": "1"}`）以及旧版 `GET /api/health?compact=1`，并同步接入 `probe_owned_agent_api`、`probe_owned_api` 与 `test_public_connection`（仍纳入审计且不计入文件活动统计）。
- **跨平台首次指引、主机名建议与命令执行平台门禁**：macOS / Linux 上可自动建议主机名并打开对应系统的 Tailscale 帮助文档，同时仅在 Windows 且具备可读写授权范围时向 Muse 公布命令执行能力。
  - `suggested_device_name` 在 Unix 平台通过 `libc::gethostname` 获取建议设备名，`open_tool_setup` 补齐 Linux Tailscale 下载与安装文档入口，首次指引改为按系统与连接方式（Funnel / Serve / Cloudflare）展示准确说明。
  - 新增 `ExecRuntime::available` 与快照 `exec_supported` / `exec_available` 字段（与用户开关偏好 `exec_enabled` 清晰分离），`GET /agent/v1/roots` 新增 `exec` 布尔字段，非 Windows 启动时自动关闭旧残留偏好并拒绝开启命令执行。
- **大小写敏感卷目录按文件系统对象去重**：选择授权文件夹时按实际目录对象标识去重，不再按路径小写字符串合并，大小写敏感卷上的 `Project` 与 `project` 可独立授权。
  - 在 `core/handle` 中提供瞬态 `(volume, object)` 目录对象标识比对，供 `pick_directory` 保留重复选择时的既有路径拼写并在 `AccessRuntime::validate` 拦截重复指向同一目录的别名（不变更配置文件版本）。
- **修复启动时自动检查更新被提前取消导致无法弹出新版本通知的问题**：全平台（macOS / Windows / Linux）打开应用后现在会稳定自动检查新版本并第一时间提示，长期驻留托盘或从休眠/断网恢复后也会按冷却周期自动复查。
  - 修复前端 `useUpdater` 依赖整份 `snapshot` 对象并在 4 秒定时器触发前提前置位 `autoChecked` 的竞态缺陷（此前启动阶段 `bridge-snapshot` 推送或 1.5s 索引轮询会触发 cleanup 取消定时器，导致首次自动检查永久失效）。
  - 抽离纯调度模块 `updater-schedule.ts` 接入窗口可见性、冷却周期（成功后 6 小时、静默失败后 10 分钟）、网络 `online` 恢复补查与焦点恢复检查；窗口隐藏到托盘时不运行后台定时器，静默复查失败不再擦除已发现的新版本状态，且静默检查在途时点击「检查更新」会复用同一请求并升级为手动反馈。
  - 在顶部导航栏「关于」页签新增新版本指示圆点，与右下角更新浮窗互补；同时在后端 `updater.rs` 补齐非 200 状态码、读取中断与清单解析失败的运行日志，并为开发模式本地回环 Mock 增加跨平台 `auto_update_check_enabled` 验收开关（正式构建编译期恒定关闭）。

### 安全与稳定性加固
- **命令执行授权收紧与启动前重校验**（[#18](https://github.com/Aenvo/MuseLink/pull/18)）：保存并收紧文件授权后，失去授权项目的待审批请求、会话免打扰与运行中命令（含子进程树）会立即停止，其他仍获授权的项目不受影响。
  - 在 `AccessRuntime::save_and_reconcile` 写锁内同步调用 `ExecRuntime::reconcile_access`，按目录范围精准撤销失权会话、拒绝待审批并取消运行中作业；并在 `run_process` 真正拉起子进程前持有 `legacy_requests` 读锁再次校验工作区授权，消除审批通过到进程启动之间的竞态窗口；同步收紧敏感写保护目录对 `Operation::Write` 权限的校验。
- **Linux / macOS 凭证目录与令牌文件权限加固**（[#18](https://github.com/Aenvo/MuseLink/pull/18)）：Unix 平台上 `~/.muse-bridge` 专用目录（`0700`）与令牌文件（`0600`）默认仅允许当前用户访问，旧版本升级后加载时自动收紧权限且保持令牌不变。
  - 新增 `core/token/private.rs`，通过 `O_DIRECTORY | O_NOFOLLOW`、`openat` / `renameat` 句柄相对操作与 `nlink == 1` / UID 校验拒绝符号链接、硬链接和跨用户凭证文件；macOS 侧在存在扩展 ACL 时自动清理并兼容不支持 ACL 的文件系统；`load_agent_token` 在读取或校验失败时显式阻断启动，避免静默回退旧版迁移。
- **保留手动及外部修改的 Tailscale Serve / Funnel 映射**（[#18](https://github.com/Aenvo/MuseLink/pull/18)）：复用已有手动映射时，暂停或退出连接仅停止本地文件服务并保留手动映射，不再误删用户原有配置。
  - 将隧道归属模型拆分为 `Borrowed` 与 `Created(mapping)` 并升级持久化文件至 `tunnel-owner-v2.json`（旧版 `tunnel-owner.json` 不再作为自动清理依据）；`stop()` 仅在确认端口映射与本次创建快照一致时执行 `off`，若映射为借用或已被外部修改则完整保留并向界面反馈对应提示。
- **旧版 `/api/write` 强制要求显式传入字符串 `content`**（[#18](https://github.com/Aenvo/MuseLink/pull/18)）：缺少 `content` 字段的旧版写入请求将返回 HTTP 400 并保留原文件，避免异常客户端意外将已有文件清空为 0 字节（写入空文件需显式传入 `"content": ""`）。
- **发布工作流锁定已核验标签提交**（[#18](https://github.com/Aenvo/MuseLink/pull/18)）：标签推送与手动触发的 Release 流程均先核验标签、三份清单版本与多语言日志，再固定从同一提交构建三平台资产、更新清单与发布说明，并在创建 Draft Release 前复核远端标签未漂移。
  - 新增 `muse-connector/scripts/resolve-release-source.ps1` 与回归测试 `muse-connector/tests/release_source.py`；`generate-release-notes.ps1` 将发布正文文档链接固定到对应提交 SHA，CI（`.github/workflows/windows.yml`）同步补齐 Linux / macOS Rust 测试与发布源解析测试。

## [v0.3.3] - 2026-11-28

### 优化与新增
- **新增 Tailscale Serve（仅 Tailnet 内网）连接方式与可配置 HTTPS 端口**：当 Muse 与目标设备位于同一 Tailnet 时，可在「连接」页切换为 Tailscale Serve 自动托管纯内网 HTTPS 转发、消除手动配置 `tailscale serve` 的黄色报警，并支持自定义对外 HTTPS 端口以避开 443 端口冲突。
  - 新增 `tailscale_serve` 提供方与 `https_port` 配置（`tunnel.rs`、`profile.rs`、`service.rs`）：Tailscale Funnel 支持 `443`（默认）/ `8443` / `10000`，Tailscale Serve 支持 `443` / `8443` / `10000` 及 `1–65535` 自定义端口；自动托管 `--https=<port>` 启停与按端口隔离的独占检查，不干涉其他端口上的既有服务，并无缝复用同端口手动 `tailscale serve`（443 省略端口、非 443 自动保留 `:port`）。
  - **双向防误暴露保护**：在 `Tailscale Funnel` 模式下检测到所选端口已存在同目标纯内网 `tailscale serve` 映射时，拒绝自动覆盖升级为公网 Funnel 并给出切换指引；在 `Tailscale Serve` 模式下检测到该端口已开启公网 Funnel 时，同样拒绝按纯内网接管。
  - 连接页新增 HTTPS 端口选择器、常显提供方说明与 `Tailscale Serve` 内网说明卡片（内置 MagicDNS / HTTPS Certificates 悬停解释与 Tailscale DNS 管理台快捷入口）；概览页、首次配置指引与入口健康测试同步适配 Tailnet 语境与中 / 英 / 日三语文案。

### 安全与稳定性加固
- **加固命令审批的混淆命令与远程下载即执行检测**（[#15](https://github.com/Aenvo/MuseLink/pull/15)，感谢 [@KammyAugust11](https://github.com/KammyAugust11)）：命令审批新增识别 PowerShell `-EncodedCommand` 各类前缀缩写与常见下载即执行（download cradle）模式，命中时始终强制单次确认，避免绕过会话级免打扰。
  - 覆盖 PowerShell `-EncodedCommand` 的长前缀（`-enc` / `-enco` 等）与 `-ec`，并将 `-e` / `-en` 等短缩写限定于 `powershell` / `pwsh` 调用上下文，避免误伤 `pip install -e .`、`rg -e`、`node -e` 等常规开发命令。
  - 新增 `download_cradle` 风险标签及三语审批弹窗文案，拦截 `Net.WebClient`（`DownloadString` / `DownloadData` / `DownloadFile`）以及 `Invoke-WebRequest` / `iwr` / `Invoke-RestMethod` / `irm` / `curl` / `wget` 结合 `iex` 或管道送入解释器执行的命令；单纯下载到文件保持原审批级别。
- **受控命令子进程默认剥离凭证类环境变量**（[#14](https://github.com/Aenvo/MuseLink/pull/14)，感谢 [@KammyAugust11](https://github.com/KammyAugust11)）：构建沙箱子进程环境块时自动剔除常见第三方令牌与密钥类环境变量，避免宿主环境凭证被代理执行的命令读取。
  - 新增平台无关模块 `core/env_scrub.rs` 并在 `sandbox.rs` 的 `build_clean_env` 接入，仅按变量名大小写不敏感匹配常见精确清单（如 `GITHUB_TOKEN`、`AWS_SECRET_ACCESS_KEY`、`OPENAI_API_KEY` 等）与敏感子串（`TOKEN` / `SECRET` / `PASSWORD` / `PASSWD` / `API_KEY` / `APIKEY` / `PRIVATE_KEY` / `ACCESS_KEY` / `CREDENTIAL`），绝不读取或记录变量值；`PATH`、`SystemRoot`、`TEMP` 等运行必需变量不受影响。
- **发布产物增加构建来源证明**（[#16](https://github.com/Aenvo/MuseLink/pull/16)，感谢 [@KammyAugust11](https://github.com/KammyAugust11)）：发布工作流为 Windows / Linux / macOS 三个平台的发布资产生成 GitHub 构建来源证明（build provenance attestation），用户可通过 `gh attestation verify` 校验下载的二进制确实由本仓库源码在 GitHub Actions 中构建，未被替换或篡改。

## [v0.3.2] - 2026-11-28

### 优化与新增
- **首次启动自动匹配系统语言（非中 / 日环境默认英文）**：新用户首次打开将自动识别系统语言（中文简繁归属简体中文、日语显示日本語、其余语言统一回退 English），在「设置 → 常规」手动切换后保持固定。
  - **三平台原生系统语言探测**：Windows 通过 `GetUserPreferredUILanguages` / `GetUserDefaultLocaleName` 读取显示语言偏好；macOS 通过 `NSLocale.preferredLanguages` 读取系统语言列表（不依赖 Finder 启动缺失的 `LANG`）；Linux 按 `LC_ALL` → `LC_MESSAGES` → `LANG` 与 `LANGUAGE` 规范解析（`C` / `POSIX` 稳定回退英文）。
  - **无闪屏与首次配置保护**：首次自动探测仅在内存生效，不提前写入 `desktop-state.json`，避免干扰新用户首次配置引导；同步将窗口默认标题、HTML 初始属性、前端首帧兜底与 Windows NSIS 安装器回退语言调整为按系统优先并默认英文。
- **更新日志阅读分层与原生日语日志支持**：应用内「关于 → 更新日志 / 更新详情」弹窗默认只展示精炼重点并支持按版本一键展开细节，日语界面改为直接展示原生日语更新日志。
  - 新增 `CHANGELOG.ja.md`，日语界面弹窗与 GitHub 链接不再回退英文。
  - 发布与 CI 工作流升级为自动扫描仓库全部 `CHANGELOG*.md` 与 `README*.md`，自动校验多语言版本一致性并生成全语种 GitHub Release 说明，便于后续零配置扩展新语言。

### 安全与稳定性加固
- **旧版 `/api` 兼容接口改为默认关闭并支持在「设置 → 兼容性」按需开启**（[#10](https://github.com/Aenvo/MuseLink/pull/10)，感谢 [@KammyAugust11](https://github.com/KammyAugust11)）：新安装与已迁移至新版 Muse 专用令牌的用户默认仅暴露 `/agent/v1`，大幅收紧公网令牌暴露面；纯旧版 File Bridge 存量用户升级后自动保持兼容不中断。
  - **精准升级迁移与首次配置保护**：未显式配置 `legacy_api_enabled` 时，仅对已存在旧版 `config.json` + `token` 且尚未启用 `agent-token` 的纯旧版用户自动保持开启（不提前写入 `desktop-state.json`，保留首次引导状态）；文件夹模式新用户不再自动生成旧版 `config.json` 与 `token`。
  - **设置页「兼容性」卡片与完整闭环**：新增「设置 → 兼容性」开关（仅允许在已有旧配置或已保存「指定文件夹」授权时开启，不向整机磁盘模式放开）以及旧版文件令牌轮换与目录定位入口；关闭时保留本地旧令牌文件，且在双表面均关闭时自动暂停连接。
  - **表面对齐与限流/统计一致性**：关闭旧表面时所有 `/api/*` 在鉴权前直接返回 404 且不污染概览文件活动统计，同时保留未鉴权限流保护；内置归属健康探针改为优先校验 `/agent/v1/roots` 协议体，接管旧系统（`takeover_legacy`）时自动开启旧表面并在回滚时还原。
- **扩大默认敏感凭证保护范围**（[#9](https://github.com/Aenvo/MuseLink/pull/9)，感谢 [@KammyAugust11](https://github.com/KammyAugust11)）：新增对主流云/容器凭证目录与浏览器登录数据目录的默认保护，即使开启整盘或主目录授权也不会被读取或搜索。
  - `.npmrc`、`.pypirc` 由仅写保护升级为读 / 搜索 / 写全面保护，并新增 `.docker`、`.kube`、`.azure` 与 gcloud 凭证目录默认保护。
  - 新增各平台浏览器凭证库默认保护：Windows（Chrome / Edge `User Data`、Firefox `Profiles`）、macOS（Application Support 下 Chrome / Edge / Firefox，配合既有 `~/Library/Keychains` 保护）、Linux（`google-chrome` / `chromium` / `microsoft-edge`、`.mozilla/firefox`）。

## [v0.3.1] - 2026-11-27

### 问题修复与跨平台适配
- **修复全平台「复制专用令牌」失败的问题**（[#12](https://github.com/Aenvo/MuseLink/pull/12)）：macOS 改用原生隐私剪贴板、Linux 接入系统剪贴板工具、Windows 增加竞态重试，并透出具体失败原因。
  - **macOS 原生隐私剪贴板**：通过 AppKit `NSPasteboard` 写入 `org.nspasteboard.ConcealedType`、`org.nspasteboard.TransientType` 标记并启用 `CurrentHostOnly`，防止令牌进入剪贴板历史或通用剪贴板跨设备同步。
  - **Linux 剪贴板支持**：支持通过 `wl-copy` / `xclip` / `xsel` 标准输入安全写入系统剪贴板（不经命令行参数传递令牌，并隔离后台守护进程输出管道）。
  - **Windows 剪贴板稳定性与隐私加固**：为 `OpenClipboard` 增加短退避重试，缓解剪贴板历史或第三方工具瞬时占用的竞态失败，并补全 4 字节 `DWORD(0)` 隐私标记（`CanIncludeInClipboardHistory`、`CanUploadClipboardData`）。
  - **透出真实错误诊断**：新手指引与接入说明卡片复制令牌失败时展示具体原因（同步中 / 英 / 日三语），同时保留「定位令牌文件」兜底入口。
- **修复 macOS / Linux「管理本机磁盘（整机授权）」返回 403 且无法读取桌面的问题**（[#12](https://github.com/Aenvo/MuseLink/pull/12)）：支持识别系统根目录 `/`，补齐敏感路径保护并优化 macOS 权限引导。
  - **实现 Unix 本地根目录发现与校验**：`fixed_local_roots()` 在 macOS 与 Linux 上返回本机系统根目录 `root`（`/`），更新磁盘别名校验与前端磁盘选择器（「系统根目录（/）」），并拒绝空的整机根映射，修复 `/agent/v1/roots` 为空与 `/agent/v1/locations/desktop` 返回 403 的问题。
  - **补齐 macOS / Linux 安全保护与搜索索引边界**：新增 macOS `~/Library/Keychains` 全保护及系统目录、开机自启项（`~/Library/LaunchAgents`、`.config/autostart`）、登录 Shell 脚本（`.zprofile` / `.zshenv` / `.bash_profile`）与 `.app` 应用包的默认写保护；后台搜索索引自动跳过 macOS `/System`、`/Library`、`/Applications`、`/usr`、`/bin`、`/sbin`、`/private`、`~/Library`（避免触发 iCloud 与 App 容器隐私弹窗风暴）、照片图库、`/dev` 及非本地挂载卷，以及 Linux `/proc`、`/sys`、`/dev`、`/run`（不影响直接按路径读取）。
  - **优化 macOS 隐私权限（TCC）体验与接口报错**：预热索引前主动探测桌面 / 文稿 / 下载以消除弹窗间长等待；macOS 整机授权界面新增「打开完全磁盘访问权限设置」一键直达按钮；更新三语接入说明桌面表述，并在 `PermissionDenied` 时返回带操作引导的 HTTP 403。
- **修正文档中 Windows 沙箱边界描述并同步三语元数据**（[#11](https://github.com/Aenvo/MuseLink/pull/11)，感谢 [@KammyAugust11](https://github.com/KammyAugust11)）：更正 README 中沙箱超时机制与 `Everyone` / `RESTRICTED` SID 写入范围说明，并同步中 / 英 / 日三语 README 顶部简介、平台徽章与包元数据。

## [v0.3.0] - 2026-11-27

### 新增功能
- **应用内自动更新与内嵌更新日志**：支持启动静默检查、签名验签一键更新（Windows 安装版 & Linux AppImage），以及应用内查看同步更新日志。
  - **一键检查与重启更新**：通过 GitHub Releases 静态 `latest.json` 与编译期固化 Minisign 公钥验签（不走受限 REST API）；右下角弹出可关闭的新版本提醒，下载验签期间保持连接不断流并展示绿色进度条，确认安装后安全停服（含释放 Windows `Everything.exe` 文件锁）并自动重启；Windows 便携版、Linux `.deb` 与 macOS / 源码构建通过同一 `latest.json` 提供版本提醒、更新详情与下载直达。
  - **内嵌更新日志弹窗**：「关于」页提供「更新日志」「GitHub」「检查更新」入口，弹窗随界面语言自动切换、本地秒开并后台同步 GitHub 最新日志，标题栏附外链直达 GitHub。
  - **三平台自动发布流水线**：新增 `.github/workflows/release.yml` 与 `generate-updater-manifest.ps1`，打 `v*` 标签后并行构建与校验三平台产物并生成 `latest.json` 与 `SHA256SUMS.txt`。
- **支持 Linux 与 macOS（Apple Silicon & Intel）**（[#3](https://github.com/Aenvo/MuseLink/pull/3)、[#7](https://github.com/Aenvo/MuseLink/pull/7)，感谢 [@eightman999](https://github.com/eightman999)；解决 [#6](https://github.com/Aenvo/MuseLink/issues/6)）：现可在三平台使用完整文件 API 与 Tailscale / Cloudflare 隧道配置，并提供预构建安装包。
  - **Linux 支持**：覆盖文件 API（搜索 / 列表 / 读取 / 写入 / 建目录）与隧道配置，提供签名 AppImage 与 `.deb` 包；本机命令执行仍仅支持 Windows。
  - **macOS 支持**：提供 Universal `.dmg` 与 `.app.zip` 预构建包，自动发现 `Tailscale.app` 与 Homebrew 安装；未做 Apple 公证，首次打开需在「系统设置 → 隐私与安全性」中放行；本机命令执行仍仅支持 Windows。
- **新增日语界面（`ja`）**（[#8](https://github.com/Aenvo/MuseLink/pull/8)，感谢 [@eightman999](https://github.com/eightman999)）：界面文案、托盘、接入说明与 README 全面支持日语，可在「设置 → 常规」切换。

## [v0.2.2] - 2026-11-27

### 优化与新增
- **大幅提升文件读取上限，新增分片读取与原始二进制直传**（解决 [#4](https://github.com/Aenvo/MuseLink/issues/4)）：整文件读取上限提至 10 MiB，大文件与图片支持分片及无膨胀高速传输。
  - **整文件 JSON 读取上限提升至 10 MiB**：与写入上限对齐，现有配置即可直接读取高分辨率图片；超限返回 HTTP `413` 并附带分片与 `raw` 建议字段；旧版 `/api/read` 保持 2 MiB 兼容。
  - **支持 `offset` / `limit` 分片读取（无总文件大小硬上限）**：在同一已校验操作系统句柄上按字节偏移分段读取，JSON 默认 2 MiB（单片上限 4 MiB），返回 `etag` 并支持 `if_match` / `If-Match`（中途文件变更返回 HTTP `409`）。
  - **支持 `raw=1` 原始二进制直传**：直接返回原始字节流与对应 `Content-Type`，消除 Base64 33% 膨胀（经公网隧道实测提速约 40%，单次上限 32 MiB，支持与分片组合），附带 `ETag` 与 `X-File-*` 响应头。
  - **更新 Muse 接入说明（Prompt）**：同步指导 Muse 读取图片/二进制优先使用 `raw=1` 并对大文件按片重试。

## [v0.2.1] - 2026-11-25

### 优化与新增
- **桌面界面全面改版与信息架构重构**：统一控件视觉与间距，理顺连接、文件权限、日志与设置四大页面结构。
  - **组件视觉升级**：`Switch` 开启态升级为 `#48C52C` 绿色配白色滑块；`Input`、`Select` 与公网地址框统一为透明描边风格；日志搜索框内置放大镜图标；危险操作使用红色语义强调。
  - **连接页与首次配置重构**：顶部独立「指引 / 开始指引」卡片，设备名称改为行内布局，「Muse 接入说明」整合至连接页底部，首次配置第 3 步并排展示「复制接入说明」与「复制专用令牌」。
  - **文件权限与日志页聚焦**：「保存授权」提至卡片标题栏右侧；日志页将时间范围筛选提至一级单行筛选条，右上角聚焦单一「暂停同步 / 继续同步」按钮。
  - **设置页重组为「常规」与「数据」**：统一收纳本机数据、文件索引、日志数据与本机令牌维护入口。
  - **优化启动与托盘行为**：开机自启默认关闭，开启后通过 `--autostart` 静默启动到托盘，手动启动始终打开主窗口；新增可配置的「关闭时最小化到托盘」（默认开启）。
- **命令审批支持实时长轮询**：审批通过、拒绝或命令结束后立即返回结果，无需切回聊天手动通知 Muse。
  - `GET /agent/v1/exec/{job_id}` 新增 `?wait_ms=` 参数（默认 `0`、上限 `25000` ms、推荐 `20000` ms），异步等待不占用请求槽位与权限锁。
  - 同步更新 Muse 接入说明，指导持续轮询至终态并内置 `expired` / `denied` 与轮询上限兜底；审批倒计时归零后自动禁用按钮防误点。
- **新增可筛选日志导出与目录直达**：支持按范围、结果、时间与关键词导出脱敏后的 `JSONL` 或 `CSV`，并可一键定位本地日志文件。
  - 入口位于「设置 → 数据 → 日志数据」，支持「清除日志」「导出日志」与「打开目录」（定位 10 MiB 轮转日志），导出使用 UTF-8 BOM 并做双重令牌脱敏兜底。
- **移除不可靠的 Cloudflare 临时隧道并补齐 MIT 开源协议**：统一聚焦 Tailscale Funnel 与 Cloudflare 命名隧道。
  - 旧配置中曾保存的 `cloudflare_quick` 会自动平滑回退至 Tailscale Funnel；新增根目录 [LICENSE](LICENSE)（MIT License）并同步至包元数据、README 与发布包。

### 问题修复
- **修复后台孙进程继承管道导致命令任务卡在 `running` 的问题**：主进程退出后立即通过 Windows `JobObject` 回收残留子进程树，避免管道写端未关闭阻塞读取线程。

## [v0.2.0] - 2026-11-25

### 新增功能
- **受控本机命令执行（Windows，默认关闭）**：开启后允许 Muse 在已授权项目子目录内运行开发工具与受控 Shell，全程受写受限沙箱与本机审批保护。
  - 在「文件权限 → Muse 文件工具」新增总开关与风险确认窗，提供 `/agent/v1/exec`、状态查询与取消接口（禁止直接对盘符根目录执行）。
  - **每工作区独立 Windows 写受限沙箱**：基于 `CreateRestrictedToken(WRITE_RESTRICTED)` 与按工作区规范路径 SHA-256 派生的独立 SID，仅允许写入目标项目子目录与单任务临时目录，配合 `JobObject` 施加内存、进程数与超时限制，失败即拒不降级。
  - **三档风险分流与自动置顶审批窗**：常见只读及构建/测试命令自动放行；首次在项目内使用 Shell、变更依赖或 `git push` 时自动唤醒置顶审批窗（120 秒超时自动拒绝，支持单次允许或按项目 4 小时会话免打扰）；触碰敏感目录、跨目录（`..`）、强推、强制删除、系统管理工具、混淆脚本或 `unsandboxed` 时强制单次确认。
- **设备命名与改名回执**（[#1](https://github.com/Aenvo/MuseLink/pull/1)）：支持多台电脑设置独立设备名称，自动生成改名说明与 Muse 回执确认流程。
- **日志筛选与关于页更新日志入口**：日志页新增「命令执行」筛选，「关于」页新增「更新日志」直达入口。

### 安全与稳定性加固
- **句柄级文件校验与敏感路径分级保护**（[#2](https://github.com/Aenvo/MuseLink/pull/2)）：读取与原子写入全程经打开的 OS 句柄核对真实路径，防符号链接/联接点逃逸与 TOCTOU 替换，并默认保护凭证与系统关键路径。
  - 默认屏蔽 `~/.muse-bridge`、`~/.ssh`、`~/.aws`、`~/.gnupg` 凭证目录，并对系统目录、启动项、Shell Profile、`.gitconfig` 及程序自身目录启用写保护。
  - 通过 Windows `JobObject` 托管 `Everything.exe`、`cloudflared` 与命令子进程，退出或关闭时回收整棵进程树。
  - 审计与运行日志自动脱敏 `mfa_` 令牌；切换文件夹/磁盘授权时保留已有边界；修复 base64 写入 10 MiB 校验、收紧 CSP、升级 `url` 修复 `RUSTSEC-2026-0592`；未开启命令执行时统一返回 HTTP 403 `exec_disabled`。

### 工程与测试
- **新增 Windows CI 自动化测试工作流**：覆盖格式化门禁、前端构建、Rust 单元测试、符号链接/联接点逃逸与 Windows 内核沙箱测试。

## [v0.1.0] - 2026-11-24

### 首个版本发布
- **首次配置引导与文件授权**：支持指定文件夹或本机固定磁盘授权，后台建立 Everything 文件名索引并支持按需重建。
- **Muse 专用令牌与文件接口**：提供独立 `/agent/v1` 接口与 `agent-token`（生成、复制、定位、轮换、撤销），支持搜索、列目录、读取、写入与建目录。
- **公网隧道、托盘管理与 Windows 分发**：默认支持 Tailscale Funnel（可选 Cloudflare 隧道），提供系统托盘控制、日志统计、中英双语界面及便携版 ZIP / NSIS 安装包。
