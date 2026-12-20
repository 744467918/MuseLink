//! 本机 CLI Agent（Claude Code / Codex）检测与受控子进程托管引擎。
//! - 跨平台检测 PATH 与常见用户目录中的 `claude` / `codex` 可执行文件（带缓存，避免频繁磁盘探针）。
//! - 通过 stdin 传递精简提货单，避免 Windows `cmd.exe` 多行转义问题与命令行参数泄露。
//! - Windows 使用 `ChildJob`（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` + `CREATE_NO_WINDOW`），
//!   Unix 使用独立进程组（`setsid` / `killpg`），保证取消、换人、暂停或更新前挂起时干净回收整棵子进程树。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::oneshot;

use crate::profile::{msg, msgf};

use super::access::is_network_path;
use super::audit::{now_iso, sanitize_diagnostic_text};

const DETECT_CACHE_TTL: Duration = Duration::from_secs(30);
const MAX_OUTPUT_TAIL_BYTES: usize = 8 * 1024;
const MAX_PROBE_OUTPUT_BYTES: usize = 16 * 1024;
const MAX_RETAINED_RUNS: usize = 32;
pub(crate) const MAX_CONCURRENT_AUTO_RUNS: usize = 2;
const MAX_AUTO_PREFLIGHT_RETRIES: u32 = 3;
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const OUTPUT_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);
const QUICK_FLAG_FAILURE_WINDOW: Duration = Duration::from_secs(10);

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
}

