//! 本机 CLI Agent（Claude Code / Codex / Antigravity）检测与受控子进程托管引擎。
//! - 跨平台检测 PATH、常见用户目录与编辑器扩展目录中的 `claude` / `codex` / `agy` 可执行文件（带缓存，避免频繁磁盘探针）。
//! - 通过 stdin 传递精简提货单，避免 Windows `cmd.exe` 多行转义问题与命令行参数泄露。
//! - Windows 使用 `ChildJob`（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` + `CREATE_NO_WINDOW`），
//!   Unix 使用独立进程组（`setsid` / `killpg`），保证超时、取消、换人、暂停或更新前挂起时干净回收整棵子进程树。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::oneshot;

use crate::profile::{msg, msgf};

use super::access::is_network_path;
use super::audit::{now_iso, sanitize_diagnostic_text};
use super::cli_adapters;
use super::cli_model::{self, Execution, Selection};
type Ledger = std::sync::Weak<super::agent_tasks::AgentTaskRuntime>;

const MAX_OUTPUT_TAIL_BYTES: usize = 8 * 1024;
const MAX_PROBE_OUTPUT_BYTES: usize = 16 * 1024;
const MAX_RETAINED_RUNS: usize = 32;
pub(crate) const MAX_CONCURRENT_AUTO_RUNS: usize = 2;
const MAX_AUTO_PREFLIGHT_RETRIES: u32 = 3;
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const OUTPUT_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);
const VERIFYING_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(3);
const AUTH_AUTO_DISPATCH_COOLDOWN: Duration = Duration::from_secs(60);
#[cfg(test)]
pub(crate) const DEFAULT_CLI_RUN_TIMEOUT: Duration = Duration::from_secs(1800);
pub(crate) const DEFAULT_PRE_CLAIM_TIMEOUT: Duration = Duration::from_secs(180);

pub(crate) use cli_adapters::{diagnose_claimed_stalled_zero_exit, diagnose_unclaimed_zero_exit};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliPermissionMode {
    #[default]
    WorkspaceAuto,
    ToolDefault,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalCliTool {
    Claude,
    Codex,
    Antigravity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetWorker {
    Claude,
    Codex,
    Antigravity,
    Cursor,
    Omp,
    Opencode,
    Windsurf,
    Cline,
    Workbuddy,
    Codebuddy,
    Dsh,
}

impl From<LocalCliTool> for TargetWorker {
    fn from(tool: LocalCliTool) -> Self {
        match tool {
            LocalCliTool::Claude => Self::Claude,
            LocalCliTool::Codex => Self::Codex,
            LocalCliTool::Antigravity => Self::Antigravity,
        }
    }
}

impl TargetWorker {
    pub fn as_managed_cli(self) -> Option<LocalCliTool> {
        match self {
            Self::Claude => Some(LocalCliTool::Claude),
            Self::Codex => Some(LocalCliTool::Codex),
            Self::Antigravity => Some(LocalCliTool::Antigravity),
            Self::Cursor
            | Self::Omp
            | Self::Opencode
            | Self::Windsurf
            | Self::Cline
            | Self::Workbuddy
            | Self::Codebuddy
            | Self::Dsh => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
            Self::Cursor => "cursor",
            Self::Omp => "omp",
            Self::Opencode => "opencode",
            Self::Windsurf => "windsurf",
            Self::Cline => "cline",
            Self::Workbuddy => "workbuddy",
            Self::Codebuddy => "codebuddy",
            Self::Dsh => "dsh",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => LocalCliTool::Claude.label(),
            Self::Codex => LocalCliTool::Codex.label(),
            Self::Antigravity => LocalCliTool::Antigravity.label(),
            Self::Cursor => "Cursor",
            Self::Omp => "omp",
            Self::Opencode => "OpenCode",
            Self::Windsurf => "Windsurf",
            Self::Cline => "Cline",
            Self::Workbuddy => "WorkBuddy",
            Self::Codebuddy => "CodeBuddy",
            Self::Dsh => "DeepSeek Harness",
        }
    }
}

pub(crate) fn parse_target_worker(raw: &str) -> Result<TargetWorker, String> {
    let value = raw.trim();
    if value.is_empty() {
        return Err("target_worker must not be empty".into());
    }
    if value.len() > 32 || raw.chars().any(char::is_control) {
        return Err("invalid target_worker".into());
    }
    let normalized = value
        .split_ascii_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase();
    match normalized.as_str() {
        "claude" | "claude_code" | "claude-code" => Ok(TargetWorker::Claude),
        "codex" | "openai-codex" | "openai_codex" | "codex-cli" | "codex_cli" => {
            Ok(TargetWorker::Codex)
        }
        "antigravity" | "agy" | "antigravity-cli" | "antigravity_cli" => {
            Ok(TargetWorker::Antigravity)
        }
        "cursor" | "cursor-ide" | "cursor_ide" | "cursor-agent" | "cursor_agent" => {
            Ok(TargetWorker::Cursor)
        }
        "omp" | "oh-my-pi" | "oh_my_pi" | "omp-cli" | "omp_cli" => Ok(TargetWorker::Omp),
        "opencode" | "open-code" | "open_code" | "opencode-cli" | "opencode_cli" => {
            Ok(TargetWorker::Opencode)
        }
        "windsurf" | "windsurf-ide" | "windsurf_ide" => Ok(TargetWorker::Windsurf),
        "cline" | "roo-cline" | "roo_cline" | "roo-code" | "roo_code" => Ok(TargetWorker::Cline),
        "workbuddy" | "work-buddy" | "work_buddy" | "workbuddy-desktop" | "workbuddy_desktop" => {
            Ok(TargetWorker::Workbuddy)
        }
        "codebuddy" | "code-buddy" | "code_buddy" | "codebuddy-ide" | "codebuddy_ide" => {
            Ok(TargetWorker::Codebuddy)
        }
        "dsh" | "deepseek-harness" | "deepseek_harness" | "dsh-cli" | "dsh_cli" => {
            Ok(TargetWorker::Dsh)
        }
        _ => Err("unsupported target_worker".into()),
    }
}

fn is_version_token(s: &str) -> bool {
    if s.is_empty() || s.len() > 32 {
        return false;
    }
    let rest = s.strip_prefix('v').unwrap_or(s);
    let (core, suffix) = match rest.find(['-', '+']) {
        Some(pos) => (&rest[..pos], Some(&rest[pos..])),
        None => (rest, None),
    };
    if core.is_empty()
        || !core
            .split('.')
            .all(|seg| !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    match suffix {
        None => true,
        Some(ext) => {
            let tail = &ext[1..];
            !tail.is_empty()
                && tail
                    .split(['.', '-', '+'])
                    .all(|seg| !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_alphanumeric()))
        }
    }
}

fn known_mcp_client_base(lower: &str) -> Option<TargetWorker> {
    if let Ok(exact) = parse_target_worker(lower) {
        return Some(exact);
    }
    match lower {
        "claude-desktop" | "claude_desktop" | "claude-code-mcp" | "claude_code_mcp"
        | "claude-mcp" | "claude_mcp" => Some(TargetWorker::Claude),
        "codex-mcp-client" | "codex_mcp_client" | "codex-desktop" | "codex_desktop"
        | "openai-codex-mcp" => Some(TargetWorker::Codex),
        "antigravity-ide"
        | "antigravity_ide"
        | "antigravity-desktop"
        | "antigravity_desktop"
        | "agy-ide"
        | "agy_ide"
        | "agy-desktop"
        | "agy_desktop" => Some(TargetWorker::Antigravity),
        "cursor-vscode" | "cursor_vscode" | "cursor-desktop" | "cursor_desktop" | "cursor-mcp"
        | "cursor_mcp" => Some(TargetWorker::Cursor),
        "omp-mcp" | "omp_mcp" | "oh-my-pi-mcp" => Some(TargetWorker::Omp),
        "opencode-desktop" | "opencode_desktop" | "opencode-mcp" | "opencode_mcp" => {
            Some(TargetWorker::Opencode)
        }
        "windsurf-vscode" | "windsurf_vscode" | "windsurf-desktop" | "windsurf_desktop"
        | "windsurf-mcp" | "windsurf_mcp" => Some(TargetWorker::Windsurf),
        "cline-vscode" | "cline_vscode" | "cline-mcp" | "cline_mcp" => Some(TargetWorker::Cline),
        "workbuddy-mcp"
        | "workbuddy_mcp"
        | "workbuddy-mcp-client"
        | "workbuddy_mcp_client"
        | "workbuddy-client"
        | "workbuddy_client"
        | "workbuddy-agent"
        | "workbuddy_agent"
        | "workbuddy connector"
        | "workbuddy-connector"
        | "workbuddy_connector"
        | "workbuddy-daemon"
        | "workbuddy_daemon"
        | "workbuddy-acp-client"
        | "workbuddy_acp_client" => Some(TargetWorker::Workbuddy),
        "codebuddy-mcp"
        | "codebuddy_mcp"
        | "codebuddy-mcp-client"
        | "codebuddy_mcp_client"
        | "codebuddy-code"
        | "codebuddy_code"
        | "codebuddy connector"
        | "codebuddy-connector"
        | "codebuddy_connector"
        | "codebuddy-vscode"
        | "codebuddy_vscode"
        | "codebuddy-desktop"
        | "codebuddy_desktop" => Some(TargetWorker::Codebuddy),
        "dsh-mcp"
        | "dsh_mcp"
        | "dsh-mcp-client"
        | "dsh_mcp_client"
        | "deepseek-harness-mcp"
        | "deepseek_harness_mcp"
        | "deepseek-harness-mcp-client"
        | "deepseek_harness_mcp_client" => Some(TargetWorker::Dsh),
        _ => None,
    }
}

/// 严格推断 MCP `clientInfo.name` 对应的 `TargetWorker`：仅接受已知别名、已知官方客户端标识，
/// 或前述标识后接版本后缀（如 `cursor/0.49.0`、`cursor v1.2`、`omp-19.8.11`），拒绝任意自由后缀。
pub(crate) fn infer_mcp_client_target_worker(client_name: &str) -> Option<TargetWorker> {
    let trimmed = client_name.trim();
    if trimmed.is_empty() || trimmed.len() > 64 || client_name.chars().any(char::is_control) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(exact) = known_mcp_client_base(&lower) {
        return Some(exact);
    }
    for (idx, ch) in lower.char_indices() {
        if !matches!(ch, '/' | ' ' | '-' | '_') {
            continue;
        }
        let base = &lower[..idx];
        let suffix = &lower[idx + ch.len_utf8()..];
        if is_version_token(suffix)
            && let Some(target) = known_mcp_client_base(base)
        {
            return Some(target);
        }
    }
    None
}

impl LocalCliTool {
    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
        }
    }

    pub fn from_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "antigravity" | "agy" => Some(Self::Antigravity),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        cli_adapters::tool_label(self)
    }
    fn candidate_names(self) -> &'static [&'static str] {
        cli_adapters::candidate_names(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectedCliSource {
    Auto,
    EditorPlugin,
    DesktopApp,
    Custom,
    None,
}

#[derive(Debug, Clone, Serialize)]
pub struct DetectedCliTool {
    pub tool: LocalCliTool,
    pub label: &'static str,
    pub available: bool,
    pub source: DetectedCliSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub executable: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_path_error: Option<String>,
    #[serde(skip)]
    pub(crate) editor_settings_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CliRunView {
    pub task_id: String,
    pub tool: LocalCliTool,
    pub state: &'static str,
    pub started_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_tail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CliRunnerSnapshot {
    pub allowed_auto_tools: Vec<LocalCliTool>,
    pub detected_tools: Vec<DetectedCliTool>,
    pub auto_run_enabled: bool,
    pub auto_run_tool: Option<LocalCliTool>,
    pub permission_mode: CliPermissionMode,
    pub runs: Vec<CliRunView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CliInvocation {
    pub program: PathBuf,
    pub args: Vec<String>,
    #[cfg(windows)]
    pub raw_cmd_tail: Option<String>,
}

#[cfg(windows)]
fn contains_unsafe_batch_path_chars(raw: &str) -> bool {
    raw.chars().any(|c| {
        matches!(
            c,
            '"' | '&' | '|' | '<' | '>' | '^' | '%' | '!' | '\r' | '\n'
        )
    })
}

#[cfg(windows)]
fn format_windows_cmd_arg(arg: &str) -> String {
    if arg.is_empty() {
        return "\"\"".to_owned();
    }
    let has_quote = arg.contains('"');
    let needs_quote = arg.chars().any(|c| {
        c.is_whitespace()
            || matches!(
                c,
                '=' | ';' | ',' | '&' | '|' | '<' | '>' | '(' | ')' | '^' | '%' | '!'
            )
    });
    if !has_quote && !needs_quote {
        return arg.to_owned();
    }
    if has_quote {
        let escaped = arg.replace('"', "\\\"");
        let has_cmd_meta = arg.chars().any(|c| {
            c.is_whitespace() || matches!(c, '&' | '|' | '<' | '>' | '(' | ')' | '^' | '%' | '!')
        });
        if has_cmd_meta {
            return format!("\"{escaped}\"");
        }
        return escaped;
    }
    format!("\"{arg}\"")
}

#[cfg(windows)]
fn build_windows_batch_raw_tail(executable: &Path, tool_args: &[String]) -> String {
    let mut parts = Vec::with_capacity(1 + tool_args.len());
    parts.push(format!("\"{}\"", executable.to_string_lossy()));
    for arg in tool_args {
        parts.push(format_windows_cmd_arg(arg));
    }
    format!("\"{}\"", parts.join(" "))
}

fn apply_invocation_to_command(cmd: &mut tokio::process::Command, invocation: &CliInvocation) {
    #[cfg(windows)]
    if let Some(ref raw_tail) = invocation.raw_cmd_tail {
        cmd.arg("/D").arg("/S").arg("/C").raw_arg(raw_tail);
        return;
    }
    cmd.args(&invocation.args);
}

fn wrap_invocation(executable: &Path, tool_args: Vec<String>) -> CliInvocation {
    #[cfg(windows)]
    {
        let is_batch = executable
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"));
        if is_batch {
            let cmd = std::env::var_os("ComSpec")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("cmd.exe"));
            let raw_tail = build_windows_batch_raw_tail(executable, &tool_args);
            let mut args = vec![
                "/D".into(),
                "/S".into(),
                "/C".into(),
                executable.to_string_lossy().into(),
            ];
            args.extend(tool_args);
            return CliInvocation {
                program: cmd,
                args,
                raw_cmd_tail: Some(raw_tail),
            };
        }
    }

    CliInvocation {
        program: executable.to_path_buf(),
        args: tool_args,
        #[cfg(windows)]
        raw_cmd_tail: None,
    }
}

#[cfg(test)]
pub(crate) fn build_cli_invocation(
    tool: LocalCliTool,
    executable: &Path,
    permission_mode: CliPermissionMode,
) -> CliInvocation {
    build_cli_invocation_with_timeout(tool, executable, permission_mode, DEFAULT_CLI_RUN_TIMEOUT)
}

#[cfg(test)]
pub(crate) fn build_cli_invocation_with_timeout(
    tool: LocalCliTool,
    executable: &Path,
    permission_mode: CliPermissionMode,
    run_timeout: Duration,
) -> CliInvocation {
    let tool_args = cli_adapters::build_tool_args(tool, permission_mode, run_timeout);
    wrap_invocation(executable, tool_args)
}

fn managed_invocation(
    tool: LocalCliTool,
    executable: &Path,
    mode: CliPermissionMode,
    timeout: Duration,
    model: Option<&str>,
    effort: Option<&str>,
) -> CliInvocation {
    let mut args = cli_adapters::build_tool_args(tool, mode, timeout);
    if tool == LocalCliTool::Claude {
        args.extend(["--output-format".into(), "json".into()]);
    }
    let insert_pos = |args: &[String]| {
        if tool == LocalCliTool::Codex {
            args.len().saturating_sub(1)
        } else {
            args.len()
        }
    };
    if let Some(name) = model {
        // Keep the Codex stdin sentinel last, before any Windows batch quoting.
        let pos = insert_pos(&args);
        args.splice(pos..pos, ["--model".into(), name.into()]);
    }
    if let Some(level) = effort {
        let pos = insert_pos(&args);
        match tool {
            LocalCliTool::Codex => {
                args.splice(
                    pos..pos,
                    ["-c".into(), format!("model_reasoning_effort={level}")],
                );
            }
            LocalCliTool::Claude | LocalCliTool::Antigravity => {
                args.splice(pos..pos, ["--effort".into(), level.into()]);
            }
        }
    }
    wrap_invocation(executable, args)
}

fn build_probe_invocation(tool: LocalCliTool, executable: &Path) -> CliInvocation {
    let args = cli_adapters::build_probe_args(tool);
    wrap_invocation(executable, args)
}

/// 校验用户手动指定的本地 CLI 可执行文件路径（纯静态文件系统校验，不拉起进程）。
pub(crate) fn validate_custom_cli_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(msg(
            "请指定可执行文件的绝对路径。",
            "Specify the absolute path to the executable.",
            "実行ファイルの絶対パスを指定してください。",
            "실행 파일의 절대 경로를 지정하세요.",
        ));
    }
    if trimmed.contains('\0') || trimmed.chars().any(char::is_control) {
        return Err(msg(
            "可执行文件路径包含非法控制字符。",
            "The executable path contains invalid control characters.",
            "実行ファイルのパスに無効な制御文字が含まれています。",
            "실행 파일 경로에 잘못된 제어 문자가 포함되어 있습니다.",
        ));
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute()
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(msg(
            "必须使用可执行文件的绝对路径。",
            "The executable path must be absolute.",
            "実行ファイルは絶対パスで指定する必要があります。",
            "실행 파일 경로는 절대 경로여야 합니다.",
        ));
    }
    if is_network_path(&path) {
        return Err(msg(
            "出于安全考虑，不允许使用网络共享路径作为执行工具。",
            "Network share paths are not allowed for local CLI executables.",
            "セキュリティ上の理由から、ネットワーク共有パスは実行ツールに使用できません。",
            "보안상 네트워크 공유 경로는 실행 도구로 사용할 수 없습니다.",
        ));
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let is_local_disk = matches!(
            path.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        );
        if !is_local_disk {
            return Err(msg(
                "仅允许使用本机磁盘上的可执行文件路径。",
                "Only local disk executable paths are allowed.",
                "ローカルディスク上の実行ファイルパスのみ使用できます。",
                "로컬 디스크의 실행 파일 경로만 사용할 수 있습니다.",
            ));
        }
    }
    let meta = std::fs::metadata(&path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            msg(
                "指定的文件不存在，请检查路径或重新选择。",
                "The specified file does not exist; check the path or choose it again.",
                "指定されたファイルが見つかりません。パスを確認するか再選択してください。",
                "지정한 파일이 없습니다. 경로를 확인하거나 다시 선택하세요.",
            )
        } else {
            msg(
                "无法访问指定的文件，请检查权限或路径是否正确。",
                "Could not access the specified file; check permissions or the path.",
                "指定されたファイルにアクセスできません。権限またはパスを確認してください。",
                "지정한 파일에 접근할 수 없습니다. 권한 또는 경로를 확인하세요.",
            )
        }
    })?;
    if !meta.is_file() {
        return Err(msg(
            "请指向具体的可执行文件，而不是文件夹。",
            "Select an executable file rather than a folder.",
            "フォルダーではなく実行ファイル自体を指定してください。",
            "폴더가 아니라 실행 파일 자체를 지정하세요.",
        ));
    }

    #[cfg(windows)]
    {
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
        let is_batch = ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat");
        let valid_ext = ext.eq_ignore_ascii_case("exe") || is_batch;
        if !valid_ext {
            return Err(msg(
                "Windows 仅支持 .exe、.cmd 或 .bat 可执行文件。",
                "On Windows, only .exe, .cmd, or .bat executables are supported.",
                "Windows では .exe、.cmd、または .bat 実行ファイルのみ対応しています。",
                "Windows에서는 .exe, .cmd 또는 .bat 실행 파일만 지원합니다.",
            ));
        }
        if is_batch && contains_unsafe_batch_path_chars(trimmed) {
            return Err(msg(
                "批处理脚本路径包含 cmd.exe 不支持的特殊字符（如 & | < > ^ % ! \"），请改用底层 .exe 或移除特殊字符。",
                "Batch script path contains characters unsafe for cmd.exe (& | < > ^ % ! \"); use the underlying .exe or a cleaner path.",
                "バッチスクリプトのパスに cmd.exe で安全に扱えない文字（& | < > ^ % ! \"）が含まれています。下位の .exe を指定するか別のパスを使用してください。",
                "배치 스크립트 경로에 cmd.exe에서 안전하게 처리할 수 없는 특수 문자(& | < > ^ % ! \")가 포함되어 있습니다. 하위 .exe를 지정하거나 다른 경로를 사용하세요.",
            ));
        }
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return Err(msg(
                "指定的文件缺少可执行权限。",
                "The specified file does not have execute permission.",
                "指定されたファイルに実行権限がありません。",
                "지정한 파일에 실행 권한이 없습니다.",
            ));
        }
    }

    // Fail closed if the real canonical target (following symlinks/junctions) cannot be determined
    // or resolves to a network share.
    let canonical = std::fs::canonicalize(&path).map_err(|_| {
        msg(
            "无法解析该可执行文件的真实本地路径，请直接指向本机目标文件。",
            "Could not resolve the real local target of the executable; select the local target file directly.",
            "実行ファイルの実際のローカルパスを解決できませんでした。ローカルの実体ファイルを直接指定してください。",
            "실행 파일의 실제 로컬 대상을 확인할 수 없습니다. 로컬 대상 파일을 직접 선택하세요.",
        )
    })?;
    if is_network_path(&canonical) {
        return Err(msg(
            "出于安全考虑，不允许使用指向网络共享路径的可执行文件。",
            "Executables resolving to a network share path are not allowed.",
            "セキュリティ上の理由から、ネットワーク共有パスを指す実行ファイルは使用できません。",
            "보안상 네트워크 공유 경로를 가리키는 실행 파일은 사용할 수 없습니다.",
        ));
    }

    Ok(path)
}

