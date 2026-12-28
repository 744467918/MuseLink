//! 托管本机 CLI 工具适配器定义、编辑器插件探测与安全环境变量继承。
//!
//! 将各 CLI（Claude Code / Codex / Antigravity `agy`）的差异收敛在此模块：
//! - 跨平台探测目录与候选文件名
//! - 编辑器内置 Claude Code 插件（VS Code / VS Code Insiders / Cursor）探测与版本排序
//! - JSONC 解析与严格白名单环境变量继承（仅内存注入、零落盘、敏感值脱敏）
//! - 启动参数、只读探针、退出/未登录/无头 soft-deny 精准诊断

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::Value;

use crate::profile::{msg, msgf};

use super::cli_runner::{CliPermissionMode, LocalCliTool};
use super::env_scrub::is_sensitive_env_name;

pub(crate) const ALL_CLI_TOOLS: &[LocalCliTool] = &[
    LocalCliTool::Claude,
    LocalCliTool::Codex,
    LocalCliTool::Antigravity,
];

const QUICK_FLAG_FAILURE_WINDOW: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EditorPluginHit {
    pub executable: PathBuf,
    pub editor_label: &'static str,
    pub settings_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InheritedEnvVar {
    pub name: String,
    pub value: String,
    pub sensitive: bool,
}

pub(crate) fn tool_label(tool: LocalCliTool) -> &'static str {
    match tool {
        LocalCliTool::Claude => "Claude Code",
        LocalCliTool::Codex => "Codex",
        LocalCliTool::Antigravity => "Antigravity",
    }
}

pub(crate) fn candidate_names(tool: LocalCliTool) -> &'static [&'static str] {
    #[cfg(windows)]
    {
        match tool {
            LocalCliTool::Claude => &["claude.exe", "claude.cmd", "claude.bat"],
            LocalCliTool::Codex => &["codex.exe", "codex.cmd", "codex.bat"],
            LocalCliTool::Antigravity => &["agy.exe", "agy.cmd", "agy.bat"],
        }
    }
    #[cfg(not(windows))]
    {
        match tool {
            LocalCliTool::Claude => &["claude"],
            LocalCliTool::Codex => &["codex"],
            LocalCliTool::Antigravity => &["agy"],
        }
    }
}

