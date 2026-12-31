<p align="center">
  <img src="assets/muselink-logo.png" alt="MuseLink app icon" width="128">
</p>

<h1 align="center">MuseLink — Capability Extender for Muse on Your Computers</h1>

<p align="center">
  MuseLink extends what Muse can do on your own Windows, Linux, and macOS computers. Muse can dispatch tasks to the local coding Agents already on your machine (Claude Code, Codex, Antigravity, Cursor, and more) — you approve, they work in isolated Git worktrees, and results return with objective Git evidence for review — read and write files within the folders you authorize, and run real commands inside a write-restricted sandbox across multiple devices. It connects through Muse's official custom connector and a loopback-only local MCP bridge without ever storing your Muse account, password, or login session, and never simulates logins or calls unofficial APIs.
</p>

<p align="center">
  <a href="README.md">简体中文</a> · <strong>English</strong> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a>
  <br>
  <a href="https://github.com/Aenvo/MuseLink/releases/latest">Download latest</a> ·
  <a href="#quick-start">Quick start</a> · <a href="#faq">FAQ</a> · <a href="#build-from-source">Build from source</a> ·
  <a href="CHANGELOG.en.md">Changelog</a>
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

![MuseLink banner: Muse, extended. Your account, untouched. UI in Simplified Chinese, English, Japanese and Korean plus Spanish docs, for Windows, macOS and Linux](assets/muselink-banner.jpg)

![MuseLink overview showing Local Agent Collaboration counters, connection status, endpoint, and file activity](assets/readme/en/overview.png)

## Security boundaries

MuseLink extends Muse's reach without putting your account at stake: everything goes through the official connector channel, and nothing runs until you approve it.

