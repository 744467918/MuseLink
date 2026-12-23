//! Git 基线公证、隔离 Worktree 生命周期与漂移护栏检测。

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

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

fn git_cmd(cwd: &Path, args: &[&str]) -> std::io::Result<std::process::Output> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(cwd).args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.output()
}

fn git_stdout_trimmed(cwd: &Path, args: &[&str]) -> Option<String> {
    let out = git_cmd(cwd, args).ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn parse_porcelain_paths(output: &[u8]) -> BTreeSet<String> {
    let text = String::from_utf8_lossy(output);
    let mut files = BTreeSet::new();
    for line in text.lines() {
        if line.len() < 4 {
            continue;
        }
        let rest = &line[3..];
        // Handle rename syntax: "old/path -> new/path"
        let path_part = rest.rsplit(" -> ").next().unwrap_or(rest).trim();
        let unquoted = path_part.trim_matches('"').replace('\\', "/");
        if !unquoted.is_empty() {
            files.insert(unquoted);
        }
    }
    files
}

/// 采集指定 Git 工作区当前的脏文件清单（含未跟踪文件）；非 Git 仓库或 git 不可用时返回 `None`。
pub fn capture_dirty_files(cwd: &Path) -> Option<Vec<String>> {
    let out = git_cmd(cwd, &["status", "--porcelain=v1", "-uall"]).ok()?;
    if !out.status.success() {
        return None;
    }
    Some(parse_porcelain_paths(&out.stdout).into_iter().collect())
}

/// 采集工作目录的 Git 基线快照；非 Git 仓库或缺少 git 时降级为 `git_available: false`。
pub fn capture_baseline(cwd: &Path) -> GitBaseline {
    let captured_at = now_iso();
    let Some(repo_root) = git_stdout_trimmed(cwd, &["rev-parse", "--show-toplevel"]) else {
        return GitBaseline {
            git_available: false,
            captured_at,
            ..Default::default()
        };
    };
    let branch = git_stdout_trimmed(cwd, &["rev-parse", "--abbrev-ref", "HEAD"]);
    let base_commit = git_stdout_trimmed(cwd, &["rev-parse", "--short=12", "HEAD"]);
    let preexisting_dirty_files = capture_dirty_files(cwd).unwrap_or_default();

    GitBaseline {
        git_available: true,
        repo_root: Some(repo_root),
        branch,
        base_commit,
        preexisting_dirty_files,
        source_preexisting_dirty_files: None,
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
    start.ancestors().any(|dir| dir.join(".git").exists())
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

fn is_unborn_empty_repo(source_cwd: &Path) -> bool {
    let Ok(sym) = git_cmd(source_cwd, &["symbolic-ref", "-q", "HEAD"]) else {
        return false;
    };
    if !sym.status.success() {
        return false;
    }
    let sym_ref = String::from_utf8_lossy(&sym.stdout).trim().to_owned();
    if sym_ref.is_empty() {
        return false;
    }
    if git_cmd(source_cwd, &["show-ref", "--verify", "-q", &sym_ref])
        .is_ok_and(|out| out.status.success())
    {
        return false;
    }
    git_cmd(source_cwd, &["rev-list", "--all", "-n", "1"])
        .is_ok_and(|out| out.status.success() && out.stdout.is_empty())
}

pub fn create_managed_worktree_from_ref(
    source_cwd: &Path,
    worktree_dir: &Path,
    branch_name: &str,
    base_ref: Option<&str>,
) -> Result<ManagedWorktreeState, WorktreeCreateError> {
    let repo_root_str = match git_cmd(source_cwd, &["rev-parse", "--show-toplevel"]) {
        Ok(out) if out.status.success() => {
            let trimmed = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if trimmed.is_empty() {
                return Err(WorktreeCreateError::NotGitRepo);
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
    let verify_out = git_cmd(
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
            if base_ref.is_none() && is_unborn_empty_repo(source_cwd) {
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
    let target_branch = git_stdout_trimmed(&repo_root, &["symbolic-ref", "--short", "-q", "HEAD"]);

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
    let out = git_cmd(
        &repo_root,
        &["worktree", "add", "-b", branch_name, wt_str, &base_commit],
    )
    .map_err(|e| WorktreeCreateError::Failed(format!("failed to invoke git worktree add: {e}")))?;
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
    if !baseline.git_available {
        return GitEvidence {
            git_available: false,
            workspace_mode,
            ..Default::default()
        };
    }

    let Some(_) = git_stdout_trimmed(effective_cwd, &["rev-parse", "--show-toplevel"]) else {
        return GitEvidence {
            git_available: false,
            workspace_mode,
            ..Default::default()
        };
    };

    let branch = git_stdout_trimmed(effective_cwd, &["rev-parse", "--abbrev-ref", "HEAD"]);
    let head_commit = git_stdout_trimmed(effective_cwd, &["rev-parse", "--short=12", "HEAD"]);
    let status_out = git_cmd(effective_cwd, &["status", "--porcelain=v1", "-uall"])
        .ok()
        .filter(|o| o.status.success());
    let mut collection_complete = status_out.is_some();
    // 已有基线提交的仓库（或 HEAD 损坏且无法解析符号引用时），rev-parse HEAD 失败视为采集不完整。
    if head_commit.is_none()
        && (baseline.base_commit.is_some()
            || git_stdout_trimmed(effective_cwd, &["symbolic-ref", "-q", "HEAD"]).is_none())
    {
        collection_complete = false;
    }
    let current_dirty = status_out
        .map(|o| parse_porcelain_paths(&o.stdout))
        .unwrap_or_default();

    let preexisting_set: BTreeSet<String> =
        baseline.preexisting_dirty_files.iter().cloned().collect();

    let mut new_commits = Vec::new();
    let mut committed_files = BTreeSet::new();
    let mut diff_stat_parts = Vec::new();

    if let Some(base) = baseline.base_commit.as_deref() {
        let range = format!("{base}..HEAD");
        if let Ok(log_out) = git_cmd(
            effective_cwd,
            &["log", "--format=%h%x09%s", "--max-count=32", &range],
        ) && log_out.status.success()
        {
            for line in String::from_utf8_lossy(&log_out.stdout).lines() {
                if let Some((hash, subject)) = line.split_once('\t') {
                    new_commits.push(CommitInfo {
                        hash: hash.trim().to_owned(),
                        subject: subject.trim().to_owned(),
                    });
                }
            }
        } else {
            collection_complete = false;
        }
        if let Ok(names_out) = git_cmd(effective_cwd, &["diff", "--name-only", &range])
            && names_out.status.success()
        {
            for line in String::from_utf8_lossy(&names_out.stdout).lines() {
                let p = line.trim().replace('\\', "/");
                if !p.is_empty() {
                    committed_files.insert(p);
                }
            }
        } else {
            collection_complete = false;
        }
        if let Ok(stat_out) = git_cmd(effective_cwd, &["diff", "--stat", &range])
            && stat_out.status.success()
        {
            let stat = String::from_utf8_lossy(&stat_out.stdout).trim().to_owned();
            if !stat.is_empty() {
                diff_stat_parts.push(stat);
            }
        } else {
            collection_complete = false;
        }
    }

    if let Ok(wt_out) = git_cmd(effective_cwd, &["diff", "--stat"])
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
        return;
    };
    let Some(current_dirty) = capture_dirty_files(source_cwd) else {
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
    if wt.cleaned {
        return Err("managed worktree has already been cleaned up".to_owned());
    }
    if !wt.repo_root.is_dir() {
        return Err("primary repository directory is unavailable".to_owned());
    }
    if repo_has_in_progress_git_op(&wt.repo_root) {
        return Err(
            "primary repository has an in-progress Git operation; finish or abort it before merging"
                .to_owned(),
        );
    }
    let current_branch = git_stdout_trimmed(
        &wt.repo_root,
        &["symbolic-ref", "--short", "-q", "HEAD"],
    )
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
    let main_dirty = git_cmd(&wt.repo_root, &["status", "--porcelain=v1"])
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
    let wt_dirty = git_cmd(&wt.worktree_dir, &["status", "--porcelain=v1", "-uall"])
        .map_err(|e| format!("failed to inspect worktree status: {e}"))?;
    if !wt_dirty.status.success() {
        return Err("failed to inspect worktree status".to_owned());
    }
    if !String::from_utf8_lossy(&wt_dirty.stdout).trim().is_empty() {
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

        let add_out = git_cmd(&wt.worktree_dir, &["add", "-A"])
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
        let commit_out = git_cmd(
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
    let task_tip_oid =
        git_stdout_trimmed(&wt.repo_root, &["rev-parse", "-q", "--verify", &branch_ref])
            .ok_or_else(|| format!("task branch `{}` no longer exists", wt.branch))?;

    let out = git_cmd(&wt.repo_root, &["merge", "--no-edit", &wt.branch])
        .map_err(|e| format!("failed to run git merge: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let _ = git_cmd(&wt.repo_root, &["merge", "--abort"]);
        return Err(
            format!("git merge failed and was aborted: {stderr} {stdout}")
                .trim()
                .to_owned(),
        );
    }

    let target_ref = format!("refs/heads/{current_branch}");
    let merged_into_target = git_cmd(
        &wt.repo_root,
        &["merge-base", "--is-ancestor", &task_tip_oid, &target_ref],
    )
    .is_ok_and(|o| o.status.success());
    if !merged_into_target {
        return Err(format!(
            "merge completed but task commit was not found in target branch `{current_branch}`"
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// 丢弃并清理受管 Worktree 及临时任务分支。
pub fn discard_managed_worktree(wt: &ManagedWorktreeState) -> Result<(), String> {
    if let Some(wt_str) = wt.worktree_dir.to_str() {
        let _ = git_cmd(&wt.repo_root, &["worktree", "remove", "--force", wt_str]);
    }
    if wt.worktree_dir.exists() {
        let _ = std::fs::remove_dir_all(&wt.worktree_dir);
    }
    let _ = git_cmd(&wt.repo_root, &["worktree", "prune"]);
    let _ = git_cmd(&wt.repo_root, &["branch", "-D", &wt.branch]);
    Ok(())
}

/// 导出受管 Worktree 中尚未合并的提交与未提交变更补丁（供清理前随任务包移入系统回收站反悔）。
pub fn export_unmerged_patch(wt: &ManagedWorktreeState) -> Option<String> {
    if wt.cleaned || !wt.worktree_dir.exists() {
        return None;
    }
    let mut sections = Vec::new();

    // 1. Commits on the task branch since base_commit.
    let range = format!("{}..HEAD", wt.base_commit);
    if let Ok(out) = git_cmd(&wt.worktree_dir, &["format-patch", "--stdout", &range])
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        if !text.trim().is_empty() {
            sections.push(format!("# === Unmerged Commits ({range}) ===\n{text}"));
        }
    }

    // 2. Uncommitted tracked changes in the worktree.
    if let Ok(out) = git_cmd(&wt.worktree_dir, &["diff", "HEAD"])
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        if !text.trim().is_empty() {
            sections.push(format!("# === Uncommitted Tracked Diff ===\n{text}"));
        }
    }

    // 3. Note any untracked files (names only, to keep patch small).
    if let Ok(out) = git_cmd(
        &wt.worktree_dir,
        &["ls-files", "--others", "--exclude-standard"],
    ) && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        if !text.trim().is_empty() {
            sections.push(format!("# === Untracked Files in Worktree ===\n{text}"));
        }
    }

    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

fn repo_has_in_progress_git_op(repo_root: &Path) -> bool {
    let Some(git_dir_raw) = git_stdout_trimmed(repo_root, &["rev-parse", "--git-dir"]) else {
        return false;
    };
    let p = PathBuf::from(&git_dir_raw);
    let git_dir = if p.is_absolute() {
        p
    } else {
        repo_root.join(p)
    };
    [
        "MERGE_HEAD",
        "REBASE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
    ]
    .iter()
    .any(|name| git_dir.join(name).exists())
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
    if wt.cleaned || !wt.repo_root.is_dir() {
        return false;
    }
    // Main repository is mid-merge, mid-rebase, mid-cherry-pick, or mid-revert.
    if repo_has_in_progress_git_op(&wt.repo_root) {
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
    // Worktree still has uncommitted changes not yet merged back.
    if wt.worktree_dir.exists()
        && let Ok(out) = git_cmd(&wt.worktree_dir, &["status", "--porcelain=v1"])
        && (!out.status.success() || !String::from_utf8_lossy(&out.stdout).trim().is_empty())
    {
        return false;
    }
    let target_oid = match git_cmd(
        &wt.repo_root,
        &["rev-parse", "-q", "--verify", &worktree_branch_ref],
    ) {
        Ok(out) if out.status.success() => {
            let oid = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if oid.is_empty() { None } else { Some(oid) }
        }
        _ => fallback_head_commit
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

/// 检测受管 Worktree 是否包含未合并提交或未提交改动。
pub fn worktree_has_unmerged_changes(wt: &ManagedWorktreeState) -> bool {
    worktree_has_unmerged_changes_checked(wt, false)
}

/// 在调用方刚刚完成外部合并核验确认仍未合并时，跳过重复的 `is_worktree_branch_merged` Git 子进程探测。
pub fn worktree_has_unmerged_changes_checked(
    wt: &ManagedWorktreeState,
    already_verified_not_merged: bool,
) -> bool {
    if wt.cleaned || wt.merged || !wt.worktree_dir.exists() {
        return false;
    }
    if !already_verified_not_merged && is_worktree_branch_merged(wt, None) {
        return false;
    }
    let range = format!("{}..HEAD", wt.base_commit);
    if let Ok(out) = git_cmd(&wt.worktree_dir, &["rev-list", "--count", &range])
        && out.status.success()
        && String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse::<u64>()
            .unwrap_or(0)
            > 0
    {
        return true;
    }
    if let Ok(out) = git_cmd(&wt.worktree_dir, &["status", "--porcelain=v1"])
        && out.status.success()
        && !String::from_utf8_lossy(&out.stdout).trim().is_empty()
    {
        return true;
    }
    false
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
    let norm = path.trim_start_matches("./").replace('\\', "/");
    if !scope_paths.is_empty() {
        let inside_scope = scope_paths.iter().any(|allowed| {
            let a = allowed.trim_matches('/');
            norm == a || norm.starts_with(&format!("{a}/"))
        });
        if !inside_scope {
            return true;
        }
    }
    // Best-effort check if an out_of_scope item explicitly names a path-like prefix.
    for item in out_of_scope {
        let trimmed = item.trim().replace('\\', "/");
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
    if !cwd.is_dir() || changed_files.is_empty() {
        return Vec::new();
    }
    let repo_root = git_stdout_trimmed(cwd, &["rev-parse", "--show-toplevel"])
        .map(PathBuf::from)
        .unwrap_or_else(|| cwd.to_path_buf());
    let mut out = Vec::new();
    for raw_path in changed_files.iter().take(MAX_DIFF_FILES) {
        let rel = raw_path.trim().trim_start_matches("./").replace('\\', "/");
        if rel.is_empty()
            || rel.contains('\0')
            || rel.starts_with('/')
            || rel.split('/').any(|s| s == "..")
        {
            continue;
        }
        let diff_out = if let Some(base) = base_commit.filter(|b| !b.is_empty()) {
            git_cmd(
                &repo_root,
                &["diff", "--no-color", "--unified=3", base, "--", &rel],
            )
        } else {
            git_cmd(
                &repo_root,
                &["diff", "--no-color", "--unified=3", "HEAD", "--", &rel],
            )
        };

        let raw_patch = diff_out
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();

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
