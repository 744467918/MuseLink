//! 任务空间、任务节点、事件时间线与幂等索引的原子本地持久化。

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::super::access::reject_reparse_ancestors;
use super::super::audit::now_iso;
use super::super::{handle, path_guard, token};
use super::model::{
    DEFAULT_SPACE_ID, GitBaseline, HandoffFileEntry, TaskDirection, TaskDiskUsage, TaskEvent,
    TaskPlan, TaskRecord, TaskResult, TaskSpace,
};

const SPACES_FILE: &str = "spaces.json";
const IDEMPOTENCY_FILE: &str = "idempotency-index.json";
const PENDING_REVOCATIONS_FILE: &str = "pending-revocations.json";
const TASKS_DIR: &str = "tasks";
const WORKTREES_DIR: &str = "worktrees";
const HANDOFF_SUBDIR: &str = "handoff";
const MAX_IDEMPOTENCY_ENTRIES: usize = 2048;
const MAX_HANDOFF_SCAN_FILES: usize = 128;
const MAX_HANDOFF_READ_BYTES: u64 = 10 * 1024 * 1024;
const MAX_DISK_WALK_ENTRIES: usize = 20_000;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct SpacesFile {
    version: u32,
    spaces: Vec<TaskSpace>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct IdempotencyEntry {
    pub task_id: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct IdempotencyFile {
    version: u32,
    entries: HashMap<String, IdempotencyEntry>,
}

/// 持久化待补偿撤销记录：当令牌撤销/停用/收回权限/轮换因个别任务文件占用而未能完成取消落盘时，
/// 按精确 `task_id` 记录撤销意图，跨重启与解锁后可精确重载并补偿取消，不误伤轮换后的新任务。
/// 当任务在启动阶段漏载且撤销瞬间仍被独占占用、暂时未知其归属令牌时，`verify_token_match = true`，
/// 解锁重载后会先核对真实 `record.token_id` 与本记录 `token_id`（空串表示全局撤销）是否匹配。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct PendingTaskRevocation {
    pub task_id: String,
    pub token_id: String,
    pub reason: String,
    pub event_kind: String,
    #[serde(default)]
    pub verify_token_match: bool,
    /// 仅针对令牌轮换场景：记录触发撤销时的最新令牌代次，仅取消 `token_rotation_epoch < max_rotation_epoch`
    /// 的轮换前遗留任务，避免任何边界时序误伤轮换后新建任务。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rotation_epoch: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct PendingRevocationsFile {
    version: u32,
    entries: Vec<PendingTaskRevocation>,
}

#[derive(Debug, Clone)]
pub(crate) struct TaskStore {
    root: PathBuf,
    worktrees_root: PathBuf,
}

impl TaskStore {
    pub(crate) fn new(bridge_home: &Path) -> Self {
        Self {
            root: bridge_home.join("agent-tasks"),
            worktrees_root: bridge_home.join(WORKTREES_DIR),
        }
    }

    pub(crate) fn load_cursor(&self) -> u64 {
        fs::read(self.root.join("cursor.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or(0)
    }
    pub(crate) fn save_cursor(&self, cursor: u64) -> Result<(), String> {
        self.ensure_base_dirs()?;
        atomic_write_json(&self.root.join("cursor.json"), &cursor)
    }

    pub(crate) fn load_short_code_seq(&self) -> u64 {
        fs::read(self.root.join("short-code-seq.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or(0)
    }
    pub(crate) fn save_short_code_seq(&self, seq: u64) -> Result<(), String> {
        self.ensure_base_dirs()?;
        atomic_write_json(&self.root.join("short-code-seq.json"), &seq)
    }

    pub(crate) fn worktree_path_for(&self, task_id: &str) -> PathBuf {
        self.worktrees_root.join(task_id)
    }

    pub(crate) fn task_dir(&self, task_id: &str) -> PathBuf {
        self.root.join(TASKS_DIR).join(task_id)
    }

    pub(crate) fn handoff_dir(&self, task_id: &str) -> PathBuf {
        self.task_dir(task_id).join(HANDOFF_SUBDIR)
    }

    pub(crate) fn ensure_handoff_dir(&self, task_id: &str) -> Result<PathBuf, String> {
        let dir = self.handoff_dir(task_id);
        fs::create_dir_all(&dir).map_err(|e| format!("failed to create handoff dir: {e}"))?;
        Ok(dir)
    }

    fn handoff_target(&self, id: &str, path: &str) -> Result<path_guard::Resolved, String> {
        let base = self.handoff_dir(id);
        reject_reparse_ancestors(&base.join(path)).map_err(|_| "unsafe handoff path")?;
        let mut target = path_guard::resolve(&[("handoff".into(), base)].into(), "handoff", path)
            .map_err(|_| "invalid handoff file path")?;
        target.reject_reparse = true;
        Ok(target)
    }

    pub(crate) fn write_artifacts(
        &self,
        id: &str,
        files: &[(String, Vec<u8>)],
    ) -> Result<Vec<HandoffFileEntry>, String> {
        self.ensure_base_dirs()?;
        reject_reparse_ancestors(&self.task_dir(id)).map_err(|_| "unsafe handoff path")?;
        fs::create_dir(self.task_dir(id)).map_err(|_| "cannot reserve task directory")?;
        self.ensure_handoff_dir(id)?;
        for (path, body) in files {
            let target = self.handoff_target(id, path)?;
            if target.path.exists() {
                return Err("duplicate artifact path".into());
            }
            handle::write(&target, body).map_err(|e| match e {
                handle::Error::Changed => "path changed; retry",
                _ => "cannot write handoff file",
            })?;
        }
        let entries = self.scan_handoff_files(id);
        if entries.len() != files.len()
            || !files.iter().all(|(path, body)| {
                entries.iter().any(|f| {
                    &f.rel_path == path && f.sha256 == format!("sha256-{:x}", Sha256::digest(body))
                })
            })
        {
            return Err("handoff files changed; retry".into());
        }
        Ok(entries)
    }

    pub(crate) fn write_unmerged_patch(&self, task_id: &str, patch: &str) -> Result<(), String> {
        let dir = self.task_dir(task_id);
        fs::create_dir_all(&dir).map_err(|e| format!("failed to create task dir: {e}"))?;
        let path = dir.join("unmerged-changes.patch");
        fs::write(&path, patch.as_bytes())
            .map_err(|e| format!("failed to write unmerged-changes.patch: {e}"))
    }

    pub(crate) fn scan_handoff_files(&self, task_id: &str) -> Vec<HandoffFileEntry> {
        let base = self.handoff_dir(task_id);
        if !base.is_dir() || reject_reparse_ancestors(&base).is_err() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut stack = vec![base.clone()];
        let mut remaining = MAX_DISK_WALK_ENTRIES;
        while let Some(cur) = stack.pop() {
            if remaining == 0 || out.len() >= MAX_HANDOFF_SCAN_FILES {
                break;
            }
            let Ok(rd) = fs::read_dir(&cur) else {
                continue;
            };
            for entry in rd.flatten() {
                if remaining == 0 || out.len() >= MAX_HANDOFF_SCAN_FILES {
                    break;
                }
                remaining -= 1;
                let path = entry.path();
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if meta.file_type().is_symlink() || reject_reparse_ancestors(&path).is_err() {
                    continue;
                }
                if meta.is_dir() {
                    stack.push(path);
                } else if meta.is_file() {
                    let Ok(rel) = path.strip_prefix(&base) else {
                        continue;
                    };
                    let rel_path = rel.to_string_lossy().replace('\\', "/");
                    let size_bytes = meta.len();
                    let sha256 = if size_bytes > MAX_HANDOFF_READ_BYTES {
                        "oversized".to_owned()
                    } else {
                        let Ok((_, digest)) = self.read_handoff_file(task_id, &rel_path) else {
                            continue;
                        };
                        digest
                    };
                    out.push(HandoffFileEntry {
                        rel_path,
                        size_bytes,
                        sha256,
                    });
                }
            }
        }
        out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        out
    }

    pub(crate) fn read_handoff_file(
        &self,
        task_id: &str,
        rel_path: &str,
    ) -> Result<(Vec<u8>, String), String> {
        let (bytes, _, truncated) =
            self.read_handoff_file_bounded(task_id, rel_path, MAX_HANDOFF_READ_BYTES as usize)?;
        if truncated {
            return Err("handoff file exceeds 10 MiB read limit".into());
        }
        let digest = format!("sha256-{:x}", Sha256::digest(&bytes));
        Ok((bytes, digest))
    }

    pub(crate) fn read_handoff_file_bounded(
        &self,
        task_id: &str,
        rel_path: &str,
        max_bytes: usize,
    ) -> Result<(Vec<u8>, u64, bool), String> {
        use std::io::Read as _;
        let normalized = rel_path.trim().replace('\\', "/");
        let trimmed = normalized.as_str();
        if trimmed.is_empty()
            || trimmed.contains('\0')
            || trimmed.contains(':')
            || trimmed
                .split('/')
                .any(|seg| seg.is_empty() || seg == "." || seg == "..")
        {
            return Err("invalid handoff file path".to_owned());
        }
        let target = self.handoff_target(task_id, trimmed)?;
        let file = handle::read(&target).map_err(|e| match e {
            handle::Error::Changed => "path changed; retry",
            _ => "handoff file not found",
        })?;
        let total_size = file.metadata().map_err(|_| "handoff file not found")?.len();
        let mut buf = Vec::new();
        file.take((max_bytes as u64).saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|e| format!("failed to read handoff file: {e}"))?;
        let truncated = buf.len() > max_bytes || total_size > max_bytes as u64;
        if buf.len() > max_bytes {
            buf.truncate(max_bytes);
        }
        Ok((buf, total_size, truncated))
    }

    pub(crate) fn compute_task_disk_usage(
        &self,
        task_id: &str,
        worktree_dir: Option<&Path>,
    ) -> TaskDiskUsage {
        let task_dir = self.task_dir(task_id);
        let handoff_dir = self.handoff_dir(task_id);
        let total_task_dir = dir_size_bounded(&task_dir);
        let handoff_bytes = dir_size_bounded(&handoff_dir);
        let record_bytes = total_task_dir.saturating_sub(handoff_bytes);
        let worktree_bytes = worktree_dir
            .filter(|p| p.exists())
            .map(dir_size_bounded)
            .unwrap_or(0);
        TaskDiskUsage {
            record_bytes,
            handoff_bytes,
            worktree_bytes,
            total_bytes: record_bytes
                .saturating_add(handoff_bytes)
                .saturating_add(worktree_bytes),
        }
    }

    pub(crate) fn full_log_rel_path(&self, task_id: &str) -> String {
        format!("agent-tasks/tasks/{task_id}/events.jsonl")
    }

    fn ensure_base_dirs(&self) -> Result<(), String> {
        fs::create_dir_all(self.root.join(TASKS_DIR))
            .map_err(|e| format!("failed to create agent-tasks directory: {e}"))
    }

    pub(crate) fn load_all(
        &self,
    ) -> (
        Vec<TaskSpace>,
        HashMap<String, TaskRecord>,
        HashMap<String, GitBaseline>,
        HashMap<String, IdempotencyEntry>,
    ) {
        let mut spaces = self.load_spaces();
        if !spaces.iter().any(|s| s.space_id == DEFAULT_SPACE_ID) {
            let now = now_iso();
            spaces.insert(
                0,
                TaskSpace {
                    policy: None,
                    space_id: DEFAULT_SPACE_ID.to_owned(),
                    name: "Default".to_owned(),
                    description: None,
                    default_root: None,
                    default_cwd_rel: None,
                    default_out_of_scope: Vec::new(),
                    default_max_handoffs: None,
                    default_max_revisions: None,
                    default_timeout_sec: None,
                    guardrails: Vec::new(),
                    archived: false,
                    created_at: now.clone(),
                    updated_at: now,
                },
            );
        }

        let mut tasks = HashMap::new();
        let mut baselines = HashMap::new();
        let tasks_dir = self.root.join(TASKS_DIR);
        if let Ok(read_dir) = fs::read_dir(&tasks_dir) {
            for entry in read_dir.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let meta_path = path.join("meta.json");
                let Ok(raw) = fs::read_to_string(&meta_path) else {
                    continue;
                };
                let Ok(record) = serde_json::from_str::<TaskRecord>(&raw) else {
                    continue;
                };
                let baseline_path = path.join("git-baseline.json");
                if let Ok(b_raw) = fs::read_to_string(&baseline_path)
                    && let Ok(baseline) = serde_json::from_str::<GitBaseline>(&b_raw)
                {
                    baselines.insert(record.task_id.clone(), baseline);
                }
                tasks.insert(record.task_id.clone(), record);
            }
        }

        for record in tasks.values_mut() {
            if record.last_decision_seq == 0 && record.needs_attention() {
                record.last_decision_seq = record.last_change_seq.max(1);
            }
        }

        let mut idempotency = self.load_idempotency();
        let mut repaired = false;
        let mut ordered_records: Vec<&TaskRecord> = tasks.values().collect();
        ordered_records.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        for record in ordered_records {
            if idempotency.len() >= MAX_IDEMPOTENCY_ENTRIES {
                break;
            }
            let raw_key = record.spec.idempotency_key.trim();
            if raw_key.is_empty() {
                continue;
            }
            let index_key = if record.direction == TaskDirection::AgentToMuse {
                if !raw_key.starts_with("handoff:") {
                    continue;
                }
                raw_key.to_owned()
            } else {
                format!("{}:{raw_key}", record.token_id)
            };
            if !idempotency.contains_key(&index_key) {
                idempotency.insert(
                    index_key,
                    IdempotencyEntry {
                        task_id: record.task_id.clone(),
                        created_at: record.created_at.clone(),
                    },
                );
                repaired = true;
            }
        }
        if repaired {
            let _ = self.save_idempotency(&idempotency);
        }
        (spaces, tasks, baselines, idempotency)
    }

    fn load_spaces(&self) -> Vec<TaskSpace> {
        let path = self.root.join(SPACES_FILE);
        let Ok(raw) = fs::read_to_string(&path) else {
            return Vec::new();
        };
        serde_json::from_str::<SpacesFile>(&raw)
            .map(|f| f.spaces)
            .unwrap_or_default()
    }

    pub(crate) fn save_spaces(&self, spaces: &[TaskSpace]) -> Result<(), String> {
        self.ensure_base_dirs()?;
        let payload = SpacesFile {
            version: 1,
            spaces: spaces.to_vec(),
        };
        atomic_write_json(&self.root.join(SPACES_FILE), &payload)
    }

    /// 严格区分账本文件不存在（`Ok(Vec::new())`）与暂不可读/格式损坏（`Err(_)`），
    /// 绝不把读取或解析失败静默折叠为空集合，避免后续写入覆盖磁盘既有待补偿记录。
    pub(crate) fn load_pending_revocations(&self) -> Result<Vec<PendingTaskRevocation>, String> {
        let path = self.root.join(PENDING_REVOCATIONS_FILE);
        let raw = match fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(format!("failed to read {}: {e}", path.display())),
        };
        serde_json::from_str::<PendingRevocationsFile>(&raw)
            .map(|f| f.entries)
            .map_err(|e| format!("failed to parse {}: {e}", path.display()))
    }

    pub(crate) fn save_pending_revocations(
        &self,
        entries: &[PendingTaskRevocation],
    ) -> Result<(), String> {
        self.ensure_base_dirs()?;
        let payload = PendingRevocationsFile {
            version: 1,
            entries: entries.to_vec(),
        };
        atomic_write_json(&self.root.join(PENDING_REVOCATIONS_FILE), &payload)
    }

    /// 列出磁盘 `tasks/` 目录下的所有任务目录 ID（不读取 `meta.json`），
    /// 用于在撤销或对账时发现启动阶段因独占占用而未能加载进内存的任务。
    pub(crate) fn list_disk_task_ids(&self) -> Result<Vec<String>, String> {
        let tasks_dir = self.root.join(TASKS_DIR);
        let read_dir = match fs::read_dir(&tasks_dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => {
                return Err(format!(
                    "failed to list task directories in {}: {e}",
                    tasks_dir.display()
                ));
            }
        };
        let mut ids = Vec::new();
        for entry in read_dir {
            let entry = entry.map_err(|e| {
                format!(
                    "failed to read task directory entry in {}: {e}",
                    tasks_dir.display()
                )
            })?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if let Some(name) = entry.file_name().to_str()
                && !name.is_empty()
                && !name.starts_with('.')
            {
                ids.push(name.to_owned());
            }
        }
        ids.sort();
        Ok(ids)
    }

    /// 精确读取单个任务的 `meta.json`（及可选 `git-baseline.json`），严格区分：
    /// - `Ok(None)`：任务文件已不存在（可安全移除待补偿记录）；
    /// - `Err(_)`：文件被独占占用、权限错误或内容损坏（绝不可视为“无残留”）。
    pub(crate) fn load_single_task(
        &self,
        task_id: &str,
    ) -> Result<Option<(TaskRecord, Option<GitBaseline>)>, String> {
        let dir = self.task_dir(task_id);
        let meta_path = dir.join("meta.json");
        let raw = match fs::read_to_string(&meta_path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("failed to read {}: {e}", meta_path.display())),
        };
        let record = serde_json::from_str::<TaskRecord>(&raw)
            .map_err(|e| format!("failed to parse {}: {e}", meta_path.display()))?;
        let baseline_path = dir.join("git-baseline.json");
        let baseline = fs::read_to_string(&baseline_path)
            .ok()
            .and_then(|b_raw| serde_json::from_str::<GitBaseline>(&b_raw).ok());
        Ok(Some((record, baseline)))
    }

    fn load_idempotency(&self) -> HashMap<String, IdempotencyEntry> {
        let path = self.root.join(IDEMPOTENCY_FILE);
        let Ok(raw) = fs::read_to_string(&path) else {
            return HashMap::new();
        };
        serde_json::from_str::<IdempotencyFile>(&raw)
            .map(|f| f.entries)
            .unwrap_or_default()
    }

    pub(crate) fn save_idempotency(
        &self,
        entries: &HashMap<String, IdempotencyEntry>,
    ) -> Result<(), String> {
        self.ensure_base_dirs()?;
        let mut trimmed = entries.clone();
        if trimmed.len() > MAX_IDEMPOTENCY_ENTRIES {
            let mut items: Vec<(String, String)> = trimmed
                .iter()
                .map(|(k, v)| (k.clone(), v.created_at.clone()))
                .collect();
            items.sort_by(|a, b| a.1.cmp(&b.1));
            let remove_count = items.len().saturating_sub(MAX_IDEMPOTENCY_ENTRIES);
            for (key, _) in items.into_iter().take(remove_count) {
                trimmed.remove(&key);
            }
        }
        let payload = IdempotencyFile {
            version: 1,
            entries: trimmed,
        };
        atomic_write_json(&self.root.join(IDEMPOTENCY_FILE), &payload)
    }

    pub(crate) fn save_task_meta(&self, record: &TaskRecord) -> Result<(), String> {
        let dir = self.task_dir(&record.task_id);
        fs::create_dir_all(&dir).map_err(|e| format!("failed to create task dir: {e}"))?;
        atomic_write_json(&dir.join("meta.json"), record)
    }

    pub(crate) fn save_baseline(
        &self,
        task_id: &str,
        baseline: &GitBaseline,
    ) -> Result<(), String> {
        let dir = self.task_dir(task_id);
        fs::create_dir_all(&dir).map_err(|e| format!("failed to create task dir: {e}"))?;
        atomic_write_json(&dir.join("git-baseline.json"), baseline)
    }

    pub(crate) fn save_plan(&self, task_id: &str, plan: &TaskPlan) -> Result<(), String> {
        let dir = self.task_dir(task_id);
        fs::create_dir_all(&dir).map_err(|e| format!("failed to create task dir: {e}"))?;
        atomic_write_json(&dir.join("plan.json"), plan)
    }

    pub(crate) fn save_result(&self, task_id: &str, result: &TaskResult) -> Result<(), String> {
        let dir = self.task_dir(task_id);
        fs::create_dir_all(&dir).map_err(|e| format!("failed to create task dir: {e}"))?;
        atomic_write_json(&dir.join("result.json"), result)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn append_event(&self, task_id: &str, event: &TaskEvent) -> Result<(), String> {
        let dir = self.task_dir(task_id);
        fs::create_dir_all(&dir).map_err(|e| format!("failed to create task dir: {e}"))?;
        let line = serde_json::to_string(event)
            .map_err(|e| format!("failed to serialize task event: {e}"))?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("events.jsonl"))
            .map_err(|e| format!("failed to open events.jsonl: {e}"))?;
        writeln!(file, "{line}").map_err(|e| format!("failed to append events.jsonl: {e}"))
    }

    pub(crate) fn append_events_rollbackable(
        &self,
        task_id: &str,
        events: &[TaskEvent],
    ) -> Result<Option<EventsUndo>, String> {
        if events.is_empty() {
            return Ok(None);
        }
        let dir = self.task_dir(task_id);
        fs::create_dir_all(&dir).map_err(|e| format!("failed to create task dir: {e}"))?;
        let mut buf = String::new();
        for event in events {
            let line = serde_json::to_string(event)
                .map_err(|e| format!("failed to serialize task event: {e}"))?;
            buf.push_str(&line);
            buf.push('\n');
        }
        let path = dir.join("events.jsonl");
        let existed = path.exists();
        let orig_len = if existed {
            fs::metadata(&path).map(|m| m.len()).unwrap_or(0)
        } else {
            0
        };
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("failed to open events.jsonl: {e}"))?;
        if let Err(e) = file.write_all(buf.as_bytes()).and_then(|()| file.flush()) {
            drop(file);
            EventsUndo {
                path,
                existed,
                orig_len,
            }
            .rollback();
            return Err(format!("failed to append events.jsonl: {e}"));
        }
        Ok(Some(EventsUndo {
            path,
            existed,
            orig_len,
        }))
    }

    pub(crate) fn remove_uncommitted_task_dir(&self, task_id: &str) {
        let dir = self.task_dir(task_id);
        let _ = fs::remove_dir_all(&dir);
    }

    pub(crate) fn remove_task_aux_file(&self, task_id: &str, file_name: &str) {
        let _ = fs::remove_file(self.task_dir(task_id).join(file_name));
    }

    pub(crate) fn read_events(&self, task_id: &str) -> Vec<TaskEvent> {
        let path = self.task_dir(task_id).join("events.jsonl");
        let Ok(raw) = fs::read_to_string(&path) else {
            return Vec::new();
        };
        raw.lines()
            .filter_map(|line| serde_json::from_str::<TaskEvent>(line).ok())
            .collect()
    }
}

pub(crate) struct EventsUndo {
    path: PathBuf,
    existed: bool,
    orig_len: u64,
}

impl EventsUndo {
    pub(crate) fn rollback(self) {
        if self.existed {
            if let Ok(file) = OpenOptions::new().write(true).open(&self.path) {
                let _ = file.set_len(self.orig_len);
                let _ = file.sync_all();
            }
        } else {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn dir_size_bounded(root: &Path) -> u64 {
    if !root.exists() {
        return 0;
    }
    let mut total = 0u64;
    let mut visited = 0usize;
    let mut stack = vec![root.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in rd.flatten() {
            visited += 1;
            if visited > MAX_DISK_WALK_ENTRIES {
                return total;
            }
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let bytes =
        serde_json::to_vec_pretty(value).map_err(|e| format!("failed to serialize json: {e}"))?;
    let parent = path
        .parent()
        .ok_or_else(|| "invalid target path".to_owned())?;
    let tmp_name = format!(
        ".{}.tmp-{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        token::generate()
    );
    let tmp_path = parent.join(tmp_name);
    {
        let mut file =
            fs::File::create(&tmp_path).map_err(|e| format!("failed to create temp file: {e}"))?;
        file.write_all(&bytes)
            .map_err(|e| format!("failed to write temp file: {e}"))?;
        let _ = file.sync_all();
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        // On Windows, rename over an existing file can fail in some FS states; remove and retry.
        #[cfg(windows)]
        {
            if path.exists() {
                let _ = fs::remove_file(path);
                if fs::rename(&tmp_path, path).is_ok() {
                    return Ok(());
                }
            }
        }
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("failed to replace {}: {err}", path.display()));
    }
    Ok(())
}