pub(crate) fn extra_search_dirs(tool: LocalCliTool) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            dirs.push(PathBuf::from(&appdata).join("npm"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let local_dir = PathBuf::from(&local);
            match tool {
                LocalCliTool::Claude => {
                    dirs.push(local_dir.join("Programs").join("claude"));
                }
                LocalCliTool::Antigravity => {
                    dirs.push(local_dir.join("agy").join("bin"));
                }
                LocalCliTool::Codex => {}
            }
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let home = PathBuf::from(profile);
            dirs.push(home.join(".local").join("bin"));
            if tool == LocalCliTool::Claude {
                dirs.push(home.join(".claude").join("local"));
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = tool;
        if let Some(home) = std::env::var_os("HOME") {
            let home = PathBuf::from(home);
            dirs.push(home.join(".local").join("bin"));
            dirs.push(home.join(".npm-global").join("bin"));
            dirs.push(home.join(".volta").join("bin"));
            dirs.push(home.join(".bun").join("bin"));
        }
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    dirs
}

pub(crate) const DEFAULT_AGY_ALLOW_RULE: &str = "mcp(muselink/*)";

fn agy_settings_path() -> Option<PathBuf> {
    user_home_dir().map(|home| {
        home.join(".gemini")
            .join("antigravity-cli")
            .join("settings.json")
    })
}

/// 构造 `agy` 会话级 `--settings` JSON：若用户 `~/.gemini/antigravity-cli/settings.json`
/// 已配置 `permissions`（含 `allow`/`ask`/`deny`），则在内存中完整保留并去重追加 `mcp(muselink/*)`，
/// 避免无论上游采用合并还是整块覆盖策略，都绝不丢失用户原有权限规则。
pub(crate) fn build_agy_workspace_auto_settings_from_file(settings_file: Option<&Path>) -> String {
    let mut permissions = serde_json::Map::new();
    if let Some(path) = settings_file
        && let Some(json) = parse_jsonc_file(path)
        && let Some(existing) = json.get("permissions").and_then(Value::as_object)
    {
        permissions = existing.clone();
    }

    let allow_val = permissions
        .entry("allow".to_owned())
        .or_insert_with(|| Value::Array(Vec::new()));
    if !allow_val.is_array() {
        *allow_val = Value::Array(Vec::new());
    }
    if let Some(arr) = allow_val.as_array_mut()
        && !arr
            .iter()
            .any(|v| v.as_str().is_some_and(|s| s == DEFAULT_AGY_ALLOW_RULE))
    {
        arr.push(Value::String(DEFAULT_AGY_ALLOW_RULE.to_owned()));
    }

    let mut root = serde_json::Map::new();
    root.insert("permissions".to_owned(), Value::Object(permissions));
    Value::Object(root).to_string()
}

pub(crate) fn build_tool_args_with_agy_settings(
    tool: LocalCliTool,
    permission_mode: CliPermissionMode,
    run_timeout: Duration,
    agy_settings_file: Option<&Path>,
) -> Vec<String> {
    let timeout_secs = run_timeout.as_secs().max(60);
    match (tool, permission_mode) {
        (LocalCliTool::Claude, CliPermissionMode::WorkspaceAuto) => vec![
            "-p".into(),
            "--permission-mode".into(),
            "acceptEdits".into(),
            "--allowedTools".into(),
            "mcp__muselink__*".into(),
        ],
        (LocalCliTool::Claude, CliPermissionMode::ToolDefault) => vec!["-p".into()],
        (LocalCliTool::Codex, CliPermissionMode::WorkspaceAuto) => vec![
            "exec".into(),
            "-c".into(),
            "approval_policy=never".into(),
            "-c".into(),
            "mcp_servers.muselink.default_tools_approval_mode=approve".into(),
            "--sandbox".into(),
            "workspace-write".into(),
            "--skip-git-repo-check".into(),
            "-".into(),
        ],
        (LocalCliTool::Codex, CliPermissionMode::ToolDefault) => {
            vec!["exec".into(), "--skip-git-repo-check".into(), "-".into()]
        }
        // Antigravity (`agy`) reads the full prompt from piped stdin cleanly when `-p` is omitted.
        // We pin `--mode=accept-edits` (works consistently across Windows 10/11, macOS, and Linux
        // without silently falling back to `default` when OS terminal sandbox is unavailable),
        // merge session-only `mcp(muselink/*)` with any user `permissions` via `--settings` without
        // touching user settings.json, and always pass an explicit `--print-timeout` instead of `0s`.
        (LocalCliTool::Antigravity, CliPermissionMode::WorkspaceAuto) => vec![
            "--mode=accept-edits".into(),
            "--settings".into(),
            build_agy_workspace_auto_settings_from_file(agy_settings_file),
            "--print-timeout".into(),
            format!("{timeout_secs}s"),
        ],
        (LocalCliTool::Antigravity, CliPermissionMode::ToolDefault) => {
            vec!["--print-timeout".into(), format!("{timeout_secs}s")]
        }
    }
}

pub(crate) fn build_tool_args(
    tool: LocalCliTool,
    permission_mode: CliPermissionMode,
    run_timeout: Duration,
) -> Vec<String> {
    let agy_settings = if tool == LocalCliTool::Antigravity
        && permission_mode == CliPermissionMode::WorkspaceAuto
    {
        agy_settings_path()
    } else {
        None
    };
    build_tool_args_with_agy_settings(tool, permission_mode, run_timeout, agy_settings.as_deref())
}

pub(crate) fn codex_desktop_candidates() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        [
            std::env::var_os("LOCALAPPDATA").map(|root| PathBuf::from(root).join("Programs")),
            std::env::var_os("ProgramFiles").map(PathBuf::from),
        ]
        .into_iter()
        .flatten()
        .flat_map(|base| {
            let dir = base.join("Codex");
            [
                dir.join("resources/codex.exe"),
                dir.join("app/resources/codex.exe"),
            ]
        })
        .collect()
    }
    #[cfg(target_os = "macos")]
    {
        std::iter::once(PathBuf::from("/Applications"))
            .chain(user_home_dir().map(|home| home.join("Applications")))
            .map(|dir| dir.join("Codex.app/Contents/Resources/codex"))
            .collect()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    Vec::new()
}

pub(crate) fn build_probe_args(tool: LocalCliTool) -> Vec<String> {
    match tool {
        LocalCliTool::Claude => vec!["--version".into()],
        LocalCliTool::Codex => vec!["exec".into(), "--help".into()],
        // Offline version check only — never invokes OAuth browser login prompts.
        LocalCliTool::Antigravity => vec!["--version".into()],
    }
}

pub(crate) fn probe_output_looks_valid(tool: LocalCliTool, combined_output: &str) -> bool {
    let lower = combined_output.to_ascii_lowercase();
    match tool {
        LocalCliTool::Codex => {
            !lower.is_empty()
                && (lower.contains("exec") || lower.contains("usage") || lower.contains("sandbox"))
        }
        LocalCliTool::Claude | LocalCliTool::Antigravity => !lower.is_empty(),
    }
}

pub(crate) fn probe_timeout_error(tool: LocalCliTool) -> String {
    match tool {
        LocalCliTool::Codex => msg(
            "该程序未在限定时间内按命令行方式响应（可能指向了桌面启动器而非底层 CLI；如使用 Codex Desktop 便携包，请选择 resources\\codex.exe）。",
            "The program did not respond as a CLI within the time limit (it may be a desktop launcher rather than the underlying CLI; for Codex Desktop portable builds, select resources\\codex.exe).",
            "指定したプログラムは制限時間内に CLI として応答しませんでした（デスクトップ起動用ランチャーを指している可能性があります。Codex Desktop ポータブル版では resources\\codex.exe を選択してください）。",
            "지정한 프로그램이 제한 시간 내에 CLI로 응답하지 않았습니다(데스크톱 런처를 가리키고 있을 수 있습니다. Codex Desktop 포터블 버전에서는 resources\\codex.exe를 선택하세요).",
        ),
        LocalCliTool::Claude => msg(
            "该程序未在限定时间内按命令行方式响应（可能指向了图形界面程序而非 Claude Code 命令行工具）。",
            "The program did not respond as a CLI within the time limit (it may be a GUI application rather than the Claude Code CLI).",
            "指定したプログラムは制限時間内に CLI として応答しませんでした（Claude Code CLI ではなく GUI アプリを指している可能性があります）。",
            "지정한 프로그램이 제한 시간 내에 CLI로 응답하지 않았습니다(Claude Code CLI가 아니라 GUI 앱을 가리키고 있을 수 있습니다).",
        ),
        LocalCliTool::Antigravity => msg(
            "该程序未在限定时间内按命令行方式响应（可能指向了 Antigravity 桌面端而非底层 agy 命令行工具）。",
            "The program did not respond as a CLI within the time limit (it may be the Antigravity desktop app rather than the underlying agy CLI).",
            "指定したプログラムは制限時間内に CLI として応答しませんでした（agy CLI ではなく Antigravity デスクトップアプリを指している可能性があります）。",
            "지정한 프로그램이 제한 시간 내에 CLI로 응답하지 않았습니다(agy CLI가 아니라 Antigravity 데스크톱 앱을 가리키고 있을 수 있습니다).",
        ),
    }
}

pub(crate) fn probe_failed_status_error(tool: LocalCliTool, code: &str, snippet: &str) -> String {
    match tool {
        LocalCliTool::Codex => msgf(
            "验证失败：该程序不支持 `codex exec --help`（退出码 {}）{}",
            "Verification failed: this executable does not support `codex exec --help` (exit code {}){}",
            "検証に失敗しました：この実行ファイルは `codex exec --help` に対応していません（終了コード {}）{}",
            "검증 실패: 이 실행 파일은 `codex exec --help`를 지원하지 않습니다(종료 코드 {}){}",
            &[&code, &snippet],
        ),
        LocalCliTool::Claude => msgf(
            "验证失败：该程序不支持 `claude --version`（退出码 {}）{}",
            "Verification failed: this executable does not support `claude --version` (exit code {}){}",
            "検証に失敗しました：この実行ファイルは `claude --version` に対応していません（終了コード {}）{}",
            "검증 실패: 이 실행 파일은 `claude --version`을 지원하지 않습니다(종료 코드 {}){}",
            &[&code, &snippet],
        ),
        LocalCliTool::Antigravity => msgf(
            "验证失败：该程序不支持 `agy --version`（退出码 {}）{}",
            "Verification failed: this executable does not support `agy --version` (exit code {}){}",
            "検証に失敗しました：この実行ファイルは `agy --version` に対応していません（終了コード {}）{}",
            "검증 실패: 이 실행 파일은 `agy --version`을 지원하지 않습니다(종료 코드 {}){}",
            &[&code, &snippet],
        ),
    }
}

pub(crate) fn probe_invalid_output_error(tool: LocalCliTool) -> String {
    match tool {
        LocalCliTool::Codex => msg(
            "验证失败：未返回 Codex CLI 帮助输出（可能指向了桌面启动器而非底层命令行工具；如使用 Codex Desktop 便携包，请选择 resources\\codex.exe）。",
            "Verification failed: no Codex CLI help output was returned (it may be a desktop launcher rather than the underlying CLI; for Codex Desktop portable builds, select resources\\codex.exe).",
            "検証に失敗しました：Codex CLI のヘルプ出力が得られませんでした（デスクトップ起動用ランチャーを指している可能性があります。Codex Desktop ポータブル版では resources\\codex.exe を選択してください）。",
            "검증 실패: Codex CLI 도움말 출력이 반환되지 않았습니다(데스크톱 런처를 가리키고 있을 수 있습니다. Codex Desktop 포터블 버전에서는 resources\\codex.exe를 선택하세요).",
        ),
        LocalCliTool::Claude => msg(
            "验证失败：未返回 Claude Code CLI 版本输出，请确认指向的是命令行可执行文件。",
            "Verification failed: no Claude Code CLI version output was returned; confirm the path points to the CLI executable.",
            "検証に失敗しました：Claude Code CLI のバージョン出力が得られませんでした。CLI 実行ファイルを指しているか確認してください。",
            "검증 실패: Claude Code CLI 버전 출력이 반환되지 않았습니다. CLI 실행 파일을 가리키는지 확인하세요.",
        ),
        LocalCliTool::Antigravity => msg(
            "验证失败：未返回 Antigravity CLI（agy）版本输出，请确认指向的是底层 agy 可执行文件。",
            "Verification failed: no Antigravity CLI (agy) version output was returned; confirm the path points to the underlying agy executable.",
            "検証に失敗しました：Antigravity CLI（agy）のバージョン出力が得られませんでした。agy 実行ファイルを指しているか確認してください。",
            "검증 실패: Antigravity CLI(agy) 버전 출력이 반환되지 않았습니다. agy 실행 파일을 가리키는지 확인하세요.",
        ),
    }
}

fn looks_like_cli_flag_error(output_tail: Option<&str>) -> bool {
    let Some(tail) = output_tail else {
        return false;
    };
    let lower = tail.to_ascii_lowercase();
    [
        "unknown option",
        "unrecognized option",
        "unrecognized argument",
        "unexpected argument",
        "unknown flag",
        "flag provided but not defined",
        "flag needs an argument",
        "invalid value",
        "wasn't expected",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn looks_like_codex_mcp_approval_blocked(output_tail: Option<&str>) -> bool {
    let Some(tail) = output_tail else {
        return false;
    };
    let lower = tail.to_ascii_lowercase();
    lower.contains("mcp tool call requires approval")
        || (lower.contains("approval policy is never") && lower.contains("mcp"))
}

fn looks_like_codex_missing_muselink_mcp(output_tail: Option<&str>) -> bool {
    let Some(tail) = output_tail else {
        return false;
    };
    let lower = tail.to_ascii_lowercase();
    lower.contains("mcp_servers.muselink")
        && (lower.contains("invalid transport") || lower.contains("error loading config"))
}

pub(crate) fn looks_like_agy_auth_required(output_tail: Option<&str>) -> bool {
    let Some(tail) = output_tail else {
        return false;
    };
    let lower = tail.to_ascii_lowercase();
    lower.contains("authentication required")
        || lower.contains("waiting for authentication")
        || lower.contains("please visit the url to log in")
}

pub(crate) fn looks_like_agy_headless_soft_deny(output_tail: Option<&str>) -> bool {
    let Some(tail) = output_tail else {
        return false;
    };
    let lower = tail.to_ascii_lowercase();
    lower.contains("headless mode cannot prompt for")
        || lower.contains("so it was auto-denied")
        || (lower.contains("no output produced") && lower.contains("permission"))
}

fn agy_auth_required_message() -> String {
    msg(
        "Antigravity CLI（agy）尚未登录。请先在终端运行 `agy` 完成账号登录，然后再点击重试。",
        "Antigravity CLI (agy) is not signed in. Run `agy` once in a terminal to complete sign-in, then retry.",
        "Antigravity CLI（agy）にサインインしていません。ターミナルで `agy` を実行してログインを完了してから再試行してください。",
        "Antigravity CLI(agy)에 로그인되어 있지 않습니다. 터미널에서 `agy`를 실행해 로그인을 완료한 뒤 다시 시도하세요.",
    )
}

pub(crate) fn diagnose_agy_soft_deny(output_tail: Option<&str>) -> String {
    let lower = output_tail.unwrap_or("").to_ascii_lowercase();
    if lower.contains("\"mcp\"") || lower.contains("mcp(") {
        return msg(
            "Antigravity CLI 无头运行被 MCP 权限策略软拒绝（退出码 0）。请确认已在 `~/.gemini/antigravity-cli/settings.json` 允许 `mcp(muselink/*)` 或使用「仅在独立副本内自动编辑」模式后重试。",
            "Antigravity CLI headless run was soft-denied by MCP permissions (exit code 0). Allow `mcp(muselink/*)` in `~/.gemini/antigravity-cli/settings.json` or switch to 'Auto-edit inside isolated copy', then retry.",
            "Antigravity CLI のヘッドレス実行が MCP 権限ポリシーでソフト拒否されました（終了コード 0）。`~/.gemini/antigravity-cli/settings.json` で `mcp(muselink/*)` を許可するか「独立コピー内でのみ自動編集」を選択して再試行してください。",
            "Antigravity CLI 헤드리스 실행이 MCP 권한 정책에 의해 소프트 거부되었습니다(종료 코드 0). `~/.gemini/antigravity-cli/settings.json`에서 `mcp(muselink/*)`를 허용하거나 '독립 복사본 내에서만 자동 편집' 모드로 전환한 뒤 다시 시도하세요.",
        );
    }
    if lower.contains("\"command\"") || lower.contains("command(") {
        return msg(
            "Antigravity CLI 无头运行因命令执行权限被软拒绝而中断（退出码 0）。请在 `~/.gemini/antigravity-cli/settings.json` 中为验证命令配置 `permissions.allow` 规则或启用终端沙箱策略后重试。",
            "Antigravity CLI headless run stopped because a terminal command was soft-denied (exit code 0). Configure `permissions.allow` rules or terminal sandbox settings in `~/.gemini/antigravity-cli/settings.json`, then retry.",
            "Antigravity CLI のヘッドレス実行はターミナルコマンドの権限がソフト拒否されたため中断されました（終了コード 0）。`~/.gemini/antigravity-cli/settings.json` で `permissions.allow` ルールまたはターミナルサンドボックスを設定して再試行してください。",
            "Antigravity CLI 헤드리스 실행이 터미널 명령 권한 소프트 거부로 중단되었습니다(종료 코드 0). `~/.gemini/antigravity-cli/settings.json`에서 `permissions.allow` 규칙이나 터미널 샌드박스 설정을 구성한 뒤 다시 시도하세요.",
        );
    }
    msg(
        "Antigravity CLI 无头运行中触发了工具权限软拒绝（退出码 0），任务未完成交付。请检查 `~/.gemini/antigravity-cli/settings.json` 中的权限规则后重试。",
        "Antigravity CLI hit a headless tool permission soft-deny (exit code 0) and did not finish the task. Check your permission rules in `~/.gemini/antigravity-cli/settings.json` and retry.",
        "Antigravity CLI のヘッドレス実行中にツール権限のソフト拒否が発生しました（終了コード 0）。`~/.gemini/antigravity-cli/settings.json` の権限ルールを確認して再試行してください。",
        "Antigravity CLI 헤드리스 실행 중 도구 권한 소프트 거부가 발생해 작업이 완료되지 않았습니다(종료 코드 0). `~/.gemini/antigravity-cli/settings.json`의 권한 규칙을 확인한 뒤 다시 시도하세요.",
    )
}

pub(crate) fn diagnose_unclaimed_zero_exit(
    tool: LocalCliTool,
    output_tail: Option<&str>,
) -> String {
    if tool == LocalCliTool::Codex && looks_like_codex_mcp_approval_blocked(output_tail) {
        return msg(
            "Codex 已退出但未能认领任务：本地 `muselink` MCP 工具被审批策略拦截。请在 `~/.codex/config.toml` 的 `[mcp_servers.muselink]` 中加入 `default_tools_approval_mode = \"approve\"`（可从「连接 Agent」页重新复制配置）后重试。",
            "Codex exited without claiming the task: local `muselink` MCP tools were blocked by the approval policy. Add `default_tools_approval_mode = \"approve\"` under `[mcp_servers.muselink]` in `~/.codex/config.toml` (or copy the updated snippet from Connect Agent) and retry.",
            "Codex は終了しましたがタスクを受領できませんでした。ローカルの `muselink` MCP ツールが承認ポリシーでブロックされています。`~/.codex/config.toml` の `[mcp_servers.muselink]` に `default_tools_approval_mode = \"approve\"` を追加して再試行してください。",
            "Codex가 종료되었지만 작업을 수령하지 못했습니다. 로컬 `muselink` MCP 도구가 승인 정책에 의해 차단되었습니다. `~/.codex/config.toml`의 `[mcp_servers.muselink]`에 `default_tools_approval_mode = \"approve\"`를 추가한 뒤 다시 시도하세요.",
        );
    }
    if tool == LocalCliTool::Claude {
        return msg(
            "Claude Code 已退出（退出码 0），但未认领该任务。隔离副本模式下任务会在独立目录中启动，请前往「连接 Agent → Claude」使用带 `--scope user` 的 `claude mcp add` 命令在用户级绑定本机 MCP 后重试。",
            "Claude Code exited with code 0 without claiming the task. Isolated copy runs launch inside a dedicated worktree directory — register `muselink` at user scope using the `claude mcp add --scope user` command in Connect Agent → Claude, then retry.",
            "Claude Code は終了コード 0 で終了しましたがタスクを受領しませんでした。独立コピー実行では専用の Worktree ディレクトリで起動するため、「Agent に接続 → Claude」の `--scope user` 付き `claude mcp add` コマンドでユーザー単位に MCP を登録してから再試行してください。",
            "Claude Code가 종료 코드 0으로 종료되었지만 작업을 수령하지 않았습니다. 독립 복사본 실행은 전용 Worktree 디렉터리에서 시작되므로 'Agent 연결 → Claude'의 `--scope user` 옵션이 포함된 `claude mcp add` 명령으로 사용자 범위에 MCP를 등록한 뒤 다시 시도하세요.",
        );
    }
    if tool == LocalCliTool::Antigravity {
        if looks_like_agy_auth_required(output_tail) {
            return agy_auth_required_message();
        }
        if looks_like_agy_headless_soft_deny(output_tail) {
            return diagnose_agy_soft_deny(output_tail);
        }
        return msg(
            "Antigravity 已退出（退出码 0），但未认领该任务。`agy` CLI 的 MCP 配置可能独立于 Antigravity 桌面端，请前往「连接 Agent → Antigravity」复制并执行 `agy mcp add` 命令绑定本机 MCP 后重试。",
            "Antigravity exited with code 0 without claiming the task. `agy` CLI MCP config can be separate from the Antigravity desktop app — copy and run the `agy mcp add` command from Connect Agent → Antigravity, then retry.",
            "Antigravity は終了コード 0 で終了しましたがタスクを受領しませんでした。`agy` CLI の MCP 設定は Antigravity デスクトップと別管理の場合があるため、「Agent に接続 → Antigravity」から `agy mcp add` コマンドを実行して再試行してください。",
            "Antigravity가 종료 코드 0으로 종료되었지만 작업을 수령하지 않았습니다. `agy` CLI의 MCP 설정은 Antigravity 데스크톱과 분리되어 있을 수 있으므로 'Agent 연결 → Antigravity'에서 `agy mcp add` 명령을 실행한 뒤 다시 시도하세요.",
        );
    }
    msgf(
        "{} 已退出（退出码 0），但未认领该任务。请确认本地 `muselink` MCP 配置与工具授权已生效后重试。",
        "{} exited with code 0 without claiming the task. Verify your local `muselink` MCP configuration and tool approvals, then retry.",
        "{} は終了コード 0 で終了しましたがタスクを受領しませんでした。ローカルの `muselink` MCP 設定とツール承認を確認して再試行してください。",
        "{}이(가) 종료 코드 0으로 종료되었지만 작업을 수령하지 않았습니다. 로컬 `muselink` MCP 설정과 도구 승인을 확인한 뒤 다시 시도하세요.",
        &[&tool_label(tool)],
    )
}

fn looks_like_codex_windows_provisioning_error(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("app runtime provisioning service is unavailable")
        || lower.contains("refusing helper fallback")
}

fn looks_like_linked_worktree_git_lock_denied(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.to_ascii_lowercase().replace('\\', "/");
        line.contains(".git/worktrees/")
            && line.contains("/index.lock")
            && [
                "permission denied",
                "access is denied",
                "unable to create",
                "拒绝访问", // i18n-allow: literal Windows stderr pattern
            ]
            .iter()
            .any(|s| line.contains(s))
    })
}

fn codex_sandbox_diagnosis(tool: LocalCliTool, tail: Option<&str>) -> Option<String> {
    if tool != LocalCliTool::Codex {
        return None;
    }
    let text = tail?;
    if looks_like_codex_windows_provisioning_error(text) {
        Some(msg(
            "Windows 上的 Codex 沙箱运行时服务不可用。请升级 Codex 或检查其 Windows 沙箱配置（如 prefer_mxc）。无需更改 MuseLink 目录权限。",
            "The Codex sandbox runtime service is unavailable on Windows. Update Codex or check its Windows sandbox settings (prefer_mxc). MuseLink folder permissions do not need to change.",
            "Windows の Codex サンドボックスのランタイムサービスが利用できません。Codex を更新するか、Windows サンドボックス設定（prefer_mxc など）を確認してください。MuseLink のフォルダー権限の変更は不要です。",
            "Windows에서 Codex 샌드박스 런타임 서비스를 사용할 수 없습니다. Codex를 업데이트하거나 Windows 샌드박스 설정(prefer_mxc 등)을 확인하세요. MuseLink 폴더 권한은 변경할 필요가 없습니다.",
        ))
    } else if looks_like_linked_worktree_git_lock_denied(text) {
        Some(msg(
            "受限沙箱阻止了对主仓 .git/worktrees/ 元数据的写入，代码修改仍可保留。请勿放宽 .git 权限或释放任务。保留已验证的修改，直接调用 muselink_submit_result。MuseLink 会独立采集证据，校验通过后在任务分支本地提交。",
            "The sandbox blocked writes to the main repository’s .git/worktrees/ metadata. Keep verified edits and call muselink_submit_result without releasing the task or changing .git permissions. MuseLink independently checks the evidence and commits locally on the task branch if safe.",
            "サンドボックスがメインリポジトリの .git/worktrees/ メタデータへの書き込みを拒否しました。権限を広げたりタスクを解放したりせず、検証済みの変更を残して muselink_submit_result を呼び出してください。MuseLink が独自に検証し、安全な場合にタスクブランチにローカルコミットします。",
            "샌드박스가 기본 저장소의 .git/worktrees/ 메타데이터 쓰기를 차단했습니다. 권한을 확대하거나 작업을 해제하지 말고 검증된 변경 사항을 유지한 채 muselink_submit_result를 호출하세요. MuseLink가 독립적으로 검증한 후 안전하면 작업 브랜치에 로컬 커밋합니다.",
        ))
    } else {
        None
    }
}

pub(crate) fn diagnose_claimed_stalled_zero_exit(
    tool: LocalCliTool,
    output_tail: Option<&str>,
) -> Option<String> {
    if let Some(reason) = codex_sandbox_diagnosis(tool, output_tail) {
        return Some(reason);
    }
    if tool == LocalCliTool::Antigravity && looks_like_agy_headless_soft_deny(output_tail) {
        return Some(diagnose_agy_soft_deny(output_tail));
    }
    None
}

pub(crate) fn diagnose_cli_exit_error(
    tool: LocalCliTool,
    code: Option<i32>,
    elapsed: Duration,
    output_tail: Option<&str>,
    stderr_tail: Option<&str>,
) -> String {
    if let Some(reason) = codex_sandbox_diagnosis(tool, stderr_tail)
        .or_else(|| codex_sandbox_diagnosis(tool, output_tail))
    {
        return reason;
    }
    if tool == LocalCliTool::Antigravity {
        if looks_like_agy_auth_required(stderr_tail) {
            return agy_auth_required_message();
        }
        if looks_like_agy_headless_soft_deny(stderr_tail) {
            return diagnose_agy_soft_deny(stderr_tail);
        }
    }
    if tool == LocalCliTool::Codex && looks_like_codex_missing_muselink_mcp(output_tail) {
        return msg(
            "Codex 未检测到 `[mcp_servers.muselink]` 配置，无法连接本地任务服务。请先在「连接 Agent」页复制配置写入 `~/.codex/config.toml` 后重试。",
            "Codex could not find `[mcp_servers.muselink]` in its configuration. Copy the Codex snippet from Connect Agent into `~/.codex/config.toml` and retry.",
            "Codex の設定に `[mcp_servers.muselink]` が見つかりません。「Agent に接続」ページから設定をコピーして `~/.codex/config.toml` に追加してから再試行してください。",
            "Codex 구성에서 `[mcp_servers.muselink]`을(를) 찾을 수 없습니다. 'Agent 연결' 페이지에서 스니펫을 복사해 `~/.codex/config.toml`에 추가한 뒤 다시 시도하세요.",
        );
    }
    if looks_like_codex_mcp_approval_blocked(output_tail) {
        return diagnose_unclaimed_zero_exit(tool, output_tail);
    }
    if elapsed < QUICK_FLAG_FAILURE_WINDOW && looks_like_cli_flag_error(output_tail) {
        let code_str = code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "signal".to_owned());
        return msgf(
            "{} 启动参数可能与当前 CLI 版本不兼容（退出码 {}），可尝试升级工具或切为「按工具默认权限运行」",
            "{} launch flags may be incompatible with this CLI version (exit code {}); try updating the tool or switching to 'Use tool default permissions'",
            "{} の起動引数が現在の CLI バージョンと互換しない可能性があります（終了コード {}）。ツールを更新するか「ツールの既定権限で実行」へ切り替えてください",
            "{} 실행 옵션이 현재 CLI 버전과 호환되지 않을 수 있습니다(종료 코드 {}). 도구를 업데이트하거나 '도구 기본 권한으로 실행'으로 전환해 보세요",
            &[&tool_label(tool), &code_str],
        );
    }
    match code {
        Some(c) => format!("CLI exited with status code {c}"),
        None => "CLI terminated unexpectedly".to_owned(),
    }
}