pub(crate) fn push_protected_cli_path(
    raw: &str,
    protected: &mut Vec<PathBuf>,
    seen: &mut HashSet<PathBuf>,
) {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return;
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() || is_network_path(&path) {
        return;
    }
    if seen.insert(path.clone()) {
        protected.push(path.clone());
    }
    #[cfg(windows)]
    if let Some(long) = super::access::long_path_spelling(&path)
        && !is_network_path(&long)
        && seen.insert(long.clone())
    {
        protected.push(long);
    }
    if let Ok(canonical) = std::fs::canonicalize(&path)
        && !is_network_path(&canonical)
        && seen.insert(canonical.clone())
    {
        protected.push(canonical);
    }
}

/// 收集自定义 CLI 路径、Codex Desktop 固定候选路径及其规范化真实目标路径（含符号链接/重解析目标与 Windows 长路径拼写），供 `AccessRuntime` 纳入动态写保护。
pub(crate) fn protected_cli_write_paths(
    custom_paths: &BTreeMap<LocalCliTool, String>,
) -> Vec<PathBuf> {
    let mut protected = Vec::new();
    let mut seen = HashSet::new();
    for raw in custom_paths.values() {
        push_protected_cli_path(raw, &mut protected, &mut seen);
    }
    for candidate in cli_adapters::codex_desktop_candidates() {
        if let Some(raw) = candidate.to_str() {
            push_protected_cli_path(raw, &mut protected, &mut seen);
        }
    }
    protected
}

/// 收集自定义 CLI 路径及自动检出的编辑器插件和桌面内置二进制真实路径，统一纳入 `AccessRuntime` 动态写保护。
pub(crate) fn protected_cli_write_paths_with_detected(
    custom_paths: &BTreeMap<LocalCliTool, String>,
    detected: &[DetectedCliTool],
) -> Vec<PathBuf> {
    let mut protected = protected_cli_write_paths(custom_paths);
    let mut seen: HashSet<PathBuf> = protected.iter().cloned().collect();
    for item in detected {
        if matches!(
            item.source,
            DetectedCliSource::EditorPlugin | DetectedCliSource::DesktopApp
        ) && let Some(ref exe) = item.executable
        {
            push_protected_cli_path(exe, &mut protected, &mut seen);
        }
    }
    protected
}

/// 对自定义 CLI 路径执行短超时、无窗口只读探针，防止误选桌面 GUI 启动器或无效程序。
pub(crate) async fn probe_custom_cli_executable(
    tool: LocalCliTool,
    executable: &Path,
) -> Result<Option<String>, String> {
    probe_custom_cli_with_timeout(tool, executable, PROBE_TIMEOUT).await
}

async fn probe_custom_cli_with_timeout(
    tool: LocalCliTool,
    executable: &Path,
    timeout: Duration,
) -> Result<Option<String>, String> {
    let invocation = build_probe_invocation(tool, executable);
    let (status, stdout_text, stderr_text) = run_probe(tool, invocation, timeout).await?;
    let combined = if stdout_text.is_empty() {
        stderr_text.clone()
    } else if stderr_text.is_empty() {
        stdout_text.clone()
    } else {
        format!("{stdout_text}\n{stderr_text}")
    };

    if !status.success() {
        let code = status
            .code()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "signal".to_owned());
        let snippet = if combined.is_empty() {
            String::new()
        } else {
            let (clean, _) = sanitize_diagnostic_text(&combined, true, 160);
            format!(" ({clean})")
        };
        return Err(cli_adapters::probe_failed_status_error(
            tool, &code, &snippet,
        ));
    }

    if !cli_adapters::probe_output_looks_valid(tool, &combined) {
        return Err(cli_adapters::probe_invalid_output_error(tool));
    }

    let first_line = combined
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| sanitize_diagnostic_text(line, true, 120).0);
    Ok(first_line)
}

async fn run_probe(
    tool: LocalCliTool,
    invocation: CliInvocation,
    timeout: Duration,
) -> Result<(std::process::ExitStatus, String, String), String> {
    run_probe_inner(tool, invocation, timeout, false).await
}

async fn run_probe_inner(
    tool: LocalCliTool,
    invocation: CliInvocation,
    timeout: Duration,
    desktop: bool,
) -> Result<(std::process::ExitStatus, String, String), String> {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut cmd = tokio::process::Command::new(&invocation.program);
    apply_invocation_to_command(&mut cmd, &invocation);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let mut child = cmd.spawn().map_err(|err| {
        let (clean, _) = sanitize_diagnostic_text(&err.to_string(), true, 160);
        msgf(
            "无法启动指定的命令行工具：{}",
            "Failed to start the specified CLI executable: {}",
            "指定された CLI 実行ファイルを起動できませんでした: {}",
            "지정한 CLI 실행 파일을 시작하지 못했습니다: {}",
            &[&clean],
        )
    })?;

    #[cfg(windows)]
    let child_job = match super::job::ChildJob::attach_tokio(&child) {
        Ok(job) => Some(job),
        Err(err) if desktop => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(err.to_string());
        }
        Err(_) => None,
    };

    let stdout_handle = child.stdout.take().map(|mut reader| {
        tauri::async_runtime::spawn(async move {
            let mut out = Vec::new();
            let mut chunk = [0u8; 2048];
            while let Ok(n) = reader.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                let remaining = MAX_PROBE_OUTPUT_BYTES.saturating_sub(out.len());
                if remaining > 0 {
                    out.extend_from_slice(&chunk[..n.min(remaining)]);
                }
            }
            out
        })
    });
    let stderr_handle = child.stderr.take().map(|mut reader| {
        tauri::async_runtime::spawn(async move {
            let mut out = Vec::new();
            let mut chunk = [0u8; 2048];
            while let Ok(n) = reader.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                let remaining = MAX_PROBE_OUTPUT_BYTES.saturating_sub(out.len());
                if remaining > 0 {
                    out.extend_from_slice(&chunk[..n.min(remaining)]);
                }
            }
            out
        })
    });

    let wait_res = tokio::time::timeout_at(deadline, wait_for_cli_exit(&mut child)).await;
    let status = match wait_res {
        Ok(Ok(status)) => status,
        Ok(Err(err)) => {
            #[cfg(windows)]
            if let Some(ref job) = child_job {
                job.terminate();
            }
            #[cfg(unix)]
            kill_owned_group(&child);
            let _ = child.kill().await;
            let _ = child.wait().await;
            #[cfg(windows)]
            drop(child_job);
            let (clean, _) = sanitize_diagnostic_text(&err.to_string(), true, 160);
            return Err(msgf(
                "验证命令行工具失败：{}",
                "Failed while verifying the CLI executable: {}",
                "CLI 実行ファイルの検証中に失敗しました: {}",
                "CLI 실행 파일 검증 중 오류가 발생했습니다: {}",
                &[&clean],
            ));
        }
        Err(_) => {
            #[cfg(windows)]
            if let Some(ref job) = child_job {
                job.terminate();
            }
            #[cfg(unix)]
            kill_owned_group(&child);
            let _ = child.kill().await;
            let _ = child.wait().await;
            #[cfg(windows)]
            drop(child_job);
            return Err(cli_adapters::probe_timeout_error(tool));
        }
    };

    #[cfg(windows)]
    drop(child_job);

    let drain_budget = || {
        if desktop {
            deadline.saturating_duration_since(tokio::time::Instant::now())
        } else {
            OUTPUT_DRAIN_TIMEOUT
        }
    };
    let stdout_bytes = match stdout_handle {
        Some(h) => tokio::time::timeout(drain_budget(), h)
            .await
            .ok()
            .and_then(|res| res.ok())
            .unwrap_or_default(),
        None => Vec::new(),
    };
    let stderr_bytes = match stderr_handle {
        Some(h) => tokio::time::timeout(drain_budget(), h)
            .await
            .ok()
            .and_then(|res| res.ok())
            .unwrap_or_default(),
        None => Vec::new(),
    };
    if desktop && tokio::time::Instant::now() >= deadline {
        return Err(cli_adapters::probe_timeout_error(tool));
    }
    let stdout_text = String::from_utf8_lossy(&stdout_bytes).trim().to_owned();
    let stderr_text = String::from_utf8_lossy(&stderr_bytes).trim().to_owned();
    Ok((status, stdout_text, stderr_text))
}

fn find_executable(tool: LocalCliTool) -> Option<PathBuf> {
    let mut search_dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|raw| std::env::split_paths(&raw).collect())
        .unwrap_or_default();
    search_dirs.extend(cli_adapters::extra_search_dirs(tool));

    let names = tool.candidate_names();
    for dir in search_dirs {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[derive(PartialEq, Eq, Clone)]
struct DesktopFingerprint {
    canonical: PathBuf,
    len: u64,
    modified: std::time::SystemTime,
}

fn desktop_fingerprint(path: &Path) -> Option<DesktopFingerprint> {
    let expected = if cfg!(windows) { "codex.exe" } else { "codex" };
    let is_resource = |p: &Path| {
        p.file_name().and_then(|s| s.to_str()) == Some(expected)
            && matches!(
                p.parent()
                    .and_then(Path::file_name)
                    .and_then(|s| s.to_str()),
                Some("resources" | "Resources")
            )
    };
    if !path.is_absolute() || is_network_path(path) || !is_resource(path) || path.to_str().is_none()
    {
        return None;
    }
    super::access::reject_reparse_ancestors(path).ok()?;
    let canonical = std::fs::canonicalize(path).ok()?;
    if is_network_path(&canonical) || !is_resource(&canonical) {
        return None;
    }
    let metadata = canonical.symlink_metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return None;
        }
    }
    Some(DesktopFingerprint {
        canonical,
        len: metadata.len(),
        modified: metadata.modified().ok()?,
    })
}

fn desktop_probe(path: &Path) -> bool {
    // Discovery is synchronous and may itself run inside a Tokio runtime.
    let tool = LocalCliTool::Codex;
    let invocation = build_probe_invocation(tool, path);
    std::thread::Builder::new()
        .spawn(move || {
            // The deadline must advance even if the calling runtime's only
            // worker is waiting for synchronous discovery to finish.
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return false;
            };
            runtime.block_on(async move {
                let Ok((status, out, err)) =
                    run_probe_inner(tool, invocation, PROBE_TIMEOUT, true).await
                else {
                    return false;
                };
                status.success()
                    && cli_adapters::probe_output_looks_valid(tool, &format!("{out}\n{err}"))
            })
        })
        .is_ok_and(|t| t.join().unwrap_or(false))
}

const DESKTOP_PROBE_FAIL_TTL: Duration = Duration::from_secs(15);

#[derive(Default)]
struct DesktopProbeState {
    in_flight: bool,
    result: Option<(bool, Instant)>,
}

struct DesktopProbeSlot {
    state: Mutex<DesktopProbeState>,
    done: std::sync::Condvar,
}

impl DesktopProbeSlot {
    fn new() -> Self {
        Self {
            state: Mutex::new(DesktopProbeState::default()),
            done: std::sync::Condvar::new(),
        }
    }
}

struct DesktopProbeInFlightGuard<'a> {
    slot: &'a DesktopProbeSlot,
    completed: bool,
}

impl Drop for DesktopProbeInFlightGuard<'_> {
    fn drop(&mut self) {
        if !self.completed {
            let mut st = self
                .slot
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            st.in_flight = false;
            self.slot.done.notify_all();
        }
    }
}

type DesktopProbeCache = HashMap<PathBuf, (DesktopFingerprint, Arc<DesktopProbeSlot>)>;

fn desktop_probe_cache() -> &'static Mutex<DesktopProbeCache> {
    static CACHE: std::sync::LazyLock<Mutex<DesktopProbeCache>> =
        std::sync::LazyLock::new(Mutex::default);
    &CACHE
}

fn clear_failed_desktop_probe_cache_in(cache: &Mutex<DesktopProbeCache>) {
    let mut cache = cache.lock().unwrap();
    cache.retain(|_, (_, slot)| {
        let Ok(st) = slot.state.try_lock() else {
            return true;
        };
        st.in_flight || matches!(st.result, Some((true, _)))
    });
}

pub(crate) fn clear_failed_desktop_probe_cache() {
    clear_failed_desktop_probe_cache_in(desktop_probe_cache());
}

fn desktop_verify_failed_msg() -> String {
    msg(
        "Codex Desktop 内置 CLI 校验失败，请刷新检测或检查安装完整性",
        "Codex Desktop CLI verification failed",
        "Codex Desktop 内蔵 CLI の検証に失敗しました。再検出するかインストール状態を確認してください",
        "Codex Desktop 내장 CLI 검증에 실패했습니다. 다시 감지하거나 설치 상태를 확인하세요",
    )
}

fn verified_desktop_cli_in(
    cache: &Mutex<DesktopProbeCache>,
    path: &Path,
    probe: &impl Fn(&Path) -> bool,
) -> Option<DesktopFingerprint> {
    let key = desktop_fingerprint(path)?;
    // Concurrent refreshes share one probe, while failed probes expire after a short TTL
    // and can be cleared immediately by explicit refreshes.
    let slot = {
        let mut cache = cache.lock().unwrap();
        let entry = cache
            .entry(key.canonical.clone())
            .or_insert_with(|| (key.clone(), Arc::new(DesktopProbeSlot::new())));
        if entry.0 != key {
            *entry = (key.clone(), Arc::new(DesktopProbeSlot::new()));
        }
        entry.1.clone()
    };
    let ok = {
        let mut st = slot.state.lock().unwrap();
        while st.in_flight {
            st = slot.done.wait(st).unwrap();
        }
        match st.result {
            Some((true, _)) => true,
            Some((false, at)) if at.elapsed() < DESKTOP_PROBE_FAIL_TTL => false,
            _ => {
                st.in_flight = true;
                drop(st);
                let mut reset = DesktopProbeInFlightGuard {
                    slot: &slot,
                    completed: false,
                };
                let ok = probe(&key.canonical);
                let mut st = slot.state.lock().unwrap();
                st.result = Some((ok, Instant::now()));
                st.in_flight = false;
                reset.completed = true;
                slot.done.notify_all();
                ok
            }
        }
    };
    (ok && desktop_fingerprint(path).as_ref() == Some(&key)).then_some(key)
}

fn verified_desktop_cli(path: &Path, probe: &impl Fn(&Path) -> bool) -> Option<DesktopFingerprint> {
    verified_desktop_cli_in(desktop_probe_cache(), path, probe)
}

fn probe_all_tools(custom_paths: &BTreeMap<LocalCliTool, String>) -> Vec<DetectedCliTool> {
    probe_tools_with_cache(
        custom_paths,
        find_executable,
        cli_adapters::codex_desktop_candidates,
        desktop_probe,
        desktop_probe_cache(),
    )
}

#[cfg(test)]
fn probe_tools_with(
    custom_paths: &BTreeMap<LocalCliTool, String>,
    find_auto: impl Fn(LocalCliTool) -> Option<PathBuf>,
    candidates: impl Fn() -> Vec<PathBuf>,
    probe: impl Fn(&Path) -> bool,
) -> Vec<DetectedCliTool> {
    probe_tools_with_cache(
        custom_paths,
        find_auto,
        candidates,
        probe,
        desktop_probe_cache(),
    )
}

fn probe_tools_with_cache(
    custom_paths: &BTreeMap<LocalCliTool, String>,
    find_auto: impl Fn(LocalCliTool) -> Option<PathBuf>,
    candidates: impl Fn() -> Vec<PathBuf>,
    probe: impl Fn(&Path) -> bool,
    desktop_cache: &Mutex<DesktopProbeCache>,
) -> Vec<DetectedCliTool> {
    cli_adapters::ALL_CLI_TOOLS
        .iter()
        .copied()
        .map(|tool| {
            if let Some(raw_custom) = custom_paths
                .get(&tool)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                return match validate_custom_cli_path(raw_custom) {
                    Ok(valid_path) => DetectedCliTool {
                        tool,
                        label: tool.label(),
                        available: true,
                        source: DetectedCliSource::Custom,
                        source_detail: None,
                        executable: Some(valid_path.to_string_lossy().into_owned()),
                        custom_path: Some(raw_custom.to_owned()),
                        custom_path_error: None,
                        editor_settings_path: None,
                    },
                    Err(err) => DetectedCliTool {
                        tool,
                        label: tool.label(),
                        available: false,
                        source: DetectedCliSource::Custom,
                        source_detail: None,
                        executable: None,
                        custom_path: Some(raw_custom.to_owned()),
                        custom_path_error: Some(err),
                        editor_settings_path: None,
                    },
                };
            }
            if let Some(found) = find_auto(tool) {
                return DetectedCliTool {
                    tool,
                    label: tool.label(),
                    available: true,
                    source: DetectedCliSource::Auto,
                    source_detail: None,
                    executable: Some(found.to_string_lossy().into_owned()),
                    custom_path: None,
                    custom_path_error: None,
                    editor_settings_path: None,
                };
            }
            if tool == LocalCliTool::Claude
                && let Some(plugin) = cli_adapters::detect_claude_editor_plugin()
            {
                return DetectedCliTool {
                    tool,
                    label: tool.label(),
                    available: true,
                    source: DetectedCliSource::EditorPlugin,
                    source_detail: Some(plugin.editor_label.to_owned()),
                    executable: Some(plugin.executable.to_string_lossy().into_owned()),
                    custom_path: None,
                    custom_path_error: None,
                    editor_settings_path: plugin.settings_path,
                };
            }
            if tool == LocalCliTool::Codex
                && let Some(path) = candidates()
                    .into_iter()
                    .find(|path| verified_desktop_cli_in(desktop_cache, path, &probe).is_some())
            {
                return DetectedCliTool {
                    tool,
                    label: tool.label(),
                    available: true,
                    source: DetectedCliSource::DesktopApp,
                    source_detail: Some("Codex Desktop".into()),
                    executable: Some(path.to_string_lossy().into_owned()),
                    custom_path: None,
                    custom_path_error: None,
                    editor_settings_path: None,
                };
            }
            DetectedCliTool {
                tool,
                label: tool.label(),
                available: false,
                source: DetectedCliSource::None,
                source_detail: None,
                executable: None,
                custom_path: None,
                custom_path_error: None,
                editor_settings_path: None,
            }
        })
        .collect()
}

fn append_tail(buf: &mut Vec<u8>, chunk: &[u8]) {
    if chunk.is_empty() {
        return;
    }
    buf.extend_from_slice(chunk);
    if buf.len() > MAX_OUTPUT_TAIL_BYTES {
        let drop_len = buf.len() - MAX_OUTPUT_TAIL_BYTES;
        buf.drain(..drop_len);
    }
}

/// 剥离终端 ANSI 颜色与 OSC 控制序列，保证任务运行日志尾部清晰可读。
pub(crate) fn strip_ansi_escapes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            out.push(ch);
            continue;
        }
        match chars.peek().copied() {
            // CSI: ESC [ ... final byte in 0x40..=0x7E
            Some('[') => {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            // OSC: ESC ] ... BEL or ST (ESC \)
            Some(']') => {
                chars.next();
                while let Some(c) = chars.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            // Short two-char escape
            Some(_) => {
                chars.next();
            }
            None => {}
        }
    }
    out
}

fn diagnose_cli_exit_error(
    tool: LocalCliTool,
    code: Option<i32>,
    elapsed: Duration,
    output_tail: Option<&str>,
    stderr_tail: Option<&str>,
) -> String {
    cli_adapters::diagnose_cli_exit_error(tool, code, elapsed, output_tail, stderr_tail)
}

fn tail_string(buf: &[u8]) -> Option<String> {
    if buf.is_empty() {
        return None;
    }
    let raw = String::from_utf8_lossy(buf);
    let text = strip_ansi_escapes(&raw).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AutoStartError {
    AtCapacity,
    ToolCooldown(Instant),
    RouteChanged,
    AlreadyActive,
    AlreadyDispatched,
    RetryExhausted,
    Failed(String),
}

type PostExitCheckFn =
    Arc<dyn Fn(&str, &str, LocalCliTool, Option<&str>) -> Option<String> + Send + Sync>;
type AbnormalExitFn = Arc<dyn Fn(&str, LocalCliTool, u64, Option<i32>, Option<&str>) + Send + Sync>;
type UnclaimedCheckFn = Arc<dyn Fn(&str) -> bool + Send + Sync>;
type SecretProtectFn = Arc<dyn Fn(&str) + Send + Sync>;

struct ResolvedCliTarget {
    executable: PathBuf,
    editor_settings_path: Option<PathBuf>,
    desktop_fingerprint: Option<DesktopFingerprint>,
    custom_paths_gen: u64,
}

struct ActiveRun {
    run_id: String,
    cancel_tx: Option<oneshot::Sender<()>>,
    cancelled: bool,
}

type LocalDiagnostic = Arc<dyn Fn(&str) + Send + Sync>;
type RunnerCallbackSlot = Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>;

#[derive(Clone, Copy, PartialEq, Eq)]
struct AutoReservation {
    tool: LocalCliTool,
    routing_generation: u64,
    reservation_id: u64,
}

pub(crate) struct AutoDispatchReservation {
    inner: Arc<Mutex<RunnerInner>>,
    on_released: RunnerCallbackSlot,
    task_id: String,
    entry: AutoReservation,
}

impl Drop for AutoDispatchReservation {
    fn drop(&mut self) {
        let wake = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // A cancelled reservation may already have a newer owner for this task.
            if guard.reservations.get(&self.task_id) == Some(&self.entry) {
                guard.reservations.remove(&self.task_id);
                std::mem::take(&mut guard.pending_slot_wakeup)
            } else {
                false
            }
        };
        if wake
            && let Some(cb) = self
                .on_released
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
        {
            cb();
        }
    }
}

struct RunnerInner {
    #[cfg(test)]
    verifying_timeout: Duration,
    reservations: HashMap<String, AutoReservation>,
    next_reservation: u64,
    pending_slot_wakeup: bool,
    custom_paths_gen: u64,
    local_diagnostic: Option<LocalDiagnostic>,
    custom_paths: BTreeMap<LocalCliTool, String>,
    detected_cache: Option<Vec<DetectedCliTool>>,
    runs: HashMap<String, CliRunView>,
    active: HashMap<String, ActiveRun>,
    auto_dispatched: HashSet<(String, u64)>,
    auto_preflight_failures: HashMap<(String, u64), u32>,
    next_run_seq: u64,
}

struct CachedAgyModels {
    executable: PathBuf,
    entries: Vec<cli_model::AgyModelEntry>,
}

