<p align="center">
  <img src="assets/muselink-logo.png" alt="MuseLink 应用图标" width="128">
</p>

<h1 align="center">MuseLink</h1>

<p align="center">
  MuseLink 是 Muse 的能力扩展器：让 Muse 能指挥你本机上的编程 Agent（Claude Code、Codex、Antigravity、Cursor 等）干活——派任务、等你批准、在隔离副本里执行、拿 Git 证据验收——也能在你授权的范围内读写文件、在写受限沙箱里运行真实命令，跨 Windows、Linux 与 macOS 多台电脑统一调度。它通过 Muse 官方自定义连接器与仅限本机回环的本地 MCP 接入，不保存你的 Muse 账号、密码或登录会话，也不模拟登录或调用非官方接口。所有高风险动作都经你批准，权限按令牌、文件夹和风险档分级。
</p>

<p align="center">
  <strong>简体中文</strong> · <a href="README.en.md">English</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a>
  <br>
  <a href="https://github.com/Aenvo/MuseLink/releases/latest">下载最新版</a> ·
  <a href="#使用指南">使用指南</a> · <a href="#常见问题">常见问题</a> · <a href="#从源码构建">源码构建</a> ·
  <a href="CHANGELOG.md">更新日志</a>
</p>

<p align="center">
  <img alt="Windows x64" src="https://img.shields.io/badge/Windows-x64-0078D4">
  <img alt="Linux x64" src="https://img.shields.io/badge/Linux-x64-FCC624?logo=linux&amp;logoColor=black">
  <img alt="macOS Universal" src="https://img.shields.io/badge/macOS-Universal-181717?logo=apple&amp;logoColor=white">
  <img alt="Tauri 2" src="https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&amp;logoColor=white">
  <a href="./LICENSE"><img alt="MIT License" src="https://img.shields.io/badge/License-MIT-green"></a>
  <br>
  <a href="https://github.com/Aenvo/MuseLink/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/Aenvo/MuseLink"></a>
  <a href="https://github.com/Aenvo/MuseLink"><img alt="GitHub stars" src="https://img.shields.io/github/stars/Aenvo/MuseLink"></a>
  <a href="https://github.com/Aenvo/MuseLink/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/Aenvo/MuseLink/total"></a>
</p>

![MuseLink 横幅：Muse, extended. Your account, untouched. 支持简体中文、English、日本語、한국어及 Español 文档，Windows、macOS 与 Linux](assets/muselink-banner.jpg)

![MuseLink 概览页，显示本机 Agent 协作计数、连接状态、连接入口和文件访问趋势](assets/readme/zh-cn/overview.png)

## 安全边界

MuseLink 扩展 Muse 的能力，但不以你的账号安全为代价：一切经官方连接器通道，你批准，它才动手。

