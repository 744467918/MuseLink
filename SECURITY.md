# 安全策略 / Security Policy

## 支持的版本 / Supported Versions

安全修复仅针对最新发布的稳定版本提供。

Security updates are provided for the latest released version.

| 版本 / Version | 是否支持 / Supported |
| --- | --- |
| `0.8.x`（最新 / Latest） | ✅ |
| `< 0.8.0` | ❌ |

## 安全架构摘要 / Security Architecture Summary

- **官方自定义连接器接入，零账号接触 / Official custom connector, zero Muse account credentials**: 经 Muse 官方 Custom Connector 接入，不保存 Muse 账号、密码或登录会话，不模拟登录，也不调用非官方接口。
- **按暴露面可选零公网暴露 / Exposure-aware endpoints**: 支持仅 Tailnet 内网可达的 Tailscale Serve，以及需令牌鉴权的 Tailscale Funnel / Cloudflare 命名隧道。使用 Tailscale 组网（Serve / Funnel）时，Tailscale 默认允许同账号下的设备互访本机共享服务——客户端连接页与完全放行弹窗提供分层自查提醒（建议按需核对 Windows `135/139/445/3389`、macOS/Linux `22/445/5900` 共享/远程端口及 Tailscale ACL；MuseLink 仅作提醒，不修改系统防火墙或共享设置）。
- **文件句柄与敏感路径防护 / OS-handle & sensitive-path protection**: 读写均经打开后的 OS 内核句柄复核，默认屏蔽私钥、凭证目录、浏览器凭据库及 `remote-approval.json`；分块 `raw` 流式大文件上传（`/agent/v1/write/uploads`）通过已钉住的验证目录句柄（`core/handle::StagedWrite`）写入独占临时文件，受并发会话数、全局暂存配额与空闲 TTL 约束，始终计算整文件 SHA-256，仅在创建或提交时提供 `expected_sha256` 才比对（不匹配返回 HTTP 422 并中止会话），经目标身份复核后原子替换，并在令牌/目录写授权收紧、暂停连接或更新退出时即时回收临时文件；外部搜索命令（JSON v1）仅限本机桌面端配置、无 Shell `argv` 启动并剥离敏感与 `MUSE_*` 环境变量、自动对配置程序与引用的本地脚本施加写保护，所有返回路径统一经授权根、敏感目录、子目录令牌与重解析点二次过滤。
- **macOS 网络卷隔离 / macOS network volume isolation**: 已保存的网络目录在卸载后保留网络属性，同名本地目录不会继承网络授权，也不能用于反向交接；网络卷禁止命令执行。Saved network folders retain their network designation while offline; local folders at the same path cannot inherit the network grant or supply files for reverse handoff, and commands remain disabled on network volumes.
- **三平台原生写受限命令沙箱 / Cross-platform write-restricted command sandboxes**: 命令执行默认关闭；开启后在 Windows（`WRITE_RESTRICTED` 受限令牌 + 工作区派生 SID + `.git` 守卫句柄）、Linux（优先 `bubblewrap`，不可用时回退内核原生 Landlock LSM ≥ 5.13）与 macOS（内置 Seatbelt / `sandbox-exec`）写受限沙箱中运行，锁定 `.git/hooks`（Windows 与 macOS 同步锁死 `.git/config` 及 `.git` 覆写/重命名）并剥离敏感环境变量；任一平台沙箱不可用时严格 fail-closed 拒绝执行，绝不静默降级无沙箱。保存的开启偏好不代表运行时可用；启动、重新开启、手动重检及运行期沙箱后端异常时均在独立阻塞线程池中异步带超时校验，检测失败时立即停止执行并隐藏命令工具。
- **本机回环 MCP 与受管 Worktree 协作隔离 / Loopback-only MCP & managed Git worktree collaboration**: 本地 Agent 协作 MCP 仅绑定 `127.0.0.1` 并采用独立 `mcp_` 令牌，不经公网暴露；Muse 派发任务受令牌 `scopes.agent_tasks` 与授权读写根目录约束，能力查询（`GET /agent/v1/agent-tasks/capabilities`）仅返回抽象工具标识而不暴露任何本机路径或配置，跨令牌读写、依赖校验与结果签收（`GET /agent/v1/agent-tasks/pending-results`、`POST .../result-ack`）均强制按令牌隔离以防存在性探测；空间级策略（`SpacePolicy`）的默认执行工具严格遵守全局自动启动开关与白名单，绝不越权拉起进程；「干净时自动验收（`auto_when_clean`）」遵循严格 fail-closed 硬门禁（校验完整 Git 证据、工作区干净基线——受管隔离副本模式下核验主仓库 `HEAD`、分支引用、暂存/工作树 diff 与授权范围内经句柄校验的未跟踪文件，并做采集中前后一致性复核；若检测到漂移、存在脏子模块、仓内出现范围外未跟踪文件、或快照不完整/不稳定，均回退人工复核——零漂移/敏感/越界路径、无未通过自检与无不可逆副作用），任一不满足即回退人工复核；支持按任务隔离在受管 Git Worktree 副本中开发、合并前校验敏感路径并保护原项目未提交改动，所有任务 Git 子进程受有界超时与进程树清理约束，Worker 身份明确标注为客户端自报未验证、验收以 MuseLink 独立采集的 Git 证据为准；反向交接（Agent → Muse）经人工确认前对 Muse 严格不可见，本地只读源校验放行已授权目录与任务自有工作树/交接目录（排除 `.git`、凭证与任务元数据）并拦截越权与路径穿越。
- **带外隔离远程审批 / Out-of-band remote approval (`/approval`)**: 默认关闭（404）；拒绝 `Authorization` 头，使 Muse `mfa_` 令牌与审批台 `HttpOnly; SameSite=Strict` 会话 Cookie（`mas_`）严格双向隔离；配对码仅存内存 3 分钟单次有效，所有写请求校验 `X-MuseLink-CSRF` + 同源头，支持 100,000 次迭代加盐独立 PIN 锁与 L1 令牌紧急停用，严禁远程扩大本机授权目录。
- **零持久化限时免审批与防篡改预约规则 / Memory-only timed auto-approve & signed schedules**: 桌面与远程网页按授权实例 ID 收回，并在授权提交时校验运行实例 `run_id` 与各目标令牌的 `grant_version` / `grant_id` 乐观并发前提（令牌轮换、权限变更、覆盖替换或服务重启均返回 `409` 并要求重新确认）；令牌停用/轮换/撤销与任务中止在同一锁临界区内原子生效。档位 2（沙箱内免审批）最长 7 天（超过 24 小时需等待并重新输入天数，远程端校验已配置的 PIN）；档位 3（完全放行）严格维持全局单令牌互斥且最长 72 小时（3 天），超过 4 小时需确认小时数、超过 24 小时需等待并手输天数且高亮当前连接暴露面，远程端开启超过 24 小时的完全放行必须已在桌面配置独立 PIN；全部运行中窗口仅存内存，重启/更新/暂停/停用立即清空，全程单调时钟与挂钟双校验并按时自动唤醒清理。闹钟式预约放行规则（`core/scheduled_grants.rs`）使用随机生成的独立密钥进行 HMAC-SHA256 签名（密钥经 Windows DPAPI / macOS Keychain / Linux `secret-tool` 保护存储；在无可用 Keyring 或受限创建/重置环境下，Unix 端可回退至 `core/token/private.rs` 的 `0700`/`0600` 私有密钥文件）并配单机防回滚修订锚点，绑定确定性 `exec_scope_fingerprint`；Tier 3 预约额外限制单窗 ≤12 小时、真实时间滑动 24 小时留白 ≥12 小时（含夏令时切表实时复核）及长期闲置自动暂停，激活前先持久化已消费窗口记录与用量历史以防时钟回拨重放；远程审批台提供查看、免 PIN 跳过/暂停/急停，以及在权限指纹未变更时恢复**经远程单条暂停**的规则（Tier 3 完全放行档必须已在桌面配置并验证 PIN，Tier 2 沙箱档在已设 PIN 时验证，全程写入本机审计日志），严禁远程创建、编辑、删除或恢复急停、桌面暂停及因权限变更/闲置暂停的预约。
- **受控本机入队 Hook 与未知 MCP 客户端隔离 / Controlled local enqueue hooks & MCP discovery isolation**: 入队通知 Hook（`core/enqueue_hooks.rs`）默认关闭且仅限桌面端配置（无 HTTP/MCP/远程写入口）；回环 Webhook 仅接受带显式非零端口的 `http://127.0.0.1:<port>` 与 `http://[::1]:<port>` 字面量（禁代理、禁重定向），本机程序禁止位于已授权可写目录内（保存与执行前双重拦截）、禁止网络路径、重解析点与 Shell 解释器，采用固定 `argv` + 受控 JSON `stdin`（先清空环境，再按白名单回填。HTTP(S) 代理变量仅接受规范化的代理端点，拒绝用户信息、非根路径、查询和片段，不继承 SSH 代理或 D-Bus 会话地址。不传自由文本或子目录）、独立动态写保护桶（`DynamicWriteProtected.enqueue_hooks`）与进程树回收（Windows `ChildJob` / Unix `killpg`），并在更新/退出/关闭时即时取消排空；高风险审批节点绝不触发。未识别的本机 MCP 客户端（`discovered_mcp_clients`）默认仅本地可见，须用户在桌面端显式开启后才会在能力列表中向云端 Muse 暴露（30 分钟未活跃自动隐藏）。
- **日志隐私与归档清理边界 / Log privacy & archive cleanup boundaries**: 按已删除 Muse 清理日志前先核验令牌存储完整性，仅删除带精确 `token_id` 的已移除令牌访问记录，保留未关联 Muse 的历史记录、系统审计与全部运行日志；历史归档导出在 Rust 侧直接流式写入目标文件并先脱敏路径/域名再转义 CSV，始终拒绝覆盖符号链接（兼容 Windows OneDrive 等用户重解析目录）。