pub(crate) struct CliRunner {
    #[cfg(test)]
    before_probe: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(test)]
    before_spawn: RunnerCallbackSlot,
    inner: Arc<Mutex<RunnerInner>>,
    on_change: Arc<dyn Fn() + Send + Sync>,
    on_finished: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
    on_reservation_released: RunnerCallbackSlot,
    post_exit_check: Arc<Mutex<Option<PostExitCheckFn>>>,
    on_abnormal_exit: Arc<Mutex<Option<AbnormalExitFn>>>,
    is_still_unclaimed: Arc<Mutex<Option<UnclaimedCheckFn>>>,
    protect_secret: Arc<Mutex<Option<SecretProtectFn>>>,
    pre_claim_timeout: Arc<Mutex<Duration>>,
    auth_cooldown_until: Arc<Mutex<HashMap<LocalCliTool, Instant>>>,
    agy_models_cache: Arc<Mutex<Option<CachedAgyModels>>>,
    agy_models_gen: Arc<AtomicU64>,
}

impl CliRunner {
    pub(crate) fn new(
        custom_paths: BTreeMap<LocalCliTool, String>,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self {
            #[cfg(test)]
            before_probe: None,
            #[cfg(test)]
            before_spawn: Arc::new(Mutex::new(None)),
            inner: Arc::new(Mutex::new(RunnerInner {
                #[cfg(test)]
                verifying_timeout: VERIFYING_HANDSHAKE_TIMEOUT,
                reservations: HashMap::new(),
                next_reservation: 0,
                pending_slot_wakeup: false,
                custom_paths_gen: 0,
                local_diagnostic: None,
                custom_paths,
                detected_cache: None,
                runs: HashMap::new(),
                active: HashMap::new(),
                auto_dispatched: HashSet::new(),
                auto_preflight_failures: HashMap::new(),
                next_run_seq: 1,
            })),
            on_change,
            on_finished: Arc::new(Mutex::new(None)),
            on_reservation_released: Arc::new(Mutex::new(None)),
            post_exit_check: Arc::new(Mutex::new(None)),
            on_abnormal_exit: Arc::new(Mutex::new(None)),
            is_still_unclaimed: Arc::new(Mutex::new(None)),
            protect_secret: Arc::new(Mutex::new(None)),
            pre_claim_timeout: Arc::new(Mutex::new(DEFAULT_PRE_CLAIM_TIMEOUT)),
            auth_cooldown_until: Arc::new(Mutex::new(HashMap::new())),
            agy_models_cache: Arc::new(Mutex::new(None)),
            agy_models_gen: Arc::new(AtomicU64::new(0)),
        }
    }

    pub(crate) fn set_on_finished(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        *self.on_finished.lock().unwrap() = Some(cb);
    }

    pub(crate) fn set_on_reservation_released(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        *self.on_reservation_released.lock().unwrap() = Some(cb);
    }

    pub(crate) fn set_post_exit_check(&self, cb: PostExitCheckFn) {
        *self.post_exit_check.lock().unwrap() = Some(cb);
    }

    pub(crate) fn set_on_abnormal_exit(&self, cb: AbnormalExitFn) {
        *self.on_abnormal_exit.lock().unwrap() = Some(cb);
    }

    pub(crate) fn set_unclaimed_check(&self, cb: UnclaimedCheckFn) {
        *self.is_still_unclaimed.lock().unwrap() = Some(cb);
    }

    pub(crate) fn set_local_diagnostic(&self, cb: LocalDiagnostic) {
        self.inner.lock().unwrap().local_diagnostic = Some(cb);
    }

    pub(crate) fn set_secret_protector(&self, cb: SecretProtectFn) {
        *self.protect_secret.lock().unwrap() = Some(cb);
    }

    #[cfg(test)]
    pub(crate) fn finish_for_test(&self, ledger: Ledger, id: &str, run: Execution) {
        self.inner.lock().unwrap().active.insert(
            id.into(),
            ActiveRun {
                run_id: run.run_id.clone(),
                cancel_tx: None,
                cancelled: false,
            },
        );
        finish_run(
            &ledger,
            run,
            &self.inner,
            &self.on_change,
            &self.on_finished,
            id,
            "exited",
            Some(0),
            None,
            None,
        );
    }

    #[cfg(test)]
    pub(crate) fn set_verifying_timeout_for_test(&self, timeout: Duration) {
        self.inner.lock().unwrap().verifying_timeout = timeout;
    }

    #[cfg(test)]
    pub(crate) fn set_pre_claim_timeout_for_test(&self, timeout: Duration) {
        *self.pre_claim_timeout.lock().unwrap() = timeout;
    }

    pub(crate) fn active_count(&self) -> usize {
        self.inner.lock().unwrap().active.len()
    }

    pub(crate) fn alloc_run_seq(&self) -> u64 {
        let mut guard = self.inner.lock().unwrap();
        let seq = guard.next_run_seq;
        guard.next_run_seq = guard.next_run_seq.saturating_add(1).max(1);
        seq
    }

    pub(crate) fn active_task_ids(&self) -> Vec<String> {
        self.inner.lock().unwrap().active.keys().cloned().collect()
    }

    /// 检查给定任务是否可由托管 CLI 有界自动续跑：
    /// - `None`：仍有活动进程，或最近一次运行为失败/手动停止（禁止续跑）；
    /// - `Some(Some(tool))`：内存中记录上次干净退出（`exited` 且 `exit_code == 0`），返回对应工具；
    /// - `Some(None)`：内存中无记录（重启或超过 32 条运行缓存淘汰），交由调用方回退持久化 `managed_cli_tool`。
    pub(crate) fn can_auto_continue(&self, task_id: &str) -> Option<Option<LocalCliTool>> {
        let guard = self.inner.lock().unwrap();
        if guard.active.contains_key(task_id) {
            return None;
        }
        match guard.runs.get(task_id) {
            Some(run) if run.state == "exited" && run.exit_code == Some(0) => Some(Some(run.tool)),
            Some(_) => None,
            None => Some(None),
        }
    }

    pub(crate) fn clean_exited_tool(&self, task_id: &str) -> Option<LocalCliTool> {
        let guard = self.inner.lock().unwrap();
        if guard.active.contains_key(task_id) {
            return None;
        }
        guard
            .runs
            .get(task_id)
            .filter(|run| run.state == "exited" && run.exit_code == Some(0))
            .map(|run| run.tool)
    }

    pub(crate) fn cooldown_until(&self, tool: LocalCliTool) -> Option<Instant> {
        let mut cooldowns = self.auth_cooldown_until.lock().unwrap();
        let until = *cooldowns.get(&tool)?;
        if until > Instant::now() {
            Some(until)
        } else {
            cooldowns.remove(&tool);
            None
        }
    }

    #[cfg(test)]
    pub(crate) fn set_test_cooldown(&self, tool: LocalCliTool, until: Instant) {
        self.auth_cooldown_until.lock().unwrap().insert(tool, until);
    }

    #[cfg(test)]
    pub(crate) fn install_test_cache(&mut self, available: &[LocalCliTool]) {
        self.before_probe = Some(Arc::new(|| panic!("unexpected CLI probe")));
        let mut items = self.cached_detected_tools();
        for item in &mut items {
            item.available = available.contains(&item.tool);
            item.executable = Some("private-path".into());
            item.source_detail = Some("private-version".into());
        }
        self.inner.lock().unwrap().detected_cache = Some(items);
    }

    #[cfg(test)]
    pub(crate) fn active_and_reserved_count(&self) -> usize {
        let guard = self.inner.lock().unwrap();
        guard.active.len() + guard.reservations.len()
    }

    #[cfg(test)]
    pub(crate) fn set_before_spawn_hook_for_test(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        *self.before_spawn.lock().unwrap() = Some(cb);
    }

    #[cfg(test)]
    pub(crate) fn has_pending_slot_wakeup(&self) -> bool {
        self.inner.lock().unwrap().pending_slot_wakeup
    }

    fn notify_reservation_released(&self) {
        if let Some(cb) = self
            .on_reservation_released
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        {
            cb();
        }
    }

    pub(crate) fn check_capacity_or_register_wait(&self, limit: usize) -> bool {
        let mut guard = self.inner.lock().unwrap();
        if guard.active.len() + guard.reservations.len() >= limit {
            guard.pending_slot_wakeup = true;
            false
        } else {
            true
        }
    }

    pub(crate) fn reserve_auto_dispatch(
        &self,
        task_id: &str,
        tool: LocalCliTool,
        routing_generation: u64,
        change_seq: u64,
        limit: usize,
    ) -> Result<AutoDispatchReservation, AutoStartError> {
        self.reserve(task_id, tool, routing_generation, Some((change_seq, limit)))
    }

    pub(crate) fn reserve_manual(
        &self,
        task_id: &str,
        tool: LocalCliTool,
        generation: u64,
    ) -> Result<AutoDispatchReservation, String> {
        self.reserve(task_id, tool, generation, None)
            .map_err(|_| "a local CLI run is already active for this task".to_owned())
    }

    fn reserve(
        &self,
        task_id: &str,
        tool: LocalCliTool,
        routing_generation: u64,
        auto: Option<(u64, usize)>,
    ) -> Result<AutoDispatchReservation, AutoStartError> {
        if auto.is_some()
            && let Some(until) = self.cooldown_until(tool)
        {
            return Err(AutoStartError::ToolCooldown(until));
        }
        let mut guard = self.inner.lock().unwrap();
        if guard.active.contains_key(task_id) || guard.reservations.contains_key(task_id) {
            return Err(AutoStartError::AlreadyActive);
        }
        if let Some((seq, limit)) = auto {
            let key = (task_id.to_owned(), seq);
            if guard.auto_dispatched.contains(&key) {
                return Err(AutoStartError::AlreadyDispatched);
            }
            if guard
                .auto_preflight_failures
                .get(&key)
                .copied()
                .unwrap_or(0)
                >= MAX_AUTO_PREFLIGHT_RETRIES
            {
                return Err(AutoStartError::RetryExhausted);
            }
            if guard.active.len() + guard.reservations.len() >= limit {
                guard.pending_slot_wakeup = true;
                return Err(AutoStartError::AtCapacity);
            }
        }
        guard.next_reservation = guard.next_reservation.wrapping_add(1);
        let entry = AutoReservation {
            tool,
            routing_generation,
            reservation_id: guard.next_reservation,
        };
        guard.reservations.insert(task_id.to_owned(), entry);
        Ok(AutoDispatchReservation {
            inner: self.inner.clone(),
            on_released: self.on_reservation_released.clone(),
            task_id: task_id.to_owned(),
            entry,
        })
    }

    pub(crate) fn capabilities(
        &self,
        desktop: &crate::profile::DesktopState,
    ) -> super::api::AgentTaskCapabilities {
        let detected = self.cached_detected_tools();
        let enabled = desktop.agent_task_auto_run_enabled;
        let available_workers: Vec<_> = desktop
            .effective_allowed_auto_tools()
            .into_iter()
            .filter(|tool| {
                detected.iter().any(|d| d.tool == *tool && d.available)
                    && self.cooldown_until(*tool).is_none()
            })
            .collect();
        super::api::AgentTaskCapabilities {
            enabled,
            default_worker: desktop
                .agent_task_auto_run_tool
                .filter(|t| enabled && available_workers.contains(t)),
            available_workers,
            connected_mcp_workers: Vec::new(),
        }
    }

    /// 零磁盘 I/O 读取当前检测缓存；仅用于高频 `snapshot()` 热路径。
    /// 若启动后台预热尚未结束，则返回基于已保存自定义路径的即时占位列表，待后台预热完成后自动推送刷新。
    pub(crate) fn cached_detected_tools(&self) -> Vec<DetectedCliTool> {
        let guard = self.inner.lock().unwrap();
        if let Some(ref tools) = guard.detected_cache {
            return tools.clone();
        }
        cli_adapters::ALL_CLI_TOOLS
            .iter()
            .copied()
            .map(|tool| {
                let raw_custom = guard
                    .custom_paths
                    .get(&tool)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                DetectedCliTool {
                    tool,
                    label: tool.label(),
                    available: false,
                    source: if raw_custom.is_some() {
                        DetectedCliSource::Custom
                    } else {
                        DetectedCliSource::None
                    },
                    source_detail: None,
                    executable: None,
                    custom_path: raw_custom,
                    custom_path_error: None,
                    editor_settings_path: None,
                }
            })
            .collect()
    }

    fn probe(&self, paths: &BTreeMap<LocalCliTool, String>) -> Vec<DetectedCliTool> {
        #[cfg(test)]
        if let Some(hook) = &self.before_probe {
            hook();
        }
        probe_all_tools(paths)
    }

    fn try_probe_tools_unlocked(
        &self,
        force_refresh: bool,
    ) -> Result<(Vec<DetectedCliTool>, u64), String> {
        for _attempt in 0..3 {
            let (paths, generation) = {
                let guard = self.inner.lock().unwrap();
                if !force_refresh && let Some(tools) = &guard.detected_cache {
                    return Ok((tools.clone(), guard.custom_paths_gen));
                }
                (guard.custom_paths.clone(), guard.custom_paths_gen)
            };
            let fresh = self.probe(&paths);
            let mut guard = self.inner.lock().unwrap();
            if generation == guard.custom_paths_gen {
                guard.detected_cache = Some(fresh.clone());
                return Ok((fresh, generation));
            }
        }
        let guard = self.inner.lock().unwrap();
        if let Some(cached) = &guard.detected_cache {
            return Ok((cached.clone(), guard.custom_paths_gen));
        }
        Err(msg(
            "CLI 配置正在更新，请稍后重试",
            "CLI configuration changed while probing; retry",
            "CLI 設定が更新中のため、少し待ってから再試行してください",
            "CLI 설정이 업데이트 중입니다. 잠시 후 다시 시도하세요",
        ))
    }

    fn probe_tools_unlocked(&self, force_refresh: bool) -> Vec<DetectedCliTool> {
        match self.try_probe_tools_unlocked(force_refresh) {
            Ok((tools, _)) => tools,
            Err(_) => self.cached_detected_tools(),
        }
    }

    pub(crate) fn cached_tools_for_paths(
        &self,
        paths: &BTreeMap<LocalCliTool, String>,
    ) -> Option<Vec<DetectedCliTool>> {
        let guard = self.inner.lock().unwrap();
        if guard.custom_paths != *paths {
            return None;
        }
        guard.detected_cache.clone()
    }

    pub(crate) fn detected_tools(&self) -> Vec<DetectedCliTool> {
        self.probe_tools_unlocked(false)
    }

    pub(crate) fn refresh_detected_tools(&self) -> Vec<DetectedCliTool> {
        clear_failed_desktop_probe_cache();
        let tools = self.probe_tools_unlocked(true);
        self.invalidate_models();
        tools
    }

    pub(crate) fn set_custom_paths(
        &self,
        custom_paths: BTreeMap<LocalCliTool, String>,
    ) -> Vec<DetectedCliTool> {
        clear_failed_desktop_probe_cache();
        let generation = {
            let mut guard = self.inner.lock().unwrap();
            guard.custom_paths_gen += 1;
            guard.custom_paths = custom_paths.clone();
            guard.detected_cache = None;
            guard.custom_paths_gen
        };
        let fresh = self.probe(&custom_paths);
        {
            let mut guard = self.inner.lock().unwrap();
            if guard.custom_paths_gen == generation {
                guard.detected_cache = Some(fresh.clone());
            }
        }
        self.invalidate_models();
        fresh
    }

    fn invalidate_models(&self) {
        {
            let mut cache = self.agy_models_cache.lock().unwrap();
            self.agy_models_gen.fetch_add(1, Ordering::SeqCst);
            *cache = None;
        }
        (self.on_change)();
    }

    pub(crate) fn snapshot(
        &self,
        auto_run_enabled: bool,
        auto_run_tool: Option<LocalCliTool>,
        permission_mode: CliPermissionMode,
    ) -> CliRunnerSnapshot {
        let detected_tools = self.cached_detected_tools();
        let mut runs: Vec<CliRunView> = self.inner.lock().unwrap().runs.values().cloned().collect();
        runs.sort_by(|a, b| b.started_at.cmp(&a.started_at));
        CliRunnerSnapshot {
            allowed_auto_tools: Vec::new(),
            detected_tools,
            auto_run_enabled,
            auto_run_tool,
            permission_mode,
            runs,
        }
    }

    #[cfg(test)]
    pub(crate) fn mark_auto_dispatch_once(&self, task_id: &str, change_seq: u64) -> bool {
        let mut guard = self.inner.lock().unwrap();
        if guard.active.contains_key(task_id) {
            return false;
        }
        if guard.auto_dispatched.len() > 512 {
            guard.auto_dispatched.clear();
        }
        guard
            .auto_dispatched
            .insert((task_id.to_owned(), change_seq))
    }

    pub(crate) fn cached_agy_models(&self) -> Option<Vec<cli_model::AgyModelEntry>> {
        let current_exec = self
            .cached_detected_tools()
            .into_iter()
            .find(|t| t.tool == LocalCliTool::Antigravity)
            .and_then(|t| t.executable)
            .map(PathBuf::from);
        let guard = self.agy_models_cache.lock().unwrap();
        let cached = guard.as_ref()?;
        (current_exec.as_ref() == Some(&cached.executable)).then(|| cached.entries.clone())
    }

    pub(crate) async fn agy_models(&self, force_refresh: bool) -> Vec<cli_model::AgyModelEntry> {
        let tool = LocalCliTool::Antigravity;
        let epoch = self.agy_models_gen.load(Ordering::SeqCst);
        let Ok(target) = self.resolve_executable_for_tool(tool) else {
            let mut cache = self.agy_models_cache.lock().unwrap();
            if self.agy_models_gen.load(Ordering::SeqCst) == epoch {
                *cache = None;
            }
            return vec![];
        };
        if !force_refresh {
            let guard = self.agy_models_cache.lock().unwrap();
            if self.agy_models_gen.load(Ordering::SeqCst) == epoch
                && let Some(cached) = guard.as_ref()
                && cached.executable == target.executable
                && !cached.entries.is_empty()
            {
                return cached.entries.clone();
            }
        }
        let invocation = wrap_invocation(&target.executable, vec!["models".into()]);
        let Ok((status, stdout, _)) = run_probe(tool, invocation, Duration::from_secs(20)).await
        else {
            return vec![];
        };
        if !status.success() {
            return vec![];
        }
        let models: Vec<cli_model::AgyModelEntry> = strip_ansi_escapes(&stdout)
            .lines()
            .filter_map(|line| {
                let (id, raw_label) = line.split_once('\t')?;
                if id.contains(' ') {
                    return None;
                }
                let id = cli_model::clean(id)?;
                let label = raw_label
                    .trim()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(128)
                    .collect::<String>();
                let label = if label.is_empty() { id.clone() } else { label };
                Some(cli_model::AgyModelEntry { id, label })
            })
            .take(128)
            .collect();
        let mut cache = self.agy_models_cache.lock().unwrap();
        if self.agy_models_gen.load(Ordering::SeqCst) != epoch {
            return vec![];
        }
        if !models.is_empty() {
            *cache = Some(CachedAgyModels {
                executable: target.executable,
                entries: models.clone(),
            });
        }
        models
    }

    fn resolve_executable_for_tool(&self, tool: LocalCliTool) -> Result<ResolvedCliTarget, String> {
        let (detected, custom_paths_gen) = self.try_probe_tools_unlocked(false)?;
        let item = detected
            .into_iter()
            .find(|item| item.tool == tool)
            .ok_or_else(|| format!("{} CLI is not installed or not found in PATH", tool.label()))?;
        if let Some(custom_err) = item.custom_path_error {
            return Err(custom_err);
        }
        match item.source {
            DetectedCliSource::Custom => {
                let raw = item
                    .custom_path
                    .as_deref()
                    .or(item.executable.as_deref())
                    .ok_or_else(|| format!("{} custom executable path is invalid", tool.label()))?;
                Ok(ResolvedCliTarget {
                    executable: validate_custom_cli_path(raw)?,
                    editor_settings_path: None,
                    desktop_fingerprint: None,
                    custom_paths_gen,
                })
            }
            DetectedCliSource::DesktopApp => {
                let executable = item
                    .executable
                    .map(PathBuf::from)
                    .ok_or_else(desktop_verify_failed_msg)?;
                let fp = verified_desktop_cli(&executable, &desktop_probe)
                    .ok_or_else(desktop_verify_failed_msg)?;
                Ok(ResolvedCliTarget {
                    executable,
                    editor_settings_path: None,
                    desktop_fingerprint: Some(fp),
                    custom_paths_gen,
                })
            }
            DetectedCliSource::EditorPlugin => {
                let executable = item.executable.map(PathBuf::from).ok_or_else(|| {
                    format!("{} CLI is not installed or not found in PATH", tool.label())
                })?;
                Ok(ResolvedCliTarget {
                    executable,
                    editor_settings_path: item.editor_settings_path,
                    desktop_fingerprint: None,
                    custom_paths_gen,
                })
            }
            _ => {
                let executable = item.executable.map(PathBuf::from).ok_or_else(|| {
                    format!("{} CLI is not installed or not found in PATH", tool.label())
                })?;
                Ok(ResolvedCliTarget {
                    executable,
                    editor_settings_path: None,
                    desktop_fingerprint: None,
                    custom_paths_gen,
                })
            }
        }
    }

    fn insert_run_view(guard: &mut RunnerInner, task_id: &str, view: CliRunView) {
        if !guard.runs.contains_key(task_id)
            && guard.runs.len() >= MAX_RETAINED_RUNS
            && let Some(oldest_key) = guard
                .runs
                .iter()
                .filter(|(id, _)| !guard.active.contains_key(*id))
                .min_by(|a, b| a.1.started_at.cmp(&b.1.started_at))
                .map(|(id, _)| id.clone())
        {
            guard.runs.remove(&oldest_key);
        }
        guard.runs.insert(task_id.to_owned(), view);
    }

