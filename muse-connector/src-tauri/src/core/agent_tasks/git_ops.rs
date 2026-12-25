//! Git 基线公证、隔离 Worktree 生命周期与漂移护栏检测。

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};
use std::{io, thread};

use super::super::access::reject_reparse_ancestors;
use super::super::audit::now_iso;
use super::model::{
    CommitInfo, GitBaseline, GitEvidence, ManagedWorktreeState, TaskFileDiff, WorkspaceMode,
    truncate_utf8_bytes,
};

const SENSITIVE_PATH_PREFIXES: &[&str] =
    &[".git/", ".github/", ".vscode/", ".ssh/", ".aws/", ".gnupg/"];

const SENSITIVE_FILENAMES: &[&str] = &[
    ".env",
    ".env.local",
    ".env.production",
    "cargo.lock",
    "pnpm-lock.yaml",
    "package-lock.json",
    "yarn.lock",
    "remote-approval.json",
    "agent-tokens.json",
];

const OUTPUT_LIMIT: usize = 2 * 1024 * 1024;
const PATCH_LIMIT: usize = 8 * 1024 * 1024;
pub const INCOMPLETE_EVIDENCE_WARNING: &str = "Git evidence collection was incomplete (command failed, timed out, exceeded a limit, or encountered non-UTF-8 paths); verify repository changes manually before accepting";

fn mark_evidence_incomplete(evidence: &mut GitEvidence) {
    evidence.collection_complete = false;
    if evidence.git_available {
        evidence.evidence_complete = Some(false);
        if !evidence
            .drift_warnings
            .iter()
            .any(|w| w == INCOMPLETE_EVIDENCE_WARNING)
        {
            evidence
                .drift_warnings
                .push(INCOMPLETE_EVIDENCE_WARNING.to_owned());
        }
    }
}

#[derive(Clone, Copy)]
struct GitDeadline(Instant);

impl GitDeadline {
    fn after(seconds: u64) -> Self {
        Self(Instant::now() + Duration::from_secs(seconds))
    }

    fn remaining(self) -> Duration {
        self.0.saturating_duration_since(Instant::now())
    }

    fn cmd(self, cwd: &Path, args: &[&str]) -> io::Result<Output> {
        let seconds = match args.first().copied() {
            Some("log" | "diff" | "format-patch") => 20,
            // -c ... commit supplies a local identity and disables signing.
            Some("worktree" | "add" | "commit" | "-c" | "merge" | "branch") => 60,
            _ => 10,
        };
        let limit = match args {
            ["format-patch", ..] | ["diff", "HEAD" | "--no-color", ..] => PATCH_LIMIT,
            _ => OUTPUT_LIMIT,
        };
        let end = self.0.min(Instant::now() + Duration::from_secs(seconds));
        if Instant::now() >= end {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let mut command = Command::new("git");
        command.arg("-C").arg(cwd).args(args);
        #[cfg(test)]
        let (command, end) = match FAKE_GIT.get() {
            Some(fake) => match fake(cwd, args) {
                TestGit::Output(output) => return Ok(output),
                TestGit::Command(cmd, timeout) => (cmd, end.min(Instant::now() + timeout)),
            },
            None => (command, end),
        };
        match run_git_bounded(command, end, limit) {
            GitRun::Success(data) | GitRun::NonZero(data) => {
                if data.stdout_truncated || data.stderr_truncated {
                    return Err(io::Error::other("git output truncated"));
                }
                Ok(data.output)
            }
            GitRun::TimedOut => Err(io::Error::new(io::ErrorKind::TimedOut, "git timed out")),
            GitRun::SpawnFailed(err) | GitRun::IoFailed(err) => Err(err),
        }
    }

    fn text(self, cwd: &Path, args: &[&str]) -> Option<String> {
        let out = self.cmd(cwd, args).ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!text.is_empty()).then_some(text)
    }
}

#[cfg(test)]
enum TestGit {
    Output(Output),
    Command(Command, Duration),
}

#[cfg(test)]
type GitHook = fn(&Path, &[&str]) -> TestGit;

#[cfg(test)]
thread_local! {
    static FAKE_GIT: std::cell::Cell<Option<GitHook>> = const { std::cell::Cell::new(None) };
}

#[derive(Debug)]
struct GitOutput {
    output: Output,
    stdout_truncated: bool,
    stderr_truncated: bool,
}

#[derive(Debug)]
enum GitRun {
    Success(GitOutput),
    NonZero(GitOutput),
    TimedOut,
    SpawnFailed(io::Error),
    IoFailed(io::Error),
}

fn drain_pipe(mut pipe: impl Read, limit: usize) -> io::Result<(Vec<u8>, bool)> {
    let mut bytes = Vec::new();
    let mut truncated = false;
    let mut buf = [0; 16384];
    loop {
        let n = match pipe.read(&mut buf) {
            Ok(0) => return Ok((bytes, truncated)),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let keep = n.min(limit - bytes.len());
        bytes.extend_from_slice(&buf[..keep]);
        truncated |= keep < n;
    }
}

fn run_git_bounded(mut cmd: Command, end: Instant, limit: usize) -> GitRun {
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: only async-signal-safe operations between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 && libc::setpgid(0, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    if Instant::now() >= end {
        return GitRun::TimedOut;
    }
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => return GitRun::SpawnFailed(err),
    };
    #[cfg(windows)]
    let job = match crate::core::job::ChildJob::attach_std(&child) {
        Ok(job) => job,
        Err(err) => {
            let _ = child.kill();
            let _ = child.wait();
            return GitRun::SpawnFailed(err);
        }
    };

    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let mut reaped = false;
    let result = (|| -> io::Result<Option<GitOutput>> {
        let out = thread::Builder::new().spawn(move || drain_pipe(stdout, limit))?;
        let err = thread::Builder::new().spawn(move || drain_pipe(stderr, limit))?;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            // Keep the leader unreaped until both pipes close. A descendant may
            // inherit a writer, so never join a blocked reader on the timeout path.
            if out.is_finished()
                && err.is_finished()
                && let Some(status) = child.try_wait()?
            {
                reaped = true;
                let (stdout, stdout_truncated) = out
                    .join()
                    .map_err(|_| io::Error::other("stdout reader failed"))??;
                let (stderr, stderr_truncated) = err
                    .join()
                    .map_err(|_| io::Error::other("stderr reader failed"))??;
                return Ok(Some(GitOutput {
                    output: Output {
                        status,
                        stdout,
                        stderr,
                    },
                    stdout_truncated,
                    stderr_truncated,
                }));
            }
            thread::sleep(left.min(Duration::from_millis(5)));
        }
    })();
    if let Ok(Some(data)) = result {
        return if data.output.status.success() {
            GitRun::Success(data)
        } else {
            GitRun::NonZero(data)
        };
    }
    // A reader error after try_wait reaped the leader must not signal a reused PID.
    if reaped && let Err(err) = result {
        return GitRun::IoFailed(err);
    }
    #[cfg(windows)]
    {
        job.terminate();
        drop(job);
    }
    #[cfg(unix)]
    {
        let group = child.id() as libc::pid_t;
        // SAFETY: the group was established before exec. Send SIGTERM first, then
        // unconditionally follow up with SIGKILL so surviving descendants are reaped
        // even if the leader exited just before SIGTERM.
        unsafe {
            let _ = libc::killpg(group, libc::SIGTERM);
        }
        thread::sleep(Duration::from_millis(200));
        unsafe {
            let _ = libc::killpg(group, libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    match result {
        Err(err) => GitRun::IoFailed(err),
        _ => GitRun::TimedOut,
    }
}

fn git_cmd(cwd: &Path, args: &[&str]) -> io::Result<Output> {
    GitDeadline::after(60).cmd(cwd, args)
}

fn git_stdout_trimmed(cwd: &Path, args: &[&str]) -> Option<String> {
    GitDeadline::after(10).text(cwd, args)
}

fn normalize_repo_rel_path(path: &str) -> String {
    let trimmed = path.trim_start_matches("./");
    #[cfg(windows)]
    {
        trimmed.replace('\\', "/")
    }
    #[cfg(not(windows))]
    {
        trimmed.to_owned()
    }
}

fn parse_porcelain_paths_checked(output: &[u8]) -> (BTreeSet<String>, bool) {
    let mut files = BTreeSet::new();
    let mut had_non_utf8 = false;
    if output.contains(&0) {
        let mut iter = output.split(|&b| b == 0);
        while let Some(entry) = iter.next() {
            if entry.len() < 4 || entry[2] != b' ' {
                continue;
            }
            let x = entry[0];
            let y = entry[1];
            // Git `-z` already uses `/` as directory separator on all platforms; preserve literal `\` on Unix.
            let path = match std::str::from_utf8(&entry[3..]) {
                Ok(valid) => valid.to_owned(),
                Err(_) => {
                    had_non_utf8 = true;
                    String::from_utf8_lossy(&entry[3..]).into_owned()
                }
            };
            if !path.is_empty() {
                files.insert(path);
            }
            // In `-z` porcelain output, rename/copy entries are followed by a second NUL-terminated
            // original path (`XY new_path\0orig_path\0`). Consume it so it is not parsed as an entry.
            if (matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C'))
                && let Some(orig) = iter.next()
                && std::str::from_utf8(orig).is_err()
            {
                had_non_utf8 = true;
            }
        }
        return (files, had_non_utf8);
    }
    if std::str::from_utf8(output).is_err() {
        had_non_utf8 = true;
    }
    let text = String::from_utf8_lossy(output);
    for line in text.lines() {
        if line.len() < 4 {
            continue;
        }
        let rest = &line[3..];
        // Handle rename syntax: "old/path -> new/path"
        let path_part = rest.rsplit(" -> ").next().unwrap_or(rest).trim();
        let unquoted = normalize_repo_rel_path(path_part.trim_matches('"'));
        if !unquoted.is_empty() {
            files.insert(unquoted);
        }
    }
    (files, had_non_utf8)
}

fn parse_porcelain_paths(output: &[u8]) -> BTreeSet<String> {
    parse_porcelain_paths_checked(output).0
}

fn parse_name_only_paths_checked(output: &[u8]) -> (Vec<String>, bool) {
    let mut had_non_utf8 = false;
    if output.contains(&0) {
        let mut out = Vec::new();
        for seg in output.split(|&b| b == 0).filter(|seg| !seg.is_empty()) {
            match std::str::from_utf8(seg) {
                Ok(valid) => out.push(valid.to_owned()),
                Err(_) => {
                    had_non_utf8 = true;
                    out.push(String::from_utf8_lossy(seg).into_owned());
                }
            }
        }
        (out, had_non_utf8)
    } else {
        if std::str::from_utf8(output).is_err() {
            had_non_utf8 = true;
        }
        let out = String::from_utf8_lossy(output)
            .lines()
            .filter(|line| !line.is_empty())
            .map(|line| normalize_repo_rel_path(line.trim_end_matches('\r')))
            .collect();
        (out, had_non_utf8)
    }
}

/// 采集指定 Git 工作区当前的脏文件清单（含未跟踪文件）；非 Git 仓库或 git 不可用时返回 `None`。
pub fn capture_dirty_files(cwd: &Path) -> Option<Vec<String>> {
    let out = git_cmd(cwd, &["status", "--porcelain=v1", "-z", "-uall"]).ok()?;
    if !out.status.success() {
        return None;
    }
    let (paths, invalid) = parse_porcelain_paths_checked(&out.stdout);
    (!invalid).then(|| paths.into_iter().collect())
}

/// 采集工作目录的 Git 基线快照；非 Git 仓库或缺少 git 时降级为 `git_available: false`。
pub fn capture_baseline(cwd: &Path) -> GitBaseline {
    let captured_at = now_iso();
    let deadline = GitDeadline::after(20);
    let Some(repo_root) = deadline.text(cwd, &["rev-parse", "--show-toplevel"]) else {
        return GitBaseline {
            git_available: false,
            captured_at,
            ..Default::default()
        };
    };
    let branch = deadline.text(cwd, &["rev-parse", "--abbrev-ref", "HEAD"]);
    let base_commit = deadline.text(cwd, &["rev-parse", "--short=12", "HEAD"]);
    let dirty_opt = capture_dirty_files(cwd);
    let confirmed_empty = if base_commit.is_none() {
        is_unborn_empty_repo(deadline, cwd) == Some(true)
    } else {
        false
    };
    let complete =
        dirty_opt.is_some() && ((base_commit.is_some() && branch.is_some()) || confirmed_empty);

    GitBaseline {
        git_available: true,
        repo_root: Some(repo_root),
        branch,
        base_commit,
        preexisting_dirty_files: dirty_opt.unwrap_or_default(),
        source_preexisting_dirty_files: None,
        baseline_complete: (!complete).then_some(false),
        started_unborn: confirmed_empty,
        captured_at,
    }
}

/// 校验既有基线是否仍归属于同一工作区仓库且基线提交仍有效，供原地/外部工作区交接复用任务初始基线。
pub fn baseline_matches_workspace(cwd: &Path, baseline: &GitBaseline) -> bool {
    if !baseline.git_available {
        return false;
    }
    let Some(repo_root) = git_stdout_trimmed(cwd, &["rev-parse", "--show-toplevel"]) else {
        return false;
    };
    if baseline.repo_root.as_deref() != Some(repo_root.as_str()) {
        return false;
    }
    if let Some(base) = baseline.base_commit.as_deref() {
        let rev = format!("{base}^{{commit}}");
        if git_stdout_trimmed(cwd, &["rev-parse", "--verify", "--end-of-options", &rev]).is_none() {
            return false;
        }
    }
    true
}

/// 同目录接力解析基线：
/// - 若原基线仓库与基线提交均仍有效，直接沿用；
/// - 若同一仓库发生历史改写（如 amend/rebase 导致旧 `base_commit` 失效），刷新 `base_commit`/`branch`
///   但保留任务启动时的 `preexisting_dirty_files`，避免把前任 Agent 未提交改动误归类为“任务前已有脏文件”。
pub fn resolve_handoff_baseline(cwd: &Path, original: Option<&GitBaseline>) -> GitBaseline {
    if let Some(orig) = original {
        if baseline_matches_workspace(cwd, orig) {
            return orig.clone();
        }
        if orig.git_available {
            let mut fresh = capture_baseline(cwd);
            if fresh.git_available && fresh.repo_root == orig.repo_root {
                fresh.preexisting_dirty_files = orig.preexisting_dirty_files.clone();
            }
            return fresh;
        }
    }
    capture_baseline(cwd)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeCreateError {
    NotGitRepo,
    NoHeadCommit,
    Failed(String),
}

impl std::fmt::Display for WorktreeCreateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotGitRepo => f.write_str("target directory is not a git repository"),
            Self::NoHeadCommit => f.write_str("git repository has no HEAD commit yet"),
            Self::Failed(msg) => f.write_str(msg),
        }
    }
}

fn has_git_marker_ancestor(start: &Path) -> bool {
    start
        .ancestors()
        .any(|dir| match dir.join(".git").symlink_metadata() {
            Ok(_) => true,
            Err(err) => err.kind() != io::ErrorKind::NotFound,
        })
}

/// 在受控目录创建独立 Git Worktree；若原 `source_cwd` 是仓库子目录，则保持相同的子目录相对路径。
pub fn create_managed_worktree(
    source_cwd: &Path,
    worktree_dir: &Path,
    branch_name: &str,
) -> Result<ManagedWorktreeState, WorktreeCreateError> {
    create_managed_worktree_from_ref(source_cwd, worktree_dir, branch_name, None)
}

pub(super) fn verified_upstream_head(
    source: &Path,
    wt: &ManagedWorktreeState,
    evidence: Option<&str>,
) -> Result<String, &'static str> {
    if wt.cleaned || !wt.worktree_dir.is_dir() {
        return Err("upstream worktree is unavailable");
    }
    let common = |path: &Path| {
        git_stdout_trimmed(
            path,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .and_then(|p| std::fs::canonicalize(p).ok())
        .ok_or("cannot verify Git repository")
    };
    if common(source)? != common(&wt.worktree_dir)? {
        return Err("different Git repositories");
    }
    let status = git_cmd(
        &wt.worktree_dir,
        &[
            "status",
            "--porcelain=v1",
            "-uall",
            "--ignore-submodules=none",
        ],
    )
    .map_err(|_| "cannot verify upstream status")?;
    if !status.status.success() || !status.stdout.is_empty() {
        return Err("unverified or uncommitted upstream changes");
    }
    let head =
        git_stdout_trimmed(&wt.worktree_dir, &["rev-parse", "HEAD"]).ok_or("no upstream HEAD")?;
    if evidence.is_some_and(|hash| hash.len() < 12 || !head.starts_with(hash)) {
        return Err("upstream HEAD changed after review");
    }
    Ok(head)
}

fn ref_exists(deadline: GitDeadline, repo: &Path, reference: &str) -> Result<bool, String> {
    let out = deadline
        .cmd(repo, &["show-ref", "--verify", "-q", reference])
        .map_err(|e| format!("cannot inspect {reference}: {e}"))?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!("cannot inspect {reference}: {}", out.status)),
    }
}