- **Your account stays out of it**: MuseLink connects through Muse's official custom connector. It never stores your Muse account, password, or login session, never simulates logins, and never calls unofficial APIs.
- **No middleman server**: It runs entirely on your own computer, with no author-operated relay or telemetry. Your file and command traffic travels only through the encrypted Tailscale or Cloudflare channel you choose, between your computer and Muse, and local Agent MCP binds strictly to `127.0.0.1`.
- **Bounded permissions**: Each Muse gets its own dedicated token (only its hash is stored on disk), scoped to the folders and capabilities you pick. Command execution is off by default; once enabled it runs in a write-restricted sandbox, high-risk actions need your confirmation, and timed auto-approve grants live only in memory and expire on their own.
- **Open source, verifiable**: MIT-licensed — every boundary above can be checked against the source. See [Access and connection boundaries](#access-and-connection-boundaries) for engineering detail and the [FAQ](#faq) for common questions.

## Key highlights

- **Local Agent Collaboration (Beta)**: Muse dispatches structured tasks through a controlled local inbox and loopback-only MCP to the coding Agents already on your machine (Claude Code, Codex, Antigravity, Cursor, WorkBuddy, CodeBuddy, DeepSeek Harness, and more), with per-task/per-space targeting, claim-only task pools, and anti-misclaim protection. Desktop/IDE Agents claim tasks (optionally awakened by controlled local enqueue hooks, or launched via managed local CLI with a bounded normal-exit `verifying` handshake) and execute inside isolated Git worktrees. Includes read-only pre-review tokens with human-approval-by-default locks on new writable tokens, non-blocking structured pre-review advice (`advise`), subtask privilege caps, bounded auto-continuation (up to 10 rounds), auto-drafted handoffs and drift/stale-reference detection, space-level collaboration policies (with fail-closed clean auto-accept), batch acceptance, restart-safe `pending-results` / `result-ack` receipt tracking, an interactive DAG dependency canvas, cascade circuit-breaking, plan review & clarification replies, mid-task Agent handoff, and up to 10 MiB bidirectional image/file handoffs. Unknown local MCP clients stay hidden until explicitly shared. Results return with objective diffs and Git evidence for review, and reverse handoffs remain strictly invisible to Muse until you approve. Worker identity is self-reported and unverified, so reviews rely on independently collected Git evidence.

- **Remote access from anywhere, choose by exposure**: No static public IP or port forwarding needed—three encrypted HTTPS endpoints: Tailscale Funnel (default; publicly reachable, token-authenticated), Tailscale Serve (Tailnet-only; the endpoint never leaves your tailnet), or a Cloudflare named tunnel on your own domain (publicly reachable, token-authenticated). If you don't want the endpoint exposed to the public internet, choose Serve. The two Tailscale modes never cross over by accident: Serve mode refuses to take over an active public Funnel, and Funnel mode refuses to auto-upgrade an existing Serve mapping to public.
- **Multi-device orchestration**: Deploy on your home desktop, work laptop, Mac, and Linux hosts at the same time. Each computer gets its own device name and connector so you can target a specific device by name without cross-device mix-ups, with synced rename confirmation.
- **Multi-Muse tokens & folder-tree scoping**: Issue separate tokens for multiple Muses on one host (stored on disk as SHA-256 hashes only), scope per-token operations and authorized folder/subfolder trees, toggle/rotate/revoke individually, sync Muse names automatically, and verify caller identity with AI-immutable Muse notes in logs and approvals.
- **Scoped file access & fast transfer**: Authorize selected folders or local fixed drives with built-in credential and system-path protection, OS handle verification against path escape, fast indexed search, chunked large-file reads, `raw=1` binary streaming, and symmetric chunked `raw` binary uploads (default `1 GiB` per file, `offset` resume, optional whole-file SHA-256 verification, and atomic handle commit).
- **Sandboxed commands, scheduled windows & cross-device remote approval (Windows / Linux / macOS)**: Off by default; when enabled, Muse runs project commands inside a write-restricted sandbox (per-workspace SID on Windows; `bubblewrap` with automatic kernel Landlock LSM fallback on Linux; built-in Seatbelt / `sandbox-exec` on macOS) and supports alarm-style scheduled auto-approve windows (OS-protected HMAC-signed schedules, memory-only active windows, no backfill after restarts, and a quiet 5-minute alert bar). The optional out-of-band Remote Approval Console (`/approval`, 404 by default) lets you approve collaboration plans and final acceptances, approve commands with an independent PIN, skip/pause scheduled rules PIN-free, or trigger L1 emergency token disable from any phone or browser—plus a read-only Tailscale mesh self-check dialog on **Connection**.
- **Native 4-language experience (简体中文 · English · 日本語 · 한국어)**: The desktop app, cross-device Remote Approval Console, tray & native notifications, and documentation are all natively localized; first launch automatically matches your system locale (defaulting to English otherwise) and can be switched anytime in Settings, plus a community-maintained Spanish README.

## App preview

The redesigned left-rail workbench unifies **Overview**, **Collab**, **Connection**, **Permissions**, **Cross-Device**, and **Logs** with a frameless dark titlebar on Windows. Click **Connect Agent** in the lower-left footer to connect Claude Code, Codex, Antigravity, Cursor, and other MCP-compatible Agents to the loopback-only local MCP, then review diffs, dependencies, and merges directly on the **Collab** canvas.

<table>
  <tr>
    <td width="33%" align="center">
      <a href="assets/readme/en/collab-canvas.png"><img src="assets/readme/en/collab-canvas.png" alt="Interactive DAG dependency canvas with inspector drawer showing task links, round-aware pre-review advice, and objective Git diff review"></a><br>
      <sub>Collab canvas · DAG dependencies, pre-review advice &amp; diffs</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/en/connect-agent.png"><img src="assets/readme/en/connect-agent.png" alt="Connect Agent page showing loopback-only local MCP, connected Agents, opt-in client sharing, and controlled enqueue hooks"></a><br>
      <sub>Connect Agent · Loopback MCP, sharing &amp; enqueue hooks</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/en/setup-guide.png"><img src="assets/readme/en/setup-guide.png" alt="Connection page choosing endpoints by exposure with Tailscale read-only mesh audit and multi-Muse tokens"></a><br>
      <sub>Connection mode · Exposure, mesh audit &amp; multi-Muse tokens</sub>
    </td>
  </tr>
  <tr>
    <td width="33%" align="center">
      <a href="assets/readme/en/token-editor.png"><img src="assets/readme/en/token-editor.png" alt="Edit Muse token modal showing the 2x3 permission grid, approval-and-acceptance confirmation lock, and folder-tree scope"></a><br>
      <sub>Scoped permissions · 2×3 grid, decision lock &amp; folder tree</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/en/file-access.png"><img src="assets/readme/en/file-access.png" alt="Permissions page showing authorized folders, write-restricted command sandbox, and scheduled auto-approve rules"></a><br>
      <sub>Permissions &amp; schedules · Sandbox &amp; recurring rules</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/en/timed-grant-dialog.png"><img src="assets/readme/en/timed-grant-dialog.png" alt="New scheduled grant modal showing quick templates, multi-Muse sandbox selection, Sandbox vs. Full tiers, and start/end time windows"></a><br>
      <sub>Scheduled grants · Templates &amp; tiered time windows</sub>
    </td>
  </tr>
</table>

### Cross-Device Remote Approval Console (Web)

No client app is needed on your phone or second computer—open the target host's `/approval` URL in any browser and pair with a 3-minute one-time code to approve collaboration tasks, **plans and final acceptances**, and commands in real time, **skip or pause scheduled rules PIN-free**, or trigger L1 emergency token disable (available even when remote command execution stays off):

<table>
  <tr>
    <td width="50%" align="center">
      <a href="assets/readme/en/web-approval-login.png"><img src="assets/readme/en/web-approval-login.png" alt="Remote Approval Console pairing login screen with 3-minute one-time pairing code input, device name, and out-of-band isolation notice"></a><br>
      <sub>Pairing login · 3-min one-time code &amp; out-of-band notice</sub>
    </td>
    <td width="50%" align="center">
      <a href="assets/readme/en/web-approval-console.png"><img src="assets/readme/en/web-approval-console.png" alt="Remote Approval Console live view showing pending plan/result reviews, command PIN verification, PIN-free schedule skip/pause, and L1 emergency token disable"></a><br>
      <sub>Live console · Plan/review approval, PIN &amp; schedule stop</sub>
    </td>
  </tr>
</table>

All screenshots above are captured from MuseLink `v0.8.0` using synthetic demo device names, folders, URLs, tokens, tasks, and activity stats—no real environment data is included.

## Features

| Feature | What it does |
| --- | --- |
| Local Agent collaboration (Beta) | Dispatch asynchronous tasks from Muse to local coding Agents (Claude Code, Codex, Antigravity, Cursor, WorkBuddy, CodeBuddy, DeepSeek Harness, etc., with per-tool/per-space targeting, claim-only pools, controlled local enqueue hooks, and anti-misclaim protection) via a `127.0.0.1`-only local MCP and controlled inbox, featuring read-only pre-review advice (`advise`), subtask privilege caps, task spaces with per-space policies (including fail-closed clean auto-accept and batch acceptance), restart-safe result receipt tracking, auto-drafted handoffs and drift/stale-reference detection, an interactive DAG canvas with cascade circuit-breaking, managed Git worktree isolation and objective diff review, plan review & clarification Q&A, mid-task Agent handoff, ≤10 MiB bidirectional image/file handoffs, bounded managed CLI auto-continuation (with normal-exit verifying handshake), and merge conflict guidance. |
| Remote secure connection | No static public IP or port forwarding required—uses Tailscale Funnel by default, and also supports Tailscale Serve (Tailnet-only, not exposed publicly) and Cloudflare named tunnels on your own domain, plus a strictly read-only Tailscale mesh self-check dialog. |
| Multi-device collaboration | Connect multiple Windows, Linux, and macOS computers at once; each device has its own name, connector, and dedicated token so you can address it by name in Muse without mix-ups, with online rename and confirmation sync. |
| File permissions | Authorize selected folders and their subfolders, or choose from local fixed drives, with built-in protection for credentials and sensitive system paths. |
| Remote file tools | Let Muse search rapidly by file name, list folders, read and write files, and create folders, with chunked large-file reads, `raw=1` raw binary streaming reads, and symmetric chunked `raw` binary upload sessions (`offset` resume and atomic commit with optional whole-file SHA-256 verification). |
| Controlled command execution | Off by default; when enabled, lets Muse remotely run developer tools and controlled shells (`powershell`/`cmd` on Windows, `sh`/`bash` on Linux, `zsh`/`bash`/`sh` on macOS) inside authorized project subfolders under a Windows / Linux / macOS write-restricted sandbox and 3-tier approvals, with alarm-style scheduled windows, tiered timed auto-approve, and a cross-device Remote Approval Console supporting plan/acceptance review and PIN-free schedule stop. |
| Dedicated tokens | Issue separate tokens for multiple Muses under **Connection** (stored as SHA-256 hashes only with one-time reveal), scope per-token operations and folders (including read-only collaboration mode and human-approval-by-default locks on new writable tokens), copy tailored setup instructions, toggle/rotate/revoke individually, sync Muse names automatically, and audit caller sources with automatic token redaction. |
| Desktop controls | Unified **All types** log timeline merging access and runtime events with filter types (All types / File operations / Command execution / Approvals / Access logs / Runtime logs), keyword search, and default folding of repeated `health 200` probes; inspect disk usage, clear or export logs (`JSONL`/`CSV`), and manage the local file index under **Settings → Data**; supports background silent update checks, native desktop update notifications on Windows / macOS / Linux (toggleable in Settings), a tray-menu shortcut to the update dialog, synced in-app changelog/release-notes modals, silent launch at startup, configurable minimize-to-tray on close, clean child-process teardown on exit, and 简体中文 / English / 日本語 / 한국어 UI. |

## Download and install

Choose a Windows x64, Linux x64, or macOS Universal (Apple Silicon & Intel) build from [GitHub Releases](https://github.com/Aenvo/MuseLink/releases/latest) (Windows builds require WebView2).

| Build | Download and launch |
| --- | --- |
| Windows Portable | Download `MuseLink-<version>-windows-x64-portable.zip`, extract the entire archive, and run `muse-connector.exe` (supports update alerts with a direct download link). |
| Windows Installer | Download `MuseLink-<version>-windows-x64-setup.exe` and run the installer (supports Minisign-verified in-app updates with automatic restart under **About → Check for updates**). |
| Linux AppImage | Download `MuseLink-<version>-x86_64.AppImage`, make it executable, and run it directly (supports Minisign-verified in-app updates with automatic restart, plus embedded update info and `.zsync` for AppImageUpdate). |
| Linux deb | Download `MuseLink-<version>-linux-x64.deb` and install via your package manager (supports update alerts, release notes, and direct download links). |
| macOS Installer (Universal) | Download `MuseLink-<version>-macos-universal.dmg`, open it, and drag `MuseLink.app` into `Applications` (Apple Silicon & Intel; macOS 13+ recommended for full UI styling, native binary compatible with Apple Silicon 11.0+ / Intel 10.13+; supports update alerts and direct download links). |
| macOS Portable (Universal) | Download `MuseLink-<version>-macos-universal.app.zip` and extract `MuseLink.app` directly. |

Use `SHA256SUMS.txt` from the same release to verify your download. The MuseLink executables and installers are unsigned, so Windows may show an unknown publisher prompt. Free code signing for Windows releases has been requested from the [SignPath Foundation](https://signpath.org); see [CODE_SIGNING_POLICY.md](./CODE_SIGNING_POLICY.md) for the signing policy.

> **Important note for macOS first launch:** Because macOS builds are currently ad-hoc signed and not notarized with an Apple Developer ID, Gatekeeper blocks browser-downloaded builds on first launch:
> 1. Try opening `MuseLink.app` once, then go to **System Settings → Privacy & Security**, scroll down to **Security**, and click **Open Anyway**.
> 2. If macOS Sequoia (15+) still reports that the app "is damaged and can't be opened", clear the download quarantine attribute once in Terminal:
>    ```bash
>    xattr -dr com.apple.quarantine /Applications/MuseLink.app
>    ```
> (You can also build locally from source — see [Build from source → Linux](#linux) / [macOS](#macos) below.)

## Quick start

For the default connection method, install [Tailscale](https://tailscale.com/download) and sign in.

1. On **Overview** or **Connection**, select **Start guide**.
2. Choose the folders or drives to authorize. All available local fixed drives are selected by default in drive mode. Open the menu to narrow the selection.
3. Generate a Muse token and prepare your chosen connection method: authorize public access for Funnel, confirm that the Muse cloud computer sending requests is joined to the same Tailnet for Serve, or configure a domain and named tunnel under **Connection** for Cloudflare; then start the connection and verify the endpoint.
4. Save a device name for this computer and send the connection instructions to Muse. Confirm that Muse uses the name to create or update the connector, then paste the token into the security card that Muse sends back.
5. Choose a non-sensitive file within the authorized scope and check the contents Muse returns.
6. **(Optional) Connect a local coding Agent**: Click **Connect Agent** in the lower-left sidebar, copy the MCP configuration or CLI command into your MCP-compatible coding Agent (such as Claude Code, Codex, Antigravity, Cursor, and more; binds strictly to `127.0.0.1`; Claude Code, Codex, and Antigravity `agy` support per-tool managed auto-launch and **Custom path** verification, and VS Code / Cursor Claude Code plugins as well as the bundled Codex Desktop CLI are auto-detected too), then dispatch tasks from Muse (optionally targeting a specific worker with anti-misclaim protection while exposing only abstract tool IDs and zero local paths) and approve, reassign if needed, review diffs, and merge from the **Collab** workbench.

   Under **Connect Agent → Manage models**, you can save a default model per tool (Claude Code, Codex, Antigravity) without modifying the CLI's own config, or open the dropdown beside **Run now** to switch the tool and model for a single run (Codex loads local cached models automatically, Claude surfaces configured models and aliases, and Antigravity fetches `agy models` on demand). MuseLink records configured and CLI-reported models in your local ledger only (never sent externally; provider routing is still determined by the CLI) under **Activity & workspace**; if a managed CLI exits without submitting a result, the task shows **Interrupted** so you can confirm **Reopen task** and keep existing changes.

When connecting several computers, give each one a distinct device name, its own connector, and its own token. Ask Muse for the device by name, for example, “Find `hello.txt` on Laptop.” To rename a connected device, save the new name under **Connection**, then copy the rename instructions and paste them into Muse. The pending status clears when Muse sends its confirmation. You can also check the new name in Muse and confirm it manually under **Connection**.

File indexing starts in the background after you first save permissions (in the default **Automatic** mode, Windows prefers bundled Everything, macOS prefers system Spotlight with built-in fallback, and Linux uses the built-in directory index; under **Settings → Data → Search engine**, you can switch anytime to **Built-in index only** to immediately stop managed Everything processes, or to **External search command (JSON v1: `query` is a file/folder name keyword matched as a case-insensitive literal substring when `regex=false` and `case_sensitive=false`, empty matches all)** — local desktop configuration only, invoked directly as an `argv` array without a shell with scrubbed environment variables, timeout/process-tree cleanup, dynamic write protection on the configured binary/scripts, and strict post-filtering against authorized scopes, sensitive paths, and subfolder tokens). Create, rotate, toggle, revoke, or scope individual Muse tokens under **Connection**; manage local data, file index usage/rebuilds, search engine selection and testing, log cleanup/export, and bulk token revocation under **Settings → Data**. Configure display language (auto-detected from the system locale on first launch with English as the default outside Chinese/Japanese/Korean locales), silent startup launch, minimize-to-tray on close, and native desktop update notifications under **Settings → General**. If you still need early File Bridge (`/api/*`) compatibility, toggle the legacy `/api` interface and manage its separate token under **Settings → Compatibility** (not needed for MuseLink v0.1.0+ users).

**Replacing a shared folder.** Add the new folder and verify the save before removing the old one. Keep at least one drive selected when closing the drive list. Switching to an empty folder list, cancelling the picker or a failed save leaves the previous scope in effect. You can restore the saved selection.

**Log exports** default to the latest 1,000 entries per type. Turn on “Include older archived logs” to stream and filter retained local archives natively while recording coverage metadata in the environment snapshot. While sync is paused, the table stays frozen and exports still read the latest matching logs; if a read fails, retry or confirm exporting available entries (including memory-only ones) within the 32 MiB limit. Selective cleanup by Muse only deletes `token_id`-matched entries once the token store is verified, keeping unknown-owner historical records and all runtime logs.

## Access and connection boundaries

- **Local Agent collaboration & loopback MCP isolation (Beta)**: The local MCP server binds strictly to `127.0.0.1` with a dedicated `mcp_` token and is never exposed over public tunnels; only Muse tokens granted `agent_tasks` with a readable and writable local root can dispatch tasks, and capabilities discovery (`GET /agent/v1/agent-tasks/capabilities`) returns abstract tool IDs only without exposing local paths or configs. Code edits run inside per-task managed Git worktrees by default, checking sensitive paths and preserving uncommitted work in your main checkout before merging. Worker identity is self-reported by local clients and unverified (noted in API metadata and hover tooltips), with reviews anchored to Git evidence collected independently by MuseLink (incomplete evidence collection is flagged explicitly in drift warnings). Reverse handoffs (`agent_to_muse`) remain strictly hidden from Muse until locally or remotely approved; read-only local handoff source checks allow authorized folders and task-owned worktree/handoff directories (blocking `.git`, credentials, and `record.json`) while rejecting path traversal and unauthorized paths. The cross-device Remote Approval Console (`/approval`) is decoupled from remote shell execution so you can approve collaboration tasks and reverse handoffs even while remote commands remain off.

- **File & sensitive-path protection**: Muse's file operations follow the saved access scope and the current OS account's permissions. Folder selection deduplicates by filesystem directory identity so differently cased folders on case-sensitive volumes can be authorized separately. Credential directories, token-bearing configs, and browser credential stores (such as `~/.muse-bridge`, `~/.ssh`, `~/.aws`, `~/.gnupg`, `~/.docker`, `~/.kube`, `~/.azure`, gcloud, `~/.npmrc`, `~/.pypirc`, macOS `~/Library/Keychains`, and Chrome / Edge / Firefox credential containers) are excluded by default, and system folders, Startup/autostart folders, shell profiles, `.gitconfig`, and the app directory (including macOS `.app` bundles) are write-protected by default. Reads and atomic writes are verified through open OS handles. On Windows, both folder mode and Manage local disks mode support attaching LAN SMB/UNC network shares (mapped drives are normalized to canonical UNC paths; scoped strictly to file read/write/list and on-demand search (mixed local + network searches support cursor pagination, require a fresh query if the index or scope changes, and enforce subfolder-scoped token isolation) with `exec` disabled, excluded from background Everything monitoring, and isolated per root so an offline share returns HTTP 503 without stalling launch or disrupting local drives; note that SMB clients cannot detect server-side symlinks or prevent remote concurrent edits on the share host).
- **Network volumes on macOS**: Both folder and local disk modes support mounted SMB, NFS, and WebDAV shares. Network folders allow authorized reads, writes, and on-demand searches while disabling command execution; ejecting a share preserves its grant, a local folder at the same path cannot inherit that grant or supply files for reverse handoff, and remounting at the original path resumes access automatically. Under **Permissions → Add network folder**, pick a folder on a mounted share or enter its mounted path (e.g. `/Volumes/Share/Design`); if the list is empty, click **Open Finder** and press ⌘K to connect to a server, then return to confirm and save. Mount status reflects the system mount table and does not guarantee that the server is currently reachable.
- **Per-workspace write-restricted sandbox**: Local command execution is supported on Windows, Linux, and macOS and is off by default; enable it under **File Access** with at least one readable and writable authorized scope before Muse setup instructions advertise command tools (re-copy the setup instructions after enabling). On Windows, commands run under `CreateRestrictedToken(WRITE_RESTRICTED)` + per-workspace SHA-256 SIDs + `JobObject` limits, locking `.git/hooks` and `.git/config` read-only and holding non-inheritable no-delete guard handles during execution to block `.git` / hooks rename or deletion bypasses (note that `Everyone` and `RESTRICTED` SIDs remain in the restricting token, so locations writable by those SIDs remain writable). On Linux, MuseLink prefers `bubblewrap` (read-only rootfs, writable workspace + per-job temp dir only, `--unshare-pid --die-with-parent`, read-only `.git/hooks` lock, and `--tmpfs` masking for `~/.muse-bridge` / `~/.ssh` etc.) and automatically falls back to native kernel Landlock LSM (Kernel ≥ 5.13) when `bwrap` or unprivileged user namespaces are unavailable. On macOS, MuseLink dynamically generates Seatbelt (`/usr/bin/sandbox-exec`) write-restricted profiles (denying writes outside the workspace and per-job temp dir by default, locking `.git/hooks` and `.git/config` read-only and blocking `.git` rename/unlink/overwrite bypasses, blocking `LaunchAgents`/`LaunchDaemons` writes, and masking `~/.muse-bridge`, `~/.ssh`, `~/Library/Keychains`, etc.). Both Linux and macOS use dedicated process groups (`setsid`/`killpg`) for full process-tree teardown. Bare drive/filesystem roots are rejected on all platforms, internal and credential-like environment variables are stripped, and sandbox initialization fails closed without silently falling back to unsandboxed execution.
  - A failed sandbox check pauses command execution. Use Check again under File Access or restart MuseLink. A successful check resumes execution only if it was previously enabled.
- **3-tier risk model, cross-device remote approval & timed auto-approve**:
  - **Auto-allowed**: Standard read-only and project build/test commands (such as `git status`/`diff`/`log`, `cargo test`/`check`, `pnpm build`, `pytest`) run without interrupting you and return HTTP 200 directly when they finish quickly; pure read-only direct commands skip workspace write ACLs entirely.
  - **Per-project session approval & read-only diagnostics**: First-time controlled shell usage (`powershell`/`cmd` on Windows, `sh`/`bash` on Linux, `zsh`/`bash`/`sh` on macOS), pure read-only diagnostics (`sc query`/`reg query`/`wevtutil qe` on Windows, `systemctl status`/`journalctl` on Linux, `launchctl list`/`sw_vers` on macOS), package installs/updates, or `git push` in a project wakes the local approval dialog (or pushes to paired remote approval consoles; unified 3-minute / 180s timeout across desktop and web defaults to deny) with long-polling via `GET /agent/v1/exec/<job_id>?wait_ms=20000`. Choose **Allow once** or **Allow project this session** (valid for 4 hours, strictly scoped per folder, revocable anytime via **Revoke session grants** in **File Access**).
  - **Always single confirmation**: Sensitive paths (including `.git/hooks`, `~/.ssh`, `~/.muse-bridge`, `~/Library/Keychains`, `LaunchAgents`), parent-directory traversal (`..`), force push, recursive/forced deletion, system-modifying or privilege-escalation tools (`sudo`, `systemctl restart`, `launchctl unload`, `security`, `osascript`, etc.), obfuscated scripts, download cradles, or `unsandboxed` requests always require single-use approval with session grants disabled.
  - **Cross-device Remote Approval Console & out-of-band isolation (`/approval`, off by default)**: Optionally enable under Windows / Linux / macOS **File Access** (all `/approval/*` routes return 404 when off). Designed around out-of-band credential isolation and least privilege:
    - **Bidirectional credential isolation**: `/approval/*` strictly rejects any request carrying an `Authorization` header, so Muse's `mfa_` agent token **cannot access the console, self-approve commands, or enable auto-approve**. Conversely, paired browsers hold only an `HttpOnly; SameSite=Strict` (`Secure` over HTTPS) `mas_` session cookie that cannot call any `/agent/v1/*` file or command endpoint.
    - **Anti-brute-force, CSRF, XSS & clickjacking hardening**: Browsers pair using a high-entropy 3-minute one-time memory-only code (single-use with rate-limited lockout). All state-changing requests enforce `X-MuseLink-CSRF` + `Sec-Fetch-Site` / `Origin` checks alongside strict CSP, `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, and `Cache-Control: no-store`. On disk, `remote-approval.json` stores only salted hashes and a 100,000-iteration salted SHA-256 PIN hash, is protected under sensitive-path exclusions (unreadable by AI), and `mas_` values are redacted from audit logs.
    - **L1 shrink-only boundary & recommended setup**: **Recommended setup: Tailscale Serve (Tailnet only) + independent high-risk PIN**. Under public tunnels (Funnel / Cloudflare), the `/approval` pairing page is publicly reachable—always enable a high-risk PIN (MuseLink also warns directly on Connection and Remote Approval settings when public exposure has no PIN). Supports **Remote preferred / Remote only / Notify both** routing (Remote preferred suppresses local focus-stealing while minimized and falls back locally when offline; Remote only never falls back locally), high-risk PIN verification (Deny and emergency stop remain PIN-free), and L1 emergency disable for individual Muse tokens—**remotely adding or expanding host `AccessPolicy` folders is forbidden**.
    - **Tailscale mesh self-check reminder (advisory only, never modifies OS settings)**: With Tailscale Serve or Funnel, Tailscale allows devices on the same account to reach each other's shared services by default. If local file sharing and remote desktop are off, you are fine; otherwise review your sharing switches (Windows: ports `135/139/445` File Sharing, `3389` Remote Desktop; macOS / Linux: `445` SMB, `22` SSH, `5900` Screen Sharing) or restrict peer-to-peer traffic in Tailscale Access Controls (ACLs). MuseLink's Connection page provides a collapsible checklist plus a strictly read-only **Read-only mesh audit** dialog and never alters your firewall or sharing settings (Cloudflare named tunnels do not use a Tailscale mesh).
    - Remote preferred waits six seconds after the last remote client disconnects. If no client reconnects, the desktop alerts you once for pending, unexpired requests that have not already triggered a local alert. Remote only skips this fallback.
  - **Timed auto-approval & scheduled windows**: Manual grants preselect a Muse only when the dialog opens and never add selections on refresh; sandbox grants support multiple tokens and 1–7 days (waiting 5s and re-entering days above 24h), while Full access is strictly single-token globally up to 72 hours (re-entering hours above 4h, waiting and re-entering days above 24h, and requiring a configured desktop PIN for >24h remote Full access). You can also configure one-time or recurring scheduled auto-approve rules from desktop (signed with a randomly generated key protected by OS credential storage—Windows DPAPI, macOS Keychain, or Linux `secret-tool`, falling back on Unix to a `0700`/`0600` private key file when no keyring is available—plus an anti-rollback anchor and a deterministic scope fingerprint; Tier 2 sandbox allows <= 24h recurring windows, Tier 3 full limits windows to <= 12h with >= 12h quiet gaps across real-time sliding 24h windows including DST transitions and idle auto-pause; active windows stay strictly memory-only and missed windows during restart or pause are never backfilled; `/approval` supports viewing, PIN-free skip/pause/emergency stop, and resuming rules paused remotely when scope is unchanged (Full tier requires a desktop PIN; emergency-stopped, desktop-paused, and create/edit/delete actions remain desktop-only).
  - **Controlled local enqueue hooks, claim-only spaces & opt-in MCP client sharing**: Task spaces can opt into claim-only mode (`disable_auto_cli`). Optional desktop-only enqueue notifications (off by default) send sanitized metadata when approved tasks enter the queue via strict literal loopback webhooks (`http://127.0.0.1:<port>` / `http://[::1]:<port>`, no redirects or proxies) or shell-free fixed-arg local programs (environment cleared and rebuilt from an allowlist, proxy endpoints without credentials only, dedicated write protection and process-tree cleanup), never firing on high-risk approval gates. Unknown local MCP clients stay local by default until explicitly toggled with **Share with Muse** (auto-hides after 30 min idle).
    - On desktop and web, Select all revokes only the grants you selected. New, renewed, replaced or reissued grants and their jobs are unaffected. Aborting running commands for the selected grants is checked by default (and can be unchecked as needed), while clearing 4-hour project sessions is opt-in.
    - Grants are held in memory. Both interfaces show a countdown. Expiry uses monotonic and wall clocks and is audited. Restarting, updating, pausing the connection, turning off execution or disabling a token clears the affected grants.
- **Kill switch, redaction, and clean teardown**: Disabling command execution or pausing the connection immediately cancels all running commands and pending approvals and terminates child process trees; disabling, rotating, or revoking an individual Muse token cancels only that token's jobs and session grants without disrupting other connected Muses; tightening saved file access likewise stops running commands (including child processes) and revokes approvals and sessions for projects that lose access (previous writes remain on disk while other authorized projects keep running). Audit and runtime logs automatically redact `mfa_` tokens, record the calling token source, default to a merged **All types** timeline with repeated `health 200` probes folded, and can be filtered by **Muse source** as well as **File operations**, **Command execution**, **Approvals** (including expired approvals and timed grants), **Access logs**, or **Runtime logs** and exported (`JSONL`/`CSV`). Exiting MuseLink cleanly tears down managed `Everything.exe`, `cloudflared`, and command child processes via Windows JobObjects.
- **Permission changes & legacy `/api` compatibility**: When you first authorize files, Muse can search, read, and write within that scope. Switching to selected folders preserves only the operations covered by your previous grant; switching from folders to drives requires confirming all operations on the selected drives. The early File Bridge legacy `/api` interface is off by default (all `/api/*` routes return 404 and no legacy token is generated automatically, leaving `/agent/v1` as the sole public surface; pure legacy File Bridge upgrades stay enabled automatically). Toggle it under **Settings → Compatibility** when needed—it stays scoped to selected folders or an existing legacy config without affecting current Muse drive access, preserves legacy read-only settings, and requires an explicit string `content` on legacy `/api/write` requests (send `"content": ""` for empty files).
- **Multi-Muse tokens, diagnostics & tunnels**: A single host can issue separate tokens for multiple Muses (stored on disk as SHA-256 hashes only; plaintext is shown once on creation or individual rotation with privacy-clipboard copy, and legacy `agent-token` files migrate automatically on upgrade). Each token can scope operations and folder subsets, enable/rotate/revoke independently, and sync its Muse name via `POST /agent/v1/client/identity` alongside an AI-immutable local note shown in approval dialogs and audit logs. Every active authenticated Muse token also has built-in access to isolated diagnostic logs via `GET /agent/v1/logs` (no extra toggle needed; `~/.muse-bridge` raw log files remain protected, audit entries are strictly isolated by calling `token_id` with `/approval/*`, other tokens, and remote device IDs stripped, and runtime logs expose only whitelisted redacted tunnel/index/health/service events capped at 30–50 entries and ≤ 32 KiB). On Linux and macOS, the private credential directory (`0700`) and token files (`0600`) enforce owner-only permissions. Local and endpoint probes use a short-lived memory-only probe credential restricted strictly to `GET /agent/v1/health` regardless of how many folders are authorized; authenticated Muses can also query the read-only `GET /agent/v1/connection` endpoint for the active tunnel provider, exposure (`tailnet` vs `public`), HTTPS port, `tailscale_cli_ready` / `cloudflare_configured` readiness flags, and remote approval/PIN posture (without revealing hostnames, tunnel IDs, or local paths), and request controlled tunnel switches via `POST /agent/v1/connection/switch-request` (never silent: always returns `202 Accepted` and opens a dedicated local desktop confirmation dialog, switching ~500ms after local approval; unconfigured Cloudflare returns `409` with step-by-step local wizard guidance without ever passing credentials through AI, and previously configured Cloudflare settings are preserved when switching back to Tailscale); transient failures keep retrying with bounded backoff up to two minutes, while port or mapping conflicts pause automatic retries and can be recovered via **Retry now** once resolved. Managed Cloudflare named tunnels verify edge readiness via local `/ready` and display process state, edge connection, endpoint check time, and categorized diagnostics (without logging raw tool output). If the Muse cloud computer is joined to the same Tailscale network as this machine and you do not want public exposure, switch to **Tailscale Serve (Tailnet only)** under **Connection**; otherwise use Tailscale Funnel or a Cloudflare named tunnel. Tailscale Funnel supports ports `443` (default), `8443`, and `10000`, while Tailscale Serve supports custom HTTPS ports (`1–65535`) so it can coexist with other services on port `443` (if the chosen port already has a matching `tailscale serve` rule, Funnel mode refuses to auto-upgrade it to public Funnel and prompts you to switch; Serve mode similarly refuses to take over an active public Funnel endpoint; existing matching manual mappings are borrowed so pausing or quitting stops the local API while preserving manual or externally modified rules). Cloudflare named tunnels require an available domain in your account; update the URL in Muse whenever switching providers or ports changes the endpoint. Writable collaboration tokens created during setup or on the Connection page require human approval by default. After restoring write or collaboration access, opt in separately to let Muse approve plans and accept results.
- **File size limits, large-file streaming reads/writes & conditional writes**: `/agent/v1/read` supports whole-file JSON reads up to **10 MiB** and returns a content-hash `edit_version` on both whole-file reads and write responses; pass `if_version` when updating an existing file to reject concurrent writes within the same MuseLink instance with HTTP 412 so callers can reread and merge (external local editors do not participate in this commit lock). Reads also support `offset`/`limit` chunked reading with **no hard total-file-size limit** (2 MiB default / 4 MiB max per JSON chunk, with `if_match` / `ETag` consistency checks) and `raw=1` raw binary streaming (no Base64 overhead, up to 32 MiB per request; 4 MiB chunks are recommended above 4 MiB for tunnel reliability). Inline JSON writes (`/agent/v1/write`) are limited to **10 MiB**, while larger files or binary packages can use chunked `raw` binary upload sessions (`/agent/v1/write/uploads`, defaulting to **16 MiB** per chunk, **1 GiB** per file, and **2 GiB** total staging quota) streaming `application/octet-stream` chunks with `offset` checkpoint/resume, atomic commit via a verified directory handle, the computed whole-file SHA-256 digest (compared only when `expected_sha256` is supplied at creation or commit, with HTTP 422 and session cancellation on mismatch), and automatic temp-file cleanup on idle expiry, token/root write revocation, pause, or app update/exit. Legacy `/api/read` remains at **2 MiB** for v0.3 compatibility.

## FAQ

### The official Muse desktop app already exists—why do I still need MuseLink?

The official Muse app lets Muse interact with files and windows on a single Windows PC, but has no terminal/shell to run commands or scripts, no Linux desktop app, no multi-device token governance, and no local coding Agent orchestration. MuseLink complements it: **the official app lets Muse use your PC, while MuseLink lets Muse direct your local coding Agents (Claude Code, Codex, Antigravity, Cursor, and more), run real commands inside a write-restricted sandbox, and manage Windows, Linux, and macOS machines with scoped per-Muse tokens** — all through Muse's official custom connector without touching your account (see [Security boundaries](#security-boundaries) and [Access and connection boundaries](#access-and-connection-boundaries)).

### Why not just tunnel an MCP server straight to my files?

You can, and for pure file access that works. What it hands over is the whole machine key: no approval step, no audit trail, and no record of who claimed a task or whether the result was reviewed. MuseLink is the layer in between on purpose — each token is scoped to the folders and capabilities you pick, commands stay off by default and run under a write-restricted sandbox and approval, tasks go to the specific Agent you name, and results come back with Git evidence and an audit trail. If direct access is all you need, a tunnel is enough; if you want Muse to direct your local Agents with control you can verify, that is what MuseLink is for (see [Security boundaries](#security-boundaries) and [Access and connection boundaries](#access-and-connection-boundaries)).

### Will local Agent collaboration mess up the Git branch I am currently working on?

Not by default. For Git repositories, MuseLink creates an isolated managed Git worktree per task so local Agents work in a separate copy without touching your active checkout. After reviewing the objective diff and accepting the task, you explicitly click **Merge changes into main directory**, and MuseLink checks for sensitive files and refuses to overwrite uncommitted edits in your main checkout (see [Access and connection boundaries](#access-and-connection-boundaries)).

### Can I approve collaboration tasks from my phone while keeping remote command execution off?

Yes. The cross-device Remote Approval Console (`/approval`) is decoupled from remote command execution: you can leave remote shell commands completely off and enable `/approval` under **Permissions** solely to approve Muse collaboration tasks, plans, final acceptances, and reverse handoffs from a phone or another browser (see [Access and connection boundaries](#access-and-connection-boundaries)).

### Can a second Muse pre-review plans and diffs without approving tasks or editing files?

Yes. Disable **Write & create folders** while keeping **Agent collaboration** on under **Connection** to place that token in zero-write read-only collaboration mode—it can inspect authorized tasks and post structured pre-review advice (`advise`) without altering task status or approving decisions. Newly created writable collaboration tokens also default to requiring human confirmation for plan approval and final acceptance on desktop or `/approval` (see [Access and connection boundaries](#access-and-connection-boundaries)).

### How can I schedule overnight batch commands without leaving auto-approve on permanently?

Create alarm-style windows under **Permissions → Scheduled grants** with explicit start and end times. Sandbox-tier rules allow recurring <= 24h windows across multiple tokens, while Full-access rules enforce <= 12h per window, >= 12h quiet gaps in any sliding 24h window, and idle auto-pause. Active windows stay strictly in memory, missed windows during restarts or pauses are never backfilled, a quiet 5-minute alert bar appears beforehand, and you can skip, pause, or stop rules PIN-free from `/approval`—or resume a rule paused remotely when scope is unchanged (Full tier requires a desktop PIN; emergency-stopped or desktop-paused rules require desktop; all actions are locally audited; see [Access and connection boundaries](#access-and-connection-boundaries)).

### How can external IDE or desktop Agents (Cursor, DeepSeek Harness, WorkBuddy) pick up tasks automatically?

Set the task space's execution policy to **Claim-only (never auto-launch CLI)**, then optionally enable desktop-only **Local enqueue notifications (Hooks)** under **Connect Agent**. When an approved task enters the queue, MuseLink sends sanitized metadata over a strict loopback webhook (`http://127.0.0.1:<port>` / `http://[::1]:<port>`) or a shell-free fixed-arg local program to wake your external tool—never firing on high-risk approval gates (see [Access and connection boundaries](#access-and-connection-boundaries)).

### Do I need a static public IP or router port forwarding?

No. Connections work through Tailscale Funnel, Tailscale Serve, or a Cloudflare named tunnel on your own domain. If you do not want a public endpoint—and your Muse cloud machine is joined to the same Tailscale network—choose Tailscale Serve so the endpoint stays strictly inside your private Tailnet (see [Access and connection boundaries](#access-and-connection-boundaries)).

### Does MuseLink route traffic through third-party relay servers or collect my data?

No. MuseLink is open-source under the MIT license and runs entirely on your own computer with no proprietary cloud relay or telemetry backend. Your files and commands travel only over the encrypted Tailscale or Cloudflare tunnel you configure between your computer and Muse.

### Will using MuseLink affect my Muse account?

MuseLink never touches your Muse account. It connects through Muse's official custom connector and stores only the hash of each dedicated access token you issue; it does not store account credentials, simulate logins, or call unofficial APIs. Account-level risk is not part of this chain. What you do need to look after is the local side: keep your tokens private, open public endpoints (Funnel / Cloudflare tunnel) only when needed, and prefer Tailnet-only Serve when you can (see [Security boundaries](#security-boundaries) and [Access and connection boundaries](#access-and-connection-boundaries)).

### How are tokens stored, and what if one leaks?

Only SHA-256 hashes are stored on disk, plaintext is shown once on creation or individual rotation, and tokens are automatically redacted in logs. Each Muse gets its own token with independent operation toggles and folder-tree scoping, so you can disable, rotate, or revoke a single token anytime without disrupting other Muses (see [Access and connection boundaries](#access-and-connection-boundaries)).

### If the sandbox fails to start, does MuseLink fall back to running unsandboxed?

Never. On Linux, MuseLink prefers `bubblewrap` and falls back to native kernel Landlock LSM (Kernel ≥ 5.13) if `bwrap` or unprivileged user namespaces are unavailable; if no sandbox backend is available on any platform (Windows, Linux, or macOS), command execution is strictly refused fail-closed without ever downgrading to unsandboxed execution (see [Access and connection boundaries](#access-and-connection-boundaries)).

### Can Muse approve its own commands or expand authorized folders?

No. The cross-device Remote Approval Console (`/approval`) is off by default (returning 404); when enabled, it uses a completely separate out-of-band browser session and strictly rejects requests carrying Muse tokens, while approval sessions cannot call any file or command APIs. Remote control is also shrink-only (L1): it can never add or expand authorized folders on the host (see [Access and connection boundaries](#access-and-connection-boundaries)).

### Can I connect multiple computers at the same time?

Yes. You can run MuseLink simultaneously across Windows, Linux, and macOS machines; each host has its own device name, connector, and dedicated tokens so you can address any machine by name in Muse without mix-ups (see [Quick start](#quick-start)).

### Is command execution enabled by default?

No. Command execution is supported on Windows, Linux, and macOS, but it is turned off by default everywhere. MuseLink advertises command tools to Muse only after you explicitly enable it under **File Access** and authorize at least one readable and writable project folder (see [Access and connection boundaries](#access-and-connection-boundaries)).

### What if Playwright, Puppeteer, or other multi-process tools fail with "Access denied" in the sandbox?

The write-restricted sandbox is designed for ordinary single-process commands inside the workspace; blocking multi-process runtimes that spawn external drivers or subprocesses (such as Playwright, Puppeteer, or Electron) is expected isolation behavior rather than a bug. Pass `"unsandboxed": true` in `POST /agent/v1/exec` to run outside the sandbox after explicit approval; MuseLink also returns a `sandbox_hint` field when this failure pattern is detected (see [Access and connection boundaries](#access-and-connection-boundaries)).

### What if MuseLink shows connected under Tailscale Serve, but Muse cannot reach it or gets an empty reply?

Troubleshoot in this order: (1) **Client-side proxy routing (check first)**—if Muse runs inside a sandbox or cloud environment behind an HTTP proxy, requests to `*.ts.net` hosts may need that environment's dedicated Tailnet proxy route or port instead of the default internet egress proxy; using the default egress proxy typically drops connections with no response (such as `RemoteDisconnected` or `Empty reply`), closely mimicking an offline host or stopped app; (2) **Tailnet and certificates**—confirm Muse and your computer are on the same Tailnet with both MagicDNS and HTTPS Certificates enabled in the Tailscale admin console; (3) **Local service status**—verify on the MuseLink **Connection** tab that the tunnel is active and the HTTPS port matches the URL configured in Muse (see [Access and connection boundaries](#access-and-connection-boundaries)).

### What if local self-check fails, or Tailscale goes Out of sync / drops after connecting?

Separate two common causes: (1) **An inconclusive local self-check does not mean peers cannot connect**—probing your own `*.ts.net` hostname from the same computer often fails under local proxy/VPN routing or routers without NAT hairpinning even while Muse can reach it fine; you can continue directly and verify from Muse, and MuseLink will mark the entry as confirmed reachable once live requests arrive. (2) **Local proxy/VPN routing disrupting Tailscale sync**—if Tailscale reports `Out of sync`, cannot reach its coordination server, or times out after working briefly, check your host proxy/VPN environment (including TUN mode, node reachability to the coordination server, and split-tunnel rules). Adding direct bypass rules for `tailscaled`/`tailscale`/`tailscale-ipn` processes, `100.64.0.0/10`, and `tailscale.com` / `tailscale.io` domains typically restores stability (see [Access and connection boundaries](#access-and-connection-boundaries)).

### What if macOS says MuseLink is damaged or blocked by Gatekeeper?

Because prebuilt macOS packages are not yet Apple Developer ID notarized, Gatekeeper blocks browser-downloaded builds on first launch. Try opening `MuseLink.app` once, then click **Open Anyway** under **System Settings → Privacy & Security**; on macOS Sequoia (15+), run `xattr -dr com.apple.quarantine /Applications/MuseLink.app` once in Terminal (see [Download and install](#download-and-install)).

## Build from source

After installing frontend dependencies, run `pnpm -C muse-connector test:reliability` with Chrome or set `CHROME_PATH` to a Chromium executable. The desktop and remote UI tests use simulated data and run without Tauri.

### Windows

You'll need Windows, WebView2, Node.js 22.12 or later, pnpm, the Rust MSVC toolchain, and Visual Studio C++ Build Tools. Run these commands from the repository root to start development.

```powershell
pnpm -C muse-connector install --frozen-lockfile
pnpm -C muse-connector tauri dev
```

Development mode uses separate local settings and a simulated connection. The following commands build the frontend, run the tests, and make an NSIS installer.

```powershell
pnpm -C muse-connector build
cargo test --manifest-path muse-connector/src-tauri/Cargo.toml --locked
pnpm -C muse-connector tauri build --bundles nsis
```

The installer is written to `muse-connector/src-tauri/target/release/bundle/nsis/`. Without `TAURI_SIGNING_PRIVATE_KEY`, append `--config '{\"bundle\":{\"createUpdaterArtifacts\":false}}'` for an unsigned local installer; or run `pnpm -C muse-connector tauri build --no-bundle` to produce just `muse-connector/src-tauri/target/release/muse-connector.exe`.

### Linux

You'll need a Rust toolchain, Node.js 22.12 or later, pnpm, and these system packages: `build-essential`, `pkg-config`, `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`, `libsoup-3.0-dev`, `libxdo-dev`, and `libssl-dev`. On Debian/Ubuntu:

```bash
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev \
  libayatana-appindicator3-dev librsvg2-dev libsoup-3.0-dev libxdo-dev libssl-dev
```

From the repository root:

```bash
pnpm -C muse-connector install --frozen-lockfile
pnpm -C muse-connector build
cargo test --manifest-path muse-connector/src-tauri/Cargo.toml --locked
pnpm -C muse-connector tauri build --no-bundle
```

The release binary is written to `muse-connector/src-tauri/target/release/muse-connector`. For local UI development, use `pnpm -C muse-connector tauri dev` (same isolated config as on Windows).

**Setup:** install Tailscale for Linux and run `sudo tailscale set --operator=$USER` once; otherwise the app cannot configure Funnel (serve config is denied).

**Sandboxed command execution:** Controlled command execution and cross-device remote approval are supported on Linux (off by default). Installing `bubblewrap` (`sudo apt install bubblewrap`) is recommended for full read-only rootfs isolation, PID namespace isolation, `.git/hooks` read-only locking, and sensitive-directory masking; if `bubblewrap` or unprivileged user namespaces are unavailable, MuseLink falls back automatically to native Linux Landlock LSM (Kernel ≥ 5.13), and fails closed if neither is available.

### macOS

You'll need a Rust toolchain, Node.js 22.12 or later, pnpm, and the Xcode Command Line Tools (`xcode-select --install`). From the repository root:

```bash
pnpm -C muse-connector install --frozen-lockfile
pnpm -C muse-connector build
cargo test --manifest-path muse-connector/src-tauri/Cargo.toml --locked
pnpm -C muse-connector tauri build --bundles app --config '{"bundle":{"createUpdaterArtifacts":false}}'
```

The app bundle is written to `muse-connector/src-tauri/target/release/bundle/macos/`. Run `pnpm -C muse-connector tauri build --no-bundle` to produce just the binary at `muse-connector/src-tauri/target/release/muse-connector`. For local UI development, use `pnpm -C muse-connector tauri dev` (same isolated config as on Windows).

**Setup:** install the Tailscale app from the website or the Mac App Store and sign in; the app discovers the CLI inside the app bundle (`/Applications/Tailscale.app/Contents/MacOS/Tailscale`) automatically, and Homebrew installs of `tailscale` / `cloudflared` (`/opt/homebrew/bin`) are discovered too. When using **Manage local drives (full access)** to access protected folders such as Desktop, Documents, or Downloads, allow the macOS system prompt or grant `MuseLink` access (or **Full Disk Access**) under **System Settings → Privacy & Security**.

**Sandboxed command execution:** Controlled command execution and cross-device remote approval are supported on macOS (off by default) using the built-in `/usr/bin/sandbox-exec` (Seatbelt) write-restricted sandbox with no external dependencies—restricting writes to the authorized workspace and per-job temp dir, locking `.git/hooks` and `.git/config`, and masking `~/.muse-bridge`, `~/.ssh`, `~/Library/Keychains`, etc. Launching `MuseLink.app` from Finder or the Dock also augments `PATH` automatically with Homebrew (`/opt/homebrew/bin`), `/usr/local/bin`, `~/.cargo/bin`, and other standard developer tool locations.

**Note:** Prebuilt macOS bundles are currently ad-hoc signed and not notarized, so browser-downloaded builds trigger Gatekeeper on first launch (follow the two-step instructions under **Download and install** above) or build locally from source using the commands here.

## Community

This project links to and recognizes the [LINUX DO](https://linux.do/) community, where it is shared and discussed. For usage questions, general discussion, and feature ideas, please visit [GitHub Discussions](https://github.com/Aenvo/MuseLink/discussions); for confirmed bugs and compatibility reports, please open a [GitHub Issue](https://github.com/Aenvo/MuseLink/issues).

## License and acknowledgments

MuseLink is open-sourced under the [MIT License](./LICENSE). The legacy file API is based on the [muse-file-bridge](https://github.com/TTNAN/muse-file-bridge) v0.3 protocol. See [THIRD_PARTY_NOTICES.md](./THIRD_PARTY_NOTICES.md) for third-party licenses and bundled binary notices.