    #[allow(clippy::too_many_arguments)]
    fn start_run_inner<G>(
        &self,
        selection: Selection,
        ledger: Ledger,
        reservation: AutoDispatchReservation,
        route_guard: impl FnOnce() -> Result<G, AutoStartError>,
        cwd: PathBuf,
        prompt: String,
        permission_mode: CliPermissionMode,
        run_timeout: Duration,
        auto_dispatch: Option<u64>,
    ) -> Result<CliRunView, AutoStartError> {
        let task_id = reservation.task_id.clone();
        let tool = reservation.entry.tool;
        // File checks may block. Keep the RAII reservation until promotion.
        let preflight = self.resolve_executable_for_tool(tool).and_then(|exe| {
            if !cwd.is_dir() {
                return Err("task working directory does not exist".to_owned());
            }
            Ok(exe)
        });

        let target = match preflight {
            Ok(target) => target,
            Err(err) => {
                {
                    let mut guard = self.inner.lock().unwrap();
                    if guard.reservations.get(&task_id) != Some(&reservation.entry) {
                        return Err(AutoStartError::AlreadyActive);
                    }
                    if let Some(change_seq) = auto_dispatch {
                        if guard.auto_preflight_failures.len() > 512 {
                            guard.auto_preflight_failures.clear();
                        }
                        let count = guard
                            .auto_preflight_failures
                            .entry((task_id.clone(), change_seq))
                            .or_insert(0);
                        *count = count.saturating_add(1);
                        let now = now_iso();
                        Self::insert_run_view(
                            &mut guard,
                            &task_id,
                            CliRunView {
                                task_id: task_id.clone(),
                                tool,
                                state: "failed",
                                started_at: now.clone(),
                                finished_at: Some(now),
                                exit_code: None,
                                output_tail: None,
                                error: Some(err.clone()),
                            },
                        );
                    }
                }
                if auto_dispatch.is_some() {
                    (self.on_change)();
                }
                return Err(AutoStartError::Failed(err));
            }
        };

        let started_at = now_iso();
        let view = CliRunView {
            task_id: task_id.clone(),
            tool,
            state: "starting",
            started_at,
            finished_at: None,
            exit_code: None,
            output_tail: None,
            error: None,
        };

        let route = route_guard()?;
        if auto_dispatch.is_some() {
            if let Some(until) = self.cooldown_until(tool) {
                return Err(AutoStartError::ToolCooldown(until));
            }
        } else {
            self.auth_cooldown_until.lock().unwrap().remove(&tool);
        }
        let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();
        {
            let mut guard = self.inner.lock().unwrap();
            if guard.reservations.get(&task_id) != Some(&reservation.entry) {
                return Err(AutoStartError::AlreadyActive);
            }
            if guard.custom_paths_gen != target.custom_paths_gen {
                return Err(AutoStartError::RouteChanged);
            }
            if let Some(tools) = guard.detected_cache.as_ref()
                && !tools.iter().any(|d| {
                    d.tool == tool
                        && d.available
                        && d.executable.as_deref().map(Path::new) == Some(&target.executable)
                })
            {
                return Err(AutoStartError::RouteChanged);
            }
            if let Some(change_seq) = auto_dispatch {
                if guard.detected_cache.is_none() {
                    return Err(AutoStartError::RouteChanged);
                }
                if guard
                    .auto_dispatched
                    .contains(&(task_id.clone(), change_seq))
                {
                    return Err(AutoStartError::AlreadyDispatched);
                }
                if guard.auto_dispatched.len() > 512 {
                    guard.auto_dispatched.clear();
                }
                guard.auto_dispatched.insert((task_id.clone(), change_seq));
            }
            Self::insert_run_view(&mut guard, &task_id, view.clone());
            guard.reservations.remove(&task_id);
            guard.active.insert(
                task_id.clone(),
                ActiveRun {
                    run_id: String::new(),
                    cancel_tx: Some(cancel_tx),
                    cancelled: false,
                },
            );
        }
        let mut slot_guard = RunSlotGuard {
            inner: self.inner.clone(),
            on_change: self.on_change.clone(),
            on_finished: self.on_finished.clone(),
            task_id: task_id.clone(),
            run_id: String::new(),
            armed: true,
        };
        drop(route);
        (self.on_change)();

        let inner = self.inner.clone();
        let on_change = self.on_change.clone();
        let on_finished = self.on_finished.clone();
        let post_exit_check = self.post_exit_check.clone();
        let is_still_unclaimed = self.is_still_unclaimed.lock().unwrap().clone();
        let auth_cooldown_until = self.auth_cooldown_until.clone();
        let pre_claim_timeout = *self.pre_claim_timeout.lock().unwrap();
        let invocation = managed_invocation(
            tool,
            &target.executable,
            permission_mode,
            run_timeout,
            selection.model.as_deref(),
            selection.effort.as_deref(),
        );

        let mut extra_env: Vec<(String, String)> = Vec::new();
        let mut sensitive_values: Vec<String> = Vec::new();
        if tool == LocalCliTool::Claude && target.editor_settings_path.is_some() {
            let inherited =
                cli_adapters::resolve_claude_plugin_env(target.editor_settings_path.as_deref());
            let protector = self.protect_secret.lock().unwrap().clone();
            for var in inherited {
                // Never overwrite an explicitly set non-empty parent process environment variable
                // (e.g. ANTHROPIC_MODEL) with editor plugin fallback values.
                if std::env::var(&var.name)
                    .ok()
                    .is_some_and(|existing| !existing.trim().is_empty())
                {
                    continue;
                }
                if var.sensitive && !var.value.is_empty() {
                    if let Some(ref protect) = protector {
                        protect(&var.value);
                    }
                    sensitive_values.push(var.value.clone());
                }
                extra_env.push((var.name, var.value));
            }
        }

        let execution = Execution::new(tool, selection, &cwd, &extra_env, &invocation.args);
        slot_guard.run_id = execution.run_id.clone();
        {
            let mut guard = inner.lock().unwrap();
            if let Some(active) = guard.active.get_mut(&task_id) {
                active.run_id = execution.run_id.clone();
            }
        }
        if let Err(err) = record_local_execution(
            &ledger,
            &inner,
            &task_id,
            execution.clone(),
            auto_dispatch.map(|_| reservation.entry.routing_generation),
        ) {
            let wake_slot = {
                let mut guard = inner.lock().unwrap();
                guard.active.remove(&task_id);
                if let Some(change_seq) = auto_dispatch {
                    guard.auto_dispatched.remove(&(task_id.clone(), change_seq));
                    if guard.auto_preflight_failures.len() > 512 {
                        guard.auto_preflight_failures.clear();
                    }
                    let count = guard
                        .auto_preflight_failures
                        .entry((task_id.clone(), change_seq))
                        .or_insert(0);
                    *count = count.saturating_add(1);
                }
                let now = now_iso();
                Self::insert_run_view(
                    &mut guard,
                    &task_id,
                    CliRunView {
                        task_id: task_id.clone(),
                        tool,
                        state: "failed",
                        started_at: view.started_at.clone(),
                        finished_at: Some(now),
                        exit_code: None,
                        output_tail: None,
                        error: Some(err.clone()),
                    },
                );
                std::mem::take(&mut guard.pending_slot_wakeup)
            };
            (on_change)();
            if wake_slot {
                self.notify_reservation_released();
            }
            slot_guard.armed = false;
            return Err(AutoStartError::Failed(err));
        }

        let run_seq = self.alloc_run_seq();
        if let Some(rt) = ledger.upgrade()
            && !rt.begin_managed_cli_launch(&task_id, tool.id(), run_seq)
        {
            let err = "failed to persist managed CLI launch metadata".to_owned();
            let mut failed_exec = execution;
            failed_exec.finished_at = Some(now_iso());
            failed_exec.outcome = "failed".into();
            let _ = record_local_execution(&ledger, &inner, &task_id, failed_exec, None);
            let wake_slot = {
                let mut guard = inner.lock().unwrap();
                guard.active.remove(&task_id);
                if let Some(change_seq) = auto_dispatch {
                    guard.auto_dispatched.remove(&(task_id.clone(), change_seq));
                    if guard.auto_preflight_failures.len() > 512 {
                        guard.auto_preflight_failures.clear();
                    }
                    let count = guard
                        .auto_preflight_failures
                        .entry((task_id.clone(), change_seq))
                        .or_insert(0);
                    *count = count.saturating_add(1);
                }
                Self::insert_run_view(
                    &mut guard,
                    &task_id,
                    CliRunView {
                        task_id: task_id.clone(),
                        tool,
                        state: "failed",
                        started_at: view.started_at.clone(),
                        finished_at: Some(now_iso()),
                        exit_code: None,
                        output_tail: None,
                        error: Some(err.clone()),
                    },
                );
                std::mem::take(&mut guard.pending_slot_wakeup)
            };
            (on_change)();
            if wake_slot {
                self.notify_reservation_released();
            }
            slot_guard.armed = false;
            return Err(AutoStartError::Failed(err));
        }

        let cancelled_before_spawn = {
            let mut guard = inner.lock().unwrap();
            if let Some(change_seq) = auto_dispatch {
                guard
                    .auto_preflight_failures
                    .remove(&(task_id.clone(), change_seq));
            } else {
                guard
                    .auto_preflight_failures
                    .retain(|(id, _), _| id != &task_id);
            }
            guard.active.get(&task_id).is_none_or(|run| run.cancelled)
                || cancel_rx.try_recv().is_ok()
        };
        if cancelled_before_spawn {
            if let Some(rt) = ledger.upgrade() {
                rt.clear_managed_cli_session(&task_id, Some(run_seq));
            }
            finish_run(
                &ledger,
                execution,
                &inner,
                &on_change,
                &on_finished,
                &task_id,
                "stopped",
                None,
                None,
                Some("stopped by user".to_owned()),
            );
            let stopped = inner
                .lock()
                .unwrap()
                .runs
                .get(&task_id)
                .cloned()
                .unwrap_or(CliRunView {
                    state: "stopped",
                    finished_at: Some(now_iso()),
                    error: Some("stopped by user".to_owned()),
                    ..view
                });
            slot_guard.armed = false;
            return Ok(stopped);
        }
        let on_abnormal_exit = self.on_abnormal_exit.clone();

        let prompt = if ledger.strong_count() > 0 {
            format!(
                "{prompt}\n- Include cli_run_id \"{}\" in muselink_claim_task for this launch.",
                execution.run_id
            )
        } else {
            prompt
        };
        let expected_desktop_target = target
            .desktop_fingerprint
            .map(|fp| (target.executable.clone(), fp));
        #[cfg(test)]
        let before_spawn = self.before_spawn.lock().unwrap().clone();
        tauri::async_runtime::spawn(async move {
            run_managed_cli(
                ledger,
                execution,
                inner,
                on_change,
                on_finished,
                post_exit_check,
                on_abnormal_exit,
                is_still_unclaimed,
                auth_cooldown_until,
                task_id,
                run_seq,
                tool,
                invocation,
                expected_desktop_target,
                extra_env,
                sensitive_values,
                cwd,
                prompt,
                run_timeout,
                pre_claim_timeout,
                cancel_rx,
                slot_guard,
                #[cfg(test)]
                before_spawn,
            )
            .await;
        });

        Ok(view)
    }

    #[cfg(test)]
    pub(crate) fn start_run(
        &self,
        task_id: String,
        tool: LocalCliTool,
        cwd: PathBuf,
        prompt: String,
        permission_mode: CliPermissionMode,
    ) -> Result<CliRunView, String> {
        self.start_run_with_timeout(
            task_id,
            tool,
            cwd,
            prompt,
            permission_mode,
            DEFAULT_CLI_RUN_TIMEOUT,
        )
    }

    #[cfg(test)]
    pub(crate) fn start_run_with_timeout(
        &self,
        task_id: String,
        tool: LocalCliTool,
        cwd: PathBuf,
        prompt: String,
        permission_mode: CliPermissionMode,
        run_timeout: Duration,
    ) -> Result<CliRunView, String> {
        self.start_selected(
            Selection::default(),
            Ledger::new(),
            self.reserve_manual(&task_id, tool, 0)?,
            || Ok(()),
            cwd,
            prompt,
            permission_mode,
            run_timeout,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_selected<G>(
        &self,
        selection: Selection,
        ledger: Ledger,
        reservation: AutoDispatchReservation,
        route_guard: impl FnOnce() -> Result<G, AutoStartError>,
        cwd: PathBuf,
        prompt: String,
        permission_mode: CliPermissionMode,
        run_timeout: Duration,
    ) -> Result<CliRunView, String> {
        self.start_run_inner(
            selection,
            ledger,
            reservation,
            route_guard,
            cwd,
            prompt,
            permission_mode,
            run_timeout,
            None,
        )
        .map_err(|err| match err {
            AutoStartError::AlreadyActive => {
                "a local CLI run is already active for this task".to_owned()
            }
            AutoStartError::Failed(msg) => msg,
            AutoStartError::RouteChanged => msg(
                "任务状态或 CLI 配置已变更，请刷新后重试",
                "Task or CLI configuration changed; refresh and retry",
                "タスクまたは CLI 設定が変更されました。更新してから再試行してください",
                "작업 또는 CLI 설정이 변경되었습니다. 새로고침 후 다시 시도하세요",
            ),
            AutoStartError::AtCapacity
            | AutoStartError::ToolCooldown(_)
            | AutoStartError::AlreadyDispatched
            | AutoStartError::RetryExhausted => "unable to start local CLI run".to_owned(),
        })
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_auto_run(
        &self,
        task_id: String,
        change_seq: u64,
        max_concurrent: usize,
        tool: LocalCliTool,
        cwd: PathBuf,
        prompt: String,
        permission_mode: CliPermissionMode,
    ) -> Result<CliRunView, AutoStartError> {
        self.start_auto_run_with_timeout(
            task_id,
            change_seq,
            max_concurrent,
            tool,
            cwd,
            prompt,
            permission_mode,
            DEFAULT_CLI_RUN_TIMEOUT,
        )
    }

    #[allow(clippy::too_many_arguments)]
    #[cfg(test)]
    pub(crate) fn start_auto_run_with_timeout(
        &self,
        task_id: String,
        change_seq: u64,
        max_concurrent: usize,
        tool: LocalCliTool,
        cwd: PathBuf,
        prompt: String,
        permission_mode: CliPermissionMode,
        run_timeout: Duration,
    ) -> Result<CliRunView, AutoStartError> {
        self.start_auto_selected(
            Selection::default(),
            Ledger::new(),
            self.reserve_auto_dispatch(&task_id, tool, 0, change_seq, max_concurrent)?,
            change_seq,
            || Ok(()),
            cwd,
            prompt,
            permission_mode,
            run_timeout,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_auto_selected<G>(
        &self,
        selection: Selection,
        ledger: Ledger,
        reservation: AutoDispatchReservation,
        change_seq: u64,
        route_guard: impl FnOnce() -> Result<G, AutoStartError>,
        cwd: PathBuf,
        prompt: String,
        permission_mode: CliPermissionMode,
        run_timeout: Duration,
    ) -> Result<CliRunView, AutoStartError> {
        self.start_run_inner(
            selection,
            ledger,
            reservation,
            route_guard,
            cwd,
            prompt,
            permission_mode,
            run_timeout,
            Some(change_seq),
        )
    }

    pub(crate) fn stop_run(&self, task_id: &str) -> bool {
        self.stop_run_inner(task_id, false)
    }

    pub(crate) fn stop_terminal_run(&self, task_id: &str) {
        self.stop_run_inner(task_id, true);
    }

    fn stop_run_inner(&self, task_id: &str, terminal_cleanup: bool) -> bool {
        let (stopped, cancel_tx, wake_slot) = {
            let mut guard = self.inner.lock().unwrap();
            // No child remains during verification. A terminal ledger update is
            // the awaited signal, not a request to cancel the handshake.
            if terminal_cleanup
                && guard
                    .runs
                    .get(task_id)
                    .is_some_and(|v| v.state == "verifying")
            {
                return false;
            }
            if let Some(run) = guard.active.get_mut(task_id) {
                run.cancelled = true;
                (true, run.cancel_tx.take(), false)
            } else if guard.reservations.remove(task_id).is_some() {
                let wake = std::mem::take(&mut guard.pending_slot_wakeup);
                (true, None, wake)
            } else {
                (false, None, false)
            }
        };
        if let Some(tx) = cancel_tx {
            let _ = tx.send(());
        }
        if wake_slot {
            self.notify_reservation_released();
        }
        stopped
    }

    pub(crate) fn stop_all(&self) {
        let (senders, wake_slot) = {
            let mut guard = self.inner.lock().unwrap();
            let had_reservations = !guard.reservations.is_empty();
            guard.reservations.clear();
            let wake = had_reservations && std::mem::take(&mut guard.pending_slot_wakeup);
            let senders: Vec<oneshot::Sender<()>> = guard
                .active
                .values_mut()
                .filter_map(|run| {
                    run.cancelled = true;
                    run.cancel_tx.take()
                })
                .collect();
            (senders, wake)
        };
        for tx in senders {
            let _ = tx.send(());
        }
        if wake_slot {
            self.notify_reservation_released();
        }
    }
}

fn redact_sensitive_tail(
    output_tail: Option<String>,
    sensitive_values: &[String],
) -> Option<String> {
    let mut text = output_tail?;
    for secret in sensitive_values {
        if !secret.is_empty() && text.contains(secret.as_str()) {
            text = text.replace(secret.as_str(), "[redacted]");
        }
    }
    Some(text)
}

// Only the owner waits for this setsid child. WNOWAIT keeps its PID reserved
// even if the last descendant exits between observing exit and signalling the group.
#[cfg(unix)]
fn observe_cli_exit(pid: libc::pid_t) -> std::io::Result<bool> {
    loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result == 0 {
            return Ok(unsafe { info.si_pid() } == pid);
        }
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

#[cfg(unix)]
fn kill_owned_group(child: &tokio::process::Child) {
    if let Some(pid) = child.id().map(|id| id as libc::pid_t)
        && pid > 1
        && observe_cli_exit(pid).is_ok()
    {
        unsafe {
            libc::killpg(pid, libc::SIGKILL);
        }
    }
}

async fn wait_for_cli_exit(
    child: &mut tokio::process::Child,
) -> std::io::Result<std::process::ExitStatus> {
    #[cfg(unix)]
    if let Some(pid) = child
        .id()
        .map(|id| id as libc::pid_t)
        .filter(|pid| *pid > 1)
    {
        // The wait is cancellable. Never put a blocking waitid on the async executor.
        let mut delay = 5;
        while !observe_cli_exit(pid)? {
            tokio::time::sleep(Duration::from_millis(delay)).await;
            delay = (delay * 2).min(100);
        }
        unsafe {
            libc::killpg(pid, libc::SIGKILL);
        }
    }
    child.wait().await
}

async fn terminate_child_tree(
    child: &mut tokio::process::Child,
    #[cfg(windows)] child_job: &Option<super::job::ChildJob>,
) {
    #[cfg(windows)]
    if let Some(job) = child_job {
        job.terminate();
    }
    #[cfg(unix)]
    kill_owned_group(child);
    let _ = child.kill().await;
    let _ = tokio::time::timeout(OUTPUT_DRAIN_TIMEOUT, child.wait()).await;
}

// The normal finish path owns the slot again as soon as the await returns.
// Dropping the future (or a panicking callback) must not strand capacity.
struct RunSlotGuard {
    inner: Arc<Mutex<RunnerInner>>,
    on_change: Arc<dyn Fn() + Send + Sync>,
    on_finished: RunnerCallbackSlot,
    task_id: String,
    run_id: String,
    armed: bool,
}

impl Drop for RunSlotGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let removed = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.active.get(&self.task_id).map(|r| r.run_id.as_str())
                == Some(self.run_id.as_str())
            {
                guard.active.remove(&self.task_id);
                guard.pending_slot_wakeup = false;
                if let Some(view) = guard.runs.get_mut(&self.task_id)
                    && matches!(view.state, "starting" | "running" | "verifying")
                {
                    view.state = "stopped";
                    view.finished_at = Some(now_iso());
                }
                true
            } else {
                false
            }
        };
        if removed {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                (self.on_change)();
            }));
            let cb = self
                .on_finished
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if let Some(cb) = cb {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    cb();
                }));
            }
        }
    }
}