// None means verification failed, not evidence of an empty or populated repo.
fn is_unborn_empty_repo(deadline: GitDeadline, cwd: &Path) -> Option<bool> {
    let reference = deadline.text(cwd, &["symbolic-ref", "-q", "HEAD"])?;
    if !reference.starts_with("refs/heads/") {
        return None;
    }
    if ref_exists(deadline, cwd, &reference).ok()? {
        return Some(false);
    }
    let revisions = deadline.cmd(cwd, &["rev-list", "--all", "-n", "1"]).ok()?;
    revisions
        .status
        .success()
        .then_some(revisions.stdout.is_empty())
}

pub fn create_managed_worktree_from_ref(
    source_cwd: &Path,
    worktree_dir: &Path,
    branch_name: &str,
    base_ref: Option<&str>,
) -> Result<ManagedWorktreeState, WorktreeCreateError> {
    let deadline = GitDeadline::after(90);
    let repo_root_str = match deadline.cmd(source_cwd, &["rev-parse", "--show-toplevel"]) {
        Ok(out) if out.status.success() => {
            let trimmed = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if trimmed.is_empty() {
                return Err(WorktreeCreateError::Failed(
                    "git returned an empty repository root".into(),
                ));
            }
            trimmed
        }
        Ok(out) => {
            if has_git_marker_ancestor(source_cwd) {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                return Err(WorktreeCreateError::Failed(if stderr.is_empty() {
                    "failed to inspect git repository".to_owned()
                } else {
                    format!("failed to inspect git repository: {stderr}")
                }));
            }
            return Err(WorktreeCreateError::NotGitRepo);
        }
        Err(err) => {
            if has_git_marker_ancestor(source_cwd) {
                return Err(WorktreeCreateError::Failed(format!(
                    "git is unavailable for git repository: {err}"
                )));
            }
            return Err(WorktreeCreateError::NotGitRepo);
        }
    };
    let verify_out = deadline.cmd(
        source_cwd,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{}^{{commit}}", base_ref.unwrap_or("HEAD")),
        ],
    );
    let base_commit = match verify_out {
        Ok(out) if out.status.success() => {
            let trimmed = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if trimmed.is_empty() {
                return Err(WorktreeCreateError::Failed(
                    "git returned empty commit hash for base ref".to_owned(),
                ));
            }
            trimmed
        }
        Ok(out) => {
            if base_ref.is_none() && is_unborn_empty_repo(deadline, source_cwd) == Some(true) {
                return Err(WorktreeCreateError::NoHeadCommit);
            }
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            return Err(WorktreeCreateError::Failed(if base_ref.is_some() {
                "requested base commit is unavailable".to_owned()
            } else if stderr.is_empty() {
                "git HEAD does not resolve to a valid commit".to_owned()
            } else {
                format!("git HEAD does not resolve to a valid commit: {stderr}")
            }));
        }
        Err(err) => {
            return Err(WorktreeCreateError::Failed(format!(
                "failed to verify git HEAD commit: {err}"
            )));
        }
    };
    let repo_root = PathBuf::from(&repo_root_str);
    let sym = deadline
        .cmd(&repo_root, &["symbolic-ref", "--short", "-q", "HEAD"])
        .map_err(|e| WorktreeCreateError::Failed(format!("cannot verify target branch: {e}")))?;
    let branch = String::from_utf8_lossy(&sym.stdout).trim().to_owned();
    let target_branch = match sym.status.code() {
        Some(0) if !branch.is_empty() => Some(branch),
        Some(1) => None, // detached HEAD
        _ => {
            return Err(WorktreeCreateError::Failed(
                "cannot verify target branch".into(),
            ));
        }
    };

    // Determine subfolder relative to repository root (if source_cwd is nested inside repo).
    let rel_sub = match (
        std::fs::canonicalize(&repo_root),
        std::fs::canonicalize(source_cwd),
    ) {
        (Ok(can_repo), Ok(can_src)) => can_src
            .strip_prefix(&can_repo)
            .ok()
            .map(Path::to_path_buf)
            .unwrap_or_default(),
        _ => PathBuf::new(),
    };

    if let Some(parent) = worktree_dir.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            WorktreeCreateError::Failed(format!("failed to prepare worktree parent: {e}"))
        })?;
    }
    if worktree_dir.exists() {
        return Err(WorktreeCreateError::Failed(
            "managed worktree directory already exists".to_owned(),
        ));
    }

    let wt_str = worktree_dir
        .to_str()
        .ok_or_else(|| WorktreeCreateError::Failed("non-utf8 worktree path".to_owned()))?;
    let out = deadline.cmd(
        &repo_root,
        &["worktree", "add", "-b", branch_name, wt_str, &base_commit],
    )
    .map_err(|e| {
        let directory = worktree_dir.try_exists().ok();
        let inspect = GitDeadline::after(5);
        let branch = ref_exists(inspect, &repo_root, &format!("refs/heads/{branch_name}")).ok();
        WorktreeCreateError::Failed(format!(
            "git worktree add failed: {e}. Directory present: {}, branch registered: {}. Inspect git worktree list before retrying",
            observed(directory), observed(branch)
        ))
    })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(WorktreeCreateError::Failed(format!(
            "git worktree add failed: {stderr}"
        )));
    }

    let effective_cwd = if rel_sub.as_os_str().is_empty() {
        worktree_dir.to_path_buf()
    } else {
        worktree_dir.join(rel_sub)
    };

    Ok(ManagedWorktreeState {
        repo_root,
        worktree_dir: worktree_dir.to_path_buf(),
        effective_cwd,
        branch: branch_name.to_owned(),
        base_commit,
        target_branch,
        merged: false,
        cleaned: false,
    })
}