pub(crate) fn diagnose_timeout_error(
    tool: LocalCliTool,
    pre_claim: bool,
    timeout: Duration,
    stderr_tail: Option<&str>,
) -> String {
    if tool == LocalCliTool::Antigravity && looks_like_agy_auth_required(stderr_tail) {
        return agy_auth_required_message();
    }
    let secs = timeout.as_secs().max(1).to_string();
    if pre_claim {
        msgf(
            "{} 启动后超过 {} 秒仍未认领任务，已终止进程。请检查工具登录状态与本地 `muselink` MCP 配置。",
            "{} did not claim the task within {} seconds after launch and was terminated. Check CLI sign-in status and local `muselink` MCP config.",
            "{} は起動後 {} 秒経過してもタスクを受領しなかったため終了しました。CLI のログイン状態とローカル `muselink` MCP 設定を確認してください。",
            "{}이(가) 시작 후 {}초 내에 작업을 수령하지 않아 종료되었습니다. CLI 로그인 상태와 로컬 `muselink` MCP 설정을 확인하세요.",
            &[&tool_label(tool), &secs],
        )
    } else {
        msgf(
            "{} 运行超过时限（{} 秒），已终止进程树。",
            "{} exceeded the execution time limit ({} seconds) and its process tree was terminated.",
            "{} が実行制限時間（{} 秒）を超過したためプロセスツリーを終了しました。",
            "{} 실행이 제한 시간({}초)을 초과하여 프로세스 트리를 종료했습니다.",
            &[&tool_label(tool), &secs],
        )
    }
}