async fn verify_zero_exit(
    ledger: &Ledger,
    inner: &Mutex<RunnerInner>,
    on_change: &Arc<dyn Fn() + Send + Sync>,
    task_id: &str,
    run_id: &str,
    cancel_rx: &mut oneshot::Receiver<()>,
) -> &'static str {
    use super::agent_tasks::runtime::ZeroExitDeliveryState;

    let Some(runtime) = ledger.upgrade() else {
        return "exited";
    };
    // Subscribe before reading to cover submissions racing process exit.
    let mut changes = runtime.subscribe();
    match runtime.zero_exit_delivery_state(task_id, run_id) {
        ZeroExitDeliveryState::Delivered => return "completed",
        ZeroExitDeliveryState::NotDelivered => return "exited",
        ZeroExitDeliveryState::ClaimedWaiting => {}
    }
    #[cfg(not(test))]
    let timeout = VERIFYING_HANDSHAKE_TIMEOUT;
    #[cfg(test)]
    let timeout = inner.lock().unwrap().verifying_timeout;
    let deadline = tokio::time::Instant::now() + timeout;
    {
        let mut guard = inner.lock().unwrap();
        if let Some(view) = guard.runs.get_mut(task_id) {
            view.state = "verifying";
        }
    }
    on_change();
    loop {
        tokio::select! {
            biased;
            _ = &mut *cancel_rx => break "stopped",
            _ = tokio::time::sleep_until(deadline) => {
                break match runtime.zero_exit_delivery_state(task_id, run_id) {
                    ZeroExitDeliveryState::Delivered => "completed",
                    ZeroExitDeliveryState::ClaimedWaiting | ZeroExitDeliveryState::NotDelivered => "exited",
                };
            }
            changed = changes.changed() => {
                match runtime.zero_exit_delivery_state(task_id, run_id) {
                    ZeroExitDeliveryState::Delivered => break "completed",
                    ZeroExitDeliveryState::NotDelivered => break "exited",
                    ZeroExitDeliveryState::ClaimedWaiting => {
                        if changed.is_err() {
                            break "exited";
                        }
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_managed_cli(
    ledger: Ledger,
    mut execution: Execution,
    inner: Arc<Mutex<RunnerInner>>,
    on_change: Arc<dyn Fn() + Send + Sync>,
    on_finished: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
    post_exit_check: Arc<Mutex<Option<PostExitCheckFn>>>,
    on_abnormal_exit: Arc<Mutex<Option<AbnormalExitFn>>>,
    is_still_unclaimed: Option<UnclaimedCheckFn>,
    auth_cooldown_until: Arc<Mutex<HashMap<LocalCliTool, Instant>>>,
    task_id: String,
    run_seq: u64,
    tool: LocalCliTool,
    invocation: CliInvocation,
    expected_desktop_target: Option<(PathBuf, DesktopFingerprint)>,
    extra_env: Vec<(String, String)>,
    sensitive_values: Vec<String>,
    cwd: PathBuf,
    prompt: String,
    run_timeout: Duration,
    pre_claim_timeout: Duration,
    mut cancel_rx: oneshot::Receiver<()>,
    mut slot_guard: RunSlotGuard,
    #[cfg(test)] before_spawn: Option<Arc<dyn Fn() + Send + Sync>>,
) {
    let early_cancelled = {
        let guard = inner.lock().unwrap();
        guard.active.get(&task_id).is_none_or(|run| run.cancelled) || cancel_rx.try_recv().is_ok()
    };
    if early_cancelled {
        if let Some(rt) = ledger.upgrade() {
            rt.clear_managed_cli_session(&task_id, Some(run_seq));
        }
        finish_run(
            &ledger,
            execution,
            &inner,
            &on_change,
            &on_finished,
            &task_id,
            "stopped",
            None,
            None,
            Some("stopped by user".to_owned()),
        );
        slot_guard.armed = false;
        return;
    }
    if let Some((expected_path, expected_fp)) = expected_desktop_target
        && desktop_fingerprint(&expected_path).as_ref() != Some(&expected_fp)
    {
        if let Some(rt) = ledger.upgrade() {
            rt.clear_managed_cli_session(&task_id, Some(run_seq));
        }
        finish_run(
            &ledger,
            execution,
            &inner,
            &on_change,
            &on_finished,
            &task_id,
            "failed",
            None,
            None,
            Some(desktop_verify_failed_msg()),
        );
        slot_guard.armed = false;
        return;
    }
    let started_instant = Instant::now();
    let mut cmd = tokio::process::Command::new(&invocation.program);
    apply_invocation_to_command(&mut cmd, &invocation);
    cmd.current_dir(&cwd)
        .env("NO_COLOR", "1")
        .env("FORCE_COLOR", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (k, v) in &extra_env {
        cmd.env(k, v);
    }

    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    #[cfg(test)]
    if let Some(hook) = before_spawn {
        hook();
    }

    // Serialize the final cancellation check with synchronous `cmd.spawn()` under `inner`
    // (no `.await` while held) so `stop_run` cannot race into the spawn window.
    let spawn_result = {
        let guard = inner.lock().unwrap();
        let cancelled = guard.active.get(&task_id).is_none_or(|run| run.cancelled)
            || cancel_rx.try_recv().is_ok();
        if cancelled { None } else { Some(cmd.spawn()) }
    };
    let mut child = match spawn_result {
        None => {
            if let Some(rt) = ledger.upgrade() {
                rt.clear_managed_cli_session(&task_id, Some(run_seq));
            }
            finish_run(
                &ledger,
                execution,
                &inner,
                &on_change,
                &on_finished,
                &task_id,
                "stopped",
                None,
                None,
                Some("stopped by user".to_owned()),
            );
            return;
        }
        Some(Ok(child)) => child,
        Some(Err(err)) => {
            if let Some(rt) = ledger.upgrade() {
                rt.clear_managed_cli_session(&task_id, Some(run_seq));
            }
            finish_run(
                &ledger,
                execution,
                &inner,
                &on_change,
                &on_finished,
                &task_id,
                "failed",
                None,
                None,
                Some(format!("failed to start CLI process: {err}")),
            );
            return;
        }
    };

    #[cfg(windows)]
    let child_job = super::job::ChildJob::attach_tokio(&child).ok();

    {
        let mut guard = inner.lock().unwrap();
        if let Some(view) = guard.runs.get_mut(&task_id) {
            view.state = "running";
        }
    }
    (on_change)();

    let stdout_handle = child.stdout.take().map(|mut reader| {
        tauri::async_runtime::spawn(async move {
            const MAX_CLAUDE_ENVELOPE_BYTES: usize = 4 * 1024 * 1024;
            let mut envelope = Vec::new();
            let mut tail = Vec::new();
            let mut chunk = [0u8; 2048];
            while let Ok(n) = reader.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                if tool == LocalCliTool::Claude && envelope.len() <= MAX_CLAUDE_ENVELOPE_BYTES {
                    envelope.extend_from_slice(&chunk[..n]);
                }
                append_tail(&mut tail, &chunk[..n]);
            }
            if tool == LocalCliTool::Claude
                && let Some((models, result)) = cli_model::claude_result(&envelope)
            {
                if !result.trim().is_empty() {
                    tail.clear();
                    append_tail(&mut tail, result.as_bytes());
                }
                return (tail, models);
            }
            (tail, Vec::new())
        })
    });
    let stderr_handle = child.stderr.take().map(|mut reader| {
        tauri::async_runtime::spawn(async move {
            let mut summary = cli_model::CodexOutput::default();
            let mut tail = Vec::new();
            let mut chunk = [0u8; 2048];
            while let Ok(n) = reader.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                if tool == LocalCliTool::Codex {
                    summary.feed(&chunk[..n]);
                }
                append_tail(&mut tail, &chunk[..n]);
            }
            (tail, summary.models, summary.effort)
        })
    });

    let mut stopped_by_user = false;
    let mut timed_out_reason: Option<(bool, Duration)> = None;
    let total_deadline = tokio::time::Instant::now() + run_timeout;

    if let Some(mut stdin) = child.stdin.take() {
        if cancel_rx.try_recv().is_ok() {
            stopped_by_user = true;
            drop(stdin);
        } else {
            let write_prompt = async {
                let _ = stdin.write_all(prompt.as_bytes()).await;
                let _ = stdin.write_all(b"\n").await;
                let _ = stdin.shutdown().await;
            };
            tokio::select! {
                biased;
                _ = &mut cancel_rx => {
                    stopped_by_user = true;
                    drop(stdin);
                }
                _ = tokio::time::sleep_until(total_deadline) => {
                    timed_out_reason = Some((false, run_timeout));
                    drop(stdin);
                }
                _ = write_prompt => {}
            }
        }
    }

    let exit_status = if stopped_by_user || timed_out_reason.is_some() {
        #[cfg(windows)]
        terminate_child_tree(&mut child, &child_job).await;
        #[cfg(unix)]
        terminate_child_tree(&mut child).await;
        None
    } else {
        let total_sleep = tokio::time::sleep_until(total_deadline);
        tokio::pin!(total_sleep);
        let pre_claim_active = is_still_unclaimed.is_some() && pre_claim_timeout < run_timeout;
        let pre_claim_sleep = tokio::time::sleep(pre_claim_timeout);
        tokio::pin!(pre_claim_sleep);
        let mut pre_claim_checked = !pre_claim_active;

        loop {
            tokio::select! {
                status = wait_for_cli_exit(&mut child) => {
                    break status.ok();
                }
                _ = &mut cancel_rx => {
                    stopped_by_user = true;
                    #[cfg(windows)]
                    terminate_child_tree(&mut child, &child_job).await;
                    #[cfg(unix)]
                    terminate_child_tree(&mut child).await;
                    break None;
                }
                _ = &mut pre_claim_sleep, if !pre_claim_checked => {
                    pre_claim_checked = true;
                    if let Some(ref check) = is_still_unclaimed
                        && check(&task_id)
                    {
                        timed_out_reason = Some((true, pre_claim_timeout));
                        #[cfg(windows)]
                        terminate_child_tree(&mut child, &child_job).await;
                        #[cfg(unix)]
                        terminate_child_tree(&mut child).await;
                        break None;
                    }
                }
                _ = &mut total_sleep => {
                    timed_out_reason = Some((false, run_timeout));
                    #[cfg(windows)]
                    terminate_child_tree(&mut child, &child_job).await;
                    #[cfg(unix)]
                    terminate_child_tree(&mut child).await;
                    break None;
                }
            }
        }
    };

    #[cfg(windows)]
    drop(child_job);

    let mut stdout_raw = Vec::new();
    let mut stderr_raw = Vec::new();
    if let Some(handle) = stdout_handle
        && let Ok(Ok(bytes)) = tokio::time::timeout(OUTPUT_DRAIN_TIMEOUT, handle).await
    {
        stdout_raw = bytes.0;
        execution.reported.extend(bytes.1);
    }
    if let Some(handle) = stderr_handle
        && let Ok(Ok(bytes)) = tokio::time::timeout(OUTPUT_DRAIN_TIMEOUT, handle).await
    {
        stderr_raw = bytes.0;
        execution.reported.extend(bytes.1);
        if execution.reported_effort.is_none() {
            execution.reported_effort = bytes.2;
        }
    }
    let stderr_tail = redact_sensitive_tail(tail_string(&stderr_raw), &sensitive_values);
    let mut combined = Vec::new();
    append_tail(&mut combined, &stdout_raw);
    if !combined.is_empty() && !stderr_raw.is_empty() {
        append_tail(&mut combined, b"\n");
    }
    append_tail(&mut combined, &stderr_raw);
    let output_tail = redact_sensitive_tail(tail_string(&combined), &sensitive_values);

    let record_auth_cooldown_if_needed = |stderr: Option<&str>| {
        if tool == LocalCliTool::Antigravity && cli_adapters::looks_like_agy_auth_required(stderr) {
            auth_cooldown_until
                .lock()
                .unwrap()
                .insert(tool, Instant::now() + AUTH_AUTO_DISPATCH_COOLDOWN);
        }
    };

    if let Some((pre_claim, limit)) = timed_out_reason {
        record_auth_cooldown_if_needed(stderr_tail.as_deref());
        let err_msg =
            cli_adapters::diagnose_timeout_error(tool, pre_claim, limit, stderr_tail.as_deref());
        complete_run_state(
            &ledger,
            execution,
            &inner,
            &on_change,
            &task_id,
            "failed",
            None,
            output_tail,
            Some(err_msg.clone()),
        );
        let abnormal_cb = on_abnormal_exit.lock().unwrap().clone();
        if let Some(cb) = abnormal_cb {
            let tid = task_id.clone();
            let err_copy = err_msg.clone();
            let _ = tauri::async_runtime::spawn_blocking(move || {
                cb(&tid, tool, run_seq, None, Some(&err_copy));
            })
            .await;
        } else if let Some(rt) = ledger.upgrade() {
            rt.clear_managed_cli_session(&task_id, Some(run_seq));
        }
        notify_run_finished(&on_finished);
        slot_guard.armed = false;
        return;
    }

    let stopped_during_drain = inner
        .lock()
        .unwrap()
        .active
        .get(&task_id)
        .is_some_and(|run| run.cancelled);
    if stopped_by_user || stopped_during_drain {
        if let Some(rt) = ledger.upgrade() {
            rt.clear_managed_cli_session(&task_id, Some(run_seq));
        }
        finish_run(
            &ledger,
            execution,
            &inner,
            &on_change,
            &on_finished,
            &task_id,
            "stopped",
            None,
            output_tail,
            None,
        );
        slot_guard.armed = false;
        return;
    }

    match exit_status {
        Some(status) if status.success() => {
            let verifier = post_exit_check.lock().unwrap().clone();
            // For Antigravity, inspect stderr only so stdout prose quoting soft-deny strings
            // cannot trigger false positives.
            let check_tail = if tool == LocalCliTool::Antigravity {
                stderr_tail.as_deref()
            } else {
                output_tail.as_deref()
            };
            let was_claimed_waiting = ledger.upgrade().is_some_and(|rt| {
                rt.is_task_claimed_without_submission_for_run(&task_id, &execution.run_id)
            });
            // Give a claimed task its bounded verifying handshake before running
            // stalled soft-deny diagnostics so in-flight MCP submissions are not
            // misclassified as failures. Unclaimed tasks still diagnose immediately.
            let state = verify_zero_exit(
                &ledger,
                &inner,
                &on_change,
                &task_id,
                &execution.run_id,
                &mut cancel_rx,
            )
            .await;
            let should_diagnose = state == "exited"
                && (!was_claimed_waiting
                    || ledger.upgrade().is_some_and(|rt| {
                        rt.is_task_claimed_without_submission_for_run(&task_id, &execution.run_id)
                    }));
            let unclaimed_error = if should_diagnose {
                verifier.and_then(|cb| cb(&task_id, &execution.run_id, tool, check_tail))
            } else {
                None
            };
            if let Some(err_msg) = unclaimed_error {
                if let Some(rt) = ledger.upgrade() {
                    rt.clear_managed_cli_session(&task_id, Some(run_seq));
                }
                record_auth_cooldown_if_needed(stderr_tail.as_deref());
                finish_run(
                    &ledger,
                    execution,
                    &inner,
                    &on_change,
                    &on_finished,
                    &task_id,
                    "failed",
                    status.code(),
                    output_tail,
                    Some(err_msg),
                );
            } else {
                finish_run(
                    &ledger,
                    execution,
                    &inner,
                    &on_change,
                    &on_finished,
                    &task_id,
                    state,
                    status.code(),
                    output_tail,
                    None,
                );
            }
        }
        Some(status) => {
            let code = status.code();
            record_auth_cooldown_if_needed(stderr_tail.as_deref());
            let err_msg = diagnose_cli_exit_error(
                tool,
                code,
                started_instant.elapsed(),
                output_tail.as_deref(),
                stderr_tail.as_deref(),
            );
            // 先标记 failed 并释放 active 槽位，避免在 Git 证据采集期间 UI 误显 running 且占用并发槽位。
            complete_run_state(
                &ledger,
                execution,
                &inner,
                &on_change,
                &task_id,
                "failed",
                code,
                output_tail,
                Some(err_msg.clone()),
            );
            let abnormal_cb = on_abnormal_exit.lock().unwrap().clone();
            if let Some(cb) = abnormal_cb {
                let tid = task_id.clone();
                let err_copy = err_msg.clone();
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    cb(&tid, tool, run_seq, code, Some(&err_copy));
                })
                .await;
            }
            notify_run_finished(&on_finished);
        }
        None => {
            let err_msg = "failed to wait for CLI process".to_owned();
            complete_run_state(
                &ledger,
                execution,
                &inner,
                &on_change,
                &task_id,
                "failed",
                None,
                output_tail,
                Some(err_msg.clone()),
            );
            let abnormal_cb = on_abnormal_exit.lock().unwrap().clone();
            if let Some(cb) = abnormal_cb {
                let tid = task_id.clone();
                let err_copy = err_msg.clone();
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    cb(&tid, tool, run_seq, None, Some(&err_copy));
                })
                .await;
            }
            notify_run_finished(&on_finished);
        }
    }
    slot_guard.armed = false;
}