/// 独立采集任务执行后的 Git 证据、基线差集、敏感路径与越界漂移警告。
pub fn collect_git_evidence(
    effective_cwd: &Path,
    workspace_mode: WorkspaceMode,
    baseline: &GitBaseline,
    scope_paths: &[String],
    out_of_scope: &[String],
) -> GitEvidence {
    let deadline = GitDeadline::after(45);
    if !baseline.git_available {
        return GitEvidence {
            git_available: false,
            workspace_mode,
            ..Default::default()
        };
    }

    let Some(_) = deadline.text(effective_cwd, &["rev-parse", "--show-toplevel"]) else {
        return GitEvidence {
            git_available: false,
            evidence_complete: Some(false),
            drift_warnings: vec![INCOMPLETE_EVIDENCE_WARNING.to_owned()],
            workspace_mode,
            ..Default::default()
        };
    };

    // Avoid running HEAD queries that are inapplicable to a verified empty repository.
    let unborn = if baseline.base_commit.is_none() {
        is_unborn_empty_repo(deadline, effective_cwd)
    } else {
        Some(false)
    };
    let (branch, head_commit) = if unborn == Some(true) {
        (None, None)
    } else {
        (
            deadline.text(effective_cwd, &["rev-parse", "--abbrev-ref", "HEAD"]),
            deadline.text(effective_cwd, &["rev-parse", "--short=12", "HEAD"]),
        )
    };
    let status_out = deadline
        .cmd(effective_cwd, &["status", "--porcelain=v1", "-z", "-uall"])
        .ok()
        .filter(|o| o.status.success());
    let mut collection_complete = status_out.is_some()
        && baseline.baseline_complete != Some(false)
        && (workspace_mode != WorkspaceMode::ManagedWorktree
            || baseline.source_preexisting_dirty_files.is_some())
        && match unborn {
            Some(true) => true,
            Some(false) => {
                branch.is_some()
                    && head_commit.is_some()
                    && (baseline.base_commit.is_some() || baseline.started_unborn)
            }
            None => false,
        };
    let (current_dirty, dirty_non_utf8) = status_out
        .map(|o| parse_porcelain_paths_checked(&o.stdout))
        .unwrap_or_default();
    if dirty_non_utf8 {
        collection_complete = false;
    }

    let preexisting_set: BTreeSet<String> =
        baseline.preexisting_dirty_files.iter().cloned().collect();

    let mut new_commits = Vec::new();
    let mut committed_files = BTreeSet::new();
    let mut diff_stat_parts = Vec::new();

    let range = baseline
        .base_commit
        .as_ref()
        .map(|base| format!("{base}..HEAD"));
    let first_commit = baseline.started_unborn && unborn == Some(false);
    if let Some(revs) = range.as_deref().or(first_commit.then_some("HEAD")) {
        // Read a sentinel row to distinguish exactly 32 commits from a truncated list.
        if let Ok(log_out) = deadline.cmd(
            effective_cwd,
            &["log", "--format=%h%x09%s", "--max-count=33", revs],
        ) && log_out.status.success()
        {
            for line in String::from_utf8_lossy(&log_out.stdout).lines() {
                if new_commits.len() == 32 {
                    collection_complete = false;
                    break;
                }
                if let Some((hash, subject)) = line.split_once('\t') {
                    new_commits.push(CommitInfo {
                        hash: hash.trim().to_owned(),
                        subject: subject.trim().to_owned(),
                    });
                } else {
                    collection_complete = false;
                }
            }
        } else {
            collection_complete = false;
        }
    }
    if let Some(range) = range {
        if let Ok(names_out) = deadline.cmd(
            effective_cwd,
            &["diff", "--no-relative", "--name-only", "-z", &range],
        ) && names_out.status.success()
        {
            let (paths, names_non_utf8) = parse_name_only_paths_checked(&names_out.stdout);
            if names_non_utf8 {
                collection_complete = false;
            }
            for p in paths {
                if !p.is_empty() {
                    committed_files.insert(p);
                }
            }
        } else {
            collection_complete = false;
        }
        if let Ok(stat_out) =
            deadline.cmd(effective_cwd, &["diff", "--no-relative", "--stat", &range])
            && stat_out.status.success()
        {
            let stat = String::from_utf8_lossy(&stat_out.stdout).trim().to_owned();
            if !stat.is_empty() {
                diff_stat_parts.push(stat);
            }
        } else {
            collection_complete = false;
        }
    } else if first_commit {
        if let Ok(names_out) = deadline.cmd(
            effective_cwd,
            &["ls-tree", "--full-tree", "-r", "--name-only", "-z", "HEAD"],
        ) && names_out.status.success()
        {
            let (paths, names_non_utf8) = parse_name_only_paths_checked(&names_out.stdout);
            if names_non_utf8 {
                collection_complete = false;
            }
            for p in paths {
                if !p.is_empty() {
                    committed_files.insert(p);
                }
            }
        } else {
            collection_complete = false;
        }
        if let Some(empty_tree) =
            deadline.text(effective_cwd, &["hash-object", "-t", "tree", "--stdin"])
        {
            let range = format!("{empty_tree}..HEAD");
            if let Ok(stat_out) =
                deadline.cmd(effective_cwd, &["diff", "--no-relative", "--stat", &range])
                && stat_out.status.success()
            {
                let stat = String::from_utf8_lossy(&stat_out.stdout).trim().to_owned();
                if !stat.is_empty() {
                    diff_stat_parts.push(stat);
                }
            } else {
                collection_complete = false;
            }
        } else {
            collection_complete = false;
        }
    }

    if let Ok(wt_out) = deadline.cmd(effective_cwd, &["diff", "--no-relative", "--stat"])
        && wt_out.status.success()
    {
        let wt_stat = String::from_utf8_lossy(&wt_out.stdout).trim().to_owned();
        if !wt_stat.is_empty() {
            diff_stat_parts.push(format!("(uncommitted)\n{wt_stat}"));
        }
    } else {
        collection_complete = false;
    }

    // Separate task changes from preexisting dirty files.
    let mut task_changed_set = committed_files;
    for path in &current_dirty {
        if !preexisting_set.contains(path) {
            task_changed_set.insert(path.clone());
        }
    }
    let task_changed_files: Vec<String> = task_changed_set.into_iter().collect();

    let mut sensitive_paths_touched = Vec::new();
    let mut out_of_scope_paths_touched = Vec::new();
    let mut drift_warnings = Vec::new();

    for path in &task_changed_files {
        if is_sensitive_repo_path(path) {
            sensitive_paths_touched.push(path.clone());
        }
        if is_out_of_scope_path(path, scope_paths, out_of_scope) {
            out_of_scope_paths_touched.push(path.clone());
        }
    }

    if !sensitive_paths_touched.is_empty() {
        drift_warnings.push(format!(
            "Sensitive paths modified ({}): {}",
            sensitive_paths_touched.len(),
            sensitive_paths_touched.join(", ")
        ));
    }
    if !out_of_scope_paths_touched.is_empty() {
        drift_warnings.push(format!(
            "Files outside declared scope modified ({}): {}",
            out_of_scope_paths_touched.len(),
            out_of_scope_paths_touched.join(", ")
        ));
    }

    if !collection_complete {
        drift_warnings.push(INCOMPLETE_EVIDENCE_WARNING.to_owned());
    }

    GitEvidence {
        git_available: true,
        workspace_mode,
        branch,
        base_commit: baseline.base_commit.clone(),
        head_commit,
        new_commits,
        task_changed_files,
        preexisting_dirty_files: baseline.preexisting_dirty_files.clone(),
        sensitive_paths_touched,
        out_of_scope_paths_touched,
        diff_stat: diff_stat_parts.join("\n"),
        drift_warnings,
        evidence_complete: Some(collection_complete),
        collection_complete,
    }
}

/// 托管隔离副本模式纵深防线：比对主仓库当前脏文件与任务创建副本时的初始快照，
/// 若主仓库在任务执行期间被意外写入（如外部 Agent 绕过隔离副本直接写回原目录），立即追加漂移警告。
pub fn check_managed_source_repo_drift(
    evidence: &mut GitEvidence,
    source_cwd: &Path,
    baseline: &GitBaseline,
) {
    if evidence.workspace_mode != WorkspaceMode::ManagedWorktree {
        return;
    }
    let Some(ref preexisting) = baseline.source_preexisting_dirty_files else {
        mark_evidence_incomplete(evidence);
        return;
    };
    let Some(current_dirty) = capture_dirty_files(source_cwd) else {
        mark_evidence_incomplete(evidence);
        return;
    };
    let pre_set: BTreeSet<&str> = preexisting.iter().map(String::as_str).collect();
    let unexpected: Vec<String> = current_dirty
        .into_iter()
        .filter(|p| !pre_set.contains(p.as_str()))
        .collect();
    if !unexpected.is_empty() {
        evidence.drift_warnings.push(format!(
            "Primary repository modified outside isolated worktree ({}): {}",
            unexpected.len(),
            unexpected.join(", ")
        ));
    }
}