## 报告安全漏洞 / Reporting a Vulnerability

**请勿通过公开 GitHub Issue 披露安全漏洞**，尤其是涉及权限边界绕过、路径逃逸、写受限沙箱绕过、远程审批会话/CSRF 绕过、令牌泄露或本地提权的问题。

请通过以下方式私下提交：

- 使用本仓库的 [GitHub Security Advisories](https://github.com/Aenvo/MuseLink/security/advisories/new)（推荐）提交私密漏洞报告。

提交报告时，请尽量提供：

1. 受影响的 MuseLink 版本与操作系统版本（Windows / Linux / macOS）。
2. 最小复现步骤、触发条件与预期/实际行为。
3. 请先脱敏真实令牌（`mfa_*`）、远程审批会话（`mas_*`）、隧道域名与个人文件路径。

收到报告后会尽快确认并在修复发布后协调公开说明。

---

**Please do not disclose security vulnerabilities in public GitHub Issues**, especially issues involving file access scope bypasses, symlink/junction escapes, write-restricted sandbox escapes, remote approval session/CSRF bypasses, token exposure, or local privilege escalation.

Please report vulnerabilities privately via:

- [GitHub Security Advisories](https://github.com/Aenvo/MuseLink/security/advisories/new) (preferred)

When submitting a report, please include:

1. Affected MuseLink version and OS version (Windows / Linux / macOS).
2. Minimal reproduction steps, prerequisites, and expected vs. actual behavior.
3. Redacted logs only — never include real `mfa_*` tokens, `mas_*` approval cookies, private tunnel hostnames, or sensitive personal paths.

We will acknowledge your report as soon as possible and coordinate disclosure once a fix is released.