impl LocalCliTool {
    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    pub fn from_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }

    fn candidate_names(self) -> &'static [&'static str] {
        #[cfg(windows)]
        {
            match self {
                Self::Claude => &["claude.exe", "claude.cmd", "claude.bat"],
                Self::Codex => &["codex.exe", "codex.cmd", "codex.bat"],
            }
        }
        #[cfg(not(windows))]
        {
            match self {
                Self::Claude => &["claude"],
                Self::Codex => &["codex"],
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectedCliSource {
    Auto,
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
    pub executable: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_path_error: Option<String>,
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
        if arg.chars().any(char::is_whitespace) {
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

pub(crate) fn build_cli_invocation(
    tool: LocalCliTool,
    executable: &Path,
    permission_mode: CliPermissionMode,
) -> CliInvocation {
    let tool_args: Vec<String> = match (tool, permission_mode) {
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
    };

    wrap_invocation(executable, tool_args)
}

fn build_probe_invocation(tool: LocalCliTool, executable: &Path) -> CliInvocation {
    let args = match tool {
        LocalCliTool::Claude => vec!["--version".into()],
        LocalCliTool::Codex => vec!["exec".into(), "--help".into()],
    };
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

/// 收集自定义 CLI 路径及其规范化真实目标路径（含符号链接/重解析目标与 Windows 长路径拼写），供 `AccessRuntime` 纳入动态写保护。
pub(crate) fn protected_cli_write_paths(
    custom_paths: &BTreeMap<LocalCliTool, String>,
) -> Vec<PathBuf> {
    let mut protected = Vec::new();
    let mut seen = HashSet::new();
    for raw in custom_paths.values() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            continue;
        }
        let path = PathBuf::from(trimmed);
        if !path.is_absolute() || is_network_path(&path) {
            continue;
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
    let child_job = super::job::ChildJob::attach_tokio(&child).ok();
    #[cfg(unix)]
    let child_pgid = child.id().map(|pid| pid as libc::pid_t);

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

    let wait_res = tokio::time::timeout(timeout, child.wait()).await;
    let status = match wait_res {
        Ok(Ok(status)) => status,
        Ok(Err(err)) => {
            #[cfg(windows)]
            if let Some(ref job) = child_job {
                job.terminate();
            }
            #[cfg(unix)]
            if let Some(pgid) = child_pgid {
                unsafe {
                    let _ = libc::killpg(pgid, libc::SIGKILL);
                }
            }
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
            if let Some(pgid) = child_pgid {
                unsafe {
                    let _ = libc::killpg(pgid, libc::SIGKILL);
                }
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
            #[cfg(windows)]
            drop(child_job);
            return Err(match tool {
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
            });
        }
    };

    #[cfg(windows)]
    drop(child_job);

    let stdout_bytes = match stdout_handle {
        Some(h) => tokio::time::timeout(OUTPUT_DRAIN_TIMEOUT, h)
            .await
            .ok()
            .and_then(|res| res.ok())
            .unwrap_or_default(),
        None => Vec::new(),
    };
    let stderr_bytes = match stderr_handle {
        Some(h) => tokio::time::timeout(OUTPUT_DRAIN_TIMEOUT, h)
            .await
            .ok()
            .and_then(|res| res.ok())
            .unwrap_or_default(),
        None => Vec::new(),
    };
    let stdout_text = String::from_utf8_lossy(&stdout_bytes).trim().to_owned();
    let stderr_text = String::from_utf8_lossy(&stderr_bytes).trim().to_owned();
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
        return Err(match tool {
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
        });
    }

    let lower = combined.to_ascii_lowercase();
    let looks_valid = match tool {
        LocalCliTool::Codex => {
            !lower.is_empty()
                && (lower.contains("exec") || lower.contains("usage") || lower.contains("sandbox"))
        }
        LocalCliTool::Claude => !lower.is_empty(),
    };

    if !looks_valid {
        return Err(match tool {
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
        });
    }

    let first_line = combined
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| sanitize_diagnostic_text(line, true, 120).0);
    Ok(first_line)
}

fn extra_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            dirs.push(PathBuf::from(&appdata).join("npm"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(PathBuf::from(&local).join("Programs").join("claude"));
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let home = PathBuf::from(profile);
            dirs.push(home.join(".local").join("bin"));
            dirs.push(home.join(".claude").join("local"));
        }
    }
    #[cfg(not(windows))]
    {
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

fn find_executable(tool: LocalCliTool) -> Option<PathBuf> {
    let mut search_dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|raw| std::env::split_paths(&raw).collect())
        .unwrap_or_default();
    search_dirs.extend(extra_search_dirs());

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

fn probe_all_tools(custom_paths: &BTreeMap<LocalCliTool, String>) -> Vec<DetectedCliTool> {
    [LocalCliTool::Claude, LocalCliTool::Codex]
        .into_iter()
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
                        executable: Some(valid_path.to_string_lossy().into_owned()),
                        custom_path: Some(raw_custom.to_owned()),
                        custom_path_error: None,
                    },
                    Err(err) => DetectedCliTool {
                        tool,
                        label: tool.label(),
                        available: false,
                        source: DetectedCliSource::Custom,
                        executable: None,
                        custom_path: Some(raw_custom.to_owned()),
                        custom_path_error: Some(err),
                    },
                };
            }
            let found = find_executable(tool);
            DetectedCliTool {
                tool,
                label: tool.label(),
                available: found.is_some(),
                source: if found.is_some() {
                    DetectedCliSource::Auto
                } else {
                    DetectedCliSource::None
                },
                executable: found.map(|p| p.to_string_lossy().into_owned()),
                custom_path: None,
                custom_path_error: None,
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

pub(crate) fn diagnose_unclaimed_zero_exit(
    tool: LocalCliTool,
    output_tail: Option<&str>,
) -> String {
    if looks_like_codex_mcp_approval_blocked(output_tail) {
        return msg(
            "Codex 已退出但未能认领任务：本地 `muselink` MCP 工具被审批策略拦截。请在 `~/.codex/config.toml` 的 `[mcp_servers.muselink]` 中加入 `default_tools_approval_mode = \"approve\"`（可从「连接 Agent」页重新复制配置）后重试。",
            "Codex exited without claiming the task: local `muselink` MCP tools were blocked by the approval policy. Add `default_tools_approval_mode = \"approve\"` under `[mcp_servers.muselink]` in `~/.codex/config.toml` (or copy the updated snippet from Connect Agent) and retry.",
            "Codex は終了しましたがタスクを受領できませんでした。ローカルの `muselink` MCP ツールが承認ポリシーでブロックされています。`~/.codex/config.toml` の `[mcp_servers.muselink]` に `default_tools_approval_mode = \"approve\"` を追加して再試行してください。",
            "Codex가 종료되었지만 작업을 수령하지 못했습니다. 로컬 `muselink` MCP 도구가 승인 정책에 의해 차단되었습니다. `~/.codex/config.toml`의 `[mcp_servers.muselink]`에 `default_tools_approval_mode = \"approve\"`를 추가한 뒤 다시 시도하세요.",
        );
    }
    msgf(
        "{} 已退出（退出码 0），但未认领该任务。请确认本地 `muselink` MCP 配置与工具授权已生效后重试。",
        "{} exited with code 0 without claiming the task. Verify your local `muselink` MCP configuration and tool approvals, then retry.",
        "{} は終了コード 0 で終了しましたがタスクを受領しませんでした。ローカルの `muselink` MCP 設定とツール承認を確認して再試行してください。",
        "{}이(가) 종료 코드 0으로 종료되었지만 작업을 수령하지 않았습니다. 로컬 `muselink` MCP 설정과 도구 승인을 확인한 뒤 다시 시도하세요.",
        &[&tool.label()],
    )
}

fn diagnose_cli_exit_error(
    tool: LocalCliTool,
    code: Option<i32>,
    elapsed: Duration,
    output_tail: Option<&str>,
) -> String {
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
            &[&tool.label(), &code_str],
        );
    }
    match code {
        Some(c) => format!("CLI exited with status code {c}"),
        None => "CLI terminated unexpectedly".to_owned(),
    }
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
    AlreadyActive,
    AlreadyDispatched,
    RetryExhausted,
    Failed(String),
}

type PostExitCheckFn =
    Arc<dyn Fn(&str, LocalCliTool, u64, Option<&str>) -> Option<String> + Send + Sync>;
type AbnormalExitFn = Arc<dyn Fn(&str, LocalCliTool, u64, Option<i32>, Option<&str>) + Send + Sync>;

struct ActiveRun {
    cancel_tx: Option<oneshot::Sender<()>>,
    cancelled_before_spawn: bool,
}

struct RunnerInner {
    custom_paths: BTreeMap<LocalCliTool, String>,
    detected_cache: Option<(Instant, Vec<DetectedCliTool>)>,
    runs: HashMap<String, CliRunView>,
    active: HashMap<String, ActiveRun>,
    auto_dispatched: HashSet<(String, u64)>,
    auto_preflight_failures: HashMap<(String, u64), u32>,
    next_run_seq: u64,
}

pub(crate) struct CliRunner {
    inner: Arc<Mutex<RunnerInner>>,
    on_change: Arc<dyn Fn() + Send + Sync>,
    on_finished: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
    post_exit_check: Arc<Mutex<Option<PostExitCheckFn>>>,
    on_abnormal_exit: Arc<Mutex<Option<AbnormalExitFn>>>,
}

impl CliRunner {
    pub(crate) fn new(
        custom_paths: BTreeMap<LocalCliTool, String>,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(RunnerInner {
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
            post_exit_check: Arc::new(Mutex::new(None)),
            on_abnormal_exit: Arc::new(Mutex::new(None)),
        }
    }

    pub(crate) fn set_on_finished(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        *self.on_finished.lock().unwrap() = Some(cb);
    }

    pub(crate) fn set_post_exit_check(&self, cb: PostExitCheckFn) {
        *self.post_exit_check.lock().unwrap() = Some(cb);
    }

    pub(crate) fn set_on_abnormal_exit(&self, cb: AbnormalExitFn) {
        *self.on_abnormal_exit.lock().unwrap() = Some(cb);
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

    pub(crate) fn detected_tools(&self) -> Vec<DetectedCliTool> {
        let custom_paths = {
            let guard = self.inner.lock().unwrap();
            if let Some((at, ref tools)) = guard.detected_cache
                && at.elapsed() < DETECT_CACHE_TTL
            {
                return tools.clone();
            }
            guard.custom_paths.clone()
        };
        let fresh = probe_all_tools(&custom_paths);
        let mut guard = self.inner.lock().unwrap();
        if guard.custom_paths == custom_paths {
            guard.detected_cache = Some((Instant::now(), fresh.clone()));
            return fresh;
        }
        let latest = probe_all_tools(&guard.custom_paths);
        guard.detected_cache = Some((Instant::now(), latest.clone()));
        latest
    }

    pub(crate) fn refresh_detected_tools(&self) -> Vec<DetectedCliTool> {
        let custom_paths = self.inner.lock().unwrap().custom_paths.clone();
        let fresh = probe_all_tools(&custom_paths);
        let mut guard = self.inner.lock().unwrap();
        let final_tools = if guard.custom_paths == custom_paths {
            fresh
        } else {
            probe_all_tools(&guard.custom_paths)
        };
        guard.detected_cache = Some((Instant::now(), final_tools.clone()));
        drop(guard);
        (self.on_change)();
        final_tools
    }

    pub(crate) fn set_custom_paths(
        &self,
        custom_paths: BTreeMap<LocalCliTool, String>,
    ) -> Vec<DetectedCliTool> {
        let fresh = probe_all_tools(&custom_paths);
        let mut guard = self.inner.lock().unwrap();
        guard.custom_paths = custom_paths;
        guard.detected_cache = Some((Instant::now(), fresh.clone()));
        drop(guard);
        (self.on_change)();
        fresh
    }

    pub(crate) fn snapshot(
        &self,
        auto_run_enabled: bool,
        auto_run_tool: Option<LocalCliTool>,
        permission_mode: CliPermissionMode,
    ) -> CliRunnerSnapshot {
        let detected_tools = self.detected_tools();
        let mut runs: Vec<CliRunView> = self.inner.lock().unwrap().runs.values().cloned().collect();
        runs.sort_by(|a, b| b.started_at.cmp(&a.started_at));
        CliRunnerSnapshot {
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

    fn resolve_executable_for_tool(&self, tool: LocalCliTool) -> Result<PathBuf, String> {
        let detected = self.detected_tools();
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
                validate_custom_cli_path(raw)
            }
            _ => item.executable.map(PathBuf::from).ok_or_else(|| {
                format!("{} CLI is not installed or not found in PATH", tool.label())
            }),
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
    fn start_run_inner(
        &self,
        task_id: String,
        run_seq: u64,
        tool: LocalCliTool,
        cwd: PathBuf,
        prompt: String,
        permission_mode: CliPermissionMode,
        auto_dispatch: Option<(u64, usize)>,
    ) -> Result<CliRunView, AutoStartError> {
        // Step 1: Atomically check capacity, active dedup, and dispatch history under a single lock,
        // and reserve an active slot before running any filesystem preflight.
        {
            let mut guard = self.inner.lock().unwrap();
            if guard.active.contains_key(&task_id) {
                return Err(AutoStartError::AlreadyActive);
            }
            if let Some((change_seq, max_concurrent)) = auto_dispatch {
                let key = (task_id.clone(), change_seq);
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
                if guard.active.len() >= max_concurrent {
                    return Err(AutoStartError::AtCapacity);
                }
            }
            guard.active.insert(
                task_id.clone(),
                ActiveRun {
                    cancel_tx: None,
                    cancelled_before_spawn: false,
                },
            );
        }

        // Step 2: Preflight executable and working directory outside the lock.
        let preflight = self.resolve_executable_for_tool(tool).and_then(|exe| {
            if !cwd.is_dir() {
                return Err("task working directory does not exist".to_owned());
            }
            Ok(exe)
        });

        let executable = match preflight {
            Ok(exe) => exe,
            Err(err) => {
                {
                    let mut guard = self.inner.lock().unwrap();
                    guard.active.remove(&task_id);
                    if let Some((change_seq, _)) = auto_dispatch {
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

        let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
        {
            let mut guard = self.inner.lock().unwrap();
            let cancelled = guard
                .active
                .get(&task_id)
                .is_none_or(|run| run.cancelled_before_spawn);
            if cancelled {
                guard.active.remove(&task_id);
                return Err(AutoStartError::Failed(
                    "CLI run was cancelled before starting".to_owned(),
                ));
            }
            if let Some((change_seq, _)) = auto_dispatch {
                if guard.auto_dispatched.len() > 512 {
                    guard.auto_dispatched.clear();
                }
                guard.auto_dispatched.insert((task_id.clone(), change_seq));
                guard
                    .auto_preflight_failures
                    .remove(&(task_id.clone(), change_seq));
            } else {
                guard
                    .auto_preflight_failures
                    .retain(|(id, _), _| id != &task_id);
            }
            Self::insert_run_view(&mut guard, &task_id, view.clone());
            if let Some(slot) = guard.active.get_mut(&task_id) {
                slot.cancel_tx = Some(cancel_tx);
            }
        }
        (self.on_change)();

        let inner = self.inner.clone();
        let on_change = self.on_change.clone();
        let on_finished = self.on_finished.clone();
        let post_exit_check = self.post_exit_check.clone();
        let on_abnormal_exit = self.on_abnormal_exit.clone();
        let invocation = build_cli_invocation(tool, &executable, permission_mode);

        tauri::async_runtime::spawn(async move {
            run_managed_cli(
                inner,
                on_change,
                on_finished,
                post_exit_check,
                on_abnormal_exit,
                task_id,
                run_seq,
                tool,
                invocation,
                cwd,
                prompt,
                cancel_rx,
            )
            .await;
        });

        Ok(view)
    }

    pub(crate) fn start_run_with_seq(
        &self,
        task_id: String,
        run_seq: u64,
        tool: LocalCliTool,
        cwd: PathBuf,
        prompt: String,
        permission_mode: CliPermissionMode,
    ) -> Result<CliRunView, String> {
        self.start_run_inner(task_id, run_seq, tool, cwd, prompt, permission_mode, None)
            .map_err(|err| match err {
                AutoStartError::AlreadyActive => {
                    "a local CLI run is already active for this task".to_owned()
                }
                AutoStartError::Failed(msg) => msg,
                AutoStartError::AtCapacity
                | AutoStartError::AlreadyDispatched
                | AutoStartError::RetryExhausted => "unable to start local CLI run".to_owned(),
            })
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
        let run_seq = self.alloc_run_seq();
        self.start_run_with_seq(task_id, run_seq, tool, cwd, prompt, permission_mode)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_auto_run_with_seq(
        &self,
        task_id: String,
        run_seq: u64,
        change_seq: u64,
        max_concurrent: usize,
        tool: LocalCliTool,
        cwd: PathBuf,
        prompt: String,
        permission_mode: CliPermissionMode,
    ) -> Result<CliRunView, AutoStartError> {
        self.start_run_inner(
            task_id,
            run_seq,
            tool,
            cwd,
            prompt,
            permission_mode,
            Some((change_seq, max_concurrent)),
        )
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
        let run_seq = self.alloc_run_seq();
        self.start_auto_run_with_seq(
            task_id,
            run_seq,
            change_seq,
            max_concurrent,
            tool,
            cwd,
            prompt,
            permission_mode,
        )
    }

    pub(crate) fn stop_run(&self, task_id: &str) -> bool {
        let (stopped, cancel_tx) = {
            let mut guard = self.inner.lock().unwrap();
            if let Some(run) = guard.active.get_mut(task_id) {
                run.cancelled_before_spawn = true;
                (true, run.cancel_tx.take())
            } else {
                (false, None)
            }
        };
        if let Some(tx) = cancel_tx {
            let _ = tx.send(());
        }
        stopped
    }

    pub(crate) fn stop_all(&self) {
        let senders: Vec<oneshot::Sender<()>> = {
            let mut guard = self.inner.lock().unwrap();
            guard
                .active
                .values_mut()
                .filter_map(|run| {
                    run.cancelled_before_spawn = true;
                    run.cancel_tx.take()
                })
                .collect()
        };
        for tx in senders {
            let _ = tx.send(());
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_managed_cli(
    inner: Arc<Mutex<RunnerInner>>,
    on_change: Arc<dyn Fn() + Send + Sync>,
    on_finished: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
    post_exit_check: Arc<Mutex<Option<PostExitCheckFn>>>,
    on_abnormal_exit: Arc<Mutex<Option<AbnormalExitFn>>>,
    task_id: String,
    run_seq: u64,
    tool: LocalCliTool,
    invocation: CliInvocation,
    cwd: PathBuf,
    prompt: String,
    mut cancel_rx: oneshot::Receiver<()>,
) {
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

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            finish_run(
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
    #[cfg(unix)]
    let child_pgid = child.id().map(|pid| pid as libc::pid_t);

    {
        let mut guard = inner.lock().unwrap();
        if let Some(view) = guard.runs.get_mut(&task_id) {
            view.state = "running";
        }
    }
    (on_change)();

    let stdout_handle = child.stdout.take().map(|mut reader| {
        tauri::async_runtime::spawn(async move {
            let mut tail = Vec::new();
            let mut chunk = [0u8; 2048];
            while let Ok(n) = reader.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                append_tail(&mut tail, &chunk[..n]);
            }
            tail
        })
    });
    let stderr_handle = child.stderr.take().map(|mut reader| {
        tauri::async_runtime::spawn(async move {
            let mut tail = Vec::new();
            let mut chunk = [0u8; 2048];
            while let Ok(n) = reader.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                append_tail(&mut tail, &chunk[..n]);
            }
            tail
        })
    });

    let mut stopped_by_user = false;
    if let Some(mut stdin) = child.stdin.take() {
        let write_prompt = async {
            let _ = stdin.write_all(prompt.as_bytes()).await;
            let _ = stdin.write_all(b"\n").await;
            let _ = stdin.shutdown().await;
        };
        tokio::select! {
            _ = write_prompt => {}
            _ = &mut cancel_rx => {
                stopped_by_user = true;
                drop(stdin);
            }
        }
    }

    let exit_status = if stopped_by_user {
        #[cfg(windows)]
        if let Some(ref job) = child_job {
            job.terminate();
        }
        #[cfg(unix)]
        if let Some(pgid) = child_pgid {
            unsafe {
                let _ = libc::killpg(pgid, libc::SIGKILL);
            }
        }
        let _ = child.kill().await;
        let _ = tokio::time::timeout(OUTPUT_DRAIN_TIMEOUT, child.wait()).await;
        None
    } else {
        tokio::select! {
            status = child.wait() => status.ok(),
            _ = &mut cancel_rx => {
                stopped_by_user = true;
                #[cfg(windows)]
                if let Some(ref job) = child_job {
                    job.terminate();
                }
                #[cfg(unix)]
                if let Some(pgid) = child_pgid {
                    unsafe {
                        let _ = libc::killpg(pgid, libc::SIGKILL);
                    }
                }
                let _ = child.kill().await;
                let _ = tokio::time::timeout(OUTPUT_DRAIN_TIMEOUT, child.wait()).await;
                None
            }
        }
    };

    #[cfg(windows)]
    drop(child_job);

    let mut combined = Vec::new();
    if let Some(handle) = stdout_handle
        && let Ok(Ok(bytes)) = tokio::time::timeout(OUTPUT_DRAIN_TIMEOUT, handle).await
    {
        append_tail(&mut combined, &bytes);
    }
    if let Some(handle) = stderr_handle
        && let Ok(Ok(bytes)) = tokio::time::timeout(OUTPUT_DRAIN_TIMEOUT, handle).await
    {
        if !combined.is_empty() && !bytes.is_empty() {
            append_tail(&mut combined, b"\n");
        }
        append_tail(&mut combined, &bytes);
    }
    let output_tail = tail_string(&combined);

    let stopped_during_drain = inner
        .lock()
        .unwrap()
        .active
        .get(&task_id)
        .is_some_and(|run| run.cancelled_before_spawn);
    if stopped_by_user || stopped_during_drain {
        finish_run(
            &inner,
            &on_change,
            &on_finished,
            &task_id,
            "stopped",
            None,
            output_tail,
            None,
        );
        return;
    }

    match exit_status {
        Some(status) if status.success() => {
            let verifier = post_exit_check.lock().unwrap().clone();
            let unclaimed_error =
                verifier.and_then(|cb| cb(&task_id, tool, run_seq, output_tail.as_deref()));
            if let Some(err_msg) = unclaimed_error {
                finish_run(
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
                    &inner,
                    &on_change,
                    &on_finished,
                    &task_id,
                    "exited",
                    status.code(),
                    output_tail,
                    None,
                );
            }
        }
        Some(status) => {
            let code = status.code();
            let err_msg = diagnose_cli_exit_error(
                tool,
                code,
                started_instant.elapsed(),
                output_tail.as_deref(),
            );
            // 先标记 failed 并释放 active 槽位，避免在 Git 证据采集期间 UI 误显 running 且占用并发槽位。
            complete_run_state(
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
}

fn complete_run_state(
    inner: &Arc<Mutex<RunnerInner>>,
    on_change: &Arc<dyn Fn() + Send + Sync>,
    task_id: &str,
    state: &'static str,
    exit_code: Option<i32>,
    output_tail: Option<String>,
    error: Option<String>,
) {
    {
        let mut guard = inner.lock().unwrap();
        guard.active.remove(task_id);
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
        runner.set_post_exit_check(Arc::new(|_task_id, tool, _run_seq, tail| {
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
        );
        assert!(msg.contains("Codex") && msg.contains("2"));
        let generic = diagnose_cli_exit_error(
            LocalCliTool::Codex,
            Some(1),
            Duration::from_secs(30),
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

        let _ = std::fs::remove_dir_all(base);
    }
}
