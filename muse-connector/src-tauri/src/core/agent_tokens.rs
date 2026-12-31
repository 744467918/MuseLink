//! 多命名 Agent 令牌存储、SHA-256 哈希鉴权、权限交集与 Muse 名称同步校验。

use std::collections::{BTreeSet, HashMap};
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use super::access::{Operation, reject_reparse_ancestors};
use super::audit::now_iso;
use super::token;

pub(crate) const AGENT_TOKENS_FILE: &str = "agent-tokens.json";
pub(crate) const LEGACY_AGENT_TOKEN_FILE: &str = "agent-token";
pub(crate) const AGENT_TOKEN_PREFIX: &str = "mfa_";
pub(crate) const MAX_AGENT_TOKENS: usize = 32;
pub(crate) const LEGACY_DEFAULT_TOKEN_ID: &str = "legacy-default";

const STORE_VERSION: u32 = 1;
const MAX_STORE_BYTES: u64 = 256 * 1024;
const MAX_NOTE_CHARS: usize = 48;
const MAX_MUSE_NAME_CHARS: usize = 32;
const IDENTITY_RATE_WINDOW: Duration = Duration::from_secs(60);
const IDENTITY_RATE_LIMIT: u32 = 5;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentTaskInboxMode {
    #[default]
    StrictApproval,
    NotifyDirect,
}

/// 令牌级协作角色边界（Bots 四级授权思路的后端硬执行层）：
/// - `AssistantOnly`：零写权项目助理，只读盯盘、对账与非否决 `advise`，不可写文件、执行命令、发 `comment` 转向或派单/审批/验收/取消；
/// - `DispatchOnly`：受控协作者，可派单、答复澄清、换人与取消，但方案批准/打回与验收拍板强制归主人桌面端；
/// - `FullCollab`：完整协作（兼容存量令牌默认行为）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentTaskRole {
    AssistantOnly,
    DispatchOnly,
    #[default]
    FullCollab,
}

impl AgentTaskRole {
    pub fn is_default(&self) -> bool {
        matches!(self, Self::FullCollab)
    }

    pub fn allows_dispatch(self) -> bool {
        !matches!(self, Self::AssistantOnly)
    }

    pub fn allows_decisions(self) -> bool {
        matches!(self, Self::FullCollab)
    }

    pub fn allows_requeue_or_answer(self) -> bool {
        !matches!(self, Self::AssistantOnly)
    }

    pub fn allows_cancel(self) -> bool {
        !matches!(self, Self::AssistantOnly)
    }
}