- **不碰账号**：通过 Muse 官方自定义连接器接入；不保存你的 Muse 账号、密码或登录会话，不模拟登录，也不调用非官方接口。
- **没有中间服务器**：完全运行在你自己的电脑上，没有作者运营的云端中转或遥测；你的文件与命令流量只经你选择的 Tailscale 或 Cloudflare 加密通道，在你的电脑与 Muse 之间传输，本地 Agent 协作 MCP 仅监听本机回环（`127.0.0.1`）。
- **权限有界**：每个 Muse 独立专用令牌（磁盘只存哈希），按文件夹与功能开关限定范围；命令执行默认关闭，开启后跑在写受限沙箱里，高风险操作需经你确认，限时免审批只存内存、到期自动失效。
- **开源可查**：MIT 协议，上述边界都可以对照源码核实。工程细节见[权限与连接边界](#权限与连接边界)，常见疑问见[常见问题](#常见问题)。

## 核心亮点

- **本机 Agent 协作（Beta）**：Muse 通过本地受控待领箱与仅限本机回环的 MCP 把任务派给你电脑上已有的编程 Agent（Claude Code、Codex、Antigravity、Cursor、WorkBuddy、CodeBuddy、DeepSeek Harness 等），支持按任务与按空间策略定向指定执行工具、空间「仅等待外部认领」任务池与防误抢；桌面/IDE 里的 Agent 主动认领（或由可选本机入队通知 Hook 唤醒，也可由本机 CLI 一键托管启动并在正常退出时经「核验中」握手防误闪）并在隔离 Git Worktree 中执行；内置只读预审令牌与新令牌默认人工确认锁、非否决结构化预审意见（`advise`）、子任务权限封顶、托管 CLI 最多 10 轮有界自动续跑、自动交接草稿与工作区/引用变更检测，以及空间级协作治理（默认工具、收件/工作区/强制先审方案、干净时自动验收 fail-closed 硬门禁）、批量验收、跨重启可恢复的 `pending-results` / `result-ack` 签收、交互式 DAG 依赖画布与级联熔断、方案确认与追问互动、中途换 Agent 接手和最高 10 MiB 图片/文件双向交接；未知本机 MCP 客户端默认本地隔离并可按需一键公开；完成后以客观 Diff 与 Git 证据回交审查，反向交接在你批准前对 Muse 严格不可见；Worker 身份由本机客户端自报、未经验证，验收以独立采集的 Git 证据为准。

- **跨网远程直连，按暴露面选入口**：无需公网固定 IP 或端口映射，提供三种加密 HTTPS 入口——Tailscale Funnel（默认，公网可达，靠令牌鉴权）、Tailscale Serve（仅 Tailnet 内网，入口不出公网）与自有域名 Cloudflare 命名隧道（公网可达，靠令牌鉴权）。不想把入口暴露到公网，就选 Serve，入口只在自己的 Tailnet 里。两种 Tailscale 入口互不误开：Serve 模式不会接管已开启的公网 Funnel，Funnel 模式也不会把已有的 Serve 配置自动升成公网。
- **多设备按名调度**：同时部署在家用台式机、办公笔记本、Mac 与 Linux 主机上；每台设备独立命名、独立连接器，在 Muse 中按设备名精准点名不串台，支持在线改名与回执同步。
- **多 Muse 独立令牌与树形分权**：单台电脑可为多个 Muse 分别签发独立专用令牌（磁盘仅保存 SHA-256 哈希），按令牌独立限定操作开关与树形子目录范围，支持单令牌启停/轮换/撤销与 Muse 名称自动同步，日志与审批弹窗清晰标注来源与 Muse 备注。
- **细粒度授权与高速传输**：支持指定文件夹或本机固定磁盘授权，默认保护凭证与敏感系统路径，经内核句柄校验防逃逸，支持快速索引搜索、大文件分片读取、`raw=1` 二进制直传以及对称的分块 `raw` 流式上传（单文件默认上限 `1 GiB`，支持 `offset` 断点续传、可选整文件 SHA-256 校验与句柄原子落盘）。
- **沙箱命令、定时预约放行与跨设备远程审批（Windows / Linux / macOS）**：默认关闭；按需开启后可在写受限沙箱（Windows 独立工作区 SID，Linux 优先 `bubblewrap` 隔离并自动回退内核 Landlock LSM，macOS 内置 Seatbelt / `sandbox-exec`）内运行项目命令，并支持闹钟式定时预约放行（经系统凭据库保护的 HMAC 签名计划表，运行中窗口仅存内存、重启错窗不补放、激活前 5 分钟安静预警）；同时提供带外隔离的跨设备独立审批台（`/approval`，默认 404），可在手机或另一台电脑浏览器直接批准协作方案与验收交付、审批命令、设置独立 PIN、免 PIN 跳过/暂停预约或 L1 一键紧急停用令牌——Muse 令牌与审批凭证严格单向隔离，连接页另附 Tailscale 组网一键只读自查。
- **原生四语体验（简体中文 · English · 日本語 · 한국어）**：桌面客户端、跨设备远程审批台、托盘与系统通知以及文档均原生支持四种语言；首次启动自动匹配系统语言（其他语言环境默认英文），也可随时在设置中切换，另有社区维护的西班牙语 README 文档。

## 界面预览

新版左栏工作台将「概览」「协作」「连接」「权限」「跨设备」「日志」整合为清晰的工作流，Windows 端采用无边框暗色顶栏。通过侧栏底部「连接 Agent」即可将 Claude Code、Codex、Antigravity、Cursor 等接入本机回环 MCP，在「协作」画布审阅 Diff、处理依赖并安全合并。

<table>
  <tr>
    <td width="33%" align="center">
      <a href="assets/readme/zh-cn/collab-canvas.png"><img src="assets/readme/zh-cn/collab-canvas.png" alt="协作页交互式 DAG 依赖画布与右侧详情抽屉，展示任务依赖、轮次感知预审意见卡与客观 Git Diff 审阅"></a><br>
      <sub>协作画布 · DAG 依赖、预审意见与客观 Diff</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/zh-cn/connect-agent.png"><img src="assets/readme/zh-cn/connect-agent.png" alt="连接 Agent 页，展示本机回环 MCP 开关、已接入 Agent、按需公开与受控本机入队通知"></a><br>
      <sub>连接 Agent · 本机 MCP、按需公开与入队通知</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/zh-cn/setup-guide.png"><img src="assets/readme/zh-cn/setup-guide.png" alt="连接页按暴露面选择连接入口、Tailscale 组网一键只读自查与多 Muse 独立令牌管理"></a><br>
      <sub>连接方式 · 暴露面选择、只读自查与多令牌</sub>
    </td>
  </tr>
  <tr>
    <td width="33%" align="center">
      <a href="assets/readme/zh-cn/token-editor.png"><img src="assets/readme/zh-cn/token-editor.png" alt="编辑 Muse 令牌弹窗，展示 2×3 权限开关网格、审批与验收任务联动确认锁及树形文件夹范围"></a><br>
      <sub>权限细分 · 2×3 网格、确认锁与目录树</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/zh-cn/file-access.png"><img src="assets/readme/zh-cn/file-access.png" alt="权限页的项目目录授权、三平台写受限命令沙箱与定时预约放行规则列表"></a><br>
      <sub>权限与预约 · 沙箱授权与定时预约规则</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/zh-cn/timed-grant-dialog.png"><img src="assets/readme/zh-cn/timed-grant-dialog.png" alt="新建定时预约放行弹窗，展示快捷模板、多 Muse 沙箱勾选、沙箱/完全放行分档与起止时间窗口"></a><br>
      <sub>定时预约放行 · 快捷模板与分档时间窗口</sub>
    </td>
  </tr>
</table>

### 跨设备远程审批台（独立网页）

无需在手机或另一台电脑上安装任何客户端，直接通过浏览器打开受控电脑的 `/approval` 地址并用 3 分钟一次性配对码绑定，即可远程审批协作任务、**直接批准方案与最终验收**、审批受控命令、**免 PIN 跳过/暂停定时预约**，或执行 L1 紧急停用（即使关闭远程命令执行也可独立开启）：

<table>
  <tr>
    <td width="50%" align="center">
      <a href="assets/readme/zh-cn/web-approval-login.png"><img src="assets/readme/zh-cn/web-approval-login.png" alt="跨设备远程审批台配对登录页，展示 3 分钟一次性配对码输入、本机设备名与带外安全隔离提示"></a><br>
      <sub>配对登录页 · 3 分钟一次性配对码与带外隔离声明</sub>
    </td>
    <td width="50%" align="center">
      <a href="assets/readme/zh-cn/web-approval-console.png"><img src="assets/readme/zh-cn/web-approval-console.png" alt="跨设备远程审批控制台，展示待审方案与验收卡片、受控命令 PIN 校验、定时预约只读跳过与暂停、以及 L1 令牌紧急停用"></a><br>
      <sub>审批控制台 · 方案验收、命令 PIN 与预约急停</sub>
    </td>
  </tr>
</table>

以上全部截图均来自 MuseLink `v0.8.0` 界面，所用设备名、目录、地址、令牌、任务与访问统计均为虚拟演示数据，不含任何真实环境信息。

## 功能概览

| 能力 | 可以做什么 |
| --- | --- |
| 本机 Agent 协作（Beta） | 通过仅限 `127.0.0.1` 的本地 MCP 与受控待领箱，让 Muse 向本机 Claude Code、Codex、Antigravity、Cursor、WorkBuddy、CodeBuddy、DeepSeek Harness 等派发异步任务（支持按工具/按空间定向指派、空间仅认领池、受控本机入队通知 Hook 与防误抢）；内置只读预审意见（`advise`）、子任务权限封顶、多任务空间与空间级协作策略（含干净时自动验收与批量验收）、跨重启可恢复的结果签收、自动交接草稿与工作区/引用漂移检测、交互式 DAG 依赖画布与级联熔断、受管 Git Worktree 隔离开发与客观 Diff 审阅、方案确认/追问回复、中途换 Agent 接手、≤10 MiB 图片/文件双向交接，以及托管 CLI 有界自动续跑（含正常退出核验握手）与合并冲突引导。 |
| 远程安全直连 | 无需公网固定 IP 或端口转发，默认使用 Tailscale Funnel，同时支持 Tailscale Serve（仅 Tailnet 内网、不暴露公网）与 Cloudflare 命名隧道（自有域名），并提供 Tailscale 组网一键只读自查弹窗，灵活适配 Muse 云电脑公网与同 Tailnet 内网加密访问。 |
| 多设备协同 | 同时接入多台 Windows / Linux / macOS 电脑；每台设备拥有独立名称、连接器与专用令牌，在 Muse 中按设备名精准点名不串台，支持在线改名与回执自动同步。 |
| 文件授权 | 选择指定文件夹及其子目录，或从本机固定磁盘中选择授权范围，默认保护凭证与敏感系统路径。 |
| 远程文件工具 | 让 Muse 快速按文件名检索、列出目录、读取与写入文件及建目录，支持大文件分片读取、`raw=1` 原生二进制直传读取，以及对称的分块 `raw` 流式上传（支持 `offset` 断点续传与可选的整文件 SHA-256 校验及原子落盘）。 |
| 受控命令执行 | 默认关闭；按需开启后，让 Muse 远程在授权项目子目录内运行开发工具与受控 Shell（Windows 支持 PowerShell/cmd，Linux 支持 sh/bash，macOS 支持 zsh/bash/sh），运行于 Windows / Linux / macOS 写受限沙箱与三档审批体系下，支持闹钟式定时预约放行、分档限时免审批，以及可拍板协作方案/验收且支持预约免 PIN 跳过与暂停的跨设备远程审批台。 |
| 专用凭证 | 在「连接」为多个 Muse 分别创建独立专用令牌（仅落盘 SHA-256 哈希，明文一次性展示）、独立设定操作与目录子集（支持只读协作模式与新令牌默认开启的人工审批确认锁）、动态复制接入说明，支持单令牌启停/轮换/撤销与 Muse 名称自动同步，日志自动脱敏并标注调用来源。 |
| 桌面管理 | 默认按「全部类型」合并展示访问与运行日志，支持按时间、结果、类型（全部类型 / 文件操作 / 命令执行 / 审批记录 / 访问日志 / 运行日志）与关键词检索并默认折叠连续健康探测，在「设置 → 数据」查看占用、清除/导出（JSONL/CSV）日志与管理本机索引；支持后台静默检查更新、Windows / macOS / Linux 三端原生桌面新版本通知（设置可开关）、托盘菜单新版本直达入口与同步更新日志弹窗，支持开机静默自启、关闭时最小化到托盘、退出自动回收全部托管子进程，支持简体中文 / English / 日本語 / 한국어。 |

## 下载与安装

在 [GitHub Releases](https://github.com/Aenvo/MuseLink/releases/latest) 选择 Windows x64、Linux x64 或 macOS（Apple Silicon & Intel 通用版）安装文件（Windows 版本需要 WebView2）。

| 版本 | 下载与启动 |
| --- | --- |
| Windows 免安装版 | 下载 `MuseLink-<version>-windows-x64-portable.zip`，完整解压后运行 `muse-connector.exe`（支持新版本提醒与一键跳转下载）。 |
| Windows 安装版 | 下载 `MuseLink-<version>-windows-x64-setup.exe`，运行安装程序（支持在「关于 → 检查更新」应用内验签下载并自动重启升级）。 |
| Linux AppImage | 下载 `MuseLink-<version>-x86_64.AppImage`，赋予执行权限后直接运行（支持应用内验签下载并自动重启升级，并附带 `.zsync` 支持 AppImageUpdate 增量更新）。 |
| Linux deb | 下载 `MuseLink-<version>-linux-x64.deb` 使用包管理器安装（支持新版本提醒、查看更新详情与跳转下载）。 |
| macOS 安装镜像（通用版） | 下载 `MuseLink-<version>-macos-universal.dmg`，打开后将 `MuseLink.app` 拖入 `Applications`（Apple Silicon & Intel 通用版，完整界面样式推荐 macOS 13+，原生二进制兼容 Apple Silicon 11.0+ / Intel 10.13+；支持新版本提醒与跳转下载）。 |
| macOS 便携包（通用版） | 下载 `MuseLink-<version>-macos-universal.app.zip`，解压后即可得到 `MuseLink.app`（免挂载镜像）。 |

可用同一 Release 中的 `SHA256SUMS.txt` 校验下载文件。MuseLink 主程序及安装包尚未进行商业代码签名，Windows 可能提示未知发布者。本项目已申请 [SignPath Foundation](https://signpath.org) 免费代码签名，Windows 发布文件将由 SignPath Foundation 提供代码签名，政策见 [CODE_SIGNING_POLICY.md](./CODE_SIGNING_POLICY.md)。

> **macOS 首次启动特别提示（重要）：** 由于 macOS 包尚未经过 Apple 开发者签名与公证（Notarization），从浏览器下载后首次打开会被系统 Gatekeeper 拦截。请按以下两步放行：
> 1. 先双击尝试打开一次 `MuseLink.app`，被拦截后打开 **系统设置 → 隐私与安全性**，向下滚动到「安全性」区域点击 **仍要打开**；
> 2. 若在 macOS Sequoia（15+）上仍提示「已损坏，无法打开」，在终端执行一次清除下载隔离属性命令后即可正常打开：
>    ```bash
>    xattr -dr com.apple.quarantine /Applications/MuseLink.app
>    ```
> （如更偏好完全本地编译，也可参考下方 [从源码构建 → macOS](#macos)；Linux 同样支持 [从源码构建 → Linux](#linux)。）

## 使用指南

默认连接方式需要安装 [Tailscale](https://tailscale.com/download) 并登录。

1. 在「概览」或「连接」点击「开始指引」。
2. 选择要授权的文件夹或磁盘。磁盘模式默认选中所有可用的本机固定磁盘，展开下拉框即可调整。
3. 生成 Muse 专用令牌并准备好所选连接方式：Funnel 按指引授权公网入口，Serve 需确认运行 Muse 的云电脑已加入同一 Tailnet，Cloudflare 在「连接」页配置域名与命名隧道；随后开启连接并验证入口。
4. 保存这台电脑的设备名称，再把接入说明发给 Muse。确认 Muse 使用该名称创建或更新连接器，把专用令牌粘贴到 Muse 发来的安全卡片。
5. 在授权范围内挑一份无敏感内容的文件试读，核对 Muse 返回的内容。
6. **（可选）接入本机编程 Agent 协作**：点击左侧栏底部的「连接 Agent」，复制配置或 CLI 命令将本机支持 MCP 的 Agent（如 Claude Code、Codex、Antigravity、Cursor 等）接入 `127.0.0.1` 本地 MCP（Claude Code、Codex 与 Antigravity `agy` 支持按工具独立托管拉起与「自定义路径」验证，VS Code / Cursor 插件版 Claude Code 与 Codex Desktop 内置 CLI 亦可自动检出）；之后在 Muse 中直接派发任务（可定向指定执行工具并防其他 Agent 误抢，仅对外暴露抽象工具标识而不泄露本机路径），在「协作」页确认放行、按需改派执行工具、审阅 Git Diff 并安全合并回主目录。

   在「连接 Agent → 管理模型」可为 Claude Code、Codex、Antigravity 分别保存默认模型（仅影响之后启动的任务，不修改工具本身设置）；待接取任务底部也可直接展开下拉面板临时切换本次工具与模型（Codex 自动读取本机缓存列表、Claude 汇总本机配置与常用别名、Antigravity 按需读取 `agy models`）。任务本地账本会记录配置/自报模型（不外发，服务商最终路由仍以对应工具为准），展开「执行记录与目录」可查看明细；若托管进程中途退出未交付，任务将显示「执行中断」，确认「重新开放接手」即可保留已有改动交给其他工具继续。

接入多台电脑时，每台电脑使用不同的设备名称、独立的连接器和专用令牌。请在 Muse 中点名要访问的设备，例如「在笔记本上找 `hello.txt`」。在「连接」页可以修改设备名称。已接入的设备改名后，复制改名说明并粘贴给 Muse。收到 Muse 的回执后，待更新状态会自动清除。也可以在 Muse 确认新名称后，回到「连接」页手动确认。

第一次保存授权后，文件索引会在后台建立（默认「自动」模式下，Windows 优先使用内置 Everything，macOS 优先使用系统 Spotlight 并在未覆盖目录自动回退内置目录索引，Linux 使用内置目录索引；也可在「设置 → 数据 → 搜索引擎」随时切换为「仅内置索引」（立即停用并回收托管 Everything 进程）或「外部搜索命令（JSON v1 协议：`query` 为文件/目录名关键词，`regex=false` 按字面子串匹配且 `case_sensitive=false` 不区分大小写，空串匹配全部）」，外部命令仅可在本机桌面配置、以无 Shell 的 `argv` 数组调用并剥离敏感环境变量与强制超时/进程树清理，所选程序与本地脚本自动纳入写保护，返回路径仍经授权范围、敏感目录与子目录令牌严格过滤）。在「连接」页可为不同 Muse 创建、轮换、启停或撤销独立专用令牌并设定子权限；在「设置 → 数据」可以查看本机数据、文件索引占用/重建、搜索引擎切换与试测、日志清除与导出以及一键撤销全部专用令牌。「设置 → 常规」可切换界面语言（首次启动自动匹配系统语言，非中 / 日 / 韩环境默认英文）、开机静默自启、关闭窗口时最小化到托盘及新版本系统桌面通知开关；如需兼容早期 File Bridge（`/api/*`），可在「设置 → 兼容性」按需开关旧版 `/api` 接口并管理旧版文件令牌（MuseLink v0.1.0 及以上用户无需开启）。

**替换授权目录**时，先添加新文件夹并确认保存成功，再移除旧文件夹。磁盘列表关闭时至少要选中一个磁盘。切到空文件夹列表、取消选择或保存失败时，原授权仍然有效。可按提示恢复已保存设置。

**导出日志**默认每类仅取最近 1,000 条；如需排查更早记录，打开「包含更早的历史日志」可由本机原生流式检索保留的历史归档，并在环境快照中附带覆盖范围摘要。暂停同步时，列表保持冻结而导出仍读取符合当前条件的最新日志；读取异常时可重试或确认导出可用记录（含尚未写入磁盘的记录），单次导出上限为 32 MiB。按 Muse 清理日志仅在令牌存储核验通过时按 `token_id` 精确删除已移除 Muse 的访问记录，保留归属不明的历史记录与全部运行日志。

## 权限与连接边界

- **本机 Agent 协作与回环 MCP 隔离（Beta）**：本地 MCP 服务严格仅绑定 `127.0.0.1` 并采用独立 `mcp_` 令牌，不经公网隧道暴露；仅授予 `agent_tasks` 权限且具备可读写本地根目录的 Muse 令牌可派发协作任务，能力查询（`GET /agent/v1/agent-tasks/capabilities`）仅返回抽象工具标识而不暴露任何本机路径或配置。代码修改默认隔离在受管 Git Worktree 独立副本中，已验收副本合并回原分支前会复核敏感路径并严格保护原项目主目录未提交改动；Worker 身份由本机客户端自报且未经验证（接口字段与悬停提示注明），验收以 MuseLink 独立采集的 Git 证据为准（证据采集不完整时自动标记并发出显式漂移警告）；反向交接（Agent → Muse）在经你本机或远程审批确认前对 Muse 严格不可见，本地只读源校验允许已授权目录与任务自有工作树/交接目录（排除 `.git`、凭证与 `record.json`），严格拦截路径穿越与越权访问；跨设备远程审批台（`/approval`）已与远程命令开关解耦，可独立用于审批协作任务与反向交接。

- **文件与敏感路径保护**：Muse 的操作受已保存的授权范围和当前系统账户权限约束。目录选择按文件系统目录对象去重，大小写敏感卷上同名异大小写的目录可分别授权。默认排除凭证私钥目录、含令牌配置与浏览器凭证库（如 `~/.muse-bridge`、`~/.ssh`、`~/.aws`、`~/.gnupg`、`~/.docker`、`~/.kube`、`~/.azure`、gcloud、`~/.npmrc`、`~/.pypirc`、macOS `~/Library/Keychains` 及 Chrome / Edge / Firefox 凭证容器），并对系统目录、启动项、Shell Profile、`.gitconfig` 与程序自身目录（含 macOS `.app` 包）启用默认写保护；文件读取与原子写入通过已校验的内核句柄完成。Windows 文件夹模式与管理本机磁盘模式均支持授权局域网 SMB/UNC 网络共享目录（映射盘符自动归一化为规范 UNC 路径，仅开放文件读写与按需搜索（同时包含本机与网络目录的混合搜索支持游标翻页并在索引或范围变更时要求重新查询，子目录令牌结果严格隔离），禁止命令执行，不纳入 Everything 持续监控，单根离线时仅该网络目录返回 503 而不阻塞启动或影响本机磁盘；注意 SMB 客户端无法检测共享服务器端的符号链接或阻止共享主机侧并发修改）。
- **macOS 网络卷**：文件夹模式和本机磁盘模式均支持已挂载的 SMB、NFS、WebDAV 等共享。网络目录仅支持授权范围内的读写和按需搜索，禁止执行命令；卸载后会保留授权，同名本地目录不能继承该授权或用作反向交接来源，在原路径重新挂载共享后即可恢复访问。在「权限」→「添加网络目录」中可直接选择已挂载共享内的文件夹，或输入挂载路径（如 `/Volumes/Share/Design`）；若列表为空，可点「打开访达」按 ⌘K 连接服务器，返回后确认目录并保存。挂载状态来自系统挂载表，不代表服务器此刻必然可读写。
- **每工作区独立写受限沙箱**：命令执行支持 Windows、Linux 与 macOS 且默认关闭，需在「文件权限」开启并至少授权一个可读写的项目范围后才会向 Muse 公布命令工具（开启后请重新复制接入说明发给 Muse）。Windows 采用 `CreateRestrictedToken(WRITE_RESTRICTED)` + 每工作区 SHA-256 派生 SID + `JobObject` 硬限制，锁定工作区内 `.git/hooks` 与 `.git/config` 不可写并在运行期间以不可继承守卫句柄阻止重命名/删除 `.git` 及 hooks（注意受限令牌仍含 `Everyone`/`RESTRICTED` SID，对二者可写的位置同样可写）；Linux 优先采用 `bubblewrap`（只读根文件系统、仅工作区与隔离临时目录可写、`--unshare-pid --die-with-parent`、锁死 `.git/hooks` 只读并遮蔽 `~/.muse-bridge` / `~/.ssh` 等敏感目录），在未装 `bwrap` 或非特权 userns 受限时自动回退至内核原生 Landlock LSM（Kernel ≥ 5.13）；macOS 基于系统内置 `/usr/bin/sandbox-exec`（Seatbelt）动态生成写受限配置（默认拒绝全盘写入、仅放行当前工作区与单任务临时目录、锁死 `.git/hooks` 与 `.git/config` 不可写并禁止重命名/删除或覆写 `.git`、拦截 `LaunchAgents`/`LaunchDaemons` 写入，并遮蔽 `~/.muse-bridge`、`~/.ssh`、`~/Library/Keychains` 等敏感目录）；Linux 与 macOS 均配合独立进程组（`setsid`/`killpg`）清理整棵子进程树；所有平台均禁止直接对盘符或 `/` 根目录执行、剥离内部与凭证类环境变量、沙箱不可用时严格失败收口（绝不静默降级无沙箱）。
  - 沙箱检测失败时，命令执行会暂停。可在「文件权限」中重新检测，或重启 MuseLink。检测通过后，只有原先开启的命令执行会自动恢复。
- **三档风险分流、跨设备远程审批与限时免审批**：
  - **自动放行**：项目内常见只读与标准开发构建/测试命令（如 `git status`/`diff`/`log`、`cargo test`/`check`、`pnpm build`、`pytest` 等），快速命令在短等待内直接返回 HTTP 200 与完整输出；纯只读直调命令不触碰工作区写权限。
  - **项目会话免打扰与只读系统诊断**：首次在某项目目录内使用受控 Shell（Windows `powershell`/`cmd`，Linux `sh`/`bash`，macOS `zsh`/`bash`/`sh`）、纯只读系统诊断（如 Windows `sc query`/`reg query`/`wevtutil qe`、Linux `systemctl status`/`journalctl`、macOS `launchctl list`/`sw_vers`）、安装/变更依赖或 `git push` 时，自动唤醒本机审批窗（或推送至已配对的远程审批台；桌面端与网页端统一 3 分钟 / 180 秒未确认自动拒绝），支持通过 `GET /agent/v1/exec/<job_id>?wait_ms=20000` 长轮询实时感知结果，可选择「仅允许这一次」或「本次会话允许该项目」（4 小时有效、按目录严格隔离，可在「文件权限 → 收回会话授权」一键撤销）。
  - **强制单次确认**：触碰敏感目录（含 `.git/hooks`、`~/.ssh`、`~/.muse-bridge`、`~/Library/Keychains`、`LaunchAgents` 等）、命令含跨目录路径（`..`）、强制推送、递归/强制删除、系统修改与提权工具（如 `sudo`/`systemctl restart`/`launchctl unload`/`security`/`osascript`）、混淆脚本、远程下载即执行（download cradle）或显式请求 `unsandboxed` 时，始终要求单次确认，不提供会话免打扰。
  - **跨设备远程审批控制台与带外零信任隔离（`/approval`，默认关闭）**：可在 Windows / Linux / macOS「文件权限」按需开启（关闭时全部 `/approval/*` 返回 404）。其安全设计遵循「带外凭证隔离 + 最小权限」原则：
    - **双向凭证隔离**：`/approval/*` 强制拒绝任何携带 `Authorization` 头的请求，Muse 持有的 `mfa_` 专用令牌**绝对无法访问审批台、自批命令或开启免审批**；反之，审批端浏览器仅使用独立 `HttpOnly; SameSite=Strict`（HTTPS 下附加 `Secure`）会话 Cookie（`mas_`），无法调用任何 `/agent/v1/*` 文件或命令接口。
    - **防爆破、防 CSRF / XSS / 点击劫持**：通过本机生成的 3 分钟高熵一次性内存配对码绑定浏览器（用后即焚、带失败限流锁定）；全部写请求强制校验 `X-MuseLink-CSRF` 自定义头与 `Sec-Fetch-Site` / `Origin` 同源核对，并附加严格 CSP、`X-Frame-Options: DENY`、`X-Content-Type-Options: nosniff` 与 `Cache-Control: no-store`；磁盘文件 `remote-approval.json` 仅存加盐哈希及 100,000 次迭代独立确认密码（PIN）哈希，纳入敏感路径保护（AI 不可读）并对审计日志中的 `mas_` 自动脱敏。
    - **L1 只收不扩边界与推荐组合**：**官方推荐组合为「Tailscale Serve（仅 Tailnet 内网）+ 独立高风险确认密码（PIN）」**；若使用公网隧道（Funnel / Cloudflare），`/approval` 配对页公网可达，务必开启独立高风险确认密码（连接页与远程审批设置页也会主动提示）。远程审批台支持「远程优先 / 仅远程 / 双端提醒」路由（远程优先在主窗口隐藏时不抢本机焦点、无远程在线时回退本机弹窗；仅远程不回退本机弹窗）、高风险确认密码（若已配置 PIN，批准高风险/非沙箱命令或远程开启完全放行时均须验证 PIN，其中远程开启超过 24 小时的完全放行必须先在桌面配置并验证 PIN；拒绝与紧急停用始终免 PIN 秒生效）以及 L1 紧急停用单个 Muse 令牌，**严禁远程新增或扩大本机 `AccessPolicy` 授权目录**。
    - **Tailscale 组网自查提醒（仅提示，不改系统设置）**：使用 Tailscale Serve 或 Funnel 时，Tailscale 默认允许同一账号下的设备互相访问本机共享服务。若本机未开启文件共享或远程桌面可放心使用；若开过，建议按需核对本机共享开关（Windows：`135/139/445` 文件共享、`3389` 远程桌面；macOS / Linux：`445` SMB、`22` SSH、`5900` 屏幕共享），或进阶在 Tailscale 管理台用 Access Controls（ACL）限制同网段设备互访（连接页提供可展开的自查清单与全程只读的「一键只读自查」弹窗，完全放行弹窗亦按通道提示风险；Cloudflare 命名隧道不涉及 Tailscale 组网）。
    - 「远程优先」在最后一个远程客户端断开后等待 6 秒。若仍未重连，本机会为尚未处理、未过期且未提醒过的审批补发一次提醒。「仅远程」不会补发。
  - **限时免审批与定时预约放行**：手动授权仅在打开弹窗时预选 Muse，刷新不会补选；沙箱内免审批支持多选与 1–7 天（超 24 小时需等待 5 秒并重输天数），完全放行全局单令牌互斥且最长 72 小时（超 4 小时确认小时数，超 24 小时等待并重输天数，远程端须先在桌面设置独立 PIN）。另可在桌面端配置一次性或长期重复的闹钟式预约放行规则（使用随机生成并经平台凭据保护存储的独立密钥做 HMAC-SHA256 防篡改签名——Windows DPAPI / macOS Keychain / Linux `secret-tool`，无 Keyring 时 Unix 回退至 `0700`/`0600` 私有密钥文件——并配单机防回滚锚点与确定性权限指纹；Tier 2 沙箱档支持 ≤24h 长期重复，Tier 3 完全放行档限单窗 ≤12h、真实时间滑动 24h 留白 ≥12h 与长期闲置自动暂停；运行中窗口仍严格仅存内存，重启落窗或暂停连接时不补放；`/approval` 支持查看、免 PIN 跳过/暂停/急停，以及在权限未变时恢复从远程单条暂停的规则（完全放行需已设 PIN；急停、桌面暂停与新建/编辑/删除仍限桌面端）。
  - **受控本机入队通知（Hook）、空间仅认领池与未知 MCP 客户端按需公开**：任务空间支持设为「仅等待外部认领（不自动启动 CLI）」。可选开启仅限桌面端配置的入队通知（默认关闭），在已批准任务进入待认领队列时通过严格字面量回环 Webhook（`http://127.0.0.1:<port>` / `http://[::1]:<port>`，禁重定向与代理）或无 Shell 固定参数本机程序（先清空环境再按白名单传入必要变量，代理地址仅保留无认证信息的端点，提供独立写保护与进程树回收）仅发送脱敏元数据，高风险审批节点绝不触发。未识别的本机 MCP 客户端默认仅本地显示，需手动开启「向 Muse 公开」才会出现在云端能力列表中（30 分钟未活跃自动隐藏）。
    - 桌面和远程网页的「全选」只收回勾选时的授权。新增、续期、换档或过期后重新建立的授权及其任务不受影响。收回时默认勾选「同时中止运行中命令」（可按需取消），清除 4 小时项目会话授权可按需勾选。
    - 授权仅存于内存，双端显示倒计时。到期由单调时钟和系统时间共同判断并记录审计日志。重启、更新、暂停连接、关闭命令执行或停用相应令牌都会清除相关授权。
- **紧急中止与审计清理**：关闭命令执行开关或暂停连接时会立即中止全部运行中命令与待审批请求并强杀进程树；停用、轮换或撤销单个 Muse 专用令牌时仅精准中止该令牌名下的作业与会话，不影响其他已接入的 Muse；保存并收紧文件权限时，也会立即终止失去授权项目的运行中命令（含子进程）并撤销其审批与会话（已写入内容不会回滚，其他仍获授权的项目继续运行）。审计与运行日志自动脱敏 `mfa_` 专用令牌并记录调用令牌来源，在「日志」页默认提供「全部类型」合并时间线并折叠连续成功健康探测，支持按 **Muse 来源**以及「文件操作」「命令执行」「审批记录」（含审批与限时授权过期记录）、「访问日志」与「运行日志」筛选并导出 CSV/JSONL；应用退出时通过 Windows JobObject 自动回收托管的 `Everything.exe`、`cloudflared` 与命令子进程。
- **权限切换与旧版 `/api` 兼容**：首次保存文件授权时，Muse 默认可搜索、读取和写入所选范围。切换到指定文件夹时，只保留原授权范围覆盖的操作；从文件夹切换到磁盘时，需要确认对所选磁盘启用全部操作。早期 File Bridge 兼容接口（`/api/*`）默认关闭（全部 `/api/*` 返回 404 且不再自动生成旧版令牌，公网入口仅暴露 `/agent/v1`；纯旧版 File Bridge 存量用户升级后自动保持开启）；如需兼容可在「设置 → 兼容性」按需开关，旧接口仅限于已保存的指定文件夹或既有旧配置（不影响新版 Muse 整机授权），继续遵守旧版只读配置，且旧版 `/api/write` 须显式传入字符串 `content`（空文件请传 `"content": ""`）。
- **连接与多 Muse 令牌管理**：单台电脑支持为多个 Muse 分别创建独立专用令牌（磁盘仅保存 SHA-256 哈希，明文仅在新建或单令牌轮换时一次性展示并支持隐私剪贴板复制；存量旧版 `agent-token` 升级后自动无感迁移），每个令牌可独立限定操作开关与目录子集、独立启停/轮换/撤销，并通过 `POST /agent/v1/client/identity` 自动同步 Muse 名称（本机仅编辑不可被 AI 篡改的备注，审批弹窗与审计日志同步展示）；已认证的 Muse 内置支持受控隔离的排障诊断日志接口 `GET /agent/v1/logs`（无需额外配置；绝不开放 `~/.muse-bridge` 原始日志文件，审计日志严格按当前 `token_id` 隔离并剔除 `/approval/*`、其他令牌与远程设备标识，运行日志仅返回白名单分类的脱敏隧道/索引/健康事件，单次限 30–50 条且 ≤ 32 KiB）。在 Linux 与 macOS 上，凭证目录（`0700`）与令牌文件（`0600`）仅允许当前用户访问。本机与入口探测使用独立的内存态短效探针凭证请求 `GET /agent/v1/health`（仅放行健康检查，不受授权目录数量影响）；已认证的 Muse 可通过只读接口 `GET /agent/v1/connection` 查询当前连接方式、暴露面（`tailnet` / `public`）、HTTPS 端口、`tailscale_cli_ready` / `cloudflare_configured` 就绪标记及远程审批/PIN 状态（绝不返回域名、隧道 ID 或本机路径），也可通过 `POST /agent/v1/connection/switch-request` 发起受控通道切换请求（严禁 AI 静默切换：一律返回 `202 Accepted` 并在电脑端弹出专用本机确认窗，用户确认后延迟 ~500ms 执行；Cloudflare 尚未在本机配置时返回 `409` 分步引导用户在本机「连接」页完成命名隧道向导，绝不经 AI 传递凭据；切回 Tailscale 时保留已配置的 Cloudflare 命名隧道参数）；临时断网或工具未就绪时会以最长 2 分钟的退避间隔持续尝试恢复，端口或映射冲突会暂停自动重试并在处理后可通过「立即重试」恢复。Cloudflare 命名隧道会通过本地 `/ready` 确认边缘连接就绪，并在「连接」页分别展示进程状态、边缘连接、本机验证时间与脱敏错误分类（原始工具输出不写入日志）。若 Muse 云电脑已加入与本机相同的 Tailscale 网络且不希望暴露公网，可在「连接」页切换为 **Tailscale Serve（仅 Tailnet 内网）**；否则请使用 Tailscale Funnel 或 Cloudflare 命名隧道。Tailscale Funnel 支持 `443`（默认）、`8443`、`10000` 端口，Tailscale Serve 支持自定义 HTTPS 端口（`1–65535`），方便与同机其他 Tailscale 服务共存（若所选端口已手动配置同目标 `tailscale serve`，Funnel 模式会拒绝自动升级为公网并提示切换；Serve 模式同样拒绝接管已开启公网 Funnel 的入口；已存在的同模式同目标手动映射会被借用，暂停或退出时仅停用本地 API 并保留手动或被外部修改的映射）。Cloudflare 命名隧道需要账户下的可用域名，切换提供方或端口导致连接地址变化时需更新 Muse 中的连接地址。首次引导与连接页新建的可写协作令牌默认要求人工审批。重新开启写入或协作权限后，若要让 Muse 自行审批和验收，须单独开启该能力。
- **文件大小限制、大文件流式读写与条件写入**：新版 `/agent/v1/read` 整文件 JSON 读取上限为 **10 MiB**，并在读取与写入响应中返回内容哈希 `edit_version`；编辑已有文件时可传入 `if_version`，同一 MuseLink 实例内并发冲突将返回 HTTP 412 提示先重读再合并（外部本机编辑器不参与此提交锁）。读取侧同时支持 `offset`/`limit` 分片读取（对文件总大小**无硬上限**，JSON 单片默认 2 MiB、上限 4 MiB，配合 `if_match` / `ETag` 防止中途变更）以及 `raw=1` 原始二进制直传（无 Base64 膨胀，单次上限 32 MiB，超过 4 MiB 推荐按 4 MiB 分片，兼顾速度与隧道稳定性）。写入侧单次内联 JSON（`/agent/v1/write`）上限为 **10 MiB**；超过 10 MiB 的大文件或二进制安装包可通过分块 `raw` 流式上传会话（`/agent/v1/write/uploads`，默认单块上限 **16 MiB**、单文件上限 **1 GiB**、全局未提交暂存配额 **2 GiB**）以 `application/octet-stream` 逐块直传，支持按 `offset` 查询与断点续传，提交时经已验证目录句柄原子替换正式文件并返回整文件 SHA-256。仅在创建或提交时提供 `expected_sha256` 才会比对源文件摘要，不匹配时返回 HTTP 422 并中止会话。系统会在空闲超时、令牌/目录写权限收紧、暂停连接或更新退出时自动回收未提交临时文件。旧版 `/api/read` 保持 **2 MiB** 以兼容 v0.3 协议。

## 常见问题

### 官方已经出了 Muse 桌面应用，为什么还需要 MuseLink？

官方客户端让 Muse 能直接操作单台 Windows 电脑的文件与窗口，但写死了没有终端/Shell，无法运行命令和脚本，也暂无 Linux 版、跨机多设备治理或本地编程 Agent 编排能力。MuseLink 与官方客户端定位互补：**官方让 Muse 能动手，MuseLink 让它能指挥本机编程 Agent（Claude Code、Codex、Antigravity、Cursor 等）、在写受限沙箱里运行真实命令、按独立令牌与目录树统一管理 Windows / Linux / macOS 多台电脑**——全链路走官方自定义连接器，不碰你的账号（详见 [安全边界](#安全边界) 与 [权限与连接边界](#权限与连接边界)）。

### 为什么不直接内网穿透一个 MCP 操作本地文件？

可以，纯文件访问这样确实能跑。代价是把整机钥匙直接交出去：没有审批机制、没有审计记录，也看不清任务是谁领的、结果有没有验过。MuseLink 中间这层是故意的——每个令牌严格限定在你选定的目录与开关内，命令默认关闭且在写受限沙箱与审批下运行，任务可定向指派给具体 Agent 并带 Git 证据回来验收，全程有审计记录可查。只需要纯直达的，穿透方案够用；想让 Muse 指挥本机 Agent 又全程可控可查的，用 MuseLink（详见 [安全边界](#安全边界) 与 [权限与连接边界](#权限与连接边界)）。

### 本机 Agent 协作会直接改乱我当前正在写的代码分支吗？

默认不会。对于 Git 仓库，MuseLink 默认为每个任务创建独立的受管 Git Worktree 副本供本机 Agent 开发，不会触碰你当前工作目录；任务验收通过后由你审阅客观 Diff 再手动点「合并变动到主目录」，且合并前会检查原项目工作区干净状态并拒绝覆盖你未提交的本地修改（详见 [权限与连接边界](#权限与连接边界)）。

### 只用本机 Agent 协作、不开启远程命令执行，也能用手机远程审批任务吗？

可以。跨设备远程审批台（`/approval`）现已与「远程命令执行」开关解耦：你可以保持远程命令执行完全关闭，仅在「权限」中开启跨设备远程审批，通过手机或其他电脑浏览器实时审批 Muse 协作任务、方案确认、最终验收与反向交接（详见 [权限与连接边界](#权限与连接边界)）。

### 可以让另一个 Muse 只做方案/代码预审提意见，但不替我批准任务或改文件吗？

可以。在「连接」页为该 Muse 关闭「写入与建目录」并保留「Agent 任务协作」，它会自动进入零写权的只读预审模式，只能查看授权范围内的任务并调用 `advise` 提交结构化参考意见，不会修改任务状态或代你拍板。同时，新建的可写协作令牌默认关闭「审批与验收任务」，方案批准与最终验收默认仍由你在本机桌面端或手机 `/approval` 确认（详见 [权限与连接边界](#权限与连接边界)）。

### 想在凌晨或固定时段挂机跑批处理队列，又不想长期开着免审批怎么办？

可在「权限 → 定时预约放行」按起止时段创建闹钟式预约窗口。沙箱档支持单窗 ≤24 小时周期重复与多令牌并发；完全放行档额外受单窗 ≤12 小时、任意滑动 24 小时留白 ≥12 小时以及连续闲置自动暂停保护。运行中窗口严格仅存内存，重启或暂停期间落窗绝不补放，激活前 5 分钟会显示安静预警条，你也可以随时在手机 `/approval` 免 PIN 跳过下次、暂停或一键急停，权限未变时还可远程恢复从手机单条暂停的预约（完全放行档需已设 PIN、急停与桌面暂停需回桌面恢复，全程记入本机日志；详见 [权限与连接边界](#权限与连接边界)）。

### 使用 Cursor、DeepSeek Harness、WorkBuddy 等外部 IDE/桌面 Agent 时，如何自动接单而不拉起内置 CLI？

可将对应任务空间的执行策略设为「仅等待外部认领（不自动启动 CLI）」，并按需在「连接 Agent」页开启默认关闭、仅限桌面端配置的「本机入队通知（Hook）」。已批准的任务进入待认领队列时，MuseLink 会通过严格本机回环 Webhook（`http://127.0.0.1:<port>` / `http://[::1]:<port>`）或无 Shell 固定参数本机程序发送脱敏任务元数据，唤醒外部工具自行认领；高风险审批节点绝不自动触发（详见 [权限与连接边界](#权限与连接边界)）。

### 需要公网 IP 或者做端口映射吗？

不需要。连接通过 Tailscale Funnel、Tailscale Serve 或自有域名 Cloudflare 命名隧道打通。如果你不想把入口暴露到公网，只要运行 Muse 的云电脑已加入同一个 Tailnet，就可以选择 Tailscale Serve，入口只存在于你的 Tailnet 内网（详见 [权限与连接边界](#权限与连接边界)）。

### 会经过第三方中转服务器或收集我的数据吗？

不会。MuseLink 采用 MIT 协议开源，完全运行在你自己的电脑上，没有自建云端中转或遥测服务；你的文件与命令流量仅经你自主选择的 Tailscale 或 Cloudflare 加密通道在你的电脑与 Muse 之间传输。

### 使用 MuseLink 会影响我的 Muse 账号吗？

MuseLink 不接触你的 Muse 账号。它通过 Muse 官方自定义连接器接入，本地只保存你为每个 Muse 签发的专用访问令牌哈希；不保存账号密码、不模拟登录、不调用非官方接口。账号层面的风险不在这条链路上。需要你自己管好的是本地这一侧：令牌不要外泄；公网入口（Funnel / Cloudflare 隧道）只在需要时开启；能用 Tailnet 内网（Serve）时优先用 Serve（详见 [安全边界](#安全边界) 与 [权限与连接边界](#权限与连接边界)）。

### 令牌是怎么保存的？泄露了怎么办？

磁盘上只保存令牌的 SHA-256 哈希，明文仅在新建或单令牌轮换时展示一次，日志也会自动脱敏。每个 Muse 使用独立令牌并可单独限定操作开关与树形子目录范围；一旦怀疑泄露，随时可以单独停用、轮换或撤销该令牌，不影响其他 Muse 的接入（详见 [权限与连接边界](#权限与连接边界)）。

### 沙箱起不来的时候，会降级成没有沙箱直接运行吗？

不会。Linux 在未安装 `bubblewrap` 或用户命名空间受限时会自动回退至内核原生 Landlock LSM（Kernel ≥ 5.13）；如果任一平台（Windows / Linux / macOS）没有任何可用沙箱后端，命令会直接被拒绝执行，绝不静默降级为无沙箱运行（详见 [权限与连接边界](#权限与连接边界)）。

### Muse 能自己批准命令或扩大授权目录吗？

不能。跨设备远程审批台（`/approval`）默认关闭（返回 404），开启后走完全独立的带外会话通道并强制拒绝携带 Muse 令牌的请求；反过来，审批端浏览器会话也调用不了任何文件或命令接口。同时远程端严格遵循「只收不扩」边界，不能远程新增或扩大本机已授权的目录范围（详见 [权限与连接边界](#权限与连接边界)）。

### 多台电脑可以同时接入吗？

可以。你可以同时在 Windows、Linux 与 macOS 电脑上运行 MuseLink；每台设备拥有独立的名称、连接器与专用令牌，在 Muse 里按设备名点名即可精准调度，不会串台（详见 [使用指南](#使用指南)）。

### 命令执行默认是开着的吗？

不是。Windows、Linux 与 macOS 三端均支持受控命令执行，但默认全部关闭；只有当你在本机「文件权限」主动开启并至少授权一个可读写的项目目录后，MuseLink 才会向 Muse 公布命令能力（详见 [权限与连接边界](#权限与连接边界)）。

### 在沙箱里运行 Playwright / Puppeteer 等多进程工具报「拒绝访问」怎么办？

写受限沙箱默认面向常规单进程及工作区内命令；需要拉起外部驱动或子进程的多进程运行时（如 Playwright、Puppeteer、Electron 等）被沙箱拦截属于预期安全边界，不应放宽沙箱隔离。请在 `POST /agent/v1/exec` 中显式传入 `"unsandboxed": true` 并经本机或远程审批确认后以非沙箱模式运行；MuseLink 也会在检测到此类拦截时通过 `sandbox_hint` 字段主动提示切换（详见 [权限与连接边界](#权限与连接边界)）。

### 使用 Tailscale Serve 时，本机显示正常连接但 Muse 连不上或报空回复断开怎么办？

请按以下顺序排查：① **Muse 侧代理路由（最优先）**——若 Muse 运行在带 HTTP 代理的沙箱或云端环境中，访问 `*.ts.net` 地址可能需要走该环境为 Tailnet 预留的专用代理路由或端口，而不是默认外网出口；走错默认出口时常见现象是连接被远端无响应断开（如 `RemoteDisconnected` / `Empty reply`），表现极像电脑离线或应用未运行，应先核对代理路由再判断设备状态；② **Tailnet 与证书配置**——确认 Muse 与本机已加入同一 Tailnet，且 Tailscale 管理台已开启 MagicDNS 与 HTTPS Certificates；③ **本机服务状态**——在 MuseLink「连接」页核对服务处于「已连接」状态、HTTPS 端口与 Muse 中配置的地址一致（详见 [权限与连接边界](#权限与连接边界)）。

### 本机入口自检失败，或 Tailscale 提示 Out of sync / 接入后突然掉线怎么办？

先区分两类常见原因：① **本机自检未能确认不等于对端不可达**——本机访问自己的 `*.ts.net` 地址常受本机代理/VPN 路由或家用路由器不支持 NAT 回流影响，即使本机自检未能确认，Muse 从外部或同 Tailnet 仍可能正常连入；可直接跳过自检交由 Muse 实测，收到真实 Muse 调用后状态会自动转为「已确认可达」。② **本机代理/VPN 影响了 Tailscale 同步**——若 Tailscale 出现 `Out of sync`、无法连接协调服务器或连接一段时间后超时掉线，请检查本机的代理/VPN 环境（包括但不限于 TUN 模式、所用节点对协调服务器的连通性与分流规则）；必要时为 Tailscale 配置直连放行（优先放行 `tailscaled` / `tailscale` / `tailscale-ipn` 进程、排除或直连 `100.64.0.0/10` 网段、直连 `tailscale.com` 与 `tailscale.io` 域名，详见 [权限与连接边界](#权限与连接边界)）。

### macOS 提示「已损坏」或被 Gatekeeper 拦截怎么办？

由于 macOS 预构建包目前尚未经 Apple Developer ID 签名与公证，从浏览器下载后首次打开会被系统拦截。先双击尝试打开一次后前往 **系统设置 → 隐私与安全性** 点击 **仍要打开**；若在 macOS Sequoia（15+）仍提示已损坏，在终端执行一次 `xattr -dr com.apple.quarantine /Applications/MuseLink.app` 即可（详见 [下载与安装](#下载与安装)）。

## 从源码构建

安装前端依赖后，运行 `pnpm -C muse-connector test:reliability` 可用 Chrome 验证桌面与远程页面交互。可通过 `CHROME_PATH` 指定 Chromium 可执行文件。测试使用模拟数据，无需启动 Tauri。

### Windows

准备 Windows、WebView2、Node.js 22.12 或更新版本、pnpm、Rust MSVC 工具链与 Visual Studio C++ Build Tools。在仓库根目录运行下面的命令启动开发环境。

```powershell
pnpm -C muse-connector install --frozen-lockfile
pnpm -C muse-connector tauri dev
```

开发模式使用独立的本机配置与模拟连接。以下命令用于构建前端、运行测试和生成 NSIS 安装包。

```powershell
pnpm -C muse-connector build
cargo test --manifest-path muse-connector/src-tauri/Cargo.toml --locked
pnpm -C muse-connector tauri build --bundles nsis
```

安装包输出在 `muse-connector/src-tauri/target/release/bundle/nsis/`。如未配置更新签名私钥 `TAURI_SIGNING_PRIVATE_KEY`，本地构建未签名安装包请附加 `--config '{\"bundle\":{\"createUpdaterArtifacts\":false}}'`；如只需 EXE，运行 `pnpm -C muse-connector tauri build --no-bundle`，输出为 `muse-connector/src-tauri/target/release/muse-connector.exe`。

### Linux

需要 Rust 工具链、Node.js 22.12 或更新版本、pnpm，以及系统依赖包：`build-essential`、`pkg-config`、`libwebkit2gtk-4.1-dev`、`libgtk-3-dev`、`libayatana-appindicator3-dev`、`librsvg2-dev`、`libsoup-3.0-dev`、`libxdo-dev`、`libssl-dev`。在 Debian/Ubuntu 上可执行：

```bash
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev \
  libayatana-appindicator3-dev librsvg2-dev libsoup-3.0-dev libxdo-dev libssl-dev
```

在仓库根目录运行：

```bash
pnpm -C muse-connector install --frozen-lockfile
pnpm -C muse-connector build
cargo test --manifest-path muse-connector/src-tauri/Cargo.toml --locked
pnpm -C muse-connector tauri build --no-bundle
```

发布二进制位于 `muse-connector/src-tauri/target/release/muse-connector`。本地界面开发同样使用 `pnpm -C muse-connector tauri dev`（与 Windows 相同的隔离配置）。

**配置：** 在 Linux 上安装 Tailscale 后，需执行一次 `sudo tailscale set --operator=$USER`，否则应用无法配置 Funnel（serve 配置会被拒绝）。

**沙箱命令执行：** Linux 已支持受控命令执行与跨设备远程审批（默认关闭）。推荐安装 `bubblewrap`（`sudo apt install bubblewrap`）以启用完整的只读根挂载、PID 隔离、`.git/hooks` 锁定与敏感目录遮蔽；若系统未安装 `bubblewrap` 或用户命名空间受限，将自动回退至内核原生 Landlock LSM（Kernel ≥ 5.13）；两者均不可用时严格拒绝执行。

### macOS

需要 Rust 工具链、Node.js 22.12 或更新版本、pnpm，以及 Xcode Command Line Tools（`xcode-select --install`）。在仓库根目录运行：

```bash
pnpm -C muse-connector install --frozen-lockfile
pnpm -C muse-connector build
cargo test --manifest-path muse-connector/src-tauri/Cargo.toml --locked
pnpm -C muse-connector tauri build --bundles app --config '{"bundle":{"createUpdaterArtifacts":false}}'
```

应用包输出在 `muse-connector/src-tauri/target/release/bundle/macos/`。如只需二进制，运行 `pnpm -C muse-connector tauri build --no-bundle`，输出为 `muse-connector/src-tauri/target/release/muse-connector`。本地界面开发同样使用 `pnpm -C muse-connector tauri dev`（与 Windows 相同的隔离配置）。

**配置：** 从官网或 Mac App Store 安装 Tailscale 应用并登录即可；应用会自动发现应用包内的命令行工具（`/Applications/Tailscale.app/Contents/MacOS/Tailscale`），Homebrew 安装的 `tailscale` / `cloudflared`（`/opt/homebrew/bin`）同样会被发现。使用「管理本机磁盘（整机授权）」访问桌面、文稿或下载等受保护目录时，请在系统弹窗中点击允许，或在「系统设置 → 隐私与安全性」为 `MuseLink` 授予对应权限或「完全磁盘访问权限」。

**沙箱命令执行：** macOS 已支持受控命令执行与跨设备远程审批（默认关闭），内置基于系统 `/usr/bin/sandbox-exec`（Seatbelt）的写受限沙箱（无需额外依赖），自动限制写入范围在授权工作区与单任务临时目录内、锁死 `.git/hooks` 与 `.git/config` 并遮蔽 `~/.muse-bridge` / `~/.ssh` / `~/Library/Keychains` 等敏感目录；从访达或 Dock 启动时也会自动补全 Homebrew（`/opt/homebrew/bin`）、`/usr/local/bin`、`~/.cargo/bin` 等常见开发工具路径。

**提示：** macOS 预构建包目前未签名、未公证，从浏览器下载后首次打开会被 Gatekeeper 拦截（请按上方「下载与安装」中的两步指引放行），也可直接按本节步骤本地从源码构建。

## 社区

本项目链接认可 [LINUX DO](https://linux.do/) 社区，并在社区分享与交流。使用提问、交流讨论与功能想法欢迎前往 [GitHub Discussions](https://github.com/Aenvo/MuseLink/discussions)，已确认的程序缺陷与兼容性问题请通过 [GitHub Issues](https://github.com/Aenvo/MuseLink/issues) 提交。

## 许可证与致谢

本项目采用 [MIT License](./LICENSE) 开源。旧版文件接口基于 [muse-file-bridge](https://github.com/TTNAN/muse-file-bridge) v0.3 协议；第三方许可与随包组件声明见 [THIRD_PARTY_NOTICES.md](./THIRD_PARTY_NOTICES.md)。