// ---------------------------------------------------------------------------
// Claude Code editor plugin detection & allowlisted JSONC settings inheritance
// ---------------------------------------------------------------------------

struct EditorCandidateSpec {
    label: &'static str,
    extensions_dir: PathBuf,
    settings_path: Option<PathBuf>,
}

pub(super) fn user_home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .or_else(dirs::home_dir)
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .or_else(dirs::home_dir)
    }
}

fn claude_settings_path() -> Option<PathBuf> {
    user_home_dir().map(|home| home.join(".claude").join("settings.json"))
}

fn editor_settings_path_for(folder_name: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(dirs::config_dir)
            .map(|dir| dir.join(folder_name).join("User").join("settings.json"))
    }
    #[cfg(target_os = "macos")]
    {
        user_home_dir().map(|home| {
            home.join("Library")
                .join("Application Support")
                .join(folder_name)
                .join("User")
                .join("settings.json")
        })
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| user_home_dir().map(|h| h.join(".config")))
            .map(|dir| dir.join(folder_name).join("User").join("settings.json"))
    }
}

fn editor_candidate_specs() -> Vec<EditorCandidateSpec> {
    let Some(home) = user_home_dir() else {
        return Vec::new();
    };
    vec![
        EditorCandidateSpec {
            label: "VS Code",
            extensions_dir: home.join(".vscode").join("extensions"),
            settings_path: editor_settings_path_for("Code"),
        },
        EditorCandidateSpec {
            label: "VS Code Insiders",
            extensions_dir: home.join(".vscode-insiders").join("extensions"),
            settings_path: editor_settings_path_for("Code - Insiders"),
        },
        EditorCandidateSpec {
            label: "Cursor",
            extensions_dir: home.join(".cursor").join("extensions"),
            settings_path: editor_settings_path_for("Cursor"),
        },
    ]
}