fn default_true() -> bool {
    true
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentTokenScopes {
    pub search: bool,
    pub read: bool,
    pub write: bool,
    pub exec: bool,
    #[serde(default = "default_true")]
    pub agent_tasks: bool,
}

impl Default for AgentTokenScopes {
    fn default() -> Self {
        Self {
            search: true,
            read: true,
            write: true,
            exec: true,
            agent_tasks: true,
        }
    }
}

impl AgentTokenScopes {
    pub fn permits(self, op: Operation) -> bool {
        match op {
            Operation::Search => self.search,
            Operation::Read => self.read,
            Operation::Write => self.write,
        }
    }

    pub fn any_enabled(self) -> bool {
        self.search || self.read || self.write || self.exec || self.agent_tasks
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentTokenRecord {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muse_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_muse_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muse_name_updated_at: Option<String>,
    #[serde(default)]
    pub note: String,
    pub token_hash: String,
    pub token_hint: String,
    pub enabled: bool,
    pub scopes: AgentTokenScopes,
    #[serde(default)]
    pub agent_task_inbox_mode: AgentTaskInboxMode,
    #[serde(default, skip_serializing_if = "AgentTaskRole::is_default")]
    pub agent_task_role: AgentTaskRole,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub require_task_approval: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roots: Option<BTreeSet<String>>,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub rotation_epoch: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentTokenStore {
    version: u32,
    tokens: Vec<AgentTokenRecord>,
}

#[derive(Debug, Clone)]
pub(crate) struct LoadedAgentToken {
    pub record: AgentTokenRecord,
    pub digest: [u8; 32],
}

#[derive(Debug, Clone, Default)]
pub(crate) struct AgentPrincipal {
    pub token_id: String,
    pub muse_name: Option<String>,
    pub previous_muse_name: Option<String>,
    pub note: String,
    pub token_hint: String,
    pub scopes: AgentTokenScopes,
    #[allow(dead_code)]
    pub agent_task_inbox_mode: AgentTaskInboxMode,
    pub agent_task_role: AgentTaskRole,
    pub require_task_approval: bool,
    pub roots: Option<BTreeSet<String>>,
}

impl AgentPrincipal {
    pub(crate) fn from_record(record: &AgentTokenRecord) -> Self {
        Self {
            token_id: record.id.clone(),
            muse_name: record.muse_name.clone(),
            previous_muse_name: record.previous_muse_name.clone(),
            note: record.note.clone(),
            token_hint: record.token_hint.clone(),
            scopes: record.scopes,
            agent_task_inbox_mode: record.agent_task_inbox_mode,
            agent_task_role: record.agent_task_role,
            require_task_approval: record.require_task_approval,
            roots: record.roots.clone(),
        }
    }

    pub(crate) fn allows_operation(&self, op: Operation) -> bool {
        if op == Operation::Write && self.agent_task_role == AgentTaskRole::AssistantOnly {
            return false;
        }
        self.scopes.permits(op)
    }

    pub(crate) fn allows_exec(&self) -> bool {
        if self.agent_task_role == AgentTaskRole::AssistantOnly {
            return false;
        }
        self.scopes.exec
    }

    pub(crate) fn allows_agent_tasks(&self) -> bool {
        self.scopes.agent_tasks
    }

    pub(crate) fn allows_root(&self, alias: &str) -> bool {
        let Some(allowed) = self.roots.as_ref() else {
            return true;
        };
        allowed.contains(alias)
            || allowed
                .iter()
                .any(|entry| split_root_scope(entry).0 == alias)
    }

    pub(crate) fn allows_relative_path(&self, alias: &str, relative: &str) -> bool {
        let Some(allowed) = self.roots.as_ref() else {
            return true;
        };
        if allowed.contains(alias) {
            return true;
        }
        let norm_rel = relative.replace('\\', "/");
        let norm_trimmed = norm_rel.trim_matches('/');
        if norm_trimmed.is_empty()
            || norm_trimmed
                .split('/')
                .any(|seg| seg.is_empty() || seg == "." || seg == "..")
        {
            return false;
        }
        allowed.iter().any(|entry| {
            let (root_alias, sub) = split_root_scope(entry);
            root_alias == alias
                && sub.is_some_and(|prefix| {
                    norm_trimmed == prefix
                        || norm_trimmed
                            .strip_prefix(prefix)
                            .is_some_and(|rest| rest.starts_with('/'))
                })
        })
    }

    pub(crate) fn scope_entries(&self) -> Option<&BTreeSet<String>> {
        self.roots.as_ref()
    }

    pub(crate) fn display_label(&self) -> String {
        format_token_label(self.muse_name.as_deref(), &self.note, &self.token_hint)
    }
}

pub(crate) fn format_token_label(muse_name: Option<&str>, note: &str, token_hint: &str) -> String {
    let name = muse_name.map(str::trim).filter(|s| !s.is_empty());
    let note = note.trim();
    match (name, note.is_empty()) {
        (Some(name), false) => format!("{name} ({note})"),
        (Some(name), true) => name.to_owned(),
        (None, false) => note.to_owned(),
        (None, true) => token_hint.to_owned(),
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentTokenDraft {
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub scopes: AgentTokenScopes,
    #[serde(default)]
    pub agent_task_inbox_mode: AgentTaskInboxMode,
    #[serde(default)]
    pub agent_task_role: AgentTaskRole,
    #[serde(default)]
    pub require_task_approval: bool,
    #[serde(default)]
    pub roots: Option<BTreeSet<String>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentTokenUpdate {
    #[serde(default)]
    pub note: String,
    pub enabled: bool,
    pub scopes: AgentTokenScopes,
    #[serde(default)]
    pub agent_task_inbox_mode: AgentTaskInboxMode,
    #[serde(default)]
    pub agent_task_role: AgentTaskRole,
    #[serde(default)]
    pub require_task_approval: bool,
    #[serde(default)]
    pub roots: Option<BTreeSet<String>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentTokenView {
    pub grant_version: String,
    pub id: String,
    pub muse_name: Option<String>,
    pub previous_muse_name: Option<String>,
    pub muse_name_updated_at: Option<String>,
    pub note: String,
    pub token_hint: String,
    pub enabled: bool,
    pub scopes: AgentTokenScopes,
    pub agent_task_inbox_mode: AgentTaskInboxMode,
    pub agent_task_role: AgentTaskRole,
    pub require_task_approval: bool,
    pub roots: Option<Vec<String>>,
    pub created_at: String,
    pub last_used_at: Option<String>,
    pub effective_search: bool,
    pub effective_read: bool,
    pub effective_write: bool,
    pub effective_exec: bool,
    pub effective_agent_tasks: bool,
    pub effective_roots: Vec<String>,
    pub has_effective_grant: bool,
    pub has_pending_secret: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct IssuedAgentToken {
    pub token: AgentTokenView,
    pub secret: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClientIdentityResult {
    pub name: String,
    pub previous_name: Option<String>,
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum IdentityUpdateError {
    Invalid(String),
    RateLimited,
    NotFound,
    SaveFailed,
}

#[derive(Default)]
pub(crate) struct IdentityRateLimiter {
    hits: HashMap<String, (Instant, u32)>,
}

impl IdentityRateLimiter {
    pub(crate) fn check(&mut self, token_id: &str, now: Instant) -> bool {
        let entry = self.hits.entry(token_id.to_owned()).or_insert((now, 0));
        if now.duration_since(entry.0) >= IDENTITY_RATE_WINDOW {
            *entry = (now, 0);
        }
        entry.1 += 1;
        entry.1 <= IDENTITY_RATE_LIMIT
    }
}

pub(crate) fn hash_secret(secret: &str) -> ([u8; 32], String) {
    let digest: [u8; 32] = Sha256::digest(secret.as_bytes()).into();
    let hex = digest.iter().map(|b| format!("{b:02x}")).collect();
    (digest, hex)
}

pub(crate) fn decode_hex_digest(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    let bytes = hex.as_bytes();
    for i in 0..32 {
        let hi = (bytes[i * 2] as char).to_digit(16)?;
        let lo = (bytes[i * 2 + 1] as char).to_digit(16)?;
        out[i] = ((hi << 4) | lo) as u8;
    }
    Some(out)
}

pub(crate) fn token_hint(secret: &str) -> String {
    let body = secret.strip_prefix(AGENT_TOKEN_PREFIX).unwrap_or(secret);
    if body.len() >= 8 {
        format!(
            "{AGENT_TOKEN_PREFIX}{}…{}",
            &body[..4],
            &body[body.len() - 4..]
        )
    } else {
        format!("{AGENT_TOKEN_PREFIX}…")
    }
}

pub(crate) fn generate_secret() -> (String, String, [u8; 32], String) {
    let secret = format!("{AGENT_TOKEN_PREFIX}{}", token::generate());
    let (digest, hash_hex) = hash_secret(&secret);
    let hint = token_hint(&secret);
    (secret, hash_hex, digest, hint)
}

pub(crate) fn generate_token_id() -> String {
    format!("tok_{}", &token::generate()[..12])
}

pub(crate) fn extract_bearer(header: Option<&str>) -> Option<&str> {
    header?
        .strip_prefix("Bearer ")
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

pub(crate) fn authenticate_index(
    tokens: &[LoadedAgentToken],
    header: Option<&str>,
) -> Option<usize> {
    let raw = extract_bearer(header)?;
    let (digest, _) = hash_secret(raw);
    let mut matched = None;
    for (idx, item) in tokens.iter().enumerate() {
        let same = item.digest.ct_eq(&digest).unwrap_u8() == 1;
        if item.record.enabled && same {
            matched = Some(idx);
        }
    }
    matched
}

fn is_bidi_or_invisible_spoof(c: char) -> bool {
    matches!(
        c,
        '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

pub(crate) fn sanitize_note(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.chars().count() > MAX_NOTE_CHARS {
        return Err(crate::profile::msg(
            "备注长度不能超过 48 个字符",
            "The note cannot exceed 48 characters",
            "メモは 48 文字以内にしてください",
            "메모는 48자를 초과할 수 없습니다",
        ));
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || is_bidi_or_invisible_spoof(c))
    {
        return Err(crate::profile::msg(
            "备注包含不允许的控制字符",
            "The note contains disallowed control characters",
            "メモに許可されていない制御文字が含まれています",
            "메모에 허용되지 않은 제어 문자가 포함되어 있습니다",
        ));
    }
    Ok(trimmed.to_owned())
}

pub(crate) fn sanitize_muse_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    if count == 0 || count > MAX_MUSE_NAME_CHARS {
        return Err(crate::profile::msg(
            "Muse 名称长度须为 1 至 32 个字符",
            "The Muse name must be 1 to 32 characters",
            "Muse 名は1〜32文字でなければなりません",
            "Muse 이름은 1~32자여야 합니다",
        ));
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || is_bidi_or_invisible_spoof(c))
    {
        return Err(crate::profile::msg(
            "Muse 名称包含不允许的控制字符",
            "The Muse name contains disallowed control characters",
            "Muse 名に使用できない制御文字が含まれています",
            "Muse 이름에 허용되지 않은 제어 문자가 포함되어 있습니다",
        ));
    }
    Ok(trimmed.to_owned())
}

pub(crate) fn split_root_scope(entry: &str) -> (&str, Option<&str>) {
    match entry.split_once('/') {
        Some((alias, rel)) if !rel.is_empty() => (alias, Some(rel)),
        _ => (entry, None),
    }
}

pub(crate) fn sanitize_roots(
    roots: Option<BTreeSet<String>>,
) -> Result<Option<BTreeSet<String>>, String> {
    let Some(roots) = roots else {
        return Ok(None);
    };
    if roots.is_empty() {
        return Err(crate::profile::msg(
            "请至少选择一个授权目录，或设为跟随全局授权",
            "Select at least one authorized folder, or set it to follow the global authorization",
            "認可済みフォルダーを少なくとも1つ選択するか、グローバル認可に従うよう設定してください",
            "권한이 부여된 폴더를 하나 이상 선택하거나 전역 권한을 따르도록 설정하세요",
        ));
    }
    let mut normalized = Vec::new();
    for raw in roots {
        let trimmed = raw.trim().trim_matches('/');
        if trimmed.is_empty()
            || trimmed.len() > 512
            || trimmed.contains(['\\', ':'])
            || trimmed
                .chars()
                .any(|c| c.is_control() || is_bidi_or_invisible_spoof(c))
        {
            return Err(crate::profile::msg(
                "目录范围无效",
                "The folder scope is invalid",
                "フォルダーのスコープが無効です",
                "폴더 범위가 올바르지 않습니다",
            ));
        }
        let mut segments = Vec::new();
        for seg in trimmed.split('/') {
            if seg.is_empty() || seg == "." || seg == ".." {
                return Err(crate::profile::msg(
                    "目录范围无效",
                    "The folder scope is invalid",
                    "フォルダーのスコープが無効です",
                    "폴더 범위가 올바르지 않습니다",
                ));
            }
            segments.push(seg);
        }
        if segments[0].len() > 64 {
            return Err(crate::profile::msg(
                "目录别名无效",
                "The folder alias is invalid",
                "フォルダーのエイリアスが無効です",
                "폴더 별칭이 올바르지 않습니다",
            ));
        }
        normalized.push(segments.join("/"));
    }
    normalized.sort();
    normalized.dedup();
    let mut cleaned = BTreeSet::new();
    for entry in normalized {
        let covered_by_parent = cleaned.iter().any(|existing: &String| {
            entry == *existing
                || entry
                    .strip_prefix(existing.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        });
        if !covered_by_parent {
            cleaned.insert(entry);
        }
    }
    Ok(Some(cleaned))
}

pub(crate) fn validate_token_record(record: &AgentTokenRecord) -> Result<[u8; 32], String> {
    if record.id.trim().is_empty() || record.id.len() > 64 {
        return Err(crate::profile::msg(
            "无效的令牌 ID",
            "Invalid token ID",
            "トークン ID が無効です",
            "토큰 ID가 올바르지 않습니다",
        ));
    }
    if let Some(name) = record.muse_name.as_deref() {
        sanitize_muse_name(name)?;
    }
    if let Some(prev) = record.previous_muse_name.as_deref() {
        sanitize_muse_name(prev)?;
    }
    sanitize_note(&record.note)?;
    sanitize_roots(record.roots.clone())?;
    decode_hex_digest(&record.token_hash).ok_or(crate::profile::msg(
        "无效的令牌哈希",
        "Invalid token hash",
        "トークン ハッシュが無効です",
        "토큰 해시가 올바르지 않습니다",
    ))
}

pub(crate) fn load_store(path: &Path) -> io::Result<Vec<LoadedAgentToken>> {
    if path
        .symlink_metadata()
        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    {
        return Err(io::ErrorKind::NotFound.into());
    }
    reject_reparse_ancestors(path).map_err(io::Error::other)?;
    let bytes = token::load_bytes_limited(path, MAX_STORE_BYTES)?;
    let text = String::from_utf8(bytes).map_err(|_| io::Error::other("invalid store utf8"))?;
    let store: AgentTokenStore =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(io::Error::other)?;
    if store.version != STORE_VERSION {
        return Err(io::Error::other("unsupported agent token store version"));
    }
    if store.tokens.len() > MAX_AGENT_TOKENS {
        return Err(io::Error::other("too many agent tokens"));
    }
    let mut seen_ids = BTreeSet::new();
    let mut loaded = Vec::with_capacity(store.tokens.len());
    for record in store.tokens {
        if !seen_ids.insert(record.id.clone()) {
            return Err(io::Error::other("duplicate agent token id"));
        }
        let digest = validate_token_record(&record).map_err(io::Error::other)?;
        loaded.push(LoadedAgentToken { record, digest });
    }
    Ok(loaded)
}

pub(crate) fn save_store(path: &Path, tokens: &[LoadedAgentToken]) -> io::Result<()> {
    reject_reparse_ancestors(path).map_err(io::Error::other)?;
    let store = AgentTokenStore {
        version: STORE_VERSION,
        tokens: tokens.iter().map(|item| item.record.clone()).collect(),
    };
    let bytes = serde_json::to_vec_pretty(&store).map_err(io::Error::other)?;
    token::save_bytes(path, &bytes)
}

pub(crate) fn load_legacy_token(path: &Path) -> io::Result<String> {
    if path
        .symlink_metadata()
        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    {
        return Err(io::ErrorKind::NotFound.into());
    }
    reject_reparse_ancestors(path).map_err(io::Error::other)?;
    let secret = token::load_limited(path, 64)?;
    if secret
        .strip_prefix(AGENT_TOKEN_PREFIX)
        .is_some_and(|value| {
            value.len() == 43
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
    {
        Ok(secret)
    } else {
        Err(io::Error::other("invalid Agent credential"))
    }
}

pub(crate) fn migrate_legacy_record(legacy_secret: &str) -> LoadedAgentToken {
    let (digest, hash_hex) = hash_secret(legacy_secret);
    LoadedAgentToken {
        record: AgentTokenRecord {
            id: LEGACY_DEFAULT_TOKEN_ID.to_owned(),
            muse_name: None,
            previous_muse_name: None,
            muse_name_updated_at: None,
            note: String::new(),
            token_hash: hash_hex,
            token_hint: token_hint(legacy_secret),
            enabled: true,
            scopes: AgentTokenScopes::default(),
            agent_task_inbox_mode: AgentTaskInboxMode::default(),
            agent_task_role: AgentTaskRole::default(),
            require_task_approval: false,
            roots: None,
            created_at: now_iso(),
            last_used_at: None,
            rotation_epoch: 0,
        },
        digest,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn record_for(id: &str, secret: &str) -> AgentTokenRecord {
        let (_, hash_hex) = hash_secret(secret);
        AgentTokenRecord {
            id: id.to_owned(),
            muse_name: None,
            previous_muse_name: None,
            muse_name_updated_at: None,
            note: String::new(),
            token_hash: hash_hex,
            token_hint: token_hint(secret),
            enabled: true,
            scopes: AgentTokenScopes::default(),
            agent_task_inbox_mode: AgentTaskInboxMode::default(),
            agent_task_role: AgentTaskRole::default(),
            require_task_approval: false,
            roots: None,
            created_at: now_iso(),
            last_used_at: None,
            rotation_epoch: 0,
        }
    }

    fn loaded_for(id: &str, secret: &str) -> LoadedAgentToken {
        let record = record_for(id, secret);
        let digest = decode_hex_digest(&record.token_hash).expect("record hash decodes");
        LoadedAgentToken { record, digest }
    }

    fn temp_store_path(label: &str) -> PathBuf {
        // The store must live in a dedicated directory: on Unix the
        // credential layer refuses to write into shared locations such as
        // the system temp directory itself.
        let dir = std::env::temp_dir().join(format!(
            "muse-agent-token-store-test-{}-{label}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create test store dir");
        dir.join(AGENT_TOKENS_FILE)
    }

    fn cleanup_store(path: &Path) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    fn write_store_json(path: &Path, version: u32, records: &[AgentTokenRecord]) -> io::Result<()> {
        let store = AgentTokenStore {
            version,
            tokens: records.to_vec(),
        };
        let text = serde_json::to_string(&store).expect("store serializes");
        std::fs::write(path, text)
    }

    #[test]
    fn hash_secret_matches_sha256_and_never_returns_plaintext() {
        let (digest, hex) = hash_secret("mfa_test-secret");
        assert_ne!(hex, "mfa_test-secret");
        assert_eq!(hex.len(), 64);
        assert_eq!(decode_hex_digest(&hex), Some(digest));
        // Known answer: the SHA-256 of the empty string.
        let (_, empty_hex) = hash_secret("");
        assert_eq!(
            empty_hex,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn authenticate_index_accepts_the_correct_secret() {
        let tokens = vec![
            loaded_for("tok_a", "mfa_first-secret"),
            loaded_for("tok_b", "mfa_second-secret"),
        ];
        assert_eq!(
            authenticate_index(&tokens, Some("Bearer mfa_first-secret")),
            Some(0)
        );
        assert_eq!(
            authenticate_index(&tokens, Some("Bearer mfa_second-secret")),
            Some(1)
        );
    }

    #[test]
    fn authenticate_index_rejects_wrong_disabled_and_missing_credentials() {
        let mut disabled = loaded_for("tok_off", "mfa_disabled-secret");
        disabled.record.enabled = false;
        let tokens = vec![loaded_for("tok_a", "mfa_first-secret"), disabled];
        assert_eq!(
            authenticate_index(&tokens, Some("Bearer mfa_wrong-secret")),
            None
        );
        assert_eq!(
            authenticate_index(&tokens, Some("Bearer mfa_disabled-secret")),
            None
        );
        assert_eq!(authenticate_index(&tokens, None), None);
        assert_eq!(authenticate_index(&tokens, Some("mfa_first-secret")), None);
    }

    #[test]
    fn legacy_migration_round_trips_once_and_stays_single() {
        let legacy_secret = "mfa_legacy-secret";
        let migrated = migrate_legacy_record(legacy_secret);
        assert_eq!(migrated.record.id, LEGACY_DEFAULT_TOKEN_ID);
        assert_ne!(migrated.record.token_hash, legacy_secret);
        let path = temp_store_path("migration");
        save_store(&path, std::slice::from_ref(&migrated)).expect("save migrated store");
        let first = load_store(&path).expect("first load");
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].record.id, LEGACY_DEFAULT_TOKEN_ID);
        // Loading again must not repeat the migration or duplicate the record.
        let second = load_store(&path).expect("second load");
        assert_eq!(second.len(), 1);
        assert_eq!(
            authenticate_index(&second, Some("Bearer mfa_legacy-secret")),
            Some(0)
        );
        cleanup_store(&path);
    }

    #[test]
    fn load_store_rejects_a_foreign_store_version() {
        let path = temp_store_path("version");
        write_store_json(
            &path,
            STORE_VERSION + 1,
            &[record_for("tok_a", "mfa_first-secret")],
        )
        .expect("write store");
        assert!(load_store(&path).is_err());
        cleanup_store(&path);
    }

    #[test]
    fn load_store_rejects_too_many_tokens_and_duplicate_ids() {
        let path = temp_store_path("limits");
        let many: Vec<AgentTokenRecord> = (0..=MAX_AGENT_TOKENS)
            .map(|i| record_for(&format!("tok_{i}"), "mfa_first-secret"))
            .collect();
        write_store_json(&path, STORE_VERSION, &many).expect("write store");
        assert!(load_store(&path).is_err());
        let duplicates = vec![
            record_for("tok_dup", "mfa_first-secret"),
            record_for("tok_dup", "mfa_second-secret"),
        ];
        write_store_json(&path, STORE_VERSION, &duplicates).expect("write store");
        assert!(load_store(&path).is_err());
        cleanup_store(&path);
    }

    #[test]
    fn load_store_rejects_an_oversized_store_file() {
        let path = temp_store_path("oversized");
        let mut text = String::from("{\"version\":1,\"tokens\":[]}");
        text.push_str(&" ".repeat(MAX_STORE_BYTES as usize + 1));
        std::fs::write(&path, text).expect("write oversized store");
        assert!(load_store(&path).is_err());
        cleanup_store(&path);
    }

    #[test]
    fn validate_and_decode_reject_malformed_values() {
        let valid = record_for("tok_a", "mfa_first-secret");
        assert!(validate_token_record(&valid).is_ok());
        let mut bad_hash = valid.clone();
        bad_hash.token_hash = "z".repeat(64);
        assert!(validate_token_record(&bad_hash).is_err());
        let mut empty_id = valid.clone();
        empty_id.id = String::new();
        assert!(validate_token_record(&empty_id).is_err());
        assert_eq!(decode_hex_digest("abcd"), None);
        assert_eq!(decode_hex_digest(&"g".repeat(64)), None);
        let (digest, hex) = hash_secret("mfa_first-secret");
        assert_eq!(decode_hex_digest(&hex), Some(digest));
    }
}