/// 将受管 Worktree 的提交合并回原仓库目标分支。
/// - 修改任何工作树之前，先核验主仓库无进行中的 Git 操作（merge/rebase/cherry-pick/revert）、
///   未处于 detached HEAD、工作区干净，且当前分支与记录的 `target_branch` 一致；
/// - 若隔离副本内有已验收但尚未提交的改动（且不含敏感路径），会自动在副本内生成一笔任务提交后再合并；
/// - 合并命令成功后再次核验任务提交已进入目标分支，绝不误标已合并。
pub fn merge_managed_worktree_with_title(
    wt: &ManagedWorktreeState,
    task_title: Option<&str>,
) -> Result<String, String> {
    let deadline = GitDeadline::after(90);
    if wt.cleaned {
        return Err("managed worktree has already been cleaned up".to_owned());
    }
    if !wt.repo_root.is_dir() {
        return Err("primary repository directory is unavailable".to_owned());
    }
    if repo_has_in_progress_git_op(deadline, &wt.repo_root)
        .ok_or("cannot verify primary repository operation state")?
    {
        return Err(
            "primary repository has an in-progress Git operation; finish or abort it before merging"
                .to_owned(),
        );
    }
    let current_branch = deadline
        .text(&wt.repo_root, &["symbolic-ref", "--short", "-q", "HEAD"])
        .ok_or_else(|| {
            "primary repository is on a detached HEAD; switch to the target branch before merging"
                .to_owned()
        })?;
    if current_branch == wt.branch {
        return Err("primary repository cannot merge the task branch into itself".to_owned());
    }
    if let Some(expected_target) = wt
        .target_branch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && current_branch != expected_target
    {
        return Err(format!(
            "primary repository is on branch `{current_branch}`, expected target branch `{expected_target}`; switch back to `{expected_target}` before merging"
        ));
    }
    // Refuse merging into a dirty primary repository before touching the worktree.
    let main_dirty = deadline
        .cmd(&wt.repo_root, &["status", "--porcelain=v1"])
        .map_err(|e| format!("failed to inspect primary repo status: {e}"))?;
    if !main_dirty.status.success() {
        return Err("failed to inspect primary repo status".to_owned());
    }
    if !String::from_utf8_lossy(&main_dirty.stdout)
        .trim()
        .is_empty()
    {
        return Err(
            "primary repository has uncommitted changes; commit or stash them before merging"
                .to_owned(),
        );
    }

    // If worktree still has uncommitted changes from an accepted task, auto-commit them safely inside the worktree.
    let wt_dirty = deadline
        .cmd(
            &wt.worktree_dir,
            &["status", "--porcelain=v1", "-z", "-uall"],
        )
        .map_err(|e| format!("failed to inspect worktree status: {e}"))?;
    if !wt_dirty.status.success() {
        return Err("failed to inspect worktree status".to_owned());
    }
    if !wt_dirty.stdout.is_empty() {
        let dirty_paths = parse_porcelain_paths(&wt_dirty.stdout);
        let sensitive: Vec<String> = dirty_paths
            .iter()
            .filter(|p| is_sensitive_repo_path(p))
            .cloned()
            .collect();
        if !sensitive.is_empty() {
            return Err(format!(
                "refusing to auto-commit sensitive paths in worktree: {}",
                sensitive.join(", ")
            ));
        }

        let add_out = deadline
            .cmd(&wt.worktree_dir, &["add", "-A"])
            .map_err(|e| format!("failed to stage worktree changes: {e}"))?;
        if !add_out.status.success() {
            let stderr = String::from_utf8_lossy(&add_out.stderr).trim().to_owned();
            return Err(format!("failed to stage worktree changes: {stderr}"));
        }

        let clean_title = task_title
            .map(|t| {
                t.replace(['\r', '\n'], " ")
                    .trim()
                    .chars()
                    .take(72)
                    .collect::<String>()
            })
            .filter(|t| !t.is_empty());
        let commit_msg = match clean_title {
            Some(title) => format!("chore(muselink): {title}"),
            None => "chore(muselink): commit accepted task changes".to_owned(),
        };
        let commit_out = deadline
            .cmd(
                &wt.worktree_dir,
                &[
                    "-c",
                    "user.name=MuseLink",
                    "-c",
                    "user.email=muselink@local",
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "--no-verify",
                    "-m",
                    &commit_msg,
                ],
            )
            .map_err(|e| format!("failed to commit worktree changes: {e}"))?;
        if !commit_out.status.success() {
            let stderr = String::from_utf8_lossy(&commit_out.stderr)
                .trim()
                .to_owned();
            let stdout = String::from_utf8_lossy(&commit_out.stdout)
                .trim()
                .to_owned();
            return Err(
                format!("failed to auto-commit worktree changes: {stderr} {stdout}")
                    .trim()
                    .to_owned(),
            );
        }
    }

    let branch_ref = format!("refs/heads/{}", wt.branch);
    let task_tip_oid = deadline
        .text(&wt.repo_root, &["rev-parse", "-q", "--verify", &branch_ref])
        .ok_or_else(|| format!("task branch `{}` no longer exists", wt.branch))?;

    let target_ref = format!("refs/heads/{current_branch}");
    let check_target = |check_deadline: GitDeadline| {
        let out = check_deadline
            .cmd(
                &wt.repo_root,
                &["merge-base", "--is-ancestor", &task_tip_oid, &target_ref],
            )
            .ok()?;
        match out.status.code() {
            Some(0) => Some(true),
            Some(1) => Some(false),
            _ => None,
        }
    };
    let out = match deadline.cmd(&wt.repo_root, &["merge", "--no-edit", &wt.branch]) {
        Ok(out) => out,
        Err(err) => {
            let inspect = GitDeadline::after(5);
            let pending = repo_has_in_progress_git_op(inspect, &wt.repo_root);
            let included = check_target(inspect);
            return Err(format!(
                "git merge: {err}. Git operation in progress: {}. Task commit in target branch `{current_branch}`: {}. Check git status and verify the target before retrying",
                observed(pending),
                observed(included)
            ));
        }
    };
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let aborted = deadline
            .cmd(&wt.repo_root, &["merge", "--abort"])
            .is_ok_and(|o| o.status.success());
        let action = if aborted {
            "was aborted"
        } else {
            "could not confirm rollback, check git status"
        };
        return Err(format!("git merge failed and {action}: {stderr} {stdout}")
            .trim()
            .to_owned());
    }

    let merged_into_target = check_target(deadline)
        .ok_or("merge completed but target verification failed, check git status")?;
    if !merged_into_target {
        return Err(format!(
            "merge completed but task commit was not found in target branch `{current_branch}`"
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// 丢弃并清理受管 Worktree 及临时任务分支。
pub fn discard_managed_worktree(wt: &ManagedWorktreeState) -> Result<(), String> {
    let deadline = GitDeadline::after(90);
    let path = &wt.worktree_dir;
    let reference = format!("refs/heads/{}", wt.branch);
    let present = || match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("cannot inspect worktree directory: {e}")),
    };
    let run = |args: &[&str]| -> Result<(), String> {
        let op = args[..2].join(" ");
        let out = deadline
            .cmd(&wt.repo_root, args)
            .map_err(|e| format!("git {op}: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "git {op} failed ({}): {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(())
    };
    let task = path
        .file_name()
        .and_then(|id| id.to_str())
        .ok_or("invalid worktree name")?;
    if !path.is_absolute()
        || path.parent().and_then(Path::file_name) != Some("worktrees".as_ref())
        || wt.branch.strip_prefix("muselink/") != Some(task)
        || !wt.effective_cwd.starts_with(path)
        || reject_reparse_ancestors(path).is_err()
    {
        return Err("unsafe managed worktree directory or branch".into());
    }
    if present()? {
        let wt_str = path.to_str().ok_or("non-utf8 worktree path")?;
        // Only Git may remove its registered worktree. Never recursively delete
        // an unknown residual directory, or drop its branch on removal failure.
        run(&["worktree", "remove", "--force", "--", wt_str])?;
        if present()? {
            return Err("worktree directory remains after git worktree remove".into());
        }
    }
    run(&["worktree", "prune"])?;
    if ref_exists(deadline, &wt.repo_root, &reference)? {
        run(&["branch", "-D", "--", &wt.branch])?;
        if ref_exists(deadline, &wt.repo_root, &reference)? {
            return Err(format!("branch {reference} remains after git branch -D"));
        }
    }
    if present()? {
        return Err("worktree directory remains after cleanup".into());
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchExportError {
    /// 副本包含未跟踪文件、二进制差异、非 UTF-8 改动、未合并冲突或同文件暂存/工作树双层改动，无法无损导出纯文本补丁。
    UnsupportedContent(&'static str),
    /// Git 执行超时、退出失败或副本状态异常（可重试）。
    Transient(String),
}

fn check_porcelain_z_exportable(output: &[u8]) -> Result<(), PatchExportError> {
    let mut iter = output.split(|&b| b == 0);
    while let Some(entry) = iter.next() {
        if entry.is_empty() {
            continue;
        }
        if entry.len() < 4 || entry[2] != b' ' {
            return Err(PatchExportError::Transient(
                "unexpected git status porcelain entry".into(),
            ));
        }
        let x = entry[0];
        let y = entry[1];
        if x == b'?' || y == b'?' {
            return Err(PatchExportError::UnsupportedContent("untracked"));
        }
        if x == b'U' || y == b'U' || (x == b'A' && y == b'A') || (x == b'D' && y == b'D') {
            return Err(PatchExportError::UnsupportedContent("unmerged_index"));
        }
        if x != b' ' && y != b' ' {
            return Err(PatchExportError::UnsupportedContent("staged_and_unstaged"));
        }
        if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
            let _ = iter.next();
        }
    }
    Ok(())
}

/// 校验受管副本的符号 HEAD 与提交 OID 是否与登记的任务分支严格一致。
/// 若处于 detached HEAD、已切换至其他分支，或 HEAD 与登记分支顶端不一致，按内容不可无损导出拒绝，
/// 若 Git 执行超时/失败则返回瞬态故障。
fn verify_worktree_head_matches_branch(
    wt: &ManagedWorktreeState,
    deadline: GitDeadline,
) -> Result<(), PatchExportError> {
    let expected_ref = format!("refs/heads/{}", wt.branch);
    let sym = deadline
        .cmd(&wt.worktree_dir, &["symbolic-ref", "-q", "HEAD"])
        .map_err(|e| PatchExportError::Transient(format!("git symbolic-ref failed: {e}")))?;
    if sym.status.code() == Some(1) {
        return Err(PatchExportError::UnsupportedContent(
            "detached_or_switched_head",
        ));
    }
    if !sym.status.success() {
        return Err(PatchExportError::Transient(format!(
            "git symbolic-ref exited with {}",
            sym.status
        )));
    }
    let sym_ref = String::from_utf8_lossy(&sym.stdout).trim().to_owned();
    if sym_ref != expected_ref {
        return Err(PatchExportError::UnsupportedContent(
            "detached_or_switched_head",
        ));
    }
    let head_oid = deadline
        .text(&wt.worktree_dir, &["rev-parse", "-q", "--verify", "HEAD"])
        .ok_or_else(|| PatchExportError::Transient("failed to resolve worktree HEAD".into()))?;
    let branch_oid = deadline
        .text(
            &wt.repo_root,
            &["rev-parse", "-q", "--verify", &expected_ref],
        )
        .ok_or_else(|| {
            PatchExportError::Transient("failed to resolve registered worktree branch".into())
        })?;
    if head_oid.is_empty() || head_oid != branch_oid {
        return Err(PatchExportError::UnsupportedContent(
            "detached_or_switched_head",
        ));
    }
    Ok(())
}

/// 导出受管 Worktree 中可无损还原的未合并提交与已跟踪变更补丁（供清理前随任务包移入系统回收站反悔）。
/// 严格区分「内容无法无损导出（分离 HEAD/切分支/未跟踪/二进制/非 UTF-8/双层暂存/未合并冲突）」与「Git 超时或读取故障」。
pub fn export_unmerged_patch(wt: &ManagedWorktreeState) -> Result<String, PatchExportError> {
    if wt.cleaned || !wt.worktree_dir.exists() {
        return Err(PatchExportError::Transient(
            "managed worktree directory is unavailable".into(),
        ));
    }
    let deadline = GitDeadline::after(45);
    verify_worktree_head_matches_branch(wt, deadline)?;
    let status = deadline
        .cmd(
            &wt.worktree_dir,
            &["status", "--porcelain=v1", "-z", "-uall"],
        )
        .map_err(|e| PatchExportError::Transient(format!("git status failed: {e}")))?;
    if !status.status.success() {
        return Err(PatchExportError::Transient(format!(
            "git status exited with {}",
            status.status
        )));
    }
    check_porcelain_z_exportable(&status.stdout)?;

    let untracked = deadline
        .cmd(
            &wt.worktree_dir,
            &["ls-files", "--others", "--exclude-standard"],
        )
        .map_err(|e| PatchExportError::Transient(format!("git ls-files failed: {e}")))?;
    if !untracked.status.success() {
        return Err(PatchExportError::Transient(format!(
            "git ls-files exited with {}",
            untracked.status
        )));
    }
    if !untracked.stdout.is_empty() {
        return Err(PatchExportError::UnsupportedContent("untracked"));
    }

    let mut sections = Vec::new();
    let range = format!("{}..HEAD", wt.base_commit);
    for (label, args) in [
        (
            format!("Unmerged Commits ({range})"),
            &["format-patch", "--stdout", &range][..],
        ),
        ("Uncommitted Tracked Diff".into(), &["diff", "HEAD"][..]),
    ] {
        let out = deadline
            .cmd(&wt.worktree_dir, args)
            .map_err(|e| PatchExportError::Transient(format!("git {} failed: {e}", args[0])))?;
        if !out.status.success() {
            return Err(PatchExportError::Transient(format!(
                "git {} exited with {}",
                args[0], out.status
            )));
        }
        let text = std::str::from_utf8(&out.stdout)
            .map_err(|_| PatchExportError::UnsupportedContent("non_utf8"))?;
        let has_binary = text
            .lines()
            .any(|line| line.starts_with("Binary files ") || line == "GIT binary patch");
        if has_binary {
            return Err(PatchExportError::UnsupportedContent("binary"));
        }
        if !text.trim().is_empty() {
            sections.push(format!("# === {label} ===\n{text}"));
        }
    }
    if sections.is_empty() {
        return Err(PatchExportError::Transient(
            "no exportable diff output found".into(),
        ));
    }
    Ok(sections.join("\n\n"))
}

fn observed(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "yes",
        Some(false) => "no",
        None => "unknown",
    }
}

fn repo_has_in_progress_git_op(deadline: GitDeadline, repo_root: &Path) -> Option<bool> {
    let git_dir_raw = deadline.text(repo_root, &["rev-parse", "--git-dir"])?;
    let p = PathBuf::from(&git_dir_raw);
    let git_dir = if p.is_absolute() {
        p
    } else {
        repo_root.join(p)
    };
    for name in [
        "MERGE_HEAD",
        "REBASE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
    ] {
        if git_dir.join(name).try_exists().ok()? {
            return Some(true);
        }
    }
    Some(false)
}

/// 检查受管 Worktree 的提交是否已通过外部手动合并（例如手动解冲突后提交）并入主仓库目标分支。
/// - 主仓库正处于合并/变基/拣选/回退中间态，或副本内仍有未提交改动时返回 `false`；
/// - 优先以创建 worktree 时记录的 `target_branch`（`refs/heads/<target_branch>`）校验可达性，
///   历史未记录该字段的任务则要求主仓库当前位于非 detached HEAD 且非 worktree 自身分支的符号分支上；
/// - 要求分支顶端提交（或已删除分支时传入的 `fallback_head_commit`）确实异于 `base_commit` 且是目标分支的祖先。
pub fn is_worktree_branch_merged(
    wt: &ManagedWorktreeState,
    fallback_head_commit: Option<&str>,
) -> bool {
    if wt.merged {
        return true;
    }
    is_worktree_branch_merged_live(wt, fallback_head_commit)
}

/// 实时校验受管副本及其分支顶端是否已干净并入目标分支（不短路历史 `wt.merged` 标记）。
fn is_worktree_branch_merged_live(
    wt: &ManagedWorktreeState,
    fallback_head_commit: Option<&str>,
) -> bool {
    if wt.cleaned || !wt.repo_root.is_dir() {
        return false;
    }
    // Main repository is mid-merge, mid-rebase, mid-cherry-pick, or mid-revert.
    if repo_has_in_progress_git_op(GitDeadline::after(10), &wt.repo_root) != Some(false) {
        return false;
    }
    let worktree_branch_ref = format!("refs/heads/{}", wt.branch);
    // Resolve the target branch ref to verify ancestry against.
    // Never accept a detached HEAD (which could point directly at the task commit without merging).
    let target_ref = if let Some(target_branch) = wt
        .target_branch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let candidate = format!("refs/heads/{target_branch}");
        if candidate == worktree_branch_ref {
            return false;
        }
        candidate
    } else {
        let Some(sym_ref) = git_stdout_trimmed(&wt.repo_root, &["symbolic-ref", "-q", "HEAD"])
        else {
            return false;
        };
        if sym_ref == worktree_branch_ref {
            return false;
        }
        sym_ref
    };
    // Worktree HEAD must still point to the registered task branch (never detached/switched),
    // and working tree must have zero uncommitted/untracked changes.
    if wt.worktree_dir.exists() {
        if verify_worktree_head_matches_branch(wt, GitDeadline::after(10)).is_err() {
            return false;
        }
        if !git_cmd(
            &wt.worktree_dir,
            &["status", "--porcelain=v1", "-z", "-uall"],
        )
        .is_ok_and(|out| out.status.success() && out.stdout.is_empty())
        {
            return false;
        }
    }
    let target_oid = match git_cmd(
        &wt.repo_root,
        &["rev-parse", "-q", "--verify", &worktree_branch_ref],
    ) {
        Ok(out) if out.status.success() => {
            let oid = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if oid.is_empty() { None } else { Some(oid) }
        }
        Ok(out) if out.status.code() == Some(1) => fallback_head_commit
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|oid| {
                let spec = format!("{oid}^{{commit}}");
                git_cmd(&wt.repo_root, &["rev-parse", "-q", "--verify", &spec])
                    .ok()
                    .filter(|out| out.status.success())
                    .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
                    .filter(|s| !s.is_empty())
            }),
        _ => return false,
    };
    let Some(oid) = target_oid else {
        return false;
    };
    if oid == wt.base_commit {
        return false;
    }
    git_cmd(
        &wt.repo_root,
        &["merge-base", "--is-ancestor", &oid, &target_ref],
    )
    .is_ok_and(|out| out.status.success())
}

/// 检测受管 Worktree 是否包含未合并提交或未提交改动（强制 `-uall`，不盲信历史 `wt.merged`，未知状态按 fail-closed 视为有未合并改动）。
pub fn worktree_has_unmerged_changes(wt: &ManagedWorktreeState) -> bool {
    worktree_has_unmerged_changes_checked(wt, false)
}

/// 在调用方刚刚完成外部合并核验确认仍未合并时，跳过重复的 `is_worktree_branch_merged_live` Git 子进程探测。
pub fn worktree_has_unmerged_changes_checked(
    wt: &ManagedWorktreeState,
    already_verified_not_merged: bool,
) -> bool {
    if wt.cleaned {
        return false;
    }
    if !wt.worktree_dir.exists() {
        // Directory is absent, but a residual branch may still hold unmerged commits.
        let branch_ref = format!("refs/heads/{}", wt.branch);
        let tip_out = match git_cmd(&wt.repo_root, &["rev-parse", "-q", "--verify", &branch_ref]) {
            Ok(out) => out,
            Err(_) => return true, // fail-closed when repo cannot be inspected
        };
        if tip_out.status.code() == Some(1) {
            return false; // neither directory nor branch exists
        }
        if !tip_out.status.success() {
            return true;
        }
        let oid = String::from_utf8_lossy(&tip_out.stdout).trim().to_owned();
        if oid.is_empty() {
            return true;
        }
        if oid == wt.base_commit {
            return false;
        }
        return !is_worktree_branch_merged_live(wt, None);
    }
    if verify_worktree_head_matches_branch(wt, GitDeadline::after(10)).is_err() {
        return true;
    }
    let worktree_dirty = !git_cmd(
        &wt.worktree_dir,
        &["status", "--porcelain=v1", "-z", "-uall"],
    )
    .is_ok_and(|out| out.status.success() && out.stdout.is_empty());
    if worktree_dirty {
        return true;
    }
    // Always verify live branch tip ancestry even if `wt.merged` was previously true,
    // because new commits may have been created inside the worktree after merging.
    if (!already_verified_not_merged || wt.merged) && is_worktree_branch_merged_live(wt, None) {
        return false;
    }
    let range = format!("{}..HEAD", wt.base_commit);
    let count = git_cmd(&wt.worktree_dir, &["rev-list", "--count", &range])
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| {
            String::from_utf8_lossy(&out.stdout)
                .trim()
                .parse::<u64>()
                .ok()
        });
    count != Some(0)
}

fn is_sensitive_repo_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    if SENSITIVE_PATH_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix) || lower.contains(&format!("/{prefix}")))
    {
        return true;
    }
    let file_name = lower.rsplit('/').next().unwrap_or(&lower);
    SENSITIVE_FILENAMES.contains(&file_name)
}