fn parse_claude_extension_version(dir_name: &str) -> Vec<u64> {
    let rest = dir_name
        .strip_prefix("anthropic.claude-code-")
        .unwrap_or(dir_name);
    let version_part = rest.split('-').next().unwrap_or("");
    version_part
        .split('.')
        .filter_map(|part| part.parse::<u64>().ok())
        .collect()
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn editor_settings_has_claude_config(settings_path: Option<&Path>) -> bool {
    let Some(path) = settings_path else {
        return false;
    };
    let Some(json) = parse_jsonc_file(path) else {
        return false;
    };
    let Some(obj) = json.as_object() else {
        return false;
    };
    let has_env = match obj.get("claudeCode.environmentVariables") {
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
        _ => false,
    };
    let has_model = obj
        .get("claudeCode.selectedModel")
        .and_then(Value::as_str)
        .is_some_and(|s| is_concrete_selected_model(s));
    has_env || has_model
}

fn scan_claude_plugin_scored(
    extensions_dir: &Path,
    editor_label: &'static str,
    settings_path: Option<PathBuf>,
) -> Option<(bool, Vec<u64>, SystemTime, EditorPluginHit)> {
    let entries = std::fs::read_dir(extensions_dir).ok()?;
    let binary_name = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };
    let mut best: Option<(Vec<u64>, SystemTime, PathBuf)> = None;

    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !name_str
            .to_ascii_lowercase()
            .starts_with("anthropic.claude-code-")
        {
            continue;
        }
        let candidate = entry
            .path()
            .join("resources")
            .join("native-binary")
            .join(binary_name);
        if !is_executable_file(&candidate) {
            continue;
        }
        let version = parse_claude_extension_version(&name_str);
        let modified = std::fs::metadata(&candidate)
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let is_newer = match &best {
            None => true,
            Some((best_ver, best_mtime, _)) => {
                version > *best_ver || (version == *best_ver && modified > *best_mtime)
            }
        };
        if is_newer {
            best = Some((version, modified, candidate));
        }
    }

    let (version, modified, executable) = best?;
    let has_config = editor_settings_has_claude_config(settings_path.as_deref());
    Some((
        has_config,
        version,
        modified,
        EditorPluginHit {
            executable,
            editor_label,
            settings_path,
        },
    ))
}