fn record_local_execution(
    ledger: &Ledger,
    inner: &Mutex<RunnerInner>,
    task_id: &str,
    execution: Execution,
    auto_generation: Option<u64>,
) -> Result<(), String> {
    if let Some(runtime) = ledger.upgrade()
        && let Err(summary) = runtime.record_execution(task_id, execution, auto_generation)
    {
        let diagnostic = inner.lock().unwrap().local_diagnostic.clone();
        if let Some(log) = diagnostic {
            log(&summary);
        }
        return Err(summary);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn complete_run_state(
    ledger: &Ledger,
    mut execution: Execution,
    inner: &Arc<Mutex<RunnerInner>>,
    on_change: &Arc<dyn Fn() + Send + Sync>,
    task_id: &str,
    state: &'static str,
    exit_code: Option<i32>,
    output_tail: Option<String>,
    error: Option<String>,
) {
    execution.finished_at = Some(now_iso());
    execution.outcome = state.into();
    let _ = record_local_execution(ledger, inner, task_id, execution, None);
    {
        let mut guard = inner.lock().unwrap();
        guard.active.remove(task_id);
        guard.pending_slot_wakeup = false;
        if let Some(view) = guard.runs.get_mut(task_id) {
            view.state = state;
            view.finished_at = Some(now_iso());
            view.exit_code = exit_code;
            view.output_tail = output_tail;
            view.error = error;
        }
    }
    (on_change)();
}

fn notify_run_finished(on_finished: &Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>) {
    let cb = on_finished.lock().unwrap().clone();
    if let Some(cb) = cb {
        cb();
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_run(
    ledger: &Ledger,
    execution: Execution,
    inner: &Arc<Mutex<RunnerInner>>,
    on_change: &Arc<dyn Fn() + Send + Sync>,
    on_finished: &Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
    task_id: &str,
    state: &'static str,
    exit_code: Option<i32>,
    output_tail: Option<String>,
    error: Option<String>,
) {
    complete_run_state(
        ledger,
        execution,
        inner,
        on_change,
        task_id,
        state,
        exit_code,
        output_tail,
        error,
    );
    notify_run_finished(on_finished);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p2_desktop_binary(base: &Path, folder: &str) -> PathBuf {
        let dir = base.join(folder).join("resources");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(if cfg!(windows) { "codex.exe" } else { "codex" });
        std::fs::write(&path, b"fixture").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    #[test]
    fn p2_desktop_priority_rejection_and_fingerprint_refresh() {
        use LocalCliTool::Codex;
        let isolated_cache = Mutex::new(DesktopProbeCache::new());
        let base =
            std::env::temp_dir().join(format!("muse-desktop-{}", crate::core::token::generate()));
        let first = p2_desktop_binary(&base, "v1");
        let next = p2_desktop_binary(&base, "v2");
        let calls = std::cell::Cell::new(0);
        let detect = |custom: Option<&Path>, auto: bool, path: &Path, success: bool| {
            let paths = custom
                .map(|p| (Codex, p.display().to_string()))
                .into_iter()
                .collect();
            probe_tools_with_cache(
                &paths,
                |_| auto.then(|| base.join("standalone")),
                || vec![path.to_owned()],
                |actual| {
                    assert_eq!(actual, std::fs::canonicalize(path).unwrap());
                    calls.set(calls.get() + 1);
                    cli_adapters::probe_output_looks_valid(
                        Codex,
                        if success {
                            "Usage: codex exec"
                        } else {
                            "Desktop launcher"
                        },
                    )
                },
                &isolated_cache,
            )
            .into_iter()
            .find(|d| d.tool == Codex)
            .unwrap()
        };
        let broken = detect(Some(&base.join("missing.exe")), true, &first, true);
        assert!(!broken.available && broken.custom_path_error.is_some());
        assert_eq!(broken.source, DetectedCliSource::Custom);
        assert_eq!(
            detect(None, true, &first, true).source,
            DetectedCliSource::Auto
        );
        let launcher = base.join(first.file_name().unwrap());
        std::fs::copy(&first, &launcher).unwrap();
        assert!(!detect(None, false, &launcher, true).available);
        assert_eq!(calls.get(), 0);
        assert!(!detect(None, false, &first, false).available);
        assert!(!detect(None, false, &first, true).available);
        assert_eq!(calls.get(), 1);
        std::fs::write(&first, b"new binary").unwrap();
        let found = detect(None, false, &first, true);
        assert!(found.available);
        assert_eq!(found.source, DetectedCliSource::DesktopApp);
        assert_eq!(found.source_detail.as_deref(), Some("Codex Desktop"));
        assert_eq!(serde_json::to_value(found.source).unwrap(), "desktop_app");
        assert!(detect(None, false, &first, false).available);
        assert_eq!(calls.get(), 2);
        assert!(detect(None, false, &next, true).available);
        assert_eq!(calls.get(), 3);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cli_exit_cleans_group_before_reaping_leader() {
        use tokio::io::AsyncReadExt;
        let mut cmd = tokio::process::Command::new("/bin/sh");
        cmd.args(["-c", "sleep 10 & echo ready; exit 7"])
            .stdout(std::process::Stdio::piped());
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().unwrap();
        let mut pipe = child.stdout.take().unwrap();
        let status = tokio::time::timeout(Duration::from_secs(3), wait_for_cli_exit(&mut child))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(status.code(), Some(7));
        assert!(child.id().is_none());
        let mut output = String::new();
        tokio::time::timeout(Duration::from_secs(2), pipe.read_to_string(&mut output))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(output.trim(), "ready");
    }

    #[tokio::test]
    async fn p2_desktop_probe_checks_arguments_output_and_timeout() {
        let base =
            std::env::temp_dir().join(format!("muse-probe-{}", crate::core::token::generate()));
        std::fs::create_dir_all(&base).unwrap();
        let valid = write_test_script(
            &base,
            "probe",
            "@echo off\r\nif not \"%~1\"==\"exec\" exit /b 1\r\nif not \"%~2\"==\"--help\" exit /b 1\r\necho Usage: codex exec\r\n",
            "#!/bin/sh\n[ \"$1 $2\" = 'exec --help' ] || exit 1\necho 'Usage: codex exec'\n",
        );
        assert!(desktop_probe(&valid));
        let silent = write_test_script(
            &base,
            "silent",
            "@echo off\r\nexit /b 0\r\n",
            "#!/bin/sh\nexit 0\n",
        );
        assert!(!desktop_probe(&silent));
        let slow = write_test_script(
            &base,
            "slow",
            "@echo off\r\nping -n 15 127.0.0.1 >nul\r\necho Usage: codex exec\r\n",
            "#!/bin/sh\nsleep 15\necho 'Usage: codex exec'\n",
        );
        let start = Instant::now();
        assert!(!desktop_probe(&slow));
        assert!(start.elapsed() < Duration::from_secs(9));
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn p2_desktop_rejects_symlink_escape_before_probe() {
        let base =
            std::env::temp_dir().join(format!("muse-link-{}", crate::core::token::generate()));
        let real = p2_desktop_binary(&base, "outside");
        let link = base.join("Codex");
        #[cfg(unix)]
        std::os::unix::fs::symlink(base.join("outside"), &link).unwrap();
        #[cfg(windows)]
        if let Err(err) = std::os::windows::fs::symlink_dir(base.join("outside"), &link) {
            assert!(
                matches!(err.raw_os_error(), Some(5 | 1314))
                    && std::env::var_os("MUSE_CONNECTOR_REQUIRE_SYMLINK_TESTS").is_none(),
                "{err}"
            );
            std::fs::remove_dir_all(base).unwrap();
            return;
        }
        let path = link.join("resources").join(real.file_name().unwrap());
        assert!(path.is_file());
        assert!(
            verified_desktop_cli(&path, &|_| panic!("must reject link before probing")).is_none()
        );
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn p2_desktop_protection_denies_agent_write() {
        use crate::core::access::{AccessPolicy, GrantScope, Operation, ScopeMode};
        use crate::core::access_runtime::AccessRuntime;
        use crate::profile::{ProfileKind, RuntimeProfile};
        let base =
            std::env::temp_dir().join(format!("muse-protect-{}", crate::core::token::generate()));
        let path = p2_desktop_binary(&base, "bin");
        let tools = probe_tools_with(&BTreeMap::new(), |_| None, || vec![path.clone()], |_| true);
        let protected = protected_cli_write_paths_with_detected(&BTreeMap::new(), &tools);
        assert!(protected.contains(&path));
        assert!(protected.contains(&std::fs::canonicalize(&path).unwrap()));
        let home = base.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let (access, err) = AccessRuntime::open(&RuntimeProfile {
            home,
            kind: ProfileKind::Development,
            onboarding_qa: false,
        });
        assert!(err.is_none());
        access
            .save(
                AccessPolicy {
                    mode: ScopeMode::Folders,
                    roots: [("work".into(), base.join("bin"))].into(),
                    read: GrantScope::Folders,
                    write: GrantScope::Folders,
                    search: GrantScope::Folders,
                    ..Default::default()
                },
                false,
            )
            .unwrap();
        let relative = format!("resources/{}", path.file_name().unwrap().to_str().unwrap());
        let resolve = |op| access.resolve_agent_target(op, "work", &relative);
        assert!(resolve(Operation::Write).is_ok());
        access.apply_cli_write_protection(protected);
        assert!(access.is_write_protected_path(&std::fs::canonicalize(&path).unwrap()));
        assert!(resolve(Operation::Write).is_err());
        assert!(resolve(Operation::Read).is_ok());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn stale_probe_cannot_block_or_replace_new_paths() {
        use std::sync::mpsc;
        for operation in ["cached", "refresh", "set"] {
            let paths = |name: &str| BTreeMap::from([(LocalCliTool::Codex, name.to_owned())]);
            let mut runner = CliRunner::new(paths("demo-old"), Arc::new(|| {}));
            let (started, ready) = mpsc::channel();
            let (resume, wait) = mpsc::channel();
            let wait = Mutex::new(wait);
            let first = std::sync::atomic::AtomicBool::new(true);
            let inner = runner.inner.clone();
            runner.before_probe = Some(Arc::new(move || {
                if first.swap(false, Ordering::SeqCst) {
                    assert!(inner.try_lock().is_ok());
                    started.send(()).unwrap();
                    wait.lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(10))
                        .unwrap();
                }
            }));
            let runner = Arc::new(runner);
            let slow = runner.clone();
            let worker = std::thread::spawn(move || match operation {
                "cached" => slow.detected_tools(),
                "refresh" => slow.refresh_detected_tools(),
                _ => slow.set_custom_paths(paths("demo-old")),
            });
            ready.recv_timeout(Duration::from_secs(5)).unwrap();
            runner.set_custom_paths(paths("demo-new"));
            resume.send(()).unwrap();
            worker.join().unwrap();
            let guard = runner.inner.lock().unwrap();
            assert_eq!(guard.custom_paths, paths("demo-new"));
            let cached = guard
                .detected_cache
                .as_ref()
                .unwrap()
                .iter()
                .find(|t| t.tool == LocalCliTool::Codex)
                .unwrap();
            assert_eq!(cached.custom_path.as_deref(), Some("demo-new"));
        }
    }

    #[test]
    fn managed_model_args_preserve_stdin_and_permissions() {
        for tool in [
            LocalCliTool::Codex,
            LocalCliTool::Claude,
            LocalCliTool::Antigravity,
        ] {
            for mode in [
                CliPermissionMode::WorkspaceAuto,
                CliPermissionMode::ToolDefault,
            ] {
                let make = |model, effort| {
                    managed_invocation(
                        tool,
                        Path::new("tool"),
                        mode,
                        DEFAULT_CLI_RUN_TIMEOUT,
                        model,
                        effort,
                    )
                    .args
                };
                let base = make(None, None);
                let mut selected = make(Some("custom/model"), None);
                let pos = selected.iter().position(|v| v == "--model").unwrap();
                assert_eq!(selected[pos + 1], "custom/model");
                selected.drain(pos..pos + 2);
                assert_eq!(base, selected);
                let with_effort = make(Some("custom/model"), Some("high"));
                if tool == LocalCliTool::Codex {
                    assert_eq!(base.last().unwrap(), "-");
                    assert_eq!(with_effort.last().unwrap(), "-");
                    assert!(
                        with_effort
                            .iter()
                            .any(|v| v == "model_reasoning_effort=high")
                    );
                } else {
                    let epos = with_effort.iter().position(|v| v == "--effort").unwrap();
                    assert_eq!(with_effort[epos + 1], "high");
                }
            }
        }
    }
    #[test]
    fn builds_expected_cli_invocations_for_permission_modes() {
        let claude_auto = build_cli_invocation(
            LocalCliTool::Claude,
            Path::new("claude"),
            CliPermissionMode::WorkspaceAuto,
        );
        assert_eq!(
            claude_auto.args,
            vec![
                "-p",
                "--permission-mode",
                "acceptEdits",
                "--allowedTools",
                "mcp__muselink__*",
            ]
        );

        let claude_def = build_cli_invocation(
            LocalCliTool::Claude,
            Path::new("claude"),
            CliPermissionMode::ToolDefault,
        );
        assert_eq!(claude_def.args, vec!["-p"]);

        let codex_auto = build_cli_invocation(
            LocalCliTool::Codex,
            Path::new("codex"),
            CliPermissionMode::WorkspaceAuto,
        );
        assert_eq!(
            codex_auto.args,
            vec![
                "exec",
                "-c",
                "approval_policy=never",
                "-c",
                "mcp_servers.muselink.default_tools_approval_mode=approve",
                "--sandbox",
                "workspace-write",
                "--skip-git-repo-check",
                "-"
            ]
        );
        assert!(!codex_auto.args.iter().any(|arg| arg == "--full-auto"));

        let codex_def = build_cli_invocation(
            LocalCliTool::Codex,
            Path::new("codex"),
            CliPermissionMode::ToolDefault,
        );
        assert_eq!(codex_def.args, vec!["exec", "--skip-git-repo-check", "-"]);

        let agy_auto = build_cli_invocation_with_timeout(
            LocalCliTool::Antigravity,
            Path::new("agy"),
            CliPermissionMode::WorkspaceAuto,
            Duration::from_secs(900),
        );
        assert_eq!(agy_auto.args[0], "--mode=accept-edits");
        assert_eq!(agy_auto.args[1], "--settings");
        assert!(
            agy_auto.args[2].contains(r#""mcp(muselink/*)""#),
            "settings={}",
            agy_auto.args[2]
        );
        assert_eq!(agy_auto.args[3], "--print-timeout");
        assert_eq!(agy_auto.args[4], "900s");
        assert!(
            !agy_auto
                .args
                .iter()
                .any(|arg| arg == "--dangerously-skip-permissions")
        );

        let agy_def = build_cli_invocation_with_timeout(
            LocalCliTool::Antigravity,
            Path::new("agy"),
            CliPermissionMode::ToolDefault,
            Duration::from_secs(600),
        );
        assert_eq!(agy_def.args, vec!["--print-timeout", "600s"]);
    }

    #[cfg(windows)]
    #[test]
    fn wraps_windows_cmd_scripts_with_comspec() {
        let inv = build_cli_invocation(
            LocalCliTool::Codex,
            Path::new(r"C:\Users\dev\AppData\Roaming\npm\codex.cmd"),
            CliPermissionMode::WorkspaceAuto,
        );
        assert!(
            inv.program
                .to_string_lossy()
                .to_ascii_lowercase()
                .contains("cmd"),
            "expected cmd wrapper, got {:?}",
            inv.program
        );
        assert_eq!(inv.args[0], "/D");
        assert_eq!(inv.args[1], "/S");
        assert_eq!(inv.args[2], "/C");
        assert!(inv.args[3].ends_with("codex.cmd"));
        assert_eq!(inv.args[4], "exec");
        let raw_tail = inv.raw_cmd_tail.as_deref().expect("expected raw_cmd_tail");
        assert!(raw_tail.starts_with("\"\""));
        assert!(raw_tail.ends_with('"'));
        assert!(raw_tail.contains("approval_policy=never"));
        assert!(raw_tail.contains("mcp_servers.muselink.default_tools_approval_mode=approve"));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_batch_with_spaces_and_quoted_args_executes_cleanly() {
        let base =
            std::env::temp_dir().join(format!("muse cli space {}", crate::core::token::generate()));
        std::fs::create_dir_all(&base).unwrap();

        // Reject unsafe cmd.exe metacharacters in batch path
        let bad = base.join("bad&cmd.cmd");
        std::fs::write(&bad, "@echo off\r\necho bad\r\n").unwrap();
        assert!(validate_custom_cli_path(&bad.to_string_lossy()).is_err());

        // Space in both directory and filename
        let bat = base.join("with space.cmd");
        std::fs::write(&bat, "@echo off\r\necho ARGS:%*\r\n").unwrap();
        assert!(validate_custom_cli_path(&bat.to_string_lossy()).is_ok());

        // 1) Probe succeeds on batch path with spaces
        let probe =
            probe_custom_cli_with_timeout(LocalCliTool::Codex, &bat, Duration::from_secs(3))
                .await
                .expect("probe should succeed on batch path with spaces");
        assert!(
            probe.as_deref().unwrap_or("").contains("exec --help"),
            "unexpected probe output: {probe:?}"
        );

        // 2) Full WorkspaceAuto invocation passes all args intact without path truncation
        let inv = build_cli_invocation(LocalCliTool::Codex, &bat, CliPermissionMode::WorkspaceAuto);
        let mut cmd = tokio::process::Command::new(&inv.program);
        apply_invocation_to_command(&mut cmd, &inv);
        cmd.creation_flags(CREATE_NO_WINDOW);
        let out = cmd.output().await.expect("batch command should run");
        assert!(
            out.status.success(),
            "batch with spaces failed: stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("approval_policy=never"), "stdout={stdout}");
        assert!(
            stdout.contains("mcp_servers.muselink.default_tools_approval_mode=approve"),
            "stdout={stdout}"
        );
        assert!(
            stdout.contains("--sandbox workspace-write"),
            "stdout={stdout}"
        );

        // 3) Batch path with spaces + explicit quoted argument also succeeds without cmd.exe stripping path quotes
        let quoted_inv = wrap_invocation(
            &bat,
            vec![
                "exec".into(),
                "-c".into(),
                "approval_policy=\"never\"".into(),
                "--sandbox".into(),
                "workspace-write".into(),
            ],
        );
        let mut cmd2 = tokio::process::Command::new(&quoted_inv.program);
        apply_invocation_to_command(&mut cmd2, &quoted_inv);
        cmd2.creation_flags(CREATE_NO_WINDOW);
        let out2 = cmd2
            .output()
            .await
            .expect("quoted batch command should run");
        assert!(
            out2.status.success(),
            "quoted batch with spaces failed: stderr={}",
            String::from_utf8_lossy(&out2.stderr)
        );
        let stdout2 = String::from_utf8_lossy(&out2.stdout);
        assert!(stdout2.contains("approval_policy"), "stdout2={stdout2}");
        assert!(stdout2.contains("workspace-write"), "stdout2={stdout2}");

        // 4) Antigravity inline JSON --settings with quotes and parentheses survives batch wrapper intact
        let agy_inv = build_cli_invocation_with_timeout(
            LocalCliTool::Antigravity,
            &bat,
            CliPermissionMode::WorkspaceAuto,
            Duration::from_secs(300),
        );
        let mut cmd3 = tokio::process::Command::new(&agy_inv.program);
        apply_invocation_to_command(&mut cmd3, &agy_inv);
        cmd3.creation_flags(CREATE_NO_WINDOW);
        let out3 = cmd3.output().await.expect("agy batch command should run");
        assert!(
            out3.status.success(),
            "agy batch failed: stderr={}",
            String::from_utf8_lossy(&out3.stderr)
        );
        let stdout3 = String::from_utf8_lossy(&out3.stdout);
        assert!(stdout3.contains("--mode=accept-edits"), "stdout3={stdout3}");
        assert!(stdout3.contains("mcp(muselink/*)"), "stdout3={stdout3}");
        assert!(stdout3.contains("300s"), "stdout3={stdout3}");

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn protected_cli_write_paths_includes_symlink_and_real_target() {
        let base = std::env::temp_dir().join(format!(
            "muse-cli-symlink-wp-{}",
            crate::core::token::generate()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let real_target = write_test_script(
            &base,
            "real-codex",
            "@echo off\r\necho Usage: codex exec\r\n",
            "#!/bin/sh\necho 'Usage: codex exec'\n",
        );
        let link_path = base.join(if cfg!(windows) {
            "codex-link.cmd"
        } else {
            "codex-link"
        });

        #[cfg(windows)]
        let link_res = std::os::windows::fs::symlink_file(&real_target, &link_path);
        #[cfg(unix)]
        let link_res = std::os::unix::fs::symlink(&real_target, &link_path);

        if let Err(err) = link_res {
            let require = std::env::var_os("MUSE_CONNECTOR_REQUIRE_SYMLINK_TESTS").is_some();
            if require {
                panic!("failed to create symlink for CLI write-protection test: {err}");
            }
            let _ = std::fs::remove_dir_all(base);
            return;
        }

        assert!(validate_custom_cli_path(&link_path.to_string_lossy()).is_ok());
        let mut map = BTreeMap::new();
        map.insert(
            LocalCliTool::Codex,
            link_path.to_string_lossy().into_owned(),
        );
        let protected = protected_cli_write_paths(&map);
        let canonical_target = std::fs::canonicalize(&real_target).unwrap();
        assert!(
            super::super::access::protected_path(&link_path, &protected),
            "symlink path itself must be write-protected"
        );
        assert!(
            super::super::access::protected_path(&real_target, &protected)
                || super::super::access::protected_path(&canonical_target, &protected),
            "symlink real target must also be write-protected: protected={protected:?}"
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[tokio::test]
    async fn post_exit_unclaimed_zero_exit_marks_run_failed_with_diagnostic() {
        let base = std::env::temp_dir().join(format!(
            "muse-cli-unclaimed-{}",
            crate::core::token::generate()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let script = write_test_script(
            &base,
            "approval-blocked-codex",
            "@echo off\r\necho MCP tool call requires approval, but approval policy is never 1>&2\r\nexit /b 0\r\n",
            "#!/bin/sh\necho 'MCP tool call requires approval, but approval policy is never' >&2\nexit 0\n",
        );

        let mut custom = BTreeMap::new();
        custom.insert(LocalCliTool::Codex, script.to_string_lossy().into_owned());
        let runner = CliRunner::new(custom, Arc::new(|| {}));
        runner.set_post_exit_check(Arc::new(|_task_id, _run_id, tool, tail| {
            Some(diagnose_unclaimed_zero_exit(tool, tail))
        }));

        runner
            .start_run(
                "tsk_unclaimed".into(),
                LocalCliTool::Codex,
                base.clone(),
                "claim task".into(),
                CliPermissionMode::WorkspaceAuto,
            )
            .expect("should start");

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if runner.active_count() == 0 {
                break;
            }
            assert!(Instant::now() < deadline, "timed out waiting for CLI exit");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        let snap = runner.snapshot(
            true,
            Some(LocalCliTool::Codex),
            CliPermissionMode::WorkspaceAuto,
        );
        let run = snap
            .runs
            .iter()
            .find(|r| r.task_id == "tsk_unclaimed")
            .expect("run view should exist");
        assert_eq!(run.state, "failed");
        assert_eq!(run.exit_code, Some(0));
        let err = run.error.as_deref().unwrap_or("");
        assert!(
            err.contains("default_tools_approval_mode"),
            "expected MCP approval remediation hint, got: {err}"
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn p2_reservations_bound_capacity_and_drop_on_unwind() {
        let runner = CliRunner::new(BTreeMap::new(), Arc::new(|| {}));
        let reserve = |id| {
            runner.reserve_auto_dispatch(id, LocalCliTool::Claude, 1, 1, MAX_CONCURRENT_AUTO_RUNS)
        };
        let a = reserve("a").unwrap();
        let b = reserve("b").unwrap();
        assert_eq!(runner.active_and_reserved_count(), 2);
        assert!(matches!(reserve("c"), Err(AutoStartError::AtCapacity)));
        assert!(matches!(reserve("a"), Err(AutoStartError::AlreadyActive)));
        assert!(runner.stop_run("a"));
        let newer = reserve("a").unwrap();
        drop(a);
        assert_eq!(runner.active_and_reserved_count(), 2);
        drop((newer, b));
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _slot = reserve("panic").unwrap();
            panic!("simulated preparation failure");
        }));
        assert!(caught.is_err());
        assert_eq!(runner.active_and_reserved_count(), 0);
    }

    #[tokio::test]
    async fn auto_dispatch_barrier_never_exceeds_max_concurrent_and_retries_missing_cwd() {
        let base = std::env::temp_dir().join(format!(
            "muse-cli-dispatch-{}",
            crate::core::token::generate()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let slow_script = write_test_script(
            &base,
            "slow-codex",
            "@echo off\r\nping -n 4 127.0.0.1 >nul\r\n",
            "#!/bin/sh\nsleep 3\n",
        );

        let mut custom = BTreeMap::new();
        custom.insert(
            LocalCliTool::Codex,
            slow_script.to_string_lossy().into_owned(),
        );
        let runner = Arc::new(CliRunner::new(custom, Arc::new(|| {})));

        // 1) Transient missing cwd fails without consuming auto_dispatched, then succeeds once restored.
        let transient_cwd = base.join("temp-cwd");
        let err = runner
            .start_auto_run(
                "tsk_retry".into(),
                1,
                MAX_CONCURRENT_AUTO_RUNS,
                LocalCliTool::Codex,
                transient_cwd.clone(),
                "go".into(),
                CliPermissionMode::WorkspaceAuto,
            )
            .expect_err("missing cwd should fail");
        assert!(matches!(err, AutoStartError::Failed(_)));
        assert_eq!(runner.active_count(), 0);

        std::fs::create_dir_all(&transient_cwd).unwrap();
        runner
            .start_auto_run(
                "tsk_retry".into(),
                1,
                MAX_CONCURRENT_AUTO_RUNS,
                LocalCliTool::Codex,
                transient_cwd.clone(),
                "go".into(),
                CliPermissionMode::WorkspaceAuto,
            )
            .expect("restored cwd should retry and succeed");
        runner.stop_all();
        let deadline = Instant::now() + Duration::from_secs(4);
        while runner.active_count() > 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(runner.active_count(), 0);

        // 2) 8 parallel callers racing behind a barrier for 4 tasks must never exceed MAX_CONCURRENT_AUTO_RUNS (2).
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let mut handles = Vec::new();
        for _ in 0..8 {
            let r = runner.clone();
            let b = barrier.clone();
            let cwd = base.clone();
            handles.push(std::thread::spawn(move || {
                b.wait();
                for idx in 1..=4 {
                    let _ = r.start_auto_run(
                        format!("tsk_race_{idx}"),
                        1,
                        MAX_CONCURRENT_AUTO_RUNS,
                        LocalCliTool::Codex,
                        cwd.clone(),
                        "go".into(),
                        CliPermissionMode::WorkspaceAuto,
                    );
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(
            runner.active_count(),
            MAX_CONCURRENT_AUTO_RUNS,
            "active runs must never exceed MAX_CONCURRENT_AUTO_RUNS"
        );

        // Stop one active task and verify a waiting 3rd task can immediately take its slot.
        let active_ids = runner.active_task_ids();
        assert_eq!(active_ids.len(), 2);
        let stopped_id = active_ids[0].clone();
        assert!(runner.stop_run(&stopped_id));
        let deadline = Instant::now() + Duration::from_secs(4);
        while runner.active_count() >= MAX_CONCURRENT_AUTO_RUNS && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let mut promoted = false;
        for idx in 1..=4 {
            let id = format!("tsk_race_{idx}");
            if runner
                .start_auto_run(
                    id,
                    1,
                    MAX_CONCURRENT_AUTO_RUNS,
                    LocalCliTool::Codex,
                    base.clone(),
                    "go".into(),
                    CliPermissionMode::WorkspaceAuto,
                )
                .is_ok()
            {
                promoted = true;
                break;
            }
        }
        assert!(promoted, "a queued task should backfill the freed slot");

        runner.stop_all();
        let deadline = Instant::now() + Duration::from_secs(4);
        while runner.active_count() > 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn auto_dispatch_deduplicates_same_task_change_seq() {
        let runner = CliRunner::new(BTreeMap::new(), Arc::new(|| {}));
        assert!(runner.mark_auto_dispatch_once("tsk_1", 10));
        assert!(!runner.mark_auto_dispatch_once("tsk_1", 10));
        assert!(runner.mark_auto_dispatch_once("tsk_1", 11));
    }

    #[test]
    fn append_tail_keeps_bounded_latest_bytes() {
        let mut buf = Vec::new();
        append_tail(&mut buf, &vec![b'a'; MAX_OUTPUT_TAIL_BYTES + 200]);
        assert_eq!(buf.len(), MAX_OUTPUT_TAIL_BYTES);
        append_tail(&mut buf, b"END");
        assert_eq!(buf.len(), MAX_OUTPUT_TAIL_BYTES);
        assert!(buf.ends_with(b"END"));
    }

    #[test]
    fn strip_ansi_escapes_and_flag_diagnostics_work() {
        let dirty = "\x1b[31merror:\x1b[0m unexpected argument '--foo'\x1b]0;title\x07\n";
        assert_eq!(
            strip_ansi_escapes(dirty).trim(),
            "error: unexpected argument '--foo'"
        );
        let msg = diagnose_cli_exit_error(
            LocalCliTool::Codex,
            Some(2),
            Duration::from_millis(500),
            Some("error: unexpected argument '--foo' found"),
            Some("error: unexpected argument '--foo' found"),
        );
        assert!(msg.contains("Codex") && msg.contains("2"));
        let generic = diagnose_cli_exit_error(
            LocalCliTool::Codex,
            Some(1),
            Duration::from_secs(30),
            Some("error: unexpected argument"),
            Some("error: unexpected argument"),
        );
        assert_eq!(generic, "CLI exited with status code 1");
    }

    fn write_test_script(dir: &Path, stem: &str, body_windows: &str, body_unix: &str) -> PathBuf {
        #[cfg(windows)]
        {
            let _ = body_unix;
            let p = dir.join(format!("{stem}.cmd"));
            std::fs::write(&p, body_windows).unwrap();
            p
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = body_windows;
            let p = dir.join(format!("{stem}.sh"));
            std::fs::write(&p, body_unix).unwrap();
            let mut perms = std::fs::metadata(&p).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&p, perms).unwrap();
            p
        }
    }

    #[tokio::test]
    async fn model_flag_reaches_all_three_managed_processes() {
        let dir =
            std::env::temp_dir().join(format!("muse model {}", crate::core::token::generate()));
        std::fs::create_dir_all(&dir).unwrap();
        // Simulate a launcher that forwards arguments, including names with spaces.
        let script = write_test_script(
            &dir,
            "model launcher",
            "@echo off\r\n:next\r\nif \"%~1\"==\"\" exit /b 0\r\nif \"%~1\"==\"--model\" goto model\r\nshift\r\ngoto next\r\n:model\r\necho %~2\r\nexit /b 0\r\n",
            "#!/bin/sh\nwhile [ $# -gt 0 ]; do if [ \"$1\" = '--model' ]; then echo \"$2\"; exit 0; fi; shift; done\nexit 0\n",
        );
        #[cfg(windows)]
        assert!(
            !std::fs::read_to_string(&script)
                .unwrap()
                .replace("\r\n", "")
                .contains('\n')
        );
        for tool in [
            LocalCliTool::Claude,
            LocalCliTool::Codex,
            LocalCliTool::Antigravity,
        ] {
            for model in [None, Some("local test-v1")] {
                let inv = managed_invocation(
                    tool,
                    &script,
                    CliPermissionMode::ToolDefault,
                    DEFAULT_CLI_RUN_TIMEOUT,
                    model,
                    None,
                );
                let (status, out, err) =
                    run_probe(tool, inv, Duration::from_secs(5)).await.unwrap();
                assert!(status.success(), "{tool:?}: {err}");
                assert_eq!(out, model.unwrap_or_default());
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validates_custom_cli_path_rejects_invalid_inputs() {
        let base = std::env::temp_dir().join(format!(
            "muse-cli-validate-{}",
            crate::core::token::generate()
        ));
        std::fs::create_dir_all(&base).unwrap();

        assert!(validate_custom_cli_path("").is_err());
        assert!(validate_custom_cli_path("   ").is_err());
        assert!(validate_custom_cli_path("relative/codex.exe").is_err());
        assert!(validate_custom_cli_path(&base.to_string_lossy()).is_err());
        assert!(validate_custom_cli_path(&base.join("missing.exe").to_string_lossy()).is_err());
        assert!(validate_custom_cli_path(r"\\server\share\codex.exe").is_err());
        assert!(
            validate_custom_cli_path(&format!("{}\n", base.join("codex.exe").display())).is_err()
        );

        #[cfg(windows)]
        {
            let txt = base.join("codex.txt");
            std::fs::write(&txt, "not executable").unwrap();
            assert!(validate_custom_cli_path(&txt.to_string_lossy()).is_err());
        }

        let valid = write_test_script(
            &base,
            "ok-codex",
            "@echo off\r\necho Usage: codex exec\r\n",
            "#!/bin/sh\necho 'Usage: codex exec'\n",
        );
        assert!(validate_custom_cli_path(&valid.to_string_lossy()).is_ok());

        let mut map = BTreeMap::new();
        map.insert(LocalCliTool::Codex, valid.to_string_lossy().into_owned());
        let protected = protected_cli_write_paths(&map);
        assert!(!protected.is_empty());
        assert!(protected.iter().any(|p| p == &valid));

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn custom_path_takes_priority_and_broken_path_does_not_fallback() {
        let base = std::env::temp_dir().join(format!(
            "muse-cli-priority-{}",
            crate::core::token::generate()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let valid = write_test_script(
            &base,
            "custom-codex",
            "@echo off\r\necho Usage: codex exec\r\n",
            "#!/bin/sh\necho 'Usage: codex exec'\n",
        );

        let mut custom = BTreeMap::new();
        custom.insert(LocalCliTool::Codex, valid.to_string_lossy().into_owned());
        let runner = CliRunner::new(custom, Arc::new(|| {}));
        let detected = runner.detected_tools();
        let codex = detected
            .iter()
            .find(|item| item.tool == LocalCliTool::Codex)
            .unwrap();
        assert!(codex.available);
        assert_eq!(codex.source, DetectedCliSource::Custom);
        assert_eq!(
            codex.executable.as_deref(),
            Some(valid.to_string_lossy().as_ref())
        );
        assert!(codex.custom_path_error.is_none());

        // Break the custom path: must report unavailable with error, never silently fall back.
        let missing = base.join("removed-codex.cmd");
        let mut broken = BTreeMap::new();
        broken.insert(LocalCliTool::Codex, missing.to_string_lossy().into_owned());
        let refreshed = runner.set_custom_paths(broken);
        let codex_broken = refreshed
            .iter()
            .find(|item| item.tool == LocalCliTool::Codex)
            .unwrap();
        assert!(!codex_broken.available);
        assert_eq!(codex_broken.source, DetectedCliSource::Custom);
        assert!(codex_broken.executable.is_none());
        assert!(codex_broken.custom_path_error.is_some());

        let _ = std::fs::remove_dir_all(base);
    }

    #[tokio::test]
    async fn probe_custom_cli_accepts_valid_and_rejects_launcher_or_hang() {
        let base =
            std::env::temp_dir().join(format!("muse-cli-probe-{}", crate::core::token::generate()));
        std::fs::create_dir_all(&base).unwrap();

        let good_codex = write_test_script(
            &base,
            "good-codex",
            "@echo off\r\necho Usage: codex exec [OPTIONS]\r\n",
            "#!/bin/sh\necho 'Usage: codex exec [OPTIONS]'\n",
        );
        let ok =
            probe_custom_cli_with_timeout(LocalCliTool::Codex, &good_codex, Duration::from_secs(3))
                .await;
        assert!(ok.is_ok(), "expected valid codex probe to pass: {ok:?}");

        // Silent exit-0 launcher (mimics a GUI launcher that returns immediately with no CLI output)
        let silent_launcher = write_test_script(
            &base,
            "silent-launcher",
            "@echo off\r\nexit /b 0\r\n",
            "#!/bin/sh\nexit 0\n",
        );
        assert!(
            probe_custom_cli_with_timeout(
                LocalCliTool::Codex,
                &silent_launcher,
                Duration::from_secs(3),
            )
            .await
            .is_err()
        );
        assert!(
            probe_custom_cli_with_timeout(
                LocalCliTool::Claude,
                &silent_launcher,
                Duration::from_secs(3),
            )
            .await
            .is_err()
        );

        // Non-zero exit
        let failing = write_test_script(
            &base,
            "fail-cli",
            "@echo off\r\necho unsupported option 1>&2\r\nexit /b 2\r\n",
            "#!/bin/sh\necho 'unsupported option' >&2\nexit 2\n",
        );
        assert!(
            probe_custom_cli_with_timeout(LocalCliTool::Codex, &failing, Duration::from_secs(3))
                .await
                .is_err()
        );

        // Hanging process must time out and be cleanly terminated
        let hanging = write_test_script(
            &base,
            "hang-launcher",
            "@echo off\r\nping -n 10 127.0.0.1 >nul\r\n",
            "#!/bin/sh\nsleep 10\n",
        );
        let started = Instant::now();
        let res = probe_custom_cli_with_timeout(
            LocalCliTool::Codex,
            &hanging,
            Duration::from_millis(400),
        )
        .await;
        assert!(res.is_err());
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "hanging probe should be killed promptly, took {:?}",
            started.elapsed()
        );

        // Valid Antigravity probe succeeds offline with version output
        let good_agy = write_test_script(
            &base,
            "good-agy",
            "@echo off\r\necho 1.6.1\r\n",
            "#!/bin/sh\necho '1.6.1'\n",
        );
        let agy_ok = probe_custom_cli_with_timeout(
            LocalCliTool::Antigravity,
            &good_agy,
            Duration::from_secs(3),
        )
        .await;
        assert_eq!(agy_ok.expect("valid agy probe").as_deref(), Some("1.6.1"));

        let _ = std::fs::remove_dir_all(base);
    }

    #[tokio::test]
    async fn hard_total_timeout_terminates_cli_process_tree() {
        let base = std::env::temp_dir().join(format!(
            "muse-cli-timeout-{}",
            crate::core::token::generate()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let slow = write_test_script(
            &base,
            "slow-agy",
            "@echo off\r\nping -n 10 127.0.0.1 >nul\r\n",
            "#!/bin/sh\nsleep 10\n",
        );

        let mut custom = BTreeMap::new();
        custom.insert(
            LocalCliTool::Antigravity,
            slow.to_string_lossy().into_owned(),
        );
        let runner = CliRunner::new(custom, Arc::new(|| {}));
        let started = Instant::now();
        runner
            .start_run_with_timeout(
                "tsk_timeout".into(),
                LocalCliTool::Antigravity,
                base.clone(),
                "do task".into(),
                CliPermissionMode::WorkspaceAuto,
                Duration::from_millis(500),
            )
            .expect("should start");

        let deadline = Instant::now() + Duration::from_secs(5);
        while runner.active_count() > 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(runner.active_count(), 0);
        assert!(started.elapsed() < Duration::from_secs(4));

        let snap = runner.snapshot(
            true,
            Some(LocalCliTool::Antigravity),
            CliPermissionMode::WorkspaceAuto,
        );
        let run = snap
            .runs
            .iter()
            .find(|r| r.task_id == "tsk_timeout")
            .expect("timeout run view");
        assert_eq!(run.state, "failed");
        assert!(run.error.is_some());

        let _ = std::fs::remove_dir_all(base);
    }

    #[tokio::test]
    async fn pre_claim_timeout_terminates_unclaimed_cli_and_diagnoses_auth() {
        let base = std::env::temp_dir().join(format!(
            "muse-cli-preclaim-{}",
            crate::core::token::generate()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let auth_hang = write_test_script(
            &base,
            "auth-hang-agy",
            "@echo off\r\necho Authentication required. Please visit the URL to log in: 1>&2\r\nping -n 10 127.0.0.1 >nul\r\n",
            "#!/bin/sh\necho 'Authentication required. Please visit the URL to log in:' >&2\nsleep 10\n",
        );

        let mut custom = BTreeMap::new();
        custom.insert(
            LocalCliTool::Antigravity,
            auth_hang.to_string_lossy().into_owned(),
        );
        let runner = CliRunner::new(custom, Arc::new(|| {}));
        runner.set_pre_claim_timeout_for_test(Duration::from_millis(400));
        runner.set_unclaimed_check(Arc::new(|_| true));

        let started = Instant::now();
        runner
            .start_run_with_timeout(
                "tsk_preclaim".into(),
                LocalCliTool::Antigravity,
                base.clone(),
                "do task".into(),
                CliPermissionMode::WorkspaceAuto,
                Duration::from_secs(10),
            )
            .expect("should start");

        let deadline = Instant::now() + Duration::from_secs(5);
        while runner.active_count() > 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(runner.active_count(), 0);
        assert!(started.elapsed() < Duration::from_secs(4));

        let snap = runner.snapshot(
            true,
            Some(LocalCliTool::Antigravity),
            CliPermissionMode::WorkspaceAuto,
        );
        let run = snap
            .runs
            .iter()
            .find(|r| r.task_id == "tsk_preclaim")
            .expect("preclaim run view");
        assert_eq!(run.state, "failed");
        assert!(
            run.error.as_deref().unwrap_or("").contains("agy"),
            "expected agy auth remediation hint, got: {:?}",
            run.error
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn protected_cli_write_paths_with_detected_protects_editor_plugin_binary() {
        let base = std::env::temp_dir().join(format!(
            "muse-cli-plugin-wp-{}",
            crate::core::token::generate()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let plugin_bin = write_test_script(
            &base,
            "claude-plugin",
            "@echo off\r\necho 2.1.301\r\n",
            "#!/bin/sh\necho '2.1.301'\n",
        );
        let detected = vec![DetectedCliTool {
            tool: LocalCliTool::Claude,
            label: "Claude Code",
            available: true,
            source: DetectedCliSource::EditorPlugin,
            source_detail: Some("VS Code".into()),
            executable: Some(plugin_bin.to_string_lossy().into_owned()),
            custom_path: None,
            custom_path_error: None,
            editor_settings_path: None,
        }];
        let protected = protected_cli_write_paths_with_detected(&BTreeMap::new(), &detected);
        assert!(
            super::super::access::protected_path(&plugin_bin, &protected),
            "editor plugin binary must be write-protected"
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn redact_sensitive_tail_hides_inherited_secret() {
        let redacted = redact_sensitive_tail(
            Some("using key sk-super-secret-123 to connect".into()),
            &["sk-super-secret-123".into()],
        );
        assert_eq!(redacted.as_deref(), Some("using key [redacted] to connect"));
    }

    #[tokio::test]
    async fn agy_auth_failure_activates_auto_dispatch_cooldown_without_blocking_manual_run() {
        let base = std::env::temp_dir().join(format!(
            "muse-cli-cooldown-{}",
            crate::core::token::generate()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let auth_fail = write_test_script(
            &base,
            "auth-fail-agy",
            "@echo off\r\necho Authentication required. Please visit the URL to log in: 1>&2\r\nexit /b 1\r\n",
            "#!/bin/sh\necho 'Authentication required. Please visit the URL to log in:' >&2\nexit 1\n",
        );

        let mut custom = BTreeMap::new();
        custom.insert(
            LocalCliTool::Antigravity,
            auth_fail.to_string_lossy().into_owned(),
        );
        let runner = CliRunner::new(custom, Arc::new(|| {}));
        runner
            .start_auto_run_with_timeout(
                "tsk_auth_1".into(),
                1,
                MAX_CONCURRENT_AUTO_RUNS,
                LocalCliTool::Antigravity,
                base.clone(),
                "go".into(),
                CliPermissionMode::WorkspaceAuto,
                Duration::from_secs(10),
            )
            .expect("first auto run should start");

        let deadline = Instant::now() + Duration::from_secs(5);
        while runner.active_count() > 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        // Second background auto-dispatch for another task should be cooled down
        let err = runner
            .start_auto_run_with_timeout(
                "tsk_auth_2".into(),
                1,
                MAX_CONCURRENT_AUTO_RUNS,
                LocalCliTool::Antigravity,
                base.clone(),
                "go".into(),
                CliPermissionMode::WorkspaceAuto,
                Duration::from_secs(10),
            )
            .expect_err("second auto run should be suppressed during auth cooldown");
        assert!(matches!(err, AutoStartError::ToolCooldown(until) if until > Instant::now()));

        // Manual run is never blocked by auth cooldown and clears it
        runner
            .start_run_with_timeout(
                "tsk_auth_manual".into(),
                LocalCliTool::Antigravity,
                base.clone(),
                "go".into(),
                CliPermissionMode::WorkspaceAuto,
                Duration::from_secs(10),
            )
            .expect("manual run must bypass cooldown");

        let deadline2 = Instant::now() + Duration::from_secs(5);
        while runner.active_count() > 0 && Instant::now() < deadline2 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn agy_stdout_quoting_soft_deny_does_not_trigger_false_positive() {
        let base = std::env::temp_dir().join(format!(
            "muse-cli-stdout-ok-{}",
            crate::core::token::generate()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let stdout_quote = write_test_script(
            &base,
            "stdout-quote-agy",
            "@echo off\r\necho Documenting: headless mode cannot prompt for, so it was auto-denied.\r\nexit /b 0\r\n",
            "#!/bin/sh\necho 'Documenting: headless mode cannot prompt for, so it was auto-denied.'\nexit 0\n",
        );

        let mut custom = BTreeMap::new();
        custom.insert(
            LocalCliTool::Antigravity,
            stdout_quote.to_string_lossy().into_owned(),
        );
        let runner = CliRunner::new(custom, Arc::new(|| {}));
        runner.set_post_exit_check(Arc::new(|_task_id, _run_id, tool, stderr_tail| {
            diagnose_claimed_stalled_zero_exit(tool, stderr_tail)
        }));
        runner
            .start_run_with_timeout(
                "tsk_stdout_quote".into(),
                LocalCliTool::Antigravity,
                base.clone(),
                "go".into(),
                CliPermissionMode::WorkspaceAuto,
                Duration::from_secs(10),
            )
            .expect("should start");

        let deadline = Instant::now() + Duration::from_secs(5);
        while runner.active_count() > 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        let snap = runner.snapshot(
            true,
            Some(LocalCliTool::Antigravity),
            CliPermissionMode::WorkspaceAuto,
        );
        let run = snap
            .runs
            .iter()
            .find(|r| r.task_id == "tsk_stdout_quote")
            .expect("run view");
        assert_eq!(run.state, "exited");
        assert!(run.error.is_none());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn agy_models_cache_invalidates_when_custom_executable_changes() {
        let base = std::env::temp_dir().join(format!(
            "muse-cli-agy-cache-{}",
            crate::core::token::generate()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let agy_a = write_test_script(
            &base,
            "agy-a",
            "@echo off\r\n<nul set /p =gemini-alpha\tGemini Alpha\r\necho.\r\nexit /b 0\r\n",
            "#!/bin/sh\nprintf 'gemini-alpha\\tGemini Alpha\\n'\nexit 0\n",
        );
        let agy_b = write_test_script(
            &base,
            "agy-b",
            "@echo off\r\n<nul set /p =gemini-beta\tGemini Beta\r\necho.\r\nexit /b 0\r\n",
            "#!/bin/sh\nprintf 'gemini-beta\\tGemini Beta\\n'\nexit 0\n",
        );
        #[cfg(windows)]
        {
            // PowerShell/cmd echo with literal tab character is cleaner via powershell or raw bytes.
            std::fs::write(
                &agy_a,
                b"@echo off\r\necho gemini-alpha\tGemini Alpha\r\nexit /b 0\r\n",
            )
            .unwrap();
            std::fs::write(
                &agy_b,
                b"@echo off\r\necho gemini-beta\tGemini Beta\r\nexit /b 0\r\n",
            )
            .unwrap();
        }

        let mut custom = BTreeMap::new();
        custom.insert(
            LocalCliTool::Antigravity,
            agy_a.to_string_lossy().into_owned(),
        );
        let runner = CliRunner::new(custom, Arc::new(|| {}));
        let first = runner.agy_models(false).await;
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].id, "gemini-alpha");
        assert_eq!(runner.cached_agy_models().unwrap()[0].id, "gemini-alpha");

        // Switch custom path to agy-b: cache must be invalidated immediately.
        let mut custom_b = BTreeMap::new();
        custom_b.insert(
            LocalCliTool::Antigravity,
            agy_b.to_string_lossy().into_owned(),
        );
        runner.set_custom_paths(custom_b);
        assert!(runner.cached_agy_models().is_none());

        let second = runner.agy_models(false).await;
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].id, "gemini-beta");
        assert_eq!(runner.cached_agy_models().unwrap()[0].id, "gemini-beta");

        // Refreshing detected tools also clears stale cache.
        runner.refresh_detected_tools();
        assert!(runner.cached_agy_models().is_none());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn agy_models_slow_stale_probe_cannot_overwrite_newer_executable_cache() {
        let base = std::env::temp_dir().join(format!(
            "muse-cli-agy-race-{}",
            crate::core::token::generate()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let started_marker = base.join("a-started.flag");
        let agy_a = write_test_script(
            &base,
            "agy-slow-a",
            "@echo off\r\nexit /b 0\r\n",
            &format!(
                "#!/bin/sh\necho started > '{}'\nsleep 1\nprintf 'gemini-alpha\\tGemini Alpha\\n'\nexit 0\n",
                started_marker.display()
            ),
        );
        let agy_b = write_test_script(
            &base,
            "agy-fast-b",
            "@echo off\r\nexit /b 0\r\n",
            "#!/bin/sh\nprintf 'gemini-beta\\tGemini Beta\\n'\nexit 0\n",
        );
        #[cfg(windows)]
        {
            let slow_bat = format!(
                "@echo off\r\necho started>\"{}\"\r\nping -n 3 127.0.0.1 >nul\r\necho gemini-alpha\tGemini Alpha\r\nexit /b 0\r\n",
                started_marker.display()
            );
            std::fs::write(&agy_a, slow_bat.as_bytes()).unwrap();
            std::fs::write(
                &agy_b,
                b"@echo off\r\necho gemini-beta\tGemini Beta\r\nexit /b 0\r\n",
            )
            .unwrap();
        }

        let mut custom_a = BTreeMap::new();
        custom_a.insert(
            LocalCliTool::Antigravity,
            agy_a.to_string_lossy().into_owned(),
        );
        let runner = Arc::new(CliRunner::new(custom_a, Arc::new(|| {})));

        // Launch slow probe A in the background.
        let runner_a = Arc::clone(&runner);
        let slow_handle = tokio::spawn(async move { runner_a.agy_models(true).await });

        // Wait until slow probe A has actually spawned before switching to B.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !started_marker.exists() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            started_marker.exists(),
            "slow probe A did not start in time"
        );

        let mut custom_b = BTreeMap::new();
        custom_b.insert(
            LocalCliTool::Antigravity,
            agy_b.to_string_lossy().into_owned(),
        );
        runner.set_custom_paths(custom_b);
        let fast_b = runner.agy_models(false).await;
        assert_eq!(fast_b.len(), 1);
        assert_eq!(fast_b[0].id, "gemini-beta");

        // Slow probe A finishes later: must return empty and must NOT overwrite B's cache.
        let delayed_a = slow_handle.await.unwrap();
        assert!(
            delayed_a.is_empty(),
            "stale probe A should be discarded, got: {delayed_a:?}"
        );
        let cached = runner
            .cached_agy_models()
            .expect("B cache must remain intact");
        assert_eq!(cached.len(), 1);
        assert_eq!(cached[0].id, "gemini-beta");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn p4_desktop_candidates_protected_before_probe_and_failed_probe_recovers_on_refresh() {
        // P0-04: fixed Codex Desktop candidates are write-protected even before first probe.
        let candidates = cli_adapters::codex_desktop_candidates();
        if !candidates.is_empty() {
            let protected = protected_cli_write_paths(&BTreeMap::new());
            for cand in &candidates {
                assert!(
                    protected.contains(cand),
                    "expected desktop candidate {:?} in pre-probe write protection",
                    cand
                );
            }
        }

        // P1-12: failed probe can recover immediately after explicit refresh cache clear,
        // and concurrent probes for the same fingerprint deduplicate to one call.
        let isolated_cache = Arc::new(Mutex::new(DesktopProbeCache::new()));
        let base = std::env::temp_dir().join(format!(
            "muse-p4-desktop-retry-{}",
            crate::core::token::generate()
        ));
        let path = p2_desktop_binary(&base, "retry");
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fail_first = {
            let calls = calls.clone();
            move |_: &Path| {
                calls.fetch_add(1, Ordering::SeqCst);
                false
            }
        };
        assert!(verified_desktop_cli_in(&isolated_cache, &path, &fail_first).is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // Short-TTL caches failure before refresh.
        assert!(verified_desktop_cli_in(&isolated_cache, &path, &fail_first).is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Clearing failed cache (as done by refresh_detected_tools) allows immediate recovery.
        clear_failed_desktop_probe_cache_in(&isolated_cache);
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let ok_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let path_a = path.clone();
        let path_b = path.clone();
        let cache_a = isolated_cache.clone();
        let cache_b = isolated_cache.clone();
        let calls_a = ok_calls.clone();
        let calls_b = ok_calls.clone();
        let b_a = barrier.clone();
        let b_b = barrier.clone();
        let t1 = std::thread::spawn(move || {
            b_a.wait();
            verified_desktop_cli_in(&cache_a, &path_a, &|_| {
                calls_a.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(60));
                true
            })
        });
        let t2 = std::thread::spawn(move || {
            b_b.wait();
            verified_desktop_cli_in(&cache_b, &path_b, &|_| {
                calls_b.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(60));
                true
            })
        });
        let fp1 = t1.join().unwrap();
        let fp2 = t2.join().unwrap();
        assert!(fp1.is_some() && fp1 == fp2);
        assert_eq!(
            ok_calls.load(Ordering::SeqCst),
            1,
            "concurrent verification of the same desktop fingerprint must deduplicate"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn p4_triple_config_drift_never_returns_stale_probe() {
        let mut runner = CliRunner::new(BTreeMap::new(), Arc::new(|| {}));
        let inner = runner.inner.clone();
        runner.before_probe = Some(Arc::new(move || {
            let mut guard = inner.lock().unwrap();
            guard.custom_paths_gen += 1;
            guard.detected_cache = None;
        }));
        assert!(
            runner.try_probe_tools_unlocked(true).is_err(),
            "exhausting retries under concurrent config drift must fail rather than return stale probe"
        );
    }

    #[tokio::test]
    async fn p4_stop_during_execution_save_and_save_failure_never_spawn_process() {
        use crate::core::access_runtime::AccessRuntime;
        use crate::core::agent_tasks::{AgentTaskRuntime, WorkspaceMode};
        use crate::core::agent_tokens::{AgentPrincipal, AgentTaskInboxMode, AgentTokenScopes};
        use crate::profile::{ProfileKind, RuntimeProfile};

        let base = std::env::temp_dir().join(format!(
            "muse-p4-stop-spawn-{}",
            crate::core::token::generate()
        ));
        let home = base.join("home");
        let work = base.join("work");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        let spawned_marker = base.join("spawned.flag");
        let mock_cli = write_test_script(
            &base,
            "mock-claude",
            &format!(
                "@echo off\r\necho spawned > \"{}\"\r\nexit /b 0\r\n",
                spawned_marker.display()
            ),
            &format!(
                "#!/bin/sh\necho spawned > \"{}\"\nexit 0\n",
                spawned_marker.display()
            ),
        );

        let profile = RuntimeProfile {
            home: home.clone(),
            kind: ProfileKind::Development,
            onboarding_qa: false,
        };
        let (access, _) = AccessRuntime::open(&profile);
        let runtime = AgentTaskRuntime::new(
            &home,
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::NotifyDirect,
            access,
        );
        let runner = Arc::new(CliRunner::new(
            BTreeMap::from([(
                LocalCliTool::Claude,
                mock_cli.to_string_lossy().into_owned(),
            )]),
            Arc::new(|| {}),
        ));
        let _ = runner.detected_tools();

        // Create tasks so record_execution actually runs save_task_meta.
        let policy = crate::core::access::AccessPolicy {
            mode: crate::core::access::ScopeMode::Folders,
            roots: [("work".into(), work.clone())].into(),
            read: crate::core::access::GrantScope::Folders,
            write: crate::core::access::GrantScope::Folders,
            search: crate::core::access::GrantScope::Folders,
            ..Default::default()
        };
        runtime.access_for_test().save(policy, false).unwrap();
        let principal = AgentPrincipal {
            token_id: "tok_stop".into(),
            muse_name: Some("Muse".into()),
            previous_muse_name: None,
            note: String::new(),
            token_hint: "mfa_test".into(),
            scopes: AgentTokenScopes {
                search: true,
                read: true,
                write: true,
                exec: false,
                agent_tasks: true,
            },
            agent_task_inbox_mode: AgentTaskInboxMode::NotifyDirect,
            agent_task_role: Default::default(),
            require_task_approval: false,
            roots: None,
        };
        let (_, fail_created) = runtime
            .submit_task(
                &principal,
                crate::core::agent_tasks::AgentTaskSubmitRequest {
                    target_worker: Some("claude".into()),
                    title: "Save fail task".into(),
                    goal: "Ensure failed execution save aborts launch before spawn".into(),
                    root: "work".into(),
                    cwd: String::new(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::Inplace),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-p4-save-fail".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        // Replace the task directory with a regular file so save_task_meta fails deterministically.
        let fail_dir = runtime.task_dir_for_test(&fail_created.task_id);
        std::fs::remove_dir_all(&fail_dir).unwrap();
        std::fs::write(&fail_dir, b"block-meta-save").unwrap();

        // Case B (P1-08): record_execution fails on disk save -> must abort launch,
        // never spawn process, free active slot, and not lock auto_dispatched.
        let res = runner
            .reserve_auto_dispatch(&fail_created.task_id, LocalCliTool::Claude, 0, 1, 2)
            .unwrap();
        let err = runner.start_auto_selected(
            Selection::default(),
            Arc::downgrade(&runtime),
            res,
            1,
            || Ok(()),
            work.clone(),
            "hello".into(),
            CliPermissionMode::WorkspaceAuto,
            Duration::from_secs(30),
        );
        assert!(matches!(err, Err(AutoStartError::Failed(_))));
        assert_eq!(runner.active_count(), 0);
        assert!(
            !runner
                .inner
                .lock()
                .unwrap()
                .auto_dispatched
                .contains(&(fail_created.task_id.clone(), 1))
        );
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(
            !spawned_marker.exists(),
            "failed execution record save must never spawn CLI process"
        );

        // Case A (P1-07): stop_run issued while record_execution is saving must abort before spawn.
        let (tx_stopped, rx_stopped) = std::sync::mpsc::channel();
        let runner_for_hook = runner.clone();
        let (_, created) = runtime
            .submit_task(
                &principal,
                crate::core::agent_tasks::AgentTaskSubmitRequest {
                    target_worker: Some("claude".into()),
                    title: "Stop before spawn".into(),
                    goal: "Ensure stop_run cancels launch before child spawn".into(),
                    root: "work".into(),
                    cwd: String::new(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::Inplace),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-p4-stop-spawn".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let task_id_hook = created.task_id.clone();
        runtime.set_before_execution_save_hook_for_test(Box::new(move || {
            let stopped = runner_for_hook.stop_run(&task_id_hook);
            let _ = tx_stopped.send(stopped);
        }));
        let res2 = runner
            .reserve_manual(&created.task_id, LocalCliTool::Claude, 0)
            .unwrap();
        let view = runner
            .start_selected(
                Selection::default(),
                Arc::downgrade(&runtime),
                res2,
                || Ok(()),
                work,
                "hello".into(),
                CliPermissionMode::WorkspaceAuto,
                Duration::from_secs(30),
            )
            .unwrap();
        assert!(rx_stopped.recv_timeout(Duration::from_secs(2)).unwrap());
        assert_eq!(view.state, "stopped");
        assert_eq!(runner.active_count(), 0);
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(
            !spawned_marker.exists(),
            "stopped launch must never spawn CLI process"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn p4_round2_strict_mcp_client_inference() {
        assert_eq!(
            infer_mcp_client_target_worker("cursor"),
            Some(TargetWorker::Cursor)
        );
        assert_eq!(
            infer_mcp_client_target_worker("cursor-vscode"),
            Some(TargetWorker::Cursor)
        );
        assert_eq!(
            infer_mcp_client_target_worker("cursor/0.49.1"),
            Some(TargetWorker::Cursor)
        );
        assert_eq!(
            infer_mcp_client_target_worker("codex-mcp-client"),
            Some(TargetWorker::Codex)
        );
        assert_eq!(
            infer_mcp_client_target_worker("claude-desktop"),
            Some(TargetWorker::Claude)
        );
        assert_eq!(
            infer_mcp_client_target_worker("omp-19.8.11"),
            Some(TargetWorker::Omp)
        );
        assert_eq!(
            infer_mcp_client_target_worker("opencode v1.2.0"),
            Some(TargetWorker::Opencode)
        );
        assert_eq!(
            infer_mcp_client_target_worker("cursor-1.2.0-beta.1"),
            Some(TargetWorker::Cursor)
        );
        for rejected in [
            "cursor-other",
            "cursor-1helper",
            "cursor-1+.",
            "cursor/1.0-.",
            "codex-helper",
            "omp-",
            "omp/2..",
            "omp-1-",
            "omp-1--",
            "cline/anything",
            "my-cursor",
            "cursor-vscode-evil",
        ] {
            assert_eq!(
                infer_mcp_client_target_worker(rejected),
                None,
                "must reject non-version suffix `{rejected}`"
            );
        }
    }

    #[test]
    fn issue75_claim_only_target_workers_parse_and_infer() {
        for (raw, expected) in [
            ("workbuddy", TargetWorker::Workbuddy),
            ("work-buddy", TargetWorker::Workbuddy),
            ("WorkBuddy Desktop", TargetWorker::Workbuddy),
            ("codebuddy", TargetWorker::Codebuddy),
            ("codebuddy-ide", TargetWorker::Codebuddy),
            ("dsh", TargetWorker::Dsh),
            ("deepseek-harness", TargetWorker::Dsh),
            ("deepseek_harness", TargetWorker::Dsh),
            ("DeepSeek Harness", TargetWorker::Dsh),
        ] {
            let parsed = parse_target_worker(raw).unwrap();
            assert_eq!(parsed, expected, "parse_target_worker({raw})");
            assert_eq!(parsed.as_managed_cli(), None);
        }
        for (client, expected) in [
            ("WorkBuddy", TargetWorker::Workbuddy),
            ("WorkBuddy/1.2.0", TargetWorker::Workbuddy),
            ("WorkBuddy Connector", TargetWorker::Workbuddy),
            ("WorkBuddy Connector/5.13.2", TargetWorker::Workbuddy),
            ("workbuddy-daemon", TargetWorker::Workbuddy),
            ("workbuddy-acp-client", TargetWorker::Workbuddy),
            ("workbuddy-mcp", TargetWorker::Workbuddy),
            ("workbuddy-mcp-client", TargetWorker::Workbuddy),
            ("CodeBuddy", TargetWorker::Codebuddy),
            ("codebuddy-code", TargetWorker::Codebuddy),
            ("CodeBuddy Connector", TargetWorker::Codebuddy),
            ("CodeBuddy-vscode", TargetWorker::Codebuddy),
            ("codebuddy-mcp/0.9.1", TargetWorker::Codebuddy),
            ("codebuddy-mcp-client", TargetWorker::Codebuddy),
            ("dsh", TargetWorker::Dsh),
            ("deepseek-harness/0.5.0", TargetWorker::Dsh),
            ("dsh-mcp", TargetWorker::Dsh),
            ("dsh-mcp-client", TargetWorker::Dsh),
            ("dsh-mcp-client/0.0.1", TargetWorker::Dsh),
            ("deepseek-harness-mcp-client", TargetWorker::Dsh),
        ] {
            assert_eq!(
                infer_mcp_client_target_worker(client),
                Some(expected),
                "infer_mcp_client_target_worker({client})"
            );
        }
        assert_eq!(TargetWorker::Workbuddy.id(), "workbuddy");
        assert_eq!(TargetWorker::Codebuddy.id(), "codebuddy");
        assert_eq!(TargetWorker::Dsh.id(), "dsh");
        assert_eq!(TargetWorker::Workbuddy.label(), "WorkBuddy");
        assert_eq!(TargetWorker::Codebuddy.label(), "CodeBuddy");
        assert_eq!(TargetWorker::Dsh.label(), "DeepSeek Harness");
    }

    #[tokio::test]
    async fn p4_round2_stop_before_spawn_and_save_failure_retry_exhaustion() {
        use crate::core::access_runtime::AccessRuntime;
        use crate::core::agent_tasks::{AgentTaskRuntime, WorkspaceMode};
        use crate::core::agent_tokens::{AgentPrincipal, AgentTaskInboxMode, AgentTokenScopes};
        use crate::profile::{ProfileKind, RuntimeProfile};

        let base = std::env::temp_dir().join(format!(
            "muse-p4r2-spawn-retry-{}",
            crate::core::token::generate()
        ));
        let home = base.join("home");
        let work = base.join("work");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        let spawned_marker = base.join("spawned.flag");
        let mock_cli = write_test_script(
            &base,
            "mock-claude",
            &format!(
                "@echo off\r\necho spawned > \"{}\"\r\nexit /b 0\r\n",
                spawned_marker.display()
            ),
            &format!(
                "#!/bin/sh\necho spawned > \"{}\"\nexit 0\n",
                spawned_marker.display()
            ),
        );

        let profile = RuntimeProfile {
            home: home.clone(),
            kind: ProfileKind::Development,
            onboarding_qa: false,
        };
        let (access, _) = AccessRuntime::open(&profile);
        let runtime = AgentTaskRuntime::new(
            &home,
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::NotifyDirect,
            access,
        );
        let policy = crate::core::access::AccessPolicy {
            mode: crate::core::access::ScopeMode::Folders,
            roots: [("work".into(), work.clone())].into(),
            read: crate::core::access::GrantScope::Folders,
            write: crate::core::access::GrantScope::Folders,
            search: crate::core::access::GrantScope::Folders,
            ..Default::default()
        };
        runtime.access_for_test().save(policy, false).unwrap();
        let principal = AgentPrincipal {
            token_id: "tok_r2".into(),
            muse_name: Some("Muse".into()),
            previous_muse_name: None,
            note: String::new(),
            token_hint: "mfa_r2".into(),
            scopes: AgentTokenScopes {
                search: true,
                read: true,
                write: true,
                exec: false,
                agent_tasks: true,
            },
            agent_task_inbox_mode: AgentTaskInboxMode::NotifyDirect,
            agent_task_role: Default::default(),
            require_task_approval: false,
            roots: None,
        };

        let runner = Arc::new(CliRunner::new(
            BTreeMap::from([(
                LocalCliTool::Claude,
                mock_cli.to_string_lossy().into_owned(),
            )]),
            Arc::new(|| {}),
        ));
        let _ = runner.detected_tools();

        // B5: 3 consecutive record_execution disk failures on the same (task_id, change_seq)
        // must exhaust MAX_AUTO_PREFLIGHT_RETRIES and return RetryExhausted on the 4th reserve.
        let (_, fail_created) = runtime
            .submit_task(
                &principal,
                crate::core::agent_tasks::AgentTaskSubmitRequest {
                    target_worker: Some("claude".into()),
                    title: "Retry exhaustion".into(),
                    goal: "Ensure 3 save failures stop infinite auto retry".into(),
                    root: "work".into(),
                    cwd: String::new(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::Inplace),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-p4r2-b5".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let fail_dir = runtime.task_dir_for_test(&fail_created.task_id);
        std::fs::remove_dir_all(&fail_dir).unwrap();
        std::fs::write(&fail_dir, b"block-meta-save").unwrap();

        for attempt in 0..MAX_AUTO_PREFLIGHT_RETRIES {
            let res = runner
                .reserve_auto_dispatch(&fail_created.task_id, LocalCliTool::Claude, 0, 1, 2)
                .unwrap_or_else(|e| panic!("attempt {attempt} should reserve, got {e:?}"));
            let err = runner.start_auto_selected(
                Selection::default(),
                Arc::downgrade(&runtime),
                res,
                1,
                || Ok(()),
                work.clone(),
                "hello".into(),
                CliPermissionMode::WorkspaceAuto,
                Duration::from_secs(30),
            );
            assert!(matches!(err, Err(AutoStartError::Failed(_))));
        }
        assert!(matches!(
            runner.reserve_auto_dispatch(&fail_created.task_id, LocalCliTool::Claude, 0, 1, 2),
            Err(AutoStartError::RetryExhausted)
        ));
        // A newer change_seq is allowed to retry cleanly.
        assert!(
            runner
                .reserve_auto_dispatch(&fail_created.task_id, LocalCliTool::Claude, 0, 2, 2)
                .is_ok()
        );

        // B4: stop_run arriving inside run_managed_cli right before cmd.spawn() must prevent spawn.
        let (_, b4_created) = runtime
            .submit_task(
                &principal,
                crate::core::agent_tasks::AgentTaskSubmitRequest {
                    target_worker: Some("claude".into()),
                    title: "Stop right before spawn".into(),
                    goal: "Ensure stop_run serializes with cmd.spawn".into(),
                    root: "work".into(),
                    cwd: String::new(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::Inplace),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(300),
                    max_revisions: Some(1),
                    idempotency_key: "idem-p4r2-b4".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        runner.set_before_spawn_hook_for_test(Arc::new(move || {
            let _ = entered_tx.send(());
            let _ = release_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5));
        }));
        let res_b4 = runner
            .reserve_manual(&b4_created.task_id, LocalCliTool::Claude, 0)
            .unwrap();
        let _ = runner
            .start_selected(
                Selection::default(),
                Arc::downgrade(&runtime),
                res_b4,
                || Ok(()),
                work,
                "hello".into(),
                CliPermissionMode::WorkspaceAuto,
                Duration::from_secs(30),
            )
            .unwrap();
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(runner.stop_run(&b4_created.task_id));
        release_tx.send(()).unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        while runner.active_count() > 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(runner.active_count(), 0);
        let snap = runner.snapshot(false, None, CliPermissionMode::WorkspaceAuto);
        let run_view = snap
            .runs
            .iter()
            .find(|r| r.task_id == b4_created.task_id)
            .unwrap();
        assert_eq!(run_view.state, "stopped");
        assert!(
            !spawned_marker.exists(),
            "stop_run right before cmd.spawn() must never spawn the child process"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn p2_01_owned_run_slot_guard_cleans_unpolled_slot_and_swallows_callback_panic() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let on_change_called = Arc::new(AtomicBool::new(false));
        let on_change_flag = on_change_called.clone();
        let runner = CliRunner::new(
            BTreeMap::new(),
            Arc::new(move || {
                on_change_flag.store(true, Ordering::SeqCst);
                panic!("simulated on_change panic");
            }),
        );
        let finished_called = Arc::new(AtomicBool::new(false));
        let finished_flag = finished_called.clone();
        runner.set_on_finished(Arc::new(move || {
            finished_flag.store(true, Ordering::SeqCst);
        }));
        {
            let mut guard = runner.inner.lock().unwrap();
            guard.active.insert(
                "tsk_guard".into(),
                ActiveRun {
                    run_id: "run_guard_1".into(),
                    cancel_tx: None,
                    cancelled: false,
                },
            );
            guard.pending_slot_wakeup = true;
            CliRunner::insert_run_view(
                &mut guard,
                "tsk_guard",
                CliRunView {
                    task_id: "tsk_guard".into(),
                    tool: LocalCliTool::Codex,
                    state: "starting",
                    started_at: now_iso(),
                    finished_at: None,
                    exit_code: None,
                    output_tail: None,
                    error: None,
                },
            );
        }
        let guard = RunSlotGuard {
            inner: runner.inner.clone(),
            on_change: runner.on_change.clone(),
            on_finished: runner.on_finished.clone(),
            task_id: "tsk_guard".into(),
            run_id: "run_guard_1".into(),
            armed: true,
        };
        drop(guard);
        assert_eq!(runner.active_count(), 0);
        assert!(!runner.has_pending_slot_wakeup());
        assert!(on_change_called.load(Ordering::SeqCst));
        assert!(finished_called.load(Ordering::SeqCst));
        let view = runner
            .snapshot(false, None, CliPermissionMode::WorkspaceAuto)
            .runs
            .into_iter()
            .find(|v| v.task_id == "tsk_guard")
            .unwrap();
        assert_eq!(view.state, "stopped");
        assert!(view.finished_at.is_some());
    }

    #[tokio::test]
    async fn p2_01_start_selected_releases_slot_when_on_change_panics_synchronously() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let base =
            std::env::temp_dir().join(format!("ml-p201-sync-{}", crate::core::token::generate()));
        let work = base.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let mock_cli = write_test_script(
            &base,
            "mock-claude",
            "@echo off\r\nexit /b 0\r\n",
            "#!/bin/sh\nexit 0\n",
        );
        let should_panic = Arc::new(AtomicBool::new(false));
        let should_panic_cb = should_panic.clone();
        let runner = CliRunner::new(
            BTreeMap::from([(
                LocalCliTool::Claude,
                mock_cli.to_string_lossy().into_owned(),
            )]),
            Arc::new(move || {
                if should_panic_cb.swap(false, Ordering::SeqCst) {
                    panic!("simulated sync on_change panic right after active.insert");
                }
            }),
        );
        let _ = runner.detected_tools();

        // First launch panics inside `(self.on_change)()` immediately after `active.insert`.
        let res1 = runner
            .reserve_manual("tsk_sync_1", LocalCliTool::Claude, 0)
            .unwrap();
        should_panic.store(true, Ordering::SeqCst);
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            runner.start_selected(
                Selection::default(),
                Ledger::new(),
                res1,
                || Ok(()),
                work.clone(),
                "hello".into(),
                CliPermissionMode::WorkspaceAuto,
                Duration::from_secs(10),
            )
        }));
        assert!(panicked.is_err(), "expected synchronous panic");
        assert_eq!(
            runner.active_and_reserved_count(),
            0,
            "RunSlotGuard must free active slot on synchronous panic before Execution::new"
        );

        // Subsequent launch must succeed cleanly with no stranded slot.
        let res2 = runner
            .reserve_manual("tsk_sync_2", LocalCliTool::Claude, 0)
            .unwrap();
        let started = runner
            .start_selected(
                Selection::default(),
                Ledger::new(),
                res2,
                || Ok(()),
                work,
                "hello".into(),
                CliPermissionMode::WorkspaceAuto,
                Duration::from_secs(10),
            )
            .unwrap();
        assert_eq!(started.task_id, "tsk_sync_2");
        let deadline = Instant::now() + Duration::from_secs(5);
        while runner.active_and_reserved_count() > 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(runner.active_and_reserved_count(), 0);
        let _ = std::fs::remove_dir_all(&base);
    }
}