fn is_out_of_scope_path(path: &str, scope_paths: &[String], out_of_scope: &[String]) -> bool {
    let norm = normalize_repo_rel_path(path);
    if !scope_paths.is_empty() {
        let inside_scope = scope_paths.iter().any(|allowed| {
            let a = normalize_repo_rel_path(allowed);
            let a = a.trim_matches('/');
            norm == a || norm.starts_with(&format!("{a}/"))
        });
        if !inside_scope {
            return true;
        }
    }
    // Best-effort check if an out_of_scope item explicitly names a path-like prefix.
    for item in out_of_scope {
        let trimmed = normalize_repo_rel_path(item.trim());
        if trimmed.contains('/') && !trimmed.contains(' ') {
            let prefix = trimmed.trim_matches('/');
            if !prefix.is_empty() && (norm == prefix || norm.starts_with(&format!("{prefix}/"))) {
                return true;
            }
        }
    }
    false
}

const MAX_DIFF_FILES: usize = 40;
const MAX_DIFF_FILE_BYTES: usize = 64 * 1024;

/// 按文件采集结构化 Unified Diff（用于桌面端任务详情按文件折叠审阅）。
pub fn collect_task_file_diffs(
    cwd: &Path,
    base_commit: Option<&str>,
    changed_files: &[String],
) -> Vec<TaskFileDiff> {
    let deadline = GitDeadline::after(45);
    if !cwd.is_dir() || changed_files.is_empty() {
        return Vec::new();
    }
    let Some(repo_root) = deadline
        .text(cwd, &["rev-parse", "--show-toplevel"])
        .map(PathBuf::from)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for raw_path in changed_files.iter().take(MAX_DIFF_FILES) {
        if deadline.remaining().is_zero() {
            break;
        }
        let rel = normalize_repo_rel_path(raw_path.trim());
        if rel.is_empty()
            || rel.contains('\0')
            || rel.starts_with('/')
            || rel.split('/').any(|s| s == "..")
        {
            continue;
        }
        let diff_out = if let Some(base) = base_commit.filter(|b| !b.is_empty()) {
            deadline.cmd(
                &repo_root,
                &["diff", "--no-color", "--unified=3", base, "--", &rel],
            )
        } else {
            deadline.cmd(
                &repo_root,
                &["diff", "--no-color", "--unified=3", "HEAD", "--", &rel],
            )
        };

        let Ok(diff) = diff_out else { continue };
        if !diff.status.success() {
            continue;
        }
        let raw_patch = String::from_utf8_lossy(&diff.stdout);

        if !raw_patch.trim().is_empty() {
            let (patch, truncated) = truncate_utf8_bytes(&raw_patch, MAX_DIFF_FILE_BYTES);
            let mut additions = 0usize;
            let mut deletions = 0usize;
            let mut is_new = false;
            let mut is_deleted = false;
            let mut is_binary = false;
            for line in raw_patch.lines() {
                if line.starts_with("new file mode") {
                    is_new = true;
                } else if line.starts_with("deleted file mode") {
                    is_deleted = true;
                } else if line.starts_with("Binary files ") {
                    is_binary = true;
                } else if line.starts_with('+') && !line.starts_with("+++ ") {
                    additions += 1;
                } else if line.starts_with('-') && !line.starts_with("--- ") {
                    deletions += 1;
                }
            }
            let status = if is_binary {
                "binary"
            } else if is_new {
                "added"
            } else if is_deleted {
                "deleted"
            } else {
                "modified"
            };
            out.push(TaskFileDiff {
                path: rel,
                status: status.to_owned(),
                additions,
                deletions,
                patch,
                truncated,
            });
            continue;
        }

        // Untracked newly added file fallback: read bounded contents safely.
        let candidate = repo_root.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        if reject_reparse_ancestors(&candidate).is_err() {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&candidate) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let Ok(file) = std::fs::File::open(&candidate) else {
            continue;
        };
        let mut bytes = Vec::new();
        if std::io::Read::take(file, (MAX_DIFF_FILE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .is_err()
        {
            continue;
        }
        let read_exceeded = bytes.len() > MAX_DIFF_FILE_BYTES;
        if read_exceeded {
            bytes.truncate(MAX_DIFF_FILE_BYTES);
        }
        let sample_len = bytes.len().min(8192);
        if bytes[..sample_len].contains(&0) {
            out.push(TaskFileDiff {
                path: rel,
                status: "binary".to_owned(),
                additions: 0,
                deletions: 0,
                patch: String::new(),
                truncated: false,
            });
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = text.lines().collect();
        let additions = lines.len();
        let mut synthetic = format!("--- /dev/null\n+++ b/{rel}\n@@ -0,0 +1,{additions} @@\n");
        for line in lines {
            synthetic.push('+');
            synthetic.push_str(line);
            synthetic.push('\n');
            if synthetic.len() > MAX_DIFF_FILE_BYTES + 256 {
                break;
            }
        }
        let (patch, patch_truncated) = truncate_utf8_bytes(&synthetic, MAX_DIFF_FILE_BYTES);
        out.push(TaskFileDiff {
            path: rel,
            status: "added".to_owned(),
            additions,
            deletions: 0,
            patch,
            truncated: read_exceeded || patch_truncated,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("muse-git-{}", crate::core::token::generate()));
            fs::create_dir(&dir).unwrap();
            fs::create_dir_all(dir.join(".git/refs/heads")).unwrap();
            fs::create_dir(dir.join(".git/objects")).unwrap();
            fs::write(dir.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
            Self(dir)
        }

        fn worktree(&self) -> ManagedWorktreeState {
            let dir = self.0.join("worktrees/demo");
            ManagedWorktreeState {
                repo_root: self.0.clone(),
                effective_cwd: dir.clone(),
                worktree_dir: dir,
                branch: "muselink/demo".into(),
                base_commit: "abc123".into(),
                target_branch: Some("main".into()),
                merged: false,
                cleaned: false,
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            FAKE_GIT.set(None);
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                match fs::remove_dir_all(&self.0) {
                    Ok(()) => return,
                    Err(err) if err.kind() == io::ErrorKind::NotFound => return,
                    Err(err)
                        if Instant::now() < deadline
                            && matches!(err.raw_os_error(), Some(5 | 32)) =>
                    {
                        thread::sleep(Duration::from_millis(25));
                    }
                    Err(err) => {
                        if !thread::panicking() {
                            panic!(
                                "failed to remove git test fixture {}: {err}",
                                self.0.display()
                            );
                        }
                        return;
                    }
                }
            }
        }
    }

    // Re-enter just this test as a portable fake executable, without a shell
    // or process-wide environment changes in the parent test runner.
    fn helper(dir: &Path, mode: &str) -> Command {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.current_dir(dir)
            .args([
                "--exact",
                "core::agent_tasks::git_ops::tests::fake_git_process",
                "--test-threads=1",
                "--nocapture",
            ])
            .env("MUSE_TEST_GIT_MODE", mode);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        cmd
    }

    #[test]
    fn fake_git_process() {
        let Ok(mode) = std::env::var("MUSE_TEST_GIT_MODE") else {
            return;
        };
        assert_eq!(std::env::var("GIT_TERMINAL_PROMPT").unwrap(), "0");
        assert_eq!(std::env::var("GCM_INTERACTIVE").unwrap(), "never");
        match mode.as_str() {
            "nonzero" => std::process::exit(7),
            "flood" => {
                let stderr = thread::spawn(|| {
                    io::stderr()
                        .write_all(&vec![b'e'; PATCH_LIMIT + 1])
                        .unwrap()
                });
                io::stdout()
                    .write_all(&vec![b'o'; PATCH_LIMIT + 1])
                    .unwrap();
                stderr.join().unwrap();
                return;
            }
            "leader" | "child" | "grandchild" => {
                fs::write(&mode, std::process::id().to_string()).unwrap();
                if mode != "grandchild" {
                    let next = if mode == "leader" {
                        "child"
                    } else {
                        "grandchild"
                    };
                    helper(Path::new("."), next).status().unwrap();
                    return;
                }
            }
            "merge" => fs::write(".git/MERGE_HEAD", "demo").unwrap(),
            "add" => fs::create_dir_all("worktrees/demo").unwrap(),
            "sleep" => {}
            _ => panic!("unexpected helper mode"),
        }
        thread::sleep(Duration::from_secs(30));
    }

    #[cfg(windows)]
    fn alive(pid: u32) -> bool {
        use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, GetLastError};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        // SAFETY: query-only handle for the fixture PID, closed exactly once.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                assert_eq!(GetLastError(), ERROR_INVALID_PARAMETER);
                return false;
            }
            let mut code = 0;
            let ok = GetExitCodeProcess(handle, &mut code);
            CloseHandle(handle);
            assert_ne!(ok, 0);
            code == 259
        }
    }

    #[cfg(unix)]
    fn alive(pid: u32) -> bool {
        // SAFETY: signal zero only tests for the process.
        unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
    }

    #[test]
    fn git_timeout_reaps_process_tree_and_respects_deadline() {
        let dir = Fixture::new();
        FAKE_GIT.set(Some(|cwd, _| {
            TestGit::Command(helper(cwd, "leader"), Duration::from_secs(12))
        }));
        let start = Instant::now();
        let expired = GitDeadline(start).cmd(&dir.0, &["status"]).unwrap_err();
        assert_eq!(expired.kind(), io::ErrorKind::TimedOut);
        assert!(!dir.0.join("leader").exists());
        // Allow ample startup budget for 3 nested heavy test binaries on loaded CI runners
        // while staying well below the 30s child sleep so premature reap is unambiguous.
        let run_start = Instant::now();
        let error = GitDeadline::after(8).cmd(&dir.0, &["status"]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(run_start.elapsed() < Duration::from_secs(18));
        for name in ["leader", "child", "grandchild"] {
            let pid = fs::read_to_string(dir.0.join(name))
                .unwrap_or_else(|e| panic!("missing PID file for {name}: {e}"))
                .parse()
                .unwrap();
            let end = Instant::now() + Duration::from_secs(2);
            while alive(pid) && Instant::now() < end {
                thread::sleep(Duration::from_millis(20));
            }
            assert!(!alive(pid), "{name} survived");
        }
    }

    fn reply(code: i32, text: &str) -> TestGit {
        #[cfg(unix)]
        use std::os::unix::process::ExitStatusExt;
        #[cfg(windows)]
        use std::os::windows::process::ExitStatusExt;
        #[cfg(unix)]
        let code = code << 8;
        TestGit::Output(Output {
            status: std::process::ExitStatus::from_raw(code as _),
            stdout: text.as_bytes().to_vec(),
            stderr: Vec::new(),
        })
    }

    fn hang(cwd: &Path, mode: &str) -> TestGit {
        TestGit::Command(helper(cwd, mode), Duration::from_millis(2500))
    }

    #[test]
    fn first_commit_from_subdirectory_keeps_root_paths_and_sensitive_files() {
        let dir = Fixture::new();
        let repo = dir.0.join("fresh");
        let app = repo.join("app");
        fs::create_dir_all(&app).unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .current_dir(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-b", "main"]);
        let baseline = capture_baseline(&app);
        assert!(baseline.started_unborn);
        fs::write(repo.join(".env"), "fixture").unwrap();
        fs::write(repo.join("main.rs"), "root").unwrap();
        fs::write(app.join("main.rs"), "sub").unwrap();
        git(&["add", "-f", "."]);
        git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "commit",
            "-m",
            "first",
        ]);
        let collect = || {
            collect_git_evidence(
                &app,
                WorkspaceMode::Inplace,
                &baseline,
                &["app".into()],
                &[],
            )
        };
        let evidence = collect();
        assert_eq!(evidence.evidence_complete, Some(true));
        assert_eq!(
            evidence.task_changed_files,
            [".env", "app/main.rs", "main.rs"]
        );
        assert_eq!(evidence.sensitive_paths_touched, [".env"]);
        assert_eq!(evidence.out_of_scope_paths_touched, [".env", "main.rs"]);
        fs::write(repo.join("new.txt"), "untracked").unwrap();
        assert!(collect().task_changed_files.contains(&"new.txt".to_owned()));
        // macOS APFS rejects non-UTF-8 filenames at the VFS layer with EILSEQ (errno 92).
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            use std::os::unix::ffi::OsStrExt;
            fs::write(
                repo.join(std::ffi::OsStr::from_bytes(b"bad-\xff")),
                "fixture",
            )
            .unwrap();
            git(&["add", "-f", "."]);
            git(&[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.org",
                "commit",
                "-m",
                "raw",
            ]);
            assert_eq!(collect().evidence_complete, Some(false));
        }
    }

    #[test]
    fn baseline_diff_from_subdirectory_ignores_diff_relative_config() {
        let dir = Fixture::new();
        let repo = dir.0.join("existing");
        let app = repo.join("app");
        fs::create_dir_all(&app).unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .current_dir(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-b", "main"]);
        git(&["config", "diff.relative", "true"]);
        fs::write(repo.join("main.rs"), "v0\n").unwrap();
        fs::write(app.join("main.rs"), "sub0\n").unwrap();
        git(&["add", "-f", "."]);
        git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "commit",
            "-m",
            "base",
        ]);
        let baseline = capture_baseline(&app);
        assert!(baseline.base_commit.is_some());

        fs::write(repo.join(".env"), "SECRET=1\n").unwrap();
        fs::write(repo.join("main.rs"), "v1\n").unwrap();
        fs::write(app.join("main.rs"), "sub1\n").unwrap();
        git(&["add", "-f", "."]);
        git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "commit",
            "-m",
            "changes",
        ]);
        fs::write(repo.join("main.rs"), "v2-uncommitted\n").unwrap();

        let evidence = collect_git_evidence(
            &app,
            WorkspaceMode::Inplace,
            &baseline,
            &["app".into()],
            &[],
        );
        assert_eq!(evidence.evidence_complete, Some(true));
        assert_eq!(
            evidence.task_changed_files,
            [".env", "app/main.rs", "main.rs"]
        );
        assert_eq!(evidence.sensitive_paths_touched, [".env"]);
        assert_eq!(evidence.out_of_scope_paths_touched, [".env", "main.rs"]);
        assert!(evidence.diff_stat.contains(".env"));
        assert!(evidence.diff_stat.contains("app/main.rs"));
        assert!(evidence.diff_stat.contains("(uncommitted)"));
    }

    #[test]
    fn evidence_flags_missing_root_and_commit_overflow() {
        let dir = Fixture::new();
        let base = GitBaseline {
            git_available: true,
            base_commit: Some("base".into()),
            ..Default::default()
        };
        let collect = || collect_git_evidence(&dir.0, WorkspaceMode::Inplace, &base, &[], &[]);
        FAKE_GIT.set(Some(|_, _| reply(1, "")));
        let missing = collect();
        assert!(!missing.git_available);
        assert_eq!(missing.evidence_complete, Some(false));
        assert_eq!(missing.drift_warnings, [INCOMPLETE_EVIDENCE_WARNING]);
        FAKE_GIT.set(Some(|_, args| match args {
            ["log", _, "--max-count=33", _] => reply(0, &"abc\tcommit\n".repeat(33)),
            ["rev-parse", ..] => reply(0, "demo"),
            _ => reply(0, ""),
        }));
        let truncated = collect();
        assert_eq!(truncated.new_commits.len(), 32);
        assert_eq!(truncated.evidence_complete, Some(false));
        assert_eq!(truncated.drift_warnings, [INCOMPLETE_EVIDENCE_WARNING]);
        FAKE_GIT.set(Some(|_, args| match args {
            ["log", _, "--max-count=33", _] => reply(0, &"abc\tcommit\n".repeat(32)),
            ["rev-parse", ..] => reply(0, "demo"),
            _ => reply(0, ""),
        }));
        let exact = collect();
        assert_eq!(exact.new_commits.len(), 32);
        assert_eq!(exact.evidence_complete, Some(true));
    }

    #[test]
    fn git_caps_both_pipes_and_rejects_incomplete_evidence_and_patch() {
        let dir = Fixture::new();
        let end = || Instant::now() + Duration::from_secs(5);
        assert!(matches!(
            run_git_bounded(Command::new(dir.0.join("missing")), end(), OUTPUT_LIMIT),
            GitRun::SpawnFailed(_)
        ));
        assert!(
            matches!(run_git_bounded(helper(&dir.0, "nonzero"), end(), OUTPUT_LIMIT),
            GitRun::NonZero(data) if data.output.status.code() == Some(7))
        );
        let result = run_git_bounded(
            helper(&dir.0, "flood"),
            Instant::now() + Duration::from_secs(5),
            OUTPUT_LIMIT,
        );
        let GitRun::Success(data) = result else {
            panic!("{result:?}")
        };
        assert!(data.stdout_truncated && data.stderr_truncated);
        assert_eq!(data.output.stdout.len(), OUTPUT_LIMIT);
        assert_eq!(data.output.stderr.len(), OUTPUT_LIMIT);
        FAKE_GIT.set(Some(|cwd, args| match args {
            ["symbolic-ref", "-q", "HEAD"] => reply(0, "refs/heads/muselink/demo"),
            ["status", ..] | ["diff", "HEAD"] => {
                TestGit::Command(helper(cwd, "flood"), Duration::from_secs(5))
            }
            ["rev-parse", ..] | ["format-patch", ..] => reply(0, "demo"),
            _ => reply(0, ""),
        }));
        let base = GitBaseline {
            git_available: true,
            base_commit: Some("base".into()),
            ..Default::default()
        };
        let evidence = collect_git_evidence(&dir.0, WorkspaceMode::Inplace, &base, &[], &[]);
        assert!(evidence.git_available && !evidence.collection_complete);
        let wt = dir.worktree();
        fs::create_dir_all(&wt.worktree_dir).unwrap();
        assert!(matches!(
            export_unmerged_patch(&wt),
            Err(PatchExportError::Transient(_))
        ));
        FAKE_GIT.set(Some(|cwd, args| match args {
            ["symbolic-ref", "-q", "HEAD"] => reply(0, "refs/heads/muselink/demo"),
            ["rev-parse", "-q", "--verify", ..] => reply(0, "deadbeef"),
            ["format-patch", ..] => hang(cwd, "sleep"),
            ["status", ..] | ["ls-files", ..] => reply(0, ""),
            _ => reply(0, "partial"),
        }));
        assert!(matches!(
            export_unmerged_patch(&wt),
            Err(PatchExportError::Transient(_))
        ));
        // Untracked, unmerged conflict, binary, or non-UTF-8 changes cannot be restored losslessly
        // from a text patch; retain the worktree by returning UnsupportedContent.
        FAKE_GIT.set(Some(|_, args| match args {
            ["symbolic-ref", "-q", "HEAD"] => reply(0, "refs/heads/muselink/demo"),
            ["rev-parse", "-q", "--verify", ..] => reply(0, "deadbeef"),
            ["status", ..] => reply(0, "?? new_untracked.txt\0"),
            ["ls-files", ..] => reply(0, "new_untracked.txt\n"),
            _ => reply(0, ""),
        }));
        assert!(matches!(
            export_unmerged_patch(&wt),
            Err(PatchExportError::UnsupportedContent("untracked"))
        ));
        for conflict_entry in [
            "UU conflict.txt\0",
            "AA both_added.txt\0",
            "DD both_del.txt\0",
        ] {
            assert!(matches!(
                check_porcelain_z_exportable(conflict_entry.as_bytes()),
                Err(PatchExportError::UnsupportedContent("unmerged_index"))
            ));
        }
        FAKE_GIT.set(Some(|_, args| match args {
            ["symbolic-ref", "-q", "HEAD"] => reply(0, "refs/heads/muselink/demo"),
            ["rev-parse", "-q", "--verify", ..] => reply(0, "deadbeef"),
            ["status", ..] | ["ls-files", ..] => reply(0, ""),
            ["diff", "HEAD"] => reply(0, "Binary files a/img.png and b/img.png differ\n"),
            _ => reply(0, ""),
        }));
        assert!(matches!(
            export_unmerged_patch(&wt),
            Err(PatchExportError::UnsupportedContent("binary"))
        ));
        FAKE_GIT.set(Some(|_, args| match args {
            ["symbolic-ref", "-q", "HEAD"] => reply(0, "refs/heads/muselink/demo"),
            ["rev-parse", "-q", "--verify", ..] => reply(0, "deadbeef"),
            ["status", ..] | ["ls-files", ..] => reply(0, ""),
            ["diff", "HEAD"] => {
                #[cfg(unix)]
                use std::os::unix::process::ExitStatusExt;
                #[cfg(windows)]
                use std::os::windows::process::ExitStatusExt;
                TestGit::Output(Output {
                    status: std::process::ExitStatus::from_raw(0),
                    stdout: b"diff --git a/gbk.txt b/gbk.txt\n+\xD6\xD0\xCE\xC4\n".to_vec(),
                    stderr: Vec::new(),
                })
            }
            _ => reply(0, ""),
        }));
        assert!(matches!(
            export_unmerged_patch(&wt),
            Err(PatchExportError::UnsupportedContent("non_utf8"))
        ));
    }

    #[test]
    fn failed_empty_repo_check_cannot_certify_evidence() {
        let dir = Fixture::new();
        FAKE_GIT.set(Some(|_, args| match args {
            ["symbolic-ref", ..] => reply(0, "refs/heads/main"),
            ["show-ref", ..] => reply(128, ""),
            ["rev-parse", ..] => reply(0, "demo"),
            _ => reply(0, ""),
        }));
        let base = GitBaseline {
            git_available: true,
            ..Default::default()
        };
        let evidence = collect_git_evidence(&dir.0, WorkspaceMode::Inplace, &base, &[], &[]);
        assert!(!evidence.collection_complete);
    }

    #[test]
    fn git_probe_and_add_timeouts_never_fall_back() {
        let dir = Fixture::new();
        let wt = dir.worktree();
        let create = || create_managed_worktree(&dir.0, &wt.worktree_dir, &wt.branch);
        FAKE_GIT.set(Some(|cwd, _| hang(cwd, "sleep")));
        assert!(matches!(create(), Err(WorktreeCreateError::Failed(e)) if e.contains("timed out")));
        FAKE_GIT.set(Some(|cwd, args| match args {
            ["rev-parse", "--show-toplevel"] => reply(0, cwd.to_str().unwrap()),
            ["rev-parse", ..] => reply(0, "abc123"),
            ["symbolic-ref", ..] => reply(0, "main"),
            ["worktree", "add", ..] => hang(cwd, "add"),
            ["show-ref", ..] => reply(0, ""),
            _ => panic!("unexpected cleanup: {args:?}"),
        }));
        let Err(WorktreeCreateError::Failed(e)) = create() else {
            panic!("expected failure")
        };
        assert!(
            e.contains("timed out")
                && e.contains("Directory present: yes")
                && e.contains("branch registered: yes"),
            "{e}"
        );
        assert!(wt.worktree_dir.is_dir());
    }

    #[test]
    fn git_drift_failure_and_discard_residue_are_visible() {
        let dir = Fixture::new();
        let wt = dir.worktree();
        FAKE_GIT.set(Some(|cwd, _| hang(cwd, "sleep")));
        let base = GitBaseline {
            source_preexisting_dirty_files: Some(vec![]),
            ..Default::default()
        };
        let mut evidence = GitEvidence {
            workspace_mode: WorkspaceMode::ManagedWorktree,
            collection_complete: true,
            ..Default::default()
        };
        check_managed_source_repo_drift(&mut evidence, &dir.0, &base);
        assert!(!evidence.collection_complete);
        FAKE_GIT.set(Some(|_, _| reply(0, "")));
        assert!(
            discard_managed_worktree(&wt)
                .unwrap_err()
                .contains("branch refs/heads/muselink/demo remains")
        );
        FAKE_GIT.set(Some(|_, args| match args {
            ["show-ref", ..] => reply(1, ""),
            ["worktree", "prune"] => reply(0, ""),
            _ => panic!("unexpected deletion: {args:?}"),
        }));
        discard_managed_worktree(&wt).unwrap();
        fs::create_dir_all(&wt.worktree_dir).unwrap();
        fs::write(wt.worktree_dir.join("keep"), "demo").unwrap();
        FAKE_GIT.set(Some(|_, _| reply(0, "")));
        assert!(
            discard_managed_worktree(&wt)
                .unwrap_err()
                .contains("directory remains")
        );
        assert!(wt.worktree_dir.join("keep").exists());
    }

    #[test]
    fn git_merge_timeout_rechecks_operation_and_target_without_rollback() {
        let dir = Fixture::new();
        let wt = dir.worktree();
        fs::create_dir_all(&wt.worktree_dir).unwrap();
        fs::write(dir.0.join(".git/index.lock"), "keep").unwrap();
        FAKE_GIT.set(Some(|cwd, args| match args {
            ["rev-parse", "--git-dir"] => reply(0, ".git"),
            ["symbolic-ref", ..] => reply(0, "main"),
            ["status", ..] => reply(0, ""),
            ["rev-parse", ..] => reply(0, "tip"),
            ["merge", "--no-edit", ..] if cwd.join("included").exists() => hang(cwd, "sleep"),
            ["merge", "--no-edit", ..] => hang(cwd, "merge"),
            ["merge-base", "--is-ancestor", "tip", "refs/heads/main"] => {
                reply(i32::from(!cwd.join("included").exists()), "")
            }
            _ => panic!("unexpected operation: {args:?}"),
        }));
        let merge = || merge_managed_worktree_with_title(&wt, None).unwrap_err();
        let pending = merge();
        assert!(
            pending.contains("timed out")
                && pending.contains("in progress: yes")
                && pending.contains("main`: no"),
            "{pending}"
        );
        fs::remove_file(dir.0.join(".git/MERGE_HEAD")).unwrap();
        fs::write(dir.0.join("included"), "tip").unwrap();
        let included = merge();
        assert!(
            included.contains("timed out")
                && included.contains("in progress: no")
                && included.contains("main`: yes"),
            "{included}"
        );
        assert_eq!(
            fs::read_to_string(dir.0.join(".git/index.lock")).unwrap(),
            "keep"
        );
    }

    #[test]
    fn p4_post_merge_dirty_worktree_and_incomplete_baseline_protection() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static STATUS_CALLS: AtomicUsize = AtomicUsize::new(0);
        STATUS_CALLS.store(0, Ordering::SeqCst);

        let dir = Fixture::new();
        let mut wt = dir.worktree();
        wt.merged = true;
        fs::create_dir_all(&wt.worktree_dir).unwrap();
        // P2-3: Provide valid symbolic-ref + matching OID so verify_worktree_head_matches_branch passes
        // and the dirty-tree detection actually reaches `status --porcelain=v1 -z -uall`.
        FAKE_GIT.set(Some(|_, args| match args {
            ["symbolic-ref", "-q", "HEAD"] => reply(0, "refs/heads/muselink/demo"),
            ["rev-parse", "-q", "--verify", ..] => reply(0, "deadbeef"),
            ["status", "--porcelain=v1", "-z", "-uall"] => {
                STATUS_CALLS.fetch_add(1, Ordering::SeqCst);
                reply(0, " M post-merge.txt\0")
            }
            _ => reply(0, ""),
        }));
        assert!(
            worktree_has_unmerged_changes(&wt),
            "post-merge dirty worktree must still be treated as having unmerged changes"
        );
        assert!(
            STATUS_CALLS.load(Ordering::SeqCst) >= 1,
            "post-merge dirty check must actually execute git status"
        );

        // B2: control group with complete baseline produces git_available=true && collection_complete=true.
        FAKE_GIT.set(Some(|cwd, args| match args {
            ["rev-parse", "--show-toplevel"] => reply(0, cwd.to_str().unwrap()),
            ["rev-parse", "--abbrev-ref", "HEAD"] => reply(0, "main"),
            ["rev-parse", "--short=12", "HEAD"] | ["rev-parse", "--short", "HEAD"] => {
                reply(0, "abc1234")
            }
            ["symbolic-ref", "--short", "HEAD"] => reply(0, "main"),
            ["show-ref", "--head", "-q"] => reply(0, ""),
            ["status", "--porcelain=v1", "-z", "-uall"] => reply(0, ""),
            _ => reply(0, ""),
        }));
        let complete_base = capture_baseline(&dir.0);
        assert_ne!(complete_base.baseline_complete, Some(false));
        let ev_ok = collect_git_evidence(&dir.0, WorkspaceMode::Inplace, &complete_base, &[], &[]);
        assert!(ev_ok.git_available && ev_ok.collection_complete);

        // Non-empty repo where short HEAD capture failed -> baseline_complete=Some(false).
        FAKE_GIT.set(Some(|cwd, args| match args {
            ["rev-parse", "--show-toplevel"] => reply(0, cwd.to_str().unwrap()),
            ["rev-parse", "--abbrev-ref", "HEAD"] => reply(0, "main"),
            ["rev-parse", "--short=12", "HEAD"] => reply(128, ""),
            ["symbolic-ref", "--short", "HEAD"] => reply(0, "main"),
            ["show-ref", "--head", "-q"] => reply(0, ""),
            ["status", "--porcelain=v1", "-z", "-uall"] => reply(0, ""),
            _ => reply(0, ""),
        }));
        let incomplete_base = capture_baseline(&dir.0);
        assert_eq!(incomplete_base.baseline_complete, Some(false));

        // Non-empty repo where branch capture failed -> also baseline_complete=Some(false).
        FAKE_GIT.set(Some(|cwd, args| match args {
            ["rev-parse", "--show-toplevel"] => reply(0, cwd.to_str().unwrap()),
            ["rev-parse", "--abbrev-ref", "HEAD"] => reply(128, ""),
            ["rev-parse", "--short=12", "HEAD"] => reply(0, "abc1234"),
            ["symbolic-ref", "--short", "HEAD"] => reply(0, "main"),
            ["show-ref", "--head", "-q"] => reply(0, ""),
            ["status", "--porcelain=v1", "-z", "-uall"] => reply(0, ""),
            _ => reply(0, ""),
        }));
        let no_branch_base = capture_baseline(&dir.0);
        assert_eq!(no_branch_base.baseline_complete, Some(false));

        // Use the exact same healthy end-stage fixture for complete vs incomplete baselines.
        FAKE_GIT.set(Some(|cwd, args| match args {
            ["rev-parse", "--show-toplevel"] => reply(0, cwd.to_str().unwrap()),
            ["rev-parse", "--abbrev-ref", "HEAD"] => reply(0, "main"),
            ["rev-parse", "--short=12", "HEAD"] => reply(0, "abc1234"),
            ["symbolic-ref", "-q", "HEAD"] => reply(0, "refs/heads/main"),
            ["show-ref", "--head", "-q"] => reply(0, ""),
            ["status", "--porcelain=v1", "-z", "-uall"] => reply(0, ""),
            ["log", ..] | ["diff", ..] => reply(0, ""),
            _ => reply(0, ""),
        }));
        let ev_ctrl =
            collect_git_evidence(&dir.0, WorkspaceMode::Inplace, &complete_base, &[], &[]);
        assert!(ev_ctrl.git_available && ev_ctrl.collection_complete);
        let ev = collect_git_evidence(&dir.0, WorkspaceMode::Inplace, &incomplete_base, &[], &[]);
        assert!(ev.git_available);
        assert!(
            !ev.collection_complete,
            "missing base_commit on non-empty repo must not yield collection_complete=true"
        );
        let ev_no_branch =
            collect_git_evidence(&dir.0, WorkspaceMode::Inplace, &no_branch_base, &[], &[]);
        assert!(ev_no_branch.git_available && !ev_no_branch.collection_complete);

        // ManagedWorktree missing source_preexisting_dirty_files must also mark collection_complete=false
        // in both collect_git_evidence and check_managed_source_repo_drift.
        let missing_source_base = GitBaseline {
            git_available: true,
            repo_root: Some(dir.0.to_string_lossy().into_owned()),
            branch: Some("main".into()),
            base_commit: Some("abc1234".into()),
            preexisting_dirty_files: Vec::new(),
            source_preexisting_dirty_files: None,
            baseline_complete: None,
            started_unborn: false,
            captured_at: String::new(),
        };
        let mut ev_wt = collect_git_evidence(
            &dir.0,
            WorkspaceMode::ManagedWorktree,
            &missing_source_base,
            &[],
            &[],
        );
        assert!(ev_wt.git_available && !ev_wt.collection_complete);
        ev_wt.collection_complete = true;
        check_managed_source_repo_drift(&mut ev_wt, &dir.0, &missing_source_base);
        assert!(!ev_wt.collection_complete);

        // P2-1 (C2): Non-UTF-8 filename bytes in `-z` status must mark collection_complete=false
        // so distinct invalid byte sequences can never silently collide via U+FFFD.
        FAKE_GIT.set(Some(|cwd, args| match args {
            ["rev-parse", "--show-toplevel"] => reply(0, cwd.to_str().unwrap()),
            ["rev-parse", "--abbrev-ref", "HEAD"] => reply(0, "main"),
            ["rev-parse", "--short=12", "HEAD"] => reply(0, "abc1234"),
            ["symbolic-ref", "-q", "HEAD"] => reply(0, "refs/heads/main"),
            ["show-ref", "--head", "-q"] => reply(0, ""),
            ["status", "--porcelain=v1", "-z", "-uall"] => {
                #[cfg(unix)]
                use std::os::unix::process::ExitStatusExt;
                #[cfg(windows)]
                use std::os::windows::process::ExitStatusExt;
                TestGit::Output(Output {
                    status: std::process::ExitStatus::from_raw(0),
                    stdout: b" M bad_\xFF.txt\0".to_vec(),
                    stderr: Vec::new(),
                })
            }
            ["log", ..] | ["diff", ..] => reply(0, ""),
            _ => reply(0, ""),
        }));
        assert!(capture_dirty_files(&dir.0).is_none());
        assert_eq!(capture_baseline(&dir.0).baseline_complete, Some(false));
        let mut invalid_source = complete_base.clone();
        invalid_source.source_preexisting_dirty_files = Some(vec!["bad_�.txt".into()]);
        ev_wt.collection_complete = true;
        ev_wt.evidence_complete = Some(true);
        ev_wt.drift_warnings.clear();
        check_managed_source_repo_drift(&mut ev_wt, &dir.0, &invalid_source);
        assert!(!ev_wt.collection_complete);
        assert_eq!(ev_wt.evidence_complete, Some(false));
        assert!(
            ev_wt
                .drift_warnings
                .iter()
                .any(|w| w == INCOMPLETE_EVIDENCE_WARNING)
        );

        let ev_non_utf8 =
            collect_git_evidence(&dir.0, WorkspaceMode::Inplace, &complete_base, &[], &[]);
        assert!(ev_non_utf8.git_available);
        assert!(
            !ev_non_utf8.collection_complete,
            "non-UTF-8 path bytes in porcelain -z must mark collection_complete=false"
        );
        assert_eq!(ev_non_utf8.evidence_complete, Some(false));
        assert!(
            ev_non_utf8
                .drift_warnings
                .iter()
                .any(|w| w == INCOMPLETE_EVIDENCE_WARNING)
        );
    }

    #[test]
    fn p4_round2_real_git_worktree_patch_roundtrip_untracked_config_and_porcelain_z() {
        let base =
            std::env::temp_dir().join(format!("muse-git-r2-{}", crate::core::token::generate()));
        let repo = base.join("repo");
        fs::create_dir_all(&repo).unwrap();
        let git = |cwd: &Path, args: &[&str]| {
            let out = Command::new("git")
                .args(args)
                .current_dir(cwd)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        };
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "core.autocrlf", "false"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        git(&repo, &["config", "user.name", "MuseTest"]);
        fs::write(repo.join("hello.txt"), "line-1\nline-2\n").unwrap();
        fs::write(repo.join("second.txt"), "alpha\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "initial"]);

        let wt_dir = base.join("wt_demo");
        let mut wt = create_managed_worktree(&repo, &wt_dir, "muselink/r2-demo").unwrap();

        // C2: Porcelain -z parses non-ASCII UTF-8, ` -> `, renames, and leading-space filenames losslessly.
        let parsed_z = parse_porcelain_paths(
            " M a -> b.txt\0R  dest.txt\0src.txt\0?? 界面.txt\0 M  lead.txt\0".as_bytes(),
        );
        assert_eq!(
            parsed_z,
            BTreeSet::from([
                "a -> b.txt".to_owned(),
                "dest.txt".to_owned(),
                "界面.txt".to_owned(),
                " lead.txt".to_owned(),
            ])
        );
        let disk_special_names = ["界面.txt", " lead.txt"];
        for name in disk_special_names {
            fs::write(wt_dir.join(name), "utf8-content\n").unwrap();
        }
        let dirty = capture_dirty_files(&wt_dir).unwrap();
        for name in disk_special_names {
            assert!(
                dirty.iter().any(|p| p == name),
                "expected lossless porcelain -z path `{name}`, got: {dirty:?}"
            );
            fs::remove_file(wt_dir.join(name)).unwrap();
        }

        // A1 (1): `status.showUntrackedFiles=no` must NOT hide untracked files!
        git(&wt_dir, &["config", "status.showUntrackedFiles", "no"]);
        fs::write(wt_dir.join("hidden_untracked.txt"), "untracked-data\n").unwrap();
        assert!(
            worktree_has_unmerged_changes(&wt),
            "untracked file must be detected even under status.showUntrackedFiles=no"
        );
        assert!(matches!(
            export_unmerged_patch(&wt),
            Err(PatchExportError::UnsupportedContent("untracked"))
        ));
        fs::remove_file(wt_dir.join("hidden_untracked.txt")).unwrap();

        // A2 (1): dual-layer staged + unstaged change (`MM`) must be rejected rather than losing staged layer.
        fs::write(wt_dir.join("hello.txt"), "staged-S\n").unwrap();
        git(&wt_dir, &["add", "hello.txt"]);
        fs::write(wt_dir.join("hello.txt"), "unstaged-W\n").unwrap();
        assert!(matches!(
            export_unmerged_patch(&wt),
            Err(PatchExportError::UnsupportedContent("staged_and_unstaged"))
        ));

        // A2 (2): clean tracked change exports a patch that restores byte-for-byte via `git apply`.
        git(&wt_dir, &["reset", "--hard", "HEAD"]);
        fs::write(wt_dir.join("hello.txt"), "committed-change\nline-2\n").unwrap();
        git(&wt_dir, &["add", "hello.txt"]);
        git(&wt_dir, &["commit", "-m", "feat: update hello"]);
        fs::write(wt_dir.join("second.txt"), "alpha\nbeta-dirty\n").unwrap();
        let patch = export_unmerged_patch(&wt).expect("clean tracked diff must export cleanly");
        assert!(!patch.trim().is_empty());

        // Apply exported patch to a clean checkout at base_commit and verify byte-for-byte identity.
        let verify_dir = base.join("verify_apply");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "--detach",
                verify_dir.to_str().unwrap(),
                &wt.base_commit,
            ],
        );
        let patch_file = base.join("exported.patch");
        fs::write(&patch_file, &patch).unwrap();
        git(&verify_dir, &["apply", patch_file.to_str().unwrap()]);
        assert_eq!(
            fs::read(verify_dir.join("hello.txt")).unwrap(),
            fs::read(wt_dir.join("hello.txt")).unwrap()
        );
        assert_eq!(
            fs::read(verify_dir.join("second.txt")).unwrap(),
            fs::read(wt_dir.join("second.txt")).unwrap()
        );
        git(
            &repo,
            &[
                "worktree",
                "remove",
                "--force",
                verify_dir.to_str().unwrap(),
            ],
        );

        // A1 (2), A1 (3), & P0 detached HEAD / switched branch protection:
        // Merge cleanly first -> no unmerged changes.
        git(&wt_dir, &["checkout", "--", "second.txt"]);
        merge_managed_worktree_with_title(&wt, Some("r2 merge")).unwrap();
        wt.merged = true;
        assert!(!worktree_has_unmerged_changes(&wt));
        assert!(is_worktree_branch_merged_live(&wt, None));

        // P0 Case 1: Merged branch + detached HEAD new commit (clean working tree) must NOT be treated as clean!
        git(&wt_dir, &["checkout", "--detach", "HEAD"]);
        fs::write(wt_dir.join("second.txt"), "detached-head-commit\n").unwrap();
        git(&wt_dir, &["add", "second.txt"]);
        git(&wt_dir, &["commit", "-m", "detached commit after merge"]);
        assert!(
            worktree_has_unmerged_changes(&wt),
            "detached HEAD commit after merge must be detected as unmerged"
        );
        assert!(!is_worktree_branch_merged_live(&wt, None));
        assert!(matches!(
            export_unmerged_patch(&wt),
            Err(PatchExportError::UnsupportedContent(
                "detached_or_switched_head"
            ))
        ));

        // Re-attach registered branch and add a post-merge commit on it.
        git(&wt_dir, &["checkout", "-f", &wt.branch]);
        fs::write(wt_dir.join("second.txt"), "post-merge-commit\n").unwrap();
        git(&wt_dir, &["add", "second.txt"]);
        git(&wt_dir, &["commit", "-m", "post-merge commit"]);
        assert!(
            worktree_has_unmerged_changes(&wt),
            "post-merge commit on wt.merged=true must be detected as unmerged"
        );
        assert!(!is_worktree_branch_merged_live(&wt, None));

        // P0 Case 2 (reverse): worktree checks out base_commit (detached) while registered branch still holds unmerged commit.
        git(&wt_dir, &["checkout", "--detach", &wt.base_commit]);
        assert!(
            worktree_has_unmerged_changes(&wt),
            "worktree detached at base_commit while registered branch has unmerged commits must fail closed"
        );
        assert!(matches!(
            export_unmerged_patch(&wt),
            Err(PatchExportError::UnsupportedContent(
                "detached_or_switched_head"
            ))
        ));

        // Remove worktree directory on disk while branch still holds the unmerged commit.
        fs::remove_dir_all(&wt_dir).unwrap();
        assert!(
            worktree_has_unmerged_changes(&wt),
            "missing worktree_dir with residual unmerged branch must fail closed"
        );

        let _ = discard_managed_worktree(&wt);
        let _ = fs::remove_dir_all(&base);
    }
}