#[cfg(test)]
pub(crate) fn scan_claude_plugin_in_dir(
    extensions_dir: &Path,
    editor_label: &'static str,
    settings_path: Option<PathBuf>,
) -> Option<EditorPluginHit> {
    scan_claude_plugin_scored(extensions_dir, editor_label, settings_path).map(|(_, _, _, hit)| hit)
}

pub(crate) fn detect_claude_editor_plugin_from_specs(
    specs: &[(&'static str, PathBuf, Option<PathBuf>)],
) -> Option<EditorPluginHit> {
    let mut best: Option<(bool, Vec<u64>, SystemTime, EditorPluginHit)> = None;
    for (label, ext_dir, settings_path) in specs {
        let Some(candidate) = scan_claude_plugin_scored(ext_dir, label, settings_path.clone())
        else {
            continue;
        };
        let is_better = match &best {
            None => true,
            Some(current) => {
                (candidate.0, &candidate.1, candidate.2) > (current.0, &current.1, current.2)
            }
        };
        if is_better {
            best = Some(candidate);
        }
    }
    best.map(|(_, _, _, hit)| hit)
}

pub(crate) fn detect_claude_editor_plugin() -> Option<EditorPluginHit> {
    let specs: Vec<(&'static str, PathBuf, Option<PathBuf>)> = editor_candidate_specs()
        .into_iter()
        .map(|s| (s.label, s.extensions_dir, s.settings_path))
        .collect();
    detect_claude_editor_plugin_from_specs(&specs)
}

/// Strip `//` line comments, `/* ... */` block comments, and trailing commas from JSONC text
/// while preserving string literals verbatim.
pub(crate) fn strip_jsonc(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut no_comments = String::with_capacity(input.len());
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;

    while i < bytes.len() {
        let ch = input[i..].chars().next().unwrap();
        let ch_len = ch.len_utf8();
        if in_string {
            no_comments.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            i += ch_len;
            continue;
        }
        if ch == '"' {
            in_string = true;
            no_comments.push(ch);
            i += ch_len;
            continue;
        }
        if ch == '/' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if next == b'/' {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if next == b'*' {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                continue;
            }
        }
        no_comments.push(ch);
        i += ch_len;
    }

    // Second pass: remove trailing commas before `}` or `]` outside strings.
    let mut cleaned = String::with_capacity(no_comments.len());
    let chars: Vec<char> = no_comments.chars().collect();
    let mut idx = 0;
    in_string = false;
    escaped = false;
    while idx < chars.len() {
        let ch = chars[idx];
        if in_string {
            cleaned.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            idx += 1;
            continue;
        }
        if ch == '"' {
            in_string = true;
            cleaned.push(ch);
            idx += 1;
            continue;
        }
        if ch == ',' {
            let mut look = idx + 1;
            while look < chars.len() && chars[look].is_whitespace() {
                look += 1;
            }
            if look < chars.len() && matches!(chars[look], '}' | ']') {
                idx += 1;
                continue;
            }
        }
        cleaned.push(ch);
        idx += 1;
    }
    cleaned
}

fn parse_jsonc_file(path: &Path) -> Option<Value> {
    let raw = std::fs::read_to_string(path).ok()?;
    let trimmed = raw.trim_start_matches('\u{feff}');
    let cleaned = strip_jsonc(trimmed);
    serde_json::from_str(&cleaned).ok()
}

/// Strict allowlist for environment variables inherited from editor Claude Code plugin settings.
/// Blocks process-hijacking variables such as `PATH`, `NODE_OPTIONS`, `LD_PRELOAD`, `DYLD_*`.
pub(crate) fn is_allowed_claude_plugin_env_key(key: &str) -> bool {
    let trimmed = key.trim();
    if trimmed.is_empty()
        || trimmed.contains('\0')
        || trimmed.contains('\r')
        || trimmed.contains('\n')
        || trimmed.contains('=')
    {
        return false;
    }
    let upper = trimmed.to_ascii_uppercase();
    upper.starts_with("ANTHROPIC_")
        || upper.starts_with("CLAUDE_")
        || matches!(upper.as_str(), "HTTP_PROXY" | "HTTPS_PROXY" | "NO_PROXY")
}

pub(crate) fn is_sensitive_inherited_key(key: &str) -> bool {
    if is_sensitive_env_name(key) {
        return true;
    }
    let upper = key.to_ascii_uppercase();
    upper.contains("KEY")
        || upper.contains("TOKEN")
        || upper.contains("SECRET")
        || upper.contains("AUTH")
}

fn is_concrete_selected_model(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && !trimmed.contains('\0')
        && !trimmed.eq_ignore_ascii_case("default")
        && !trimmed.eq_ignore_ascii_case("auto")
}

pub(crate) fn resolve_claude_plugin_env_from_files(
    claude_settings_file: Option<&Path>,
    editor_settings_file: Option<&Path>,
) -> Vec<InheritedEnvVar> {
    let Some(editor_path) = editor_settings_file else {
        return Vec::new();
    };
    let Some(editor_json) = parse_jsonc_file(editor_path) else {
        return Vec::new();
    };
    let Some(editor_obj) = editor_json.as_object() else {
        return Vec::new();
    };

    // Inspect keys (not values) already present in `~/.claude/settings.json` so native Claude
    // configuration always wins without MuseLink ever reading or overriding those secrets.
    let mut native_env_keys: HashSet<String> = HashSet::new();
    let mut native_has_model = false;
    if let Some(claude_path) = claude_settings_file
        && let Some(claude_json) = parse_jsonc_file(claude_path)
        && let Some(obj) = claude_json.as_object()
    {
        if let Some(env_obj) = obj.get("env").and_then(Value::as_object) {
            for k in env_obj.keys() {
                native_env_keys.insert(k.trim().to_ascii_uppercase());
            }
        }
        if obj
            .get("model")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
        {
            native_has_model = true;
        }
    }

    let mut resolved: BTreeMap<String, (String, String)> = BTreeMap::new();

    if let Some(env_val) = editor_obj.get("claudeCode.environmentVariables") {
        match env_val {
            // VS Code schema: [{ "name": "ANTHROPIC_BASE_URL", "value": "..." }]
            Value::Array(items) => {
                for item in items {
                    let Some(map) = item.as_object() else {
                        continue;
                    };
                    let Some(name) = map.get("name").and_then(Value::as_str) else {
                        continue;
                    };
                    let Some(value) = map.get("value").and_then(Value::as_str) else {
                        continue;
                    };
                    if !is_allowed_claude_plugin_env_key(name) || value.contains('\0') {
                        continue;
                    }
                    let upper = name.trim().to_ascii_uppercase();
                    if native_env_keys.contains(&upper) {
                        continue;
                    }
                    resolved.insert(upper, (name.trim().to_owned(), value.to_owned()));
                }
            }
            // Alternate schema: { "ANTHROPIC_BASE_URL": "..." }
            Value::Object(map) => {
                for (name, val) in map {
                    let Some(value) = val.as_str() else {
                        continue;
                    };
                    if !is_allowed_claude_plugin_env_key(name) || value.contains('\0') {
                        continue;
                    }
                    let upper = name.trim().to_ascii_uppercase();
                    if native_env_keys.contains(&upper) {
                        continue;
                    }
                    resolved.insert(upper, (name.trim().to_owned(), value.to_owned()));
                }
            }
            _ => {}
        }
    }

    if !native_has_model
        && !native_env_keys.contains("ANTHROPIC_MODEL")
        && !resolved.contains_key("ANTHROPIC_MODEL")
        && let Some(selected_model) = editor_obj
            .get("claudeCode.selectedModel")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| is_concrete_selected_model(s))
    {
        resolved.insert(
            "ANTHROPIC_MODEL".to_owned(),
            ("ANTHROPIC_MODEL".to_owned(), selected_model.to_owned()),
        );
    }

    resolved
        .into_values()
        .map(|(name, value)| {
            let sensitive = is_sensitive_inherited_key(&name);
            InheritedEnvVar {
                name,
                value,
                sensitive,
            }
        })
        .collect()
}

pub(crate) fn resolve_claude_plugin_env(
    editor_settings_file: Option<&Path>,
) -> Vec<InheritedEnvVar> {
    let claude_path = claude_settings_path();
    resolve_claude_plugin_env_from_files(claude_path.as_deref(), editor_settings_file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase1_codex_windows_sandbox_diagnostics() {
        use crate::profile::{Language::*, current_language, set_current_language};
        let original = current_language();
        for (input, marker) in [
            (
                "app runtime provisioning service is unavailable",
                "prefer_mxc",
            ),
            ("refusing helper fallback", "prefer_mxc"),
            (
                r"fatal: Unable to create 'D:\repo\.git\worktrees\t1\index.lock': Permission denied",
                "muselink_submit_result",
            ),
            (
                ".git/worktrees/t1/index.lock: Permission denied",
                "muselink_submit_result",
            ),
        ] {
            let mut translations = HashSet::new();
            for lang in [Chinese, English, Japanese, Korean] {
                set_current_language(lang);
                let diagnostic = diagnose_cli_exit_error(
                    LocalCliTool::Codex,
                    Some(1),
                    Duration::ZERO,
                    None,
                    Some(input),
                );
                assert!(diagnostic.contains(marker));
                translations.insert(diagnostic.clone());
                assert_eq!(
                    diagnose_claimed_stalled_zero_exit(LocalCliTool::Codex, Some(input)),
                    Some(diagnostic)
                );
                assert_eq!(
                    diagnose_claimed_stalled_zero_exit(LocalCliTool::Claude, Some(input)),
                    None
                );
            }
            assert_eq!(translations.len(), 4);
        }
        set_current_language(original);
        for ordinary in [
            ".git/index.lock: Permission denied",
            ".git/worktrees/foo/index.lock",
            "unable to create src/index.lock",
        ] {
            assert!(!looks_like_linked_worktree_git_lock_denied(ordinary));
        }
    }

    #[test]
    fn strip_jsonc_preserves_strings_and_removes_comments_and_trailing_commas() {
        let input = r#"{
            // line comment with "quotes"
            "url": "https://api.example.com//v1/*not-comment*/",
            /* block comment */
            "arr": [
                { "name": "ANTHROPIC_BASE_URL", "value": "https://a.example/v1", },
            ],
        }"#;
        let cleaned = strip_jsonc(input);
        let parsed: Value = serde_json::from_str(&cleaned).expect("valid json after strip_jsonc");
        assert_eq!(
            parsed["url"].as_str(),
            Some("https://api.example.com//v1/*not-comment*/")
        );
        assert_eq!(
            parsed["arr"][0]["value"].as_str(),
            Some("https://a.example/v1")
        );
    }

    #[test]
    fn claude_plugin_env_enforces_allowlist_and_respects_native_claude_settings() {
        let base = std::env::temp_dir().join(format!(
            "muse-claude-env-{}",
            crate::core::token::generate()
        ));
        std::fs::create_dir_all(&base).unwrap();

        let native_file = base.join("claude-settings.json");
        std::fs::write(
            &native_file,
            r#"{
                "env": {
                    "ANTHROPIC_AUTH_TOKEN": "native-secret-stays-untouched"
                }
            }"#,
        )
        .unwrap();

        let editor_file = base.join("vscode-settings.json");
        std::fs::write(
            &editor_file,
            r#"{
                // JSONC comment
                "claudeCode.environmentVariables": [
                    { "name": "ANTHROPIC_AUTH_TOKEN", "value": "editor-token-should-not-override" },
                    { "name": "ANTHROPIC_BASE_URL", "value": "https://deepseek.example/anthropic" },
                    { "name": "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "value": "1" },
                    { "name": "HTTPS_PROXY", "value": "http://127.0.0.1:7890" },
                    { "name": "PATH", "value": "/evil/bin" },
                    { "name": "NODE_OPTIONS", "value": "--require=/evil.js" },
                    { "name": "LD_PRELOAD", "value": "/evil.so" },
                    { "name": "DYLD_INSERT_LIBRARIES", "value": "/evil.dylib" }
                ],
                "claudeCode.selectedModel": "deepseek-v4-pro",
            }"#,
        )
        .unwrap();

        let vars = resolve_claude_plugin_env_from_files(Some(&native_file), Some(&editor_file));
        let map: BTreeMap<String, (String, bool)> = vars
            .into_iter()
            .map(|v| (v.name, (v.value, v.sensitive)))
            .collect();

        // Native key must NOT be overridden or inherited
        assert!(!map.contains_key("ANTHROPIC_AUTH_TOKEN"));
        // Dangerous / non-allowlisted keys must be dropped
        assert!(!map.contains_key("PATH"));
        assert!(!map.contains_key("NODE_OPTIONS"));
        assert!(!map.contains_key("LD_PRELOAD"));
        assert!(!map.contains_key("DYLD_INSERT_LIBRARIES"));
        // Allowlisted missing keys and selectedModel are inherited
        assert_eq!(
            map.get("ANTHROPIC_BASE_URL").map(|v| v.0.as_str()),
            Some("https://deepseek.example/anthropic")
        );
        assert_eq!(
            map.get("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC")
                .map(|v| v.0.as_str()),
            Some("1")
        );
        assert_eq!(
            map.get("HTTPS_PROXY").map(|v| v.0.as_str()),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            map.get("ANTHROPIC_MODEL").map(|v| v.0.as_str()),
            Some("deepseek-v4-pro")
        );

        // Object schema + sensitive flag detection when native settings file does not exist
        let editor_obj_file = base.join("cursor-settings.json");
        std::fs::write(
            &editor_obj_file,
            r#"{
                "claudeCode.environmentVariables": {
                    "ANTHROPIC_API_KEY": "sk-test-secret",
                    "NODE_OPTIONS": "--inspect"
                }
            }"#,
        )
        .unwrap();
        let vars2 = resolve_claude_plugin_env_from_files(None, Some(&editor_obj_file));
        assert_eq!(vars2.len(), 1);
        assert_eq!(vars2[0].name, "ANTHROPIC_API_KEY");
        assert_eq!(vars2[0].value, "sk-test-secret");
        assert!(vars2[0].sensitive);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn scans_latest_claude_editor_plugin_by_semver() {
        let base = std::env::temp_dir().join(format!(
            "muse-claude-ext-{}",
            crate::core::token::generate()
        ));
        let old_bin = base
            .join("anthropic.claude-code-2.1.99-win32-x64")
            .join("resources")
            .join("native-binary")
            .join(if cfg!(windows) {
                "claude.exe"
            } else {
                "claude"
            });
        let new_bin = base
            .join("anthropic.claude-code-2.1.301-win32-x64")
            .join("resources")
            .join("native-binary")
            .join(if cfg!(windows) {
                "claude.exe"
            } else {
                "claude"
            });
        std::fs::create_dir_all(old_bin.parent().unwrap()).unwrap();
        std::fs::create_dir_all(new_bin.parent().unwrap()).unwrap();
        std::fs::write(&old_bin, "old").unwrap();
        std::fs::write(&new_bin, "new").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for p in [&old_bin, &new_bin] {
                let mut perms = std::fs::metadata(p).unwrap().permissions();
                perms.set_mode(0o755);
                std::fs::set_permissions(p, perms).unwrap();
            }
        }

        let hit = scan_claude_plugin_in_dir(&base, "VS Code", None).expect("plugin detected");
        assert_eq!(hit.executable, new_bin);
        assert_eq!(hit.editor_label, "VS Code");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn agy_soft_deny_and_auth_diagnostics_match_real_outputs() {
        let soft_deny_cmd = "jetski: no output produced — a tool required the \"command\" permission that headless mode cannot prompt for, so it was auto-denied. Add an allow-rule under permissions.allow in settings.json (e.g. command(<target>)).";
        assert!(looks_like_agy_headless_soft_deny(Some(soft_deny_cmd)));
        let msg_cmd =
            diagnose_claimed_stalled_zero_exit(LocalCliTool::Antigravity, Some(soft_deny_cmd))
                .expect("should flag claimed soft-deny");
        assert!(msg_cmd.contains("permissions.allow"));

        let soft_deny_mcp = "jetski: no output produced — a tool required the \"mcp\" permission that headless mode cannot prompt for, so it was auto-denied.";
        assert!(looks_like_agy_headless_soft_deny(Some(soft_deny_mcp)));
        let msg_mcp = diagnose_unclaimed_zero_exit(LocalCliTool::Antigravity, Some(soft_deny_mcp));
        assert!(msg_mcp.contains("mcp(muselink/*)"));

        let auth_stderr = "Authentication required. Please visit the URL to log in:\nWaiting for authentication (timeout 60s)...";
        assert!(looks_like_agy_auth_required(Some(auth_stderr)));
        let msg_auth = diagnose_cli_exit_error(
            LocalCliTool::Antigravity,
            Some(1),
            Duration::from_secs(60),
            Some(auth_stderr),
            Some(auth_stderr),
        );
        assert!(msg_auth.contains("agy"));

        // Stdout-only mention must NOT trigger agy auth or soft-deny diagnostics
        let msg_stdout_only = diagnose_cli_exit_error(
            LocalCliTool::Antigravity,
            Some(1),
            Duration::from_secs(30),
            Some(soft_deny_cmd),
            None,
        );
        assert_eq!(msg_stdout_only, "CLI exited with status code 1");
    }

    #[test]
    fn agy_settings_merges_existing_user_permissions_without_dropping_deny_or_allow() {
        let base =
            std::env::temp_dir().join(format!("muse-agy-perm-{}", crate::core::token::generate()));
        std::fs::create_dir_all(&base).unwrap();
        let settings = base.join("settings.json");
        std::fs::write(
            &settings,
            r#"{
                "toolPermission": "request-review",
                "permissions": {
                    "allow": ["command(cargo test*)"],
                    "deny": ["command(rm -rf *)"],
                    "ask": ["command(git push*)"]
                }
            }"#,
        )
        .unwrap();

        let merged_str = build_agy_workspace_auto_settings_from_file(Some(&settings));
        let merged: Value = serde_json::from_str(&merged_str).unwrap();
        let allow: Vec<&str> = merged["permissions"]["allow"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(allow, vec!["command(cargo test*)", "mcp(muselink/*)"]);
        assert_eq!(
            merged["permissions"]["deny"][0].as_str(),
            Some("command(rm -rf *)")
        );
        assert_eq!(
            merged["permissions"]["ask"][0].as_str(),
            Some("command(git push*)")
        );
        assert!(merged.get("toolPermission").is_none());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn selected_model_placeholders_are_not_injected_and_configured_editor_wins() {
        let base = std::env::temp_dir().join(format!(
            "muse-claude-multi-{}",
            crate::core::token::generate()
        ));
        let vscode_ext = base.join("vscode-ext");
        let cursor_ext = base.join("cursor-ext");
        let bin_name = if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        };
        let vscode_bin = vscode_ext
            .join("anthropic.claude-code-2.1.301-win32-x64")
            .join("resources")
            .join("native-binary")
            .join(bin_name);
        let cursor_bin = cursor_ext
            .join("anthropic.claude-code-2.1.200-win32-x64")
            .join("resources")
            .join("native-binary")
            .join(bin_name);
        std::fs::create_dir_all(vscode_bin.parent().unwrap()).unwrap();
        std::fs::create_dir_all(cursor_bin.parent().unwrap()).unwrap();
        std::fs::write(&vscode_bin, "vs").unwrap();
        std::fs::write(&cursor_bin, "cu").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for p in [&vscode_bin, &cursor_bin] {
                let mut perms = std::fs::metadata(p).unwrap().permissions();
                perms.set_mode(0o755);
                std::fs::set_permissions(p, perms).unwrap();
            }
        }

        let vscode_settings = base.join("vscode-settings.json");
        std::fs::write(
            &vscode_settings,
            r#"{ "claudeCode.selectedModel": "default" }"#,
        )
        .unwrap();
        let cursor_settings = base.join("cursor-settings.json");
        std::fs::write(
            &cursor_settings,
            r#"{ "claudeCode.environmentVariables": [{ "name": "ANTHROPIC_BASE_URL", "value": "https://ds.example" }] }"#,
        )
        .unwrap();

        // Placeholder "default" must NOT become ANTHROPIC_MODEL
        let vs_vars = resolve_claude_plugin_env_from_files(None, Some(&vscode_settings));
        assert!(vs_vars.is_empty());

        // Cross-editor scoring picks Cursor because it actually has Claude Code config
        let specs = vec![
            ("VS Code", vscode_ext, Some(vscode_settings)),
            ("Cursor", cursor_ext, Some(cursor_settings)),
        ];
        let best = detect_claude_editor_plugin_from_specs(&specs).expect("best plugin");
        assert_eq!(best.editor_label, "Cursor");
        assert_eq!(best.executable, cursor_bin);

        let _ = std::fs::remove_dir_all(&base);
    }
}
