//! Signed local schedules. Only the single writer owns the key and the mutable
//! rule set. The exec service owns all live grants and their two deadlines.
use super::{
    access::reject_reparse_ancestors,
    agent_tokens::decode_hex_digest,
    exec_runtime::{ExecRuntime, TimedGrantTier},
    storage, token,
};
use chrono::{Datelike, Local, TimeZone};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock, RwLock,
        atomic::{AtomicI64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

const FILE: &str = "scheduled-grants.json";
const KEY_ERROR: &str = "schedule_key_unavailable";
const STORE_ERROR: &str = "schedule_store_invalid";
const MAX_SCHEDULED_GRANTS: usize = 32;
const ACTIVATION_GRACE_SECS: i64 = 60;
const SLEEP_JUMP_THRESHOLD_SECS: i64 = 30;
const DAY: i64 = 86_400_000;
type Result<T> = std::result::Result<T, &'static str>;
type Key = [u8; 32];

fn hmac_sha256(key: &[u8], msg: &[u8]) -> Key {
    let mut block = [0u8; 64];
    if key.len() > block.len() {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let inner = Sha256::new()
        .chain_update(block.map(|b| b ^ 0x36))
        .chain_update(msg)
        .finalize();
    Sha256::new()
        .chain_update(block.map(|b| b ^ 0x5c))
        .chain_update(inner)
        .finalize()
        .into()
}

fn verify_hmac_sha256(key: &[u8], msg: &[u8], tag_hex: &str) -> bool {
    decode_hex_digest(tag_hex).is_some_and(|tag| {
        let equal = hmac_sha256(key, msg).ct_eq(&tag);
        bool::from(equal) && !tag_hex.bytes().any(|b| b.is_ascii_uppercase())
    })
}

fn hex(bytes: &Key) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(64);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn checked(path: &Path) -> Result<bool> {
    reject_reparse_ancestors(path).map_err(|_| STORE_ERROR)?;
    path.try_exists().map_err(|_| STORE_ERROR)
}

trait ScheduleKeyStore: Send + Sync {
    fn key(&self, home: &Path, mode: KeyMode) -> Result<(Key, &'static str)>;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyMode {
    Load,
    CreateIfMissing,
    Reset,
}

struct PlatformKeyStore;

// Tests exercise the platform file path and error handling, never host credentials.
#[cfg(all(test, windows))]
fn dpapi(bytes: &[u8], protect: bool) -> Result<Vec<u8>> {
    if protect {
        Ok([b"mock:".as_slice(), bytes].concat())
    } else {
        bytes
            .strip_prefix(b"mock:")
            .map(|k| k.to_vec())
            .ok_or(KEY_ERROR)
    }
}
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
fn keyring(_: &str, _: Option<&Key>) -> Option<Vec<u8>> {
    None
}

#[cfg(all(windows, not(test)))]
fn dpapi(bytes: &[u8], protect: bool) -> Result<Vec<u8>> {
    use windows_sys::Win32::{
        Foundation::{FreeLibrary, LocalFree},
        System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    };
    #[repr(C)]
    struct Blob {
        len: u32,
        data: *mut u8,
    }
    // The second parameter is an optional description (out pointer on decrypt).
    // Both calls pass NULL. No optional entropy, prompt, or machine-wide scope.
    type Crypt = unsafe extern "system" fn(
        *const Blob,
        *mut std::ffi::c_void,
        *const Blob,
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
        u32,
        *mut Blob,
    ) -> i32;
    struct Library(windows_sys::Win32::Foundation::HMODULE);
    impl Drop for Library {
        fn drop(&mut self) {
            unsafe {
                FreeLibrary(self.0);
            }
        }
    }
    let name: Vec<u16> = "crypt32.dll\0".encode_utf16().collect();
    let null = std::ptr::null_mut();
    // SAFETY: resolve only the two system exports with the DATA_BLOB ABI.
    // The input outlives the call. Copy DPAPI-owned output before LocalFree.
    unsafe {
        let handle = LoadLibraryExW(name.as_ptr(), null, LOAD_LIBRARY_SEARCH_SYSTEM32);
        if handle.is_null() {
            return Err(KEY_ERROR);
        }
        let lib = Library(handle);
        let symbol = if protect {
            c"CryptProtectData"
        } else {
            c"CryptUnprotectData"
        };
        let proc = GetProcAddress(lib.0, symbol.as_ptr().cast()).ok_or(KEY_ERROR)?;
        let crypt: Crypt = std::mem::transmute(proc);
        let input = Blob {
            len: bytes.len().try_into().map_err(|_| KEY_ERROR)?,
            data: bytes.as_ptr().cast_mut(),
        };
        let mut out = Blob {
            len: 0,
            data: std::ptr::null_mut(),
        };
        if crypt(&input, null, std::ptr::null(), null, null, 1, &mut out) == 0 || out.data.is_null()
        {
            return Err(KEY_ERROR);
        }
        let data = std::slice::from_raw_parts(out.data, out.len as usize).to_vec();
        LocalFree(out.data.cast());
        Ok(data)
    }
}

#[cfg(all(target_os = "macos", not(test)))]
fn keyring(account: &str, save: Option<&Key>) -> Option<Vec<u8>> {
    use security_framework::passwords::{get_generic_password, set_generic_password};
    const SERVICE: &str = "ai.muselink.scheduled-grants";
    match save {
        Some(key) => set_generic_password(SERVICE, account, key)
            .ok()
            .map(|_| key.to_vec()),
        None => get_generic_password(SERVICE, account).ok(),
    }
}

#[cfg(all(target_os = "linux", not(test)))]
fn keyring(account: &str, save: Option<&Key>) -> Option<Vec<u8>> {
    use std::{
        io::{Read, Write},
        os::fd::AsRawFd,
        process::{Command, Stdio},
    };
    std::env::var_os("DBUS_SESSION_BUS_ADDRESS")?;
    let mut cmd = Command::new("secret-tool");
    if save.is_some() {
        cmd.args(["store", "--label=MuseLink scheduled grants"]);
    } else {
        cmd.arg("lookup");
    }
    let mut child = cmd
        .args([
            "service",
            "ai.muselink.scheduled-grants",
            "account",
            account,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    let written = match (child.stdin.take(), save) {
        (Some(mut pipe), Some(k)) => pipe.write_all(hex(k).as_bytes()).is_ok(),
        (_, None) => true,
        _ => false,
    };
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() && written => break,
            Ok(Some(_)) => return None,
            Ok(None) if written && start.elapsed() < Duration::from_secs(2) => {
                std::thread::sleep(Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    if let Some(k) = save {
        return Some(k.to_vec());
    }
    // A descendant retaining stdout must not keep us waiting for EOF.
    let mut pipe = child.stdout.take()?;
    // SAFETY: this private read end is still owned by pipe.
    if unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
        return None;
    }
    let mut buf = [0; 128];
    let n = pipe.read(&mut buf).ok()?;
    decode_hex_digest(std::str::from_utf8(&buf[..n]).ok()?.trim()).map(|k| k.to_vec())
}

impl ScheduleKeyStore for PlatformKeyStore {
    fn key(&self, home: &Path, mode: KeyMode) -> Result<(Key, &'static str)> {
        let generate = || -> Result<Key> {
            let mut key = [0; 32];
            getrandom::getrandom(&mut key).map_err(|_| KEY_ERROR)?;
            Ok(key)
        };
        #[cfg(windows)]
        {
            let file = home.join("scheduled-grants.key.dpapi");
            let key = if checked(&file)? && mode != KeyMode::Reset {
                let cipher = token::load_bytes_limited(&file, 16384).map_err(|_| KEY_ERROR)?;
                dpapi(&cipher, false)?.try_into().map_err(|_| KEY_ERROR)?
            } else {
                if mode == KeyMode::Load {
                    return Err(KEY_ERROR);
                }
                let k = generate()?;
                storage::atomic_write(&file, &dpapi(&k, true)?).map_err(|_| KEY_ERROR)?;
                k
            };
            Ok((key, "dpapi"))
        }
        #[cfg(not(windows))]
        {
            let file = home.join("scheduled-grants.key");
            let private = checked(&file)?;
            if private && mode != KeyMode::Reset {
                let k = token::load_bytes_limited(&file, 32).map_err(|_| KEY_ERROR)?;
                return Ok((k.try_into().map_err(|_| KEY_ERROR)?, "private_file"));
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            let account = &hex(&Sha256::digest(home.as_os_str().as_encoded_bytes()).into())[..24];
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if !private
                && mode != KeyMode::Reset
                && let Some(k) = keyring(account, None)
            {
                return Ok((k.try_into().map_err(|_| KEY_ERROR)?, "keyring"));
            }
            if mode == KeyMode::Load {
                return Err(KEY_ERROR);
            }
            let k = generate()?;
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if !private && keyring(account, Some(&k)).is_some() {
                return Ok((k, "keyring"));
            }
            token::save_bytes(&file, &k).map_err(|_| KEY_ERROR)?;
            Ok((k, "private_file"))
        }
    }
}

#[cfg(test)]
#[derive(Default)]
struct TestKeyStore(std::sync::Mutex<Option<Key>>);
#[cfg(test)]
impl ScheduleKeyStore for TestKeyStore {
    fn key(&self, _: &Path, mode: KeyMode) -> Result<(Key, &'static str)> {
        let mut slot = self.0.lock().unwrap();
        if mode == KeyMode::Reset || (mode == KeyMode::CreateIfMissing && slot.is_none()) {
            let mut k = [0; 32];
            getrandom::getrandom(&mut k).map_err(|_| KEY_ERROR)?;
            *slot = Some(k);
        }
        Ok((slot.ok_or(KEY_ERROR)?, "test"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleRuleStatus {
    Enabled,
    PausedUser,
    PausedIdle,
    PausedGrantChanged,
    CompletedOnce,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SchedulePattern {
    Once {
        start_at_ms: i64,
        duration_sec: u64,
    },
    Recurring {
        weekdays: Vec<u8>,
        start_minute_of_day: u16,
        duration_sec: u64,
    },
}

fn local_date_of<Tz: chrono::TimeZone>(timestamp_ms: i64, tz: &Tz) -> Option<String> {
    Some(
        tz.timestamp_millis_opt(timestamp_ms)
            .single()?
            .date_naive()
            .format("%Y-%m-%d")
            .to_string(),
    )
}

impl SchedulePattern {
    fn duration(&self) -> u64 {
        match self {
            Self::Once { duration_sec, .. } | Self::Recurring { duration_sec, .. } => *duration_sec,
        }
    }
    fn next(&self, after: i64) -> Option<i64> {
        self.next_with_tz(after, &Local)
    }
    fn next_with_tz<Tz: chrono::TimeZone>(&self, after: i64, tz: &Tz) -> Option<i64> {
        match self {
            Self::Once { start_at_ms, .. } => (*start_at_ms > after).then_some(*start_at_ms),
            Self::Recurring {
                weekdays,
                start_minute_of_day,
                ..
            } => {
                let date = tz.timestamp_millis_opt(after).single()?.date_naive();
                // A missing local time costs at most one weekly occurrence.
                (0..=14).find_map(|offset| {
                    let day = date.checked_add_days(chrono::Days::new(offset))?;
                    if !weekdays.contains(&(day.weekday().number_from_monday() as u8)) {
                        return None;
                    }
                    let minute = u32::from(*start_minute_of_day);
                    let naive = day.and_hms_opt(minute / 60, minute % 60, 0)?;
                    let start = tz
                        .from_local_datetime(&naive)
                        .earliest()?
                        .timestamp_millis();
                    (start > after).then_some(start)
                })
            }
        }
    }
    // Across the date line a 24-hour move preserves both UTC and local HH:MM.
    // Within UTC-12..UTC+14 the other possible date is one weekday away.
    fn legacy_skip_date_is_unique(&self, start: chrono::DateTime<chrono::FixedOffset>) -> bool {
        let Self::Recurring { weekdays, .. } = self else {
            return true;
        };
        let offset = start.offset().local_minus_utc();
        let other = if offset <= -10 * 3600 {
            start.weekday().succ()
        } else if offset >= 12 * 3600 {
            start.weekday().pred()
        } else {
            return true;
        };
        !weekdays.contains(&(other.number_from_monday() as u8))
    }
    fn start_on_local_date<Tz: chrono::TimeZone>(&self, date_str: &str, tz: &Tz) -> Option<i64> {
        let Self::Recurring {
            weekdays,
            start_minute_of_day,
            ..
        } = self
        else {
            return None;
        };
        let day = chrono::NaiveDate::parse_from_str(date_str, "%Y-%m-%d").ok()?;
        if !weekdays.contains(&(day.weekday().number_from_monday() as u8)) {
            return None;
        }
        let minute = u32::from(*start_minute_of_day);
        let naive = day.and_hms_opt(minute / 60, minute % 60, 0)?;
        Some(
            tz.from_local_datetime(&naive)
                .earliest()?
                .timestamp_millis(),
        )
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduledGrantDraft {
    pub id: Option<String>,
    pub label: Option<String>,
    pub token_id: String,
    pub tier: TimedGrantTier,
    pub pattern: SchedulePattern,
    #[serde(default)]
    pub mute_pre_alert: bool,
    #[serde(default)]
    pub expected_revision: Option<u64>,
    #[serde(default)]
    pub expected_updated_at_ms: Option<i64>,
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct ConsumedOccurrence {
    start_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    local_date: Option<String>,
}

const MAX_CONSUMED_OCCURRENCES: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ScheduledGrantView {
    pub id: String,
    pub label: Option<String>,
    pub token_id: String,
    pub tier: TimedGrantTier,
    pub pattern: SchedulePattern,
    pub status: ScheduleRuleStatus,
    #[serde(default, skip_serializing_if = "is_false")]
    pub paused_remotely: bool,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub rule_revision: u64,
    #[serde(default)]
    pub skip_next_start_ms: Option<i64>,
    #[serde(default)]
    pub mute_pre_alert: bool,
    #[serde(default)]
    pub idle_windows_count: u32,
    #[serde(default)]
    pub idle_since_ms: Option<i64>,
    #[serde(default)]
    pub last_activated_at_ms: Option<i64>,
    #[serde(default)]
    pub last_skipped_reason: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    view: ScheduledGrantView,
    expected_scope_fingerprint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skip_next_local_date: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    consumed_occurrences: Vec<ConsumedOccurrence>,
}

impl Rule {
    fn has_consumed(&self, start: i64) -> bool {
        if self.view.last_activated_at_ms == Some(start) {
            return true;
        }
        let recurring_date = matches!(self.view.pattern, SchedulePattern::Recurring { .. })
            .then(|| local_date_of(start, &Local))
            .flatten()
            .filter(|d| self.view.pattern.start_on_local_date(d, &Local) == Some(start));
        self.consumed_occurrences.iter().any(|entry| {
            entry.start_at_ms == start
                || (recurring_date.is_some()
                    && entry.local_date.as_deref() == recurring_date.as_deref())
        })
    }

    fn record_consumed(&mut self, start: i64) {
        if self.has_consumed(start) {
            return;
        }
        let local_date = matches!(self.view.pattern, SchedulePattern::Recurring { .. })
            .then(|| local_date_of(start, &Local))
            .flatten()
            .filter(|d| self.view.pattern.start_on_local_date(d, &Local) == Some(start));
        self.consumed_occurrences.push(ConsumedOccurrence {
            start_at_ms: start,
            local_date,
        });
        let excess = self
            .consumed_occurrences
            .len()
            .saturating_sub(MAX_CONSUMED_OCCURRENCES);
        if excess > 0 {
            self.consumed_occurrences.drain(..excess);
        }
    }

    fn next_unconsumed(&self, after: i64) -> Option<i64> {
        let mut cursor = after;
        for _ in 0..128 {
            let candidate = self.view.pattern.next(cursor)?;
            if !self.has_consumed(candidate) {
                return Some(candidate);
            }
            cursor = candidate;
        }
        None
    }
    // An anchor identifies the chosen calendar date even when another occurrence
    // comes first. Never transfer a legacy Full skip to a different occurrence.
    fn reconcile_recurring_skip(
        &mut self,
        now: i64,
        next: Option<i64>,
        tz: &impl TimeZone,
    ) -> bool {
        let v = &mut self.view;
        let Some(skipped) = v.skip_next_start_ms else {
            return false;
        };
        let rebound = if let Some(date) = self.skip_next_local_date.as_deref() {
            v.pattern.start_on_local_date(date, tz).filter(|&s| s > now)
        } else if v.tier == TimedGrantTier::Full {
            if skipped > now
                && next == Some(skipped)
                && tz
                    .timestamp_millis_opt(skipped)
                    .single()
                    .is_some_and(|start| v.pattern.legacy_skip_date_is_unique(start.fixed_offset()))
            {
                return false;
            }
            // A future mismatch can consume tomorrow's skip today after a
            // westward move. A recently elapsed UTC start may still be ahead
            // locally (up to 26 hours between UTC-12 and UTC+14).
            if skipped > now || now.saturating_sub(skipped) <= 26 * 3_600_000 {
                v.status = ScheduleRuleStatus::PausedUser;
                v.paused_remotely = false;
                v.last_skipped_reason = Some("tz_skip_uncertain".into());
            }
            None
        } else {
            next
        };
        if rebound == Some(skipped) {
            return false;
        }
        v.skip_next_start_ms = rebound;
        self.skip_next_local_date = rebound.and_then(|start| local_date_of(start, tz));
        v.rule_revision = v.rule_revision.saturating_add(1);
        true
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct UpcomingAlert {
    pub rule_id: String,
    pub label: Option<String>,
    pub token_id: String,
    pub token_label: String,
    pub tier: TimedGrantTier,
    pub start_at_ms: i64,
    pub duration_sec: u64,
    pub starts_in_sec: u64,
    pub muted: bool,
}

#[derive(Default, Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ScheduledGrantsSnapshot {
    pub rules: Vec<ScheduledGrantView>,
    pub upcoming_alerts: Vec<UpcomingAlert>,
    pub tampered_alert: Option<String>,
    pub storage_backend: String,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct FullUsageSpan {
    rule_id: String,
    start_at_ms: i64,
    end_at_ms: i64,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ScheduleStorePayload {
    rules: Vec<Rule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    full_usage_history: Vec<FullUsageSpan>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SignedScheduleStore {
    version: u32,
    store_revision: u64,
    payload: ScheduleStorePayload,
    hmac_hex: String,
}

impl SignedScheduleStore {
    fn canonical(&self) -> Result<Vec<u8>> {
        // No maps: compact JSON field order is fixed by the v1 declarations.
        let mut bytes = b"ml-sched-v1\0".to_vec();
        bytes.extend(self.version.to_le_bytes());
        bytes.extend(self.store_revision.to_le_bytes());
        serde_json::to_writer(&mut bytes, &self.payload).map_err(|_| STORE_ERROR)?;
        Ok(bytes)
    }
}

fn validate(rules: &[Rule]) -> Result<()> {
    if rules.len() > MAX_SCHEDULED_GRANTS {
        return Err("schedule_limit");
    }
    let mut ids = HashSet::new();
    let mut owner = None;
    const WEEK: usize = 7 * 1440;
    let mut week = [false; WEEK];
    let mut full = Vec::new();
    for rule in rules {
        let v = &rule.view;
        if !ids.insert(&v.id)
            || !v.id.starts_with("sch_")
            || v.label.as_ref().is_some_and(|s| s.chars().count() > 48)
        {
            return Err("schedule_invalid_rule");
        }
        let duration = v.pattern.duration();
        let max = if v.tier == TimedGrantTier::Full {
            43200
        } else {
            86400
        };
        if !(60..=max).contains(&duration) {
            return Err("schedule_duration");
        }
        match &v.pattern {
            SchedulePattern::Recurring {
                weekdays,
                start_minute_of_day,
                ..
            } => {
                if *start_minute_of_day >= 1440
                    || weekdays.is_empty()
                    || !weekdays.iter().all(|d| (1..=7).contains(d))
                    || weekdays.windows(2).any(|p| p[0] >= p[1])
                {
                    return Err("schedule_time");
                }
            }
            SchedulePattern::Once { start_at_ms, .. } => {
                if *start_at_ms <= 0 || Local.timestamp_millis_opt(*start_at_ms).single().is_none()
                {
                    return Err("schedule_time");
                }
            }
        }
        if v.status != ScheduleRuleStatus::Enabled || v.tier != TimedGrantTier::Full {
            continue;
        }
        if owner
            .replace(&v.token_id)
            .is_some_and(|id| id != &v.token_id)
        {
            return Err("schedule_full_token_conflict");
        }
        full.push(&v.pattern);
        if let SchedulePattern::Recurring {
            weekdays,
            start_minute_of_day,
            ..
        } = &v.pattern
        {
            for day in weekdays {
                let start = usize::from(day - 1) * 1440 + usize::from(*start_minute_of_day);
                for minute in start..start + duration.div_ceil(60) as usize {
                    week[minute % WEEK] = true;
                }
            }
        }
    }
    // Every continuous run >720 also violates one of these sliding windows.
    let mut used = week[..1440].iter().filter(|b| **b).count();
    for i in 0..WEEK {
        if used > 720 {
            return Err("schedule_full_daily_limit");
        }
        used = used - usize::from(week[i]) + usize::from(week[(i + 1440) % WEEK]);
    }
    for pattern in &full {
        if let SchedulePattern::Once {
            start_at_ms,
            duration_sec,
        } = pattern
        {
            let lo = start_at_ms - DAY;
            let hi = start_at_ms + *duration_sec as i64 * 1000 + DAY;
            let mut spans = Vec::new();
            for p in &full {
                let len = p.duration() as i64 * 1000;
                let mut cursor = lo - len;
                while let Some(start) = p.next(cursor).filter(|t| *t < hi) {
                    spans.push((start.max(lo), (start + len).min(hi)));
                    cursor = start;
                }
            }
            spans.sort_unstable();
            let mut merged: Vec<(i64, i64)> = Vec::new();
            for (a, b) in spans {
                if let Some(last) = merged.last_mut().filter(|s| s.1 >= a) {
                    last.1 = last.1.max(b);
                } else {
                    merged.push((a, b));
                }
            }
            // Sliding coverage is piecewise linear. A maximum touches a left
            // endpoint at its start or a right endpoint at its end.
            for left in merged.iter().flat_map(|&(a, b)| [a, b - DAY]) {
                let total: i64 = merged
                    .iter()
                    .map(|&(a, b)| (b.min(left + DAY) - a.max(left)).max(0))
                    .sum();
                if total > DAY / 2 {
                    return Err("schedule_full_daily_limit");
                }
            }
        }
    }
    Ok(())
}

fn exceeds_full_daily_limit_spans(mut spans: Vec<(i64, i64)>) -> bool {
    spans.retain(|(a, b)| b > a);
    spans.sort_unstable();
    let mut merged: Vec<(i64, i64)> = Vec::new();
    for (a, b) in spans {
        if let Some(last) = merged.last_mut().filter(|s| s.1 >= a) {
            last.1 = last.1.max(b);
        } else {
            merged.push((a, b));
        }
    }
    // Sliding coverage is piecewise linear. A maximum touches a left
    // endpoint at its start or a right endpoint at its end.
    for left in merged.iter().flat_map(|&(a, b)| [a, b - DAY]) {
        let total: i64 = merged
            .iter()
            .map(|&(a, b)| (b.min(left + DAY) - a.max(left)).max(0))
            .sum();
        if total > DAY / 2 {
            return true;
        }
    }
    false
}

fn exceeds_full_daily_limit_for_candidate(
    history: &[FullUsageSpan],
    start_ms: i64,
    duration_sec: u64,
) -> bool {
    let duration_ms = duration_sec as i64 * 1000;
    let lo = start_ms - DAY;
    let hi = start_ms + duration_ms + DAY;
    let mut spans = vec![(start_ms, start_ms + duration_ms)];
    // Evaluate only real past/active Tier 3 usage plus this candidate window (never future plans).
    // Usage is tracked globally across tokens and persists independently of rule deletion/edits.
    for used in history {
        if used.end_at_ms > lo && used.start_at_ms < hi {
            spans.push((used.start_at_ms.max(lo), used.end_at_ms.min(hi)));
        }
    }
    exceeds_full_daily_limit_spans(spans)
}

type Anchor = Box<dyn Fn(u64) -> bool + Send>;
struct Store {
    home: PathBuf,
    keys: Arc<dyn ScheduleKeyStore>,
    key: Option<Key>,
    backend: &'static str,
    revision: u64,
    anchor: Anchor,
}
impl Store {
    fn read_envelope(path: &Path) -> Result<SignedScheduleStore> {
        let bytes = token::load_bytes_limited(path, 256 * 1024).map_err(|_| STORE_ERROR)?;
        serde_json::from_slice(&bytes).map_err(|_| STORE_ERROR)
    }
    // Do not silently replace an externally damaged or rolled-back schedule
    // during the next edit, expiry or alarm.
    fn check_current(&self) -> Result<()> {
        let path = self.home.join(FILE);
        if !checked(&path)? {
            return if self.revision == 0 {
                Ok(())
            } else {
                Err("schedule_missing")
            };
        }
        let key = self.key.as_ref().ok_or(STORE_ERROR)?;
        let file = Self::read_envelope(&path)?;
        if file.version != 1 || file.store_revision != self.revision {
            return Err("schedule_revision_changed");
        }
        if !verify_hmac_sha256(key, &file.canonical()?, &file.hmac_hex) {
            return Err("schedule_signature");
        }
        Ok(())
    }
    fn load(&mut self) -> Result<ScheduleStorePayload> {
        let path = self.home.join(FILE);
        if !checked(&path)? {
            return if self.revision == 0 {
                Ok(ScheduleStorePayload::default())
            } else {
                Err("schedule_missing")
            };
        }
        let envelope = Self::read_envelope(&path)?;
        if envelope.version != 1 || envelope.store_revision == 0 {
            return Err(STORE_ERROR);
        }
        if envelope.store_revision < self.revision {
            return Err("schedule_rollback");
        }
        let (key, backend) = self.keys.key(&self.home, KeyMode::Load)?;
        if !verify_hmac_sha256(&key, &envelope.canonical()?, &envelope.hmac_hex) {
            return Err("schedule_signature");
        }
        validate(&envelope.payload.rules)?;
        self.revision = envelope.store_revision;
        self.key = Some(key);
        self.backend = backend;
        Ok(envelope.payload)
    }
    fn save(
        &mut self,
        rules: &[Rule],
        full_usage_history: &[FullUsageSpan],
        reset: bool,
    ) -> Result<bool> {
        let path = self.home.join(FILE);
        if reset {
            checked(&path)?;
        } else {
            self.check_current()?;
        }
        let revision = self.revision.checked_add(1).ok_or(STORE_ERROR)?;
        if self.key.is_none() || reset {
            let mode = if reset {
                KeyMode::Reset
            } else {
                KeyMode::CreateIfMissing
            };
            let (key, backend) = self.keys.key(&self.home, mode)?;
            self.key = Some(key);
            self.backend = backend;
        }
        let mut envelope = SignedScheduleStore {
            version: 1,
            store_revision: revision,
            payload: ScheduleStorePayload {
                rules: rules.to_vec(),
                full_usage_history: full_usage_history.to_vec(),
            },
            hmac_hex: String::new(),
        };
        envelope.hmac_hex = hex(&hmac_sha256(
            self.key.as_ref().ok_or(KEY_ERROR)?,
            &envelope.canonical()?,
        ));
        let bytes = serde_json::to_vec(&envelope).map_err(|_| STORE_ERROR)?;
        storage::atomic_write(&path, &bytes).map_err(|_| STORE_ERROR)?;
        self.revision = revision;
        Ok((self.anchor)(revision))
    }
}

fn now_ms() -> i64 {
    Local::now().timestamp_millis()
}
type Work = Box<dyn FnOnce(&mut Engine, &ScheduledGrantRuntime) + Send>;
type AlertHook = Box<dyn Fn(&UpcomingAlert) + Send + Sync>;

pub(crate) struct ScheduledGrantRuntime {
    tx: mpsc::Sender<Work>,
    snapshot: RwLock<ScheduledGrantsSnapshot>,
    wake: Arc<tokio::sync::Notify>,
    locked_offline: std::sync::atomic::AtomicBool,
    online_since: AtomicI64,
    exec_since: AtomicI64,
    exec: Arc<ExecRuntime>,
    alert: OnceLock<AlertHook>,
}

impl ScheduledGrantRuntime {
    pub(crate) fn open(
        home: &Path,
        revision: u64,
        exec: Arc<ExecRuntime>,
        anchor: Anchor,
    ) -> Arc<Self> {
        #[cfg(not(test))]
        let keys = Arc::new(PlatformKeyStore);
        #[cfg(test)]
        let keys = Arc::new(TestKeyStore::default());
        let store = Store {
            home: home.to_owned(),
            keys,
            revision,
            anchor,
            key: None,
            backend: "unused",
        };
        let (tx, rx) = mpsc::channel::<Work>();
        let runtime = Arc::new(Self {
            tx,
            exec,
            snapshot: Default::default(),
            wake: Default::default(),
            alert: OnceLock::new(),
            locked_offline: std::sync::atomic::AtomicBool::new(false),
            online_since: AtomicI64::new(i64::MAX),
            exec_since: AtomicI64::new(now_ms()),
        });
        runtime.exec.attach_schedules(Arc::downgrade(&runtime));
        let weak = Arc::downgrade(&runtime);
        let mut engine = Engine::load(store, &runtime);
        engine.publish(&runtime, now_ms());
        std::thread::Builder::new()
            .name("schedule-writer".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    let Some(rt) = weak.upgrade() else {
                        break;
                    };
                    job(&mut engine, &rt);
                }
            })
            .expect("schedule writer");
        let weak = Arc::downgrade(&runtime);
        let wake = runtime.wake.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                let Some(rt) = weak.upgrade() else {
                    break;
                };
                let (tx, rx) = tokio::sync::oneshot::channel();
                if rt
                    .tx
                    .send(Box::new(move |engine, rt| {
                        engine.tick(rt, now_ms(), Instant::now());
                        let _ = tx.send(engine.delay(now_ms()));
                    }))
                    .is_err()
                {
                    break;
                }
                drop(rt);
                let Ok(delay) = rx.await else {
                    break;
                };
                tokio::select! {_ = wake.notified()=>{}, _ = tokio::time::sleep(delay)=>{}}
            }
        });
        runtime
    }

    pub(crate) fn attach_alert(&self, hook: AlertHook) {
        let _ = self.alert.set(hook);
        self.wake.notify_one();
    }
    pub(crate) fn snapshot(&self) -> ScheduledGrantsSnapshot {
        let mut snap = self.snapshot.read().unwrap().clone();
        let now = now_ms();
        snap.upcoming_alerts.retain_mut(|a| {
            let remaining = a.start_at_ms - now;
            if !(1..=300_000).contains(&remaining) {
                return false;
            }
            a.starts_in_sec = (remaining as u64).div_ceil(1000);
            true
        });
        snap
    }
    /// 退出或更新维护期的独占离线闩锁：一旦锁定，并发健康发布无法将调度器重新置为在线，且同步撤销全部活动预约。
    pub(crate) fn set_lifecycle_offline(&self, locked: bool) {
        self.locked_offline.store(locked, Ordering::Release);
        if locked {
            self.online_since.store(i64::MAX, Ordering::Release);
            self.exec.revoke_scheduled(None, false);
        }
        self.wake.notify_one();
    }
    pub(crate) fn connection(&self, online: bool) {
        if online {
            if self.locked_offline.load(Ordering::Acquire) {
                return;
            }
            if self
                .online_since
                .compare_exchange(i64::MAX, now_ms(), Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return;
            }
        } else {
            self.online_since.store(i64::MAX, Ordering::Release);
            self.exec.revoke_scheduled(None, false);
        }
        self.wake.notify_one();
    }
    pub(crate) fn exec_changed(&self) {
        self.exec_since.store(now_ms(), Ordering::Release);
        self.wake.notify_one();
    }
    pub(crate) fn allows(&self, start: i64) -> bool {
        !self.locked_offline.load(Ordering::Acquire)
            && self.online_since.load(Ordering::Acquire) < start
            && self.exec_since.load(Ordering::Acquire) < start
    }
    pub(crate) fn on_window_finished(&self, id: String, count: u64, started: i64) {
        let end = now_ms();
        let _ = self.tx.send(Box::new(move |engine, rt| {
            engine.finish(rt, &id, count, started, end);
        }));
    }

    async fn request<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Engine, &Self) -> Result<T> + Send + 'static,
    ) -> std::result::Result<T, String> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.tx
            .send(Box::new(move |engine, rt| {
                let result = job(engine, rt);
                engine.publish(rt, now_ms());
                rt.wake.notify_one();
                let _ = tx.send(result);
            }))
            .map_err(|_| "schedule_stopped")?;
        rx.await
            .map_err(|_| "schedule_stopped")?
            .map_err(String::from)
    }
    pub(crate) async fn upsert(
        &self,
        input: ScheduledGrantDraft,
    ) -> std::result::Result<ScheduledGrantView, String> {
        self.request(move |e, rt| e.upsert(rt, input)).await
    }
    pub(crate) async fn status(
        &self,
        id: String,
        enabled: bool,
    ) -> std::result::Result<ScheduledGrantView, String> {
        self.request(move |e, rt| e.status(rt, &id, enabled, false))
            .await
    }
    pub(crate) async fn pause_remote(
        &self,
        id: String,
    ) -> std::result::Result<ScheduledGrantView, String> {
        self.request(move |e, rt| e.status(rt, &id, false, true))
            .await
    }
    pub(crate) fn rule_tier(&self, id: &str) -> Option<TimedGrantTier> {
        self.snapshot()
            .rules
            .into_iter()
            .find(|r| r.id == id)
            .map(|r| r.tier)
    }
    pub(crate) async fn resume_user_paused(
        &self,
        id: String,
    ) -> std::result::Result<ScheduledGrantView, String> {
        self.request(move |e, rt| e.resume_user_paused(rt, &id))
            .await
    }
    pub(crate) async fn skip_next(
        &self,
        id: String,
        expected_start_at_ms: Option<i64>,
    ) -> std::result::Result<ScheduledGrantView, String> {
        self.request(move |e, rt| {
            let mut rules = e.editable()?;
            let rule = find(&mut rules, &id)?;
            let now = now_ms();
            if rule.view.status != ScheduleRuleStatus::Enabled {
                return Err("schedule_paused");
            }
            let start = rule.next_unconsumed(now).ok_or("schedule_no_future")?;
            if let Some(expected) = expected_start_at_ms
                && (expected <= now || start != expected)
            {
                return Err("schedule_window_started");
            }
            let is_recurring = matches!(rule.view.pattern, SchedulePattern::Recurring { .. });
            rule.view.skip_next_start_ms = Some(start);
            rule.skip_next_local_date =
                is_recurring.then(|| local_date_of(start, &Local)).flatten();
            rule.view.updated_at_ms = now;
            rule.view.rule_revision = rule.view.rule_revision.saturating_add(1);
            let new_rev = rule.view.rule_revision;
            let view = rule.view.clone();
            e.commit(rt, rules, false)?;
            if let Some(entry) = e.live_window_gen.get_mut(&id) {
                entry.1 = new_rev;
            }
            Ok(view)
        })
        .await
    }
    pub(crate) async fn delete(&self, id: String) -> std::result::Result<bool, String> {
        self.request(move |e, rt| {
            let mut rules = e.editable()?;
            rules.retain(|r| r.view.id != id);
            if rules.len() == e.rules.len() {
                return Ok(false);
            }
            e.live_window_gen.remove(&id);
            rt.exec.revoke_scheduled(Some(&id), false);
            e.commit(rt, rules, false)?;
            Ok(true)
        })
        .await
    }
    pub(crate) async fn reset(&self) -> std::result::Result<ScheduledGrantsSnapshot, String> {
        self.request(|e, rt| {
            e.reset(rt)?;
            e.publish(rt, now_ms());
            Ok(rt.snapshot())
        })
        .await
    }
    pub(crate) async fn emergency_stop(&self, abort: bool) -> std::result::Result<(), String> {
        self.request(move |e, rt| {
            rt.exec.revoke_scheduled(None, abort);
            let mut rules = e.editable()?;
            let mut changed = false;
            for rule in &mut rules {
                if rule.view.status == ScheduleRuleStatus::Enabled || rule.view.paused_remotely {
                    if rule.view.status == ScheduleRuleStatus::Enabled {
                        rule.view.status = ScheduleRuleStatus::PausedUser;
                    }
                    rule.view.paused_remotely = false;
                    rule.view.updated_at_ms = now_ms();
                    rule.view.rule_revision = rule.view.rule_revision.saturating_add(1);
                    e.live_window_gen.remove(&rule.view.id);
                    changed = true;
                }
            }
            if changed {
                e.commit(rt, rules, false)
            } else {
                Ok(())
            }
        })
        .await
    }
}

fn find<'a>(rules: &'a mut [Rule], id: &str) -> Result<&'a mut Rule> {
    rules
        .iter_mut()
        .find(|r| r.view.id == id)
        .ok_or("schedule_not_found")
}

struct Engine {
    store: Store,
    rules: Vec<Rule>,
    full_usage_history: Vec<FullUsageSpan>,
    live_window_gen: HashMap<String, (i64, u64)>,
    error: Option<String>,
    next: HashMap<String, i64>,
    alerted: HashSet<(String, i64)>,
    last: (Instant, i64),
    utc_offset_sec: i32,
}

impl Engine {
    fn load(mut store: Store, rt: &ScheduledGrantRuntime) -> Self {
        let floor = store.revision;
        let loaded = store.load();
        let now = now_ms();
        let mut engine = Self {
            store,
            rules: vec![],
            full_usage_history: Vec::new(),
            live_window_gen: HashMap::new(),
            error: None,
            next: HashMap::new(),
            alerted: HashSet::new(),
            last: (Instant::now(), now),
            utc_offset_sec: Local::now().offset().local_minus_utc(),
        };
        match loaded {
            Err(reason) => engine.disable(rt, reason),
            Ok(payload) => {
                let mut rules = payload.rules;
                engine.full_usage_history = payload
                    .full_usage_history
                    .into_iter()
                    .filter(|s| s.end_at_ms > now - DAY * 2 && s.end_at_ms > s.start_at_ms)
                    .collect();
                if engine.store.revision > floor && !(engine.store.anchor)(engine.store.revision) {
                    rt.exec.schedule_audit("schedule_anchor_write_failed", true);
                }
                let mut changed = false;
                for rule in &mut rules {
                    if rule.view.status != ScheduleRuleStatus::Enabled {
                        continue;
                    }
                    if let Some(skipped) = rule.view.skip_next_start_ms {
                        match &rule.view.pattern {
                            SchedulePattern::Recurring { .. } => {
                                let next = (skipped > now)
                                    .then(|| rule.view.pattern.next(now))
                                    .flatten();
                                changed |= rule.reconcile_recurring_skip(now, next, &Local);
                            }
                            SchedulePattern::Once { .. } if skipped <= now => {
                                let v = &mut rule.view;
                                v.skip_next_start_ms = None;
                                rule.skip_next_local_date = None;
                                v.rule_revision = v.rule_revision.saturating_add(1);
                                changed = true;
                            }
                            SchedulePattern::Once { .. } => {}
                        }
                    }
                    let v = &mut rule.view;
                    if matches!(v.pattern,SchedulePattern::Once{start_at_ms,..} if start_at_ms<=now)
                    {
                        v.status = ScheduleRuleStatus::CompletedOnce;
                        if v.last_activated_at_ms.is_none() {
                            v.last_skipped_reason = Some("restart".into());
                        }
                        v.rule_revision = v.rule_revision.saturating_add(1);
                        changed = true;
                    }
                }
                if changed {
                    let _ = engine.commit(rt, rules, false);
                } else {
                    engine.rules = rules;
                }
                for r in &engine.rules {
                    if r.view.status == ScheduleRuleStatus::Enabled
                        && let Some(start) = r.next_unconsumed(now)
                    {
                        engine.next.insert(r.view.id.clone(), start);
                    }
                }
            }
        }
        engine
    }
    fn disable(&mut self, rt: &ScheduledGrantRuntime, reason: &str) {
        self.rules.clear();
        self.next.clear();
        self.live_window_gen.clear();
        rt.exec.revoke_scheduled(None, false);
        rt.exec.schedule_audit(reason, true);
        let alert = crate::profile::msg(
            "预约放行已停用，请检查计划表",
            "Scheduled grants disabled. Check the schedule store.",
            "予約許可が無効です。予定表を確認してください",
            "예약 허용이 비활성화되었습니다. 일정 저장소를 확인하세요",
        );
        self.error = Some(format!("{alert} ({reason})"));
    }
    fn editable(&self) -> Result<Vec<Rule>> {
        if self.error.is_some() {
            return Err("schedule_reset_required");
        }
        Ok(self.rules.clone())
    }
    fn reset(&mut self, rt: &ScheduledGrantRuntime) -> Result<()> {
        if self.error.is_none() {
            return Err("schedule_reset_not_required");
        }
        self.full_usage_history.clear();
        self.commit(rt, vec![], true)?;
        self.error = None;
        rt.exec.schedule_audit("schedule_reset", false);
        Ok(())
    }
    fn commit(&mut self, rt: &ScheduledGrantRuntime, rules: Vec<Rule>, reset: bool) -> Result<()> {
        let now = now_ms();
        self.full_usage_history
            .retain(|s| s.end_at_ms > now - DAY * 2 && s.end_at_ms > s.start_at_ms);
        match self.store.save(&rules, &self.full_usage_history, reset) {
            Ok(false) => rt.exec.schedule_audit("schedule_anchor_write_failed", true),
            Ok(true) => {}
            Err(reason) => {
                self.disable(rt, reason);
                return Err(reason);
            }
        }
        self.rules = rules;
        self.next.retain(|id, _| {
            self.rules
                .iter()
                .any(|r| r.view.id == *id && r.view.status == ScheduleRuleStatus::Enabled)
        });
        Ok(())
    }
    fn upsert(
        &mut self,
        rt: &ScheduledGrantRuntime,
        mut input: ScheduledGrantDraft,
    ) -> Result<ScheduledGrantView> {
        let mut rules = self.editable()?;
        let now = now_ms();
        if input
            .label
            .as_ref()
            .is_some_and(|label| label.chars().count() > 48)
        {
            return Err("schedule_label_too_long");
        }
        if let SchedulePattern::Recurring { weekdays, .. } = &mut input.pattern {
            weekdays.sort_unstable();
            weekdays.dedup();
        }
        if let Some(id) = input.id {
            let existing = find(&mut rules, &id)?;
            if input.expected_revision != Some(existing.view.rule_revision) {
                return Err("schedule_conflict");
            }
            if let Some(expected_ts) = input.expected_updated_at_ms
                && existing.view.updated_at_ms != expected_ts
            {
                return Err("schedule_conflict");
            }
            let scope_or_schedule_changed = existing.view.token_id != input.token_id
                || existing.view.tier != input.tier
                || existing.view.pattern != input.pattern;
            if !scope_or_schedule_changed {
                // Metadata-only edit preserves status, scope fingerprint, skip state, idle counters,
                // and any active live window generation (only updates revision on metadata change).
                let old_rev = existing.view.rule_revision;
                let new_rev = old_rev.saturating_add(1);
                existing.view.label = input.label;
                existing.view.mute_pre_alert = input.mute_pre_alert;
                existing.view.updated_at_ms = now;
                existing.view.rule_revision = new_rev;
                let view = existing.view.clone();
                validate(&rules)?;
                self.commit(rt, rules, false)?;
                if let Some(entry) = self.live_window_gen.get_mut(&view.id)
                    && entry.1 == old_rev
                {
                    entry.1 = new_rev;
                }
                return Ok(view);
            }
            let was_enabled = existing.view.status == ScheduleRuleStatus::Enabled;
            if was_enabled {
                existing.expected_scope_fingerprint = rt
                    .exec
                    .schedule_scope(&input.token_id)
                    .ok_or("schedule_scope_unavailable")?;
            }
            let pattern_or_token_changed =
                existing.view.pattern != input.pattern || existing.view.token_id != input.token_id;
            existing.view.label = input.label;
            existing.view.token_id = input.token_id;
            existing.view.tier = input.tier;
            existing.view.pattern = input.pattern;
            existing.view.mute_pre_alert = input.mute_pre_alert;
            existing.view.updated_at_ms = now;
            existing.view.rule_revision = existing.view.rule_revision.saturating_add(1);
            if pattern_or_token_changed {
                existing.view.skip_next_start_ms = None;
                existing.skip_next_local_date = None;
                existing.consumed_occurrences.clear();
            }
            existing.view.paused_remotely = false;
            // Never implicitly re-enable paused or completed rules on edit; user must explicitly enable.
            let next_start = if was_enabled {
                Some(existing.next_unconsumed(now).ok_or("schedule_no_future")?)
            } else {
                None
            };
            let view = existing.view.clone();
            validate(&rules)?;
            // Invalidate any live-window settlement token so queued finish callbacks from the
            // old pattern/window can never settle or complete the edited rule (N-P1-01).
            self.live_window_gen.remove(&view.id);
            if was_enabled {
                rt.exec.revoke_scheduled(Some(&view.id), false);
            }
            self.commit(rt, rules, false)?;
            if let Some(start) = next_start {
                self.next.insert(view.id.clone(), start);
            } else {
                self.next.remove(&view.id);
            }
            return Ok(view);
        }

        let id = format!("sch_{}", &token::generate()[..22]);
        let expected_scope_fingerprint = rt
            .exec
            .schedule_scope(&input.token_id)
            .ok_or("schedule_scope_unavailable")?;
        let view = ScheduledGrantView {
            id,
            created_at_ms: now,
            updated_at_ms: now,
            rule_revision: 1,
            label: input.label,
            token_id: input.token_id,
            tier: input.tier,
            pattern: input.pattern,
            status: ScheduleRuleStatus::Enabled,
            paused_remotely: false,
            skip_next_start_ms: None,
            mute_pre_alert: input.mute_pre_alert,
            idle_windows_count: 0,
            idle_since_ms: None,
            last_activated_at_ms: None,
            last_skipped_reason: None,
        };
        rules.push(Rule {
            view: view.clone(),
            expected_scope_fingerprint,
            skip_next_local_date: None,
            consumed_occurrences: Vec::new(),
        });
        validate(&rules)?;
        let start = view.pattern.next(now).ok_or("schedule_no_future")?;
        self.commit(rt, rules, false)?;
        self.next.insert(view.id.clone(), start);
        Ok(view)
    }
    fn status(
        &mut self,
        rt: &ScheduledGrantRuntime,
        id: &str,
        enabled: bool,
        remote: bool,
    ) -> Result<ScheduledGrantView> {
        let mut rules = self.editable()?;
        let rule = find(&mut rules, id)?;
        let now = now_ms();
        let next_start = if enabled {
            if rule.view.status == ScheduleRuleStatus::Enabled {
                return Ok(rule.view.clone());
            }
            rule.expected_scope_fingerprint = rt
                .exec
                .schedule_scope(&rule.view.token_id)
                .ok_or("schedule_scope_unavailable")?;
            rule.view.status = ScheduleRuleStatus::Enabled;
            rule.view.paused_remotely = false;
            rule.view.idle_windows_count = 0;
            rule.view.idle_since_ms = None;
            rule.view.skip_next_start_ms = None;
            rule.skip_next_local_date = None;
            Some(rule.next_unconsumed(now).ok_or("schedule_no_future")?)
        } else {
            rt.exec.revoke_scheduled(Some(id), false);
            if rule.view.status != ScheduleRuleStatus::Enabled {
                if !remote && rule.view.paused_remotely {
                    rule.view.paused_remotely = false;
                    rule.view.updated_at_ms = now;
                    rule.view.rule_revision = rule.view.rule_revision.saturating_add(1);
                    let view = rule.view.clone();
                    self.commit(rt, rules, false)?;
                    return Ok(view);
                }
                return Ok(rule.view.clone());
            }
            rule.view.status = ScheduleRuleStatus::PausedUser;
            rule.view.paused_remotely = remote;
            self.live_window_gen.remove(id);
            None
        };
        rule.view.updated_at_ms = now;
        rule.view.rule_revision = rule.view.rule_revision.saturating_add(1);
        let view = rule.view.clone();
        if enabled {
            validate(&rules)?;
        }
        self.commit(rt, rules, false)?;
        if let Some(start) = next_start {
            self.next.insert(id.to_owned(), start);
        }
        Ok(view)
    }
    fn resume_user_paused(
        &mut self,
        rt: &ScheduledGrantRuntime,
        id: &str,
    ) -> Result<ScheduledGrantView> {
        let mut rules = self.editable()?;
        let rule = find(&mut rules, id)?;
        if rule.view.status == ScheduleRuleStatus::Enabled {
            return Ok(rule.view.clone());
        }
        if rule.view.status != ScheduleRuleStatus::PausedUser || !rule.view.paused_remotely {
            return Err("schedule_resume_requires_desktop");
        }
        let current_scope = rt
            .exec
            .schedule_scope(&rule.view.token_id)
            .ok_or("schedule_scope_unavailable")?;
        if current_scope != rule.expected_scope_fingerprint {
            return Err("schedule_scope_changed");
        }
        let now = now_ms();
        let next = rule.next_unconsumed(now).ok_or("schedule_no_future")?;
        if rule.view.skip_next_start_ms.is_some_and(|s| s <= now) {
            rule.view.skip_next_start_ms = None;
            rule.skip_next_local_date = None;
        } else if matches!(rule.view.pattern, SchedulePattern::Recurring { .. }) {
            rule.reconcile_recurring_skip(now, Some(next), &Local);
        }
        rule.view.status = ScheduleRuleStatus::Enabled;
        rule.view.paused_remotely = false;
        rule.view.updated_at_ms = now;
        rule.view.rule_revision = rule.view.rule_revision.saturating_add(1);
        let view = rule.view.clone();
        validate(&rules)?;
        self.commit(rt, rules, false)?;
        self.next.insert(id.to_owned(), next);
        rt.exec.schedule_audit("schedule_resumed_remote", false);
        Ok(view)
    }

    fn delay(&self, now: i64) -> Duration {
        let ms = self
            .next
            .values()
            .flat_map(|t| [t - now - 300_000, t - now])
            .filter(|d| *d > 0)
            .min()
            .unwrap_or(15000);
        Duration::from_millis(ms.min(15000) as u64)
    }

    fn publish(&mut self, rt: &ScheduledGrantRuntime, now: i64) {
        let mut alerts = Vec::new();
        // Keep deduplication across pause/resume and edits of the same window.
        self.alerted
            .retain(|(id, start)| *start > now && self.rules.iter().any(|r| r.view.id == *id));
        for r in &self.rules {
            let v = &r.view;
            let Some(&start) = self.next.get(&v.id) else {
                continue;
            };
            if !(1..=300_000).contains(&(start - now)) || v.skip_next_start_ms == Some(start) {
                continue;
            }
            let alert = UpcomingAlert {
                rule_id: v.id.clone(),
                label: v.label.clone(),
                token_id: v.token_id.clone(),
                token_label: rt.exec.schedule_label(&v.token_id),
                tier: v.tier,
                start_at_ms: start,
                duration_sec: v.pattern.duration(),
                starts_in_sec: ((start - now) as u64).div_ceil(1000),
                muted: v.mute_pre_alert,
            };
            if !alert.muted
                && let Some(hook) = rt.alert.get()
                && self.alerted.insert((v.id.clone(), start))
            {
                hook(&alert);
            }
            alerts.push(alert);
        }
        alerts.sort_by_key(|a| a.start_at_ms);
        let snap = ScheduledGrantsSnapshot {
            rules: self.rules.iter().map(|r| r.view.clone()).collect(),
            upcoming_alerts: alerts,
            tampered_alert: self.error.clone(),
            storage_backend: self.store.backend.into(),
        };
        let mut guard = rt.snapshot.write().unwrap();
        if *guard != snap {
            *guard = snap;
            drop(guard);
            rt.exec.bump_external_event();
        }
    }

    fn sync_utc_offset(&mut self, rt: &ScheduledGrantRuntime, now: i64, current_offset_sec: i32) {
        if self.utc_offset_sec == current_offset_sec {
            return;
        }
        self.utc_offset_sec = current_offset_sec;
        let mut rules = self.rules.clone();
        let mut changed = false;
        for r in &mut rules {
            if r.view.status != ScheduleRuleStatus::Enabled
                || !matches!(r.view.pattern, SchedulePattern::Recurring { .. })
            {
                continue;
            }
            let next = r.next_unconsumed(now);
            if r.reconcile_recurring_skip(now, next, &Local) {
                changed = true;
                r.view.updated_at_ms = now;
                if r.view.status == ScheduleRuleStatus::PausedUser {
                    self.next.remove(&r.view.id);
                    self.live_window_gen.remove(&r.view.id);
                    rt.exec.revoke_scheduled(Some(&r.view.id), false);
                    continue;
                }
                if let Some(entry) = self.live_window_gen.get_mut(&r.view.id) {
                    entry.1 = r.view.rule_revision;
                }
            }
            if let Some(start) = next {
                self.next.insert(r.view.id.clone(), start);
            } else {
                self.next.remove(&r.view.id);
            }
        }
        if changed {
            // commit disables scheduling and revokes active grants on storage failure.
            let _ = self.commit(rt, rules, false);
        }
    }

    fn tick(&mut self, rt: &ScheduledGrantRuntime, now: i64, instant: Instant) {
        let elapsed = instant.saturating_duration_since(self.last.0).as_millis() as i64;
        let jumped = (now - self.last.1 - elapsed).abs() > SLEEP_JUMP_THRESHOLD_SECS * 1000;
        self.last = (instant, now);
        self.sync_utc_offset(rt, now, Local::now().offset().local_minus_utc());
        rt.exec.prune_scheduled(instant, now);
        if !rt.exec.is_enabled() || rt.online_since.load(Ordering::Acquire) == i64::MAX {
            rt.exec.revoke_scheduled(None, false);
        }
        if self.next.values().any(|&start| start <= now) {
            if let Err(reason) = self.store.check_current() {
                self.disable(rt, reason);
                self.publish(rt, now);
                return;
            }
            let mut rules = self.rules.clone();
            self.full_usage_history
                .retain(|s| s.end_at_ms > now - DAY * 2 && s.end_at_ms > s.start_at_ms);
            struct PendingActivation {
                id: String,
                token_id: String,
                tier: TimedGrantTier,
                duration_sec: u64,
                expected_scope: String,
                start: i64,
                rev: u64,
            }
            let mut to_activate = Vec::new();
            let mut next_updates = Vec::new();
            for r in &mut rules {
                let Some(start) = self.next.get(&r.view.id).copied().filter(|s| *s <= now) else {
                    continue;
                };
                self.next.remove(&r.view.id);
                let skipped = r.view.skip_next_start_ms == Some(start);
                if r.view.skip_next_start_ms.is_some_and(|s| s <= now) {
                    r.view.skip_next_start_ms = None;
                    r.skip_next_local_date = None;
                }
                let pre_err = if jumped {
                    Some("clock_jump")
                } else if now - start > ACTIVATION_GRACE_SECS * 1000 {
                    Some("late")
                } else if !rt.allows(start) || !rt.exec.is_enabled() {
                    Some("offline")
                } else if skipped {
                    Some("skip_next")
                } else if r.has_consumed(start) {
                    Some("already_consumed")
                } else if r.view.tier == TimedGrantTier::Full
                    && exceeds_full_daily_limit_for_candidate(
                        &self.full_usage_history,
                        start,
                        r.view.pattern.duration(),
                    )
                {
                    Some("full_daily_limit")
                } else if rt.exec.schedule_scope(&r.view.token_id).as_deref()
                    != Some(r.expected_scope_fingerprint.as_str())
                {
                    Some("scope_changed")
                } else {
                    None
                };
                r.view.updated_at_ms = now;
                r.view.rule_revision = r.view.rule_revision.saturating_add(1);
                if let Some(reason) = pre_err {
                    if skipped {
                        r.record_consumed(start);
                    }
                    r.view.last_skipped_reason = Some(reason.into());
                    rt.exec
                        .schedule_audit(&format!("skipped {} {reason}", r.view.id), true);
                    if reason == "scope_changed" {
                        r.view.status = ScheduleRuleStatus::PausedGrantChanged;
                        r.view.paused_remotely = false;
                    } else if matches!(r.view.pattern, SchedulePattern::Once { .. }) {
                        r.view.status = ScheduleRuleStatus::CompletedOnce;
                        r.view.paused_remotely = false;
                    }
                } else {
                    r.record_consumed(start);
                    r.view.last_activated_at_ms = Some(start);
                    r.view.last_skipped_reason = None;
                    if r.view.tier == TimedGrantTier::Full {
                        self.full_usage_history.push(FullUsageSpan {
                            rule_id: r.view.id.clone(),
                            start_at_ms: start,
                            end_at_ms: start + r.view.pattern.duration() as i64 * 1000,
                        });
                    }
                    to_activate.push(PendingActivation {
                        id: r.view.id.clone(),
                        token_id: r.view.token_id.clone(),
                        tier: r.view.tier,
                        duration_sec: r.view.pattern.duration(),
                        expected_scope: r.expected_scope_fingerprint.clone(),
                        start,
                        rev: r.view.rule_revision,
                    });
                }
                if r.view.status == ScheduleRuleStatus::Enabled
                    && let Some(next) = r.next_unconsumed(now)
                {
                    next_updates.push((r.view.id.clone(), next));
                }
            }
            // Persist consumed occurrences & Full-tier usage BEFORE activating any live grant.
            // If persistence fails, self.commit calls self.disable and NO live grant is activated.
            if self.commit(rt, rules, false).is_ok() {
                for (id, next) in next_updates {
                    self.next.insert(id, next);
                }
                let mut post_rollback = Vec::new();
                for act in to_activate {
                    match rt.exec.activate_scheduled_grant(
                        &act.id,
                        &act.token_id,
                        act.tier,
                        act.duration_sec,
                        &act.expected_scope,
                        act.start,
                    ) {
                        Ok(()) => {
                            self.live_window_gen
                                .insert(act.id.clone(), (act.start, act.rev));
                            rt.exec
                                .schedule_audit(&format!("activated {}", act.id), false);
                        }
                        Err(reason) => {
                            post_rollback.push((act.id, act.start, reason));
                        }
                    }
                }
                if !post_rollback.is_empty() {
                    let mut rules = self.rules.clone();
                    for (id, start, reason) in post_rollback {
                        self.full_usage_history
                            .retain(|s| !(s.rule_id == id && s.start_at_ms == start));
                        if let Ok(r) = find(&mut rules, &id) {
                            r.view.last_skipped_reason = Some(reason.into());
                            r.view.updated_at_ms = now;
                            r.view.rule_revision = r.view.rule_revision.saturating_add(1);
                            rt.exec
                                .schedule_audit(&format!("skipped {} {reason}", r.view.id), true);
                            if reason == "scope_changed" {
                                r.view.status = ScheduleRuleStatus::PausedGrantChanged;
                                r.view.paused_remotely = false;
                                self.next.remove(&id);
                            } else if matches!(r.view.pattern, SchedulePattern::Once { .. }) {
                                r.view.status = ScheduleRuleStatus::CompletedOnce;
                                r.view.paused_remotely = false;
                                self.next.remove(&id);
                            }
                        }
                    }
                    let _ = self.commit(rt, rules, false);
                }
            }
        }
        self.publish(rt, now);
    }

    fn finish(&mut self, rt: &ScheduledGrantRuntime, id: &str, count: u64, started: i64, end: i64) {
        // Always reconcile real Full-tier usage end timestamp on early revoke/finish even if the
        // rule was later edited, paused, or deleted (P0-02).
        let mut usage_changed = false;
        for span in &mut self.full_usage_history {
            if span.rule_id == id && span.start_at_ms == started {
                let clamped = end.clamp(started, span.end_at_ms);
                if clamped != span.end_at_ms {
                    span.end_at_ms = clamped;
                    usage_changed = true;
                }
            }
        }
        let mut rules = self.rules.clone();
        let mut rule_changed = false;
        if let Ok(rule) = find(&mut rules, id) {
            let v = &mut rule.view;
            // Strictly match the live-window settlement token (started, rule_revision) so callbacks
            // queued from a pre-edit window can never settle or complete an edited rule (N-P1-01).
            if self.live_window_gen.get(id) == Some(&(started, v.rule_revision))
                && v.status == ScheduleRuleStatus::Enabled
                && v.last_activated_at_ms == Some(started)
            {
                self.live_window_gen.remove(id);
                if matches!(v.pattern, SchedulePattern::Once { .. }) {
                    v.status = ScheduleRuleStatus::CompletedOnce;
                    rule_changed = true;
                } else if v.tier == TimedGrantTier::Full {
                    if count > 0 {
                        v.idle_windows_count = 0;
                        v.idle_since_ms = None;
                    } else {
                        v.idle_windows_count = v.idle_windows_count.saturating_add(1);
                        let since = *v.idle_since_ms.get_or_insert(end);
                        if v.idle_windows_count >= 6 && end - since >= 14 * DAY {
                            v.status = ScheduleRuleStatus::PausedIdle;
                            rt.exec.schedule_audit(&format!("paused_idle {id}"), false);
                        }
                    }
                    rule_changed = true;
                }
                if rule_changed {
                    v.updated_at_ms = end;
                    v.rule_revision = v.rule_revision.saturating_add(1);
                }
            }
        }
        if rule_changed || usage_changed {
            let _ = self.commit(rt, rules, false);
            self.publish(rt, now_ms());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        access::{AccessPolicy, GrantScope, Operation, ScopeMode},
        access_runtime::AccessRuntime,
        agent_tokens::{AgentTokenDraft, AgentTokenScopes, AgentTokenUpdate},
        audit::Audit,
    };
    use super::*;
    use crate::profile::{ProfileKind, RuntimeProfile};
    use ScheduleRuleStatus::*;
    use TimedGrantTier::*;
    use std::fs;

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("ml-sched-{}", token::generate()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn policy(home: &Path) -> AccessPolicy {
        AccessPolicy {
            mode: ScopeMode::Folders,
            roots: [("work".into(), home.to_owned())].into(),
            read: GrantScope::Folders,
            write: GrantScope::Folders,
            search: GrantScope::Folders,
            ..Default::default()
        }
    }
    fn scopes() -> AgentTokenScopes {
        AgentTokenScopes {
            read: true,
            write: true,
            exec: true,
            search: true,
            agent_tasks: false,
        }
    }
    fn issue(access: &AccessRuntime, note: &str) -> String {
        access
            .create_agent_token(
                AgentTokenDraft {
                    note: note.into(),
                    scopes: scopes(),
                    ..Default::default()
                },
                true,
                |_| {},
            )
            .unwrap()
            .token
            .id
    }
    fn recurring(days: &[u8], minute: u16, seconds: u64) -> SchedulePattern {
        SchedulePattern::Recurring {
            weekdays: days.to_vec(),
            start_minute_of_day: minute,
            duration_sec: seconds,
        }
    }
    fn draft(id: &str, tier: TimedGrantTier, pattern: SchedulePattern) -> ScheduledGrantDraft {
        ScheduledGrantDraft {
            id: None,
            label: Some("test".into()),
            token_id: id.into(),
            tier,
            pattern,
            mute_pre_alert: false,
            expected_revision: None,
            expected_updated_at_ms: None,
        }
    }
    fn once(start: i64, seconds: u64) -> SchedulePattern {
        SchedulePattern::Once {
            start_at_ms: start,
            duration_sec: seconds,
        }
    }
    struct Fixture {
        rt: Arc<ScheduledGrantRuntime>,
        access: Arc<AccessRuntime>,
        id: String,
        audit: Arc<Audit>,
        profile: RuntimeProfile,
        _temp: Temp,
    }
    impl Fixture {
        fn new() -> Self {
            let temp = Temp::new();
            let profile = RuntimeProfile {
                kind: ProfileKind::Development,
                home: temp.0.clone(),
                onboarding_qa: false,
            };
            let (access, error) = AccessRuntime::open(&profile);
            assert!(error.is_none());
            access
                .save_and_reconcile(policy(&profile.home), true, || {})
                .unwrap();
            let id = issue(&access, "first");
            let exec = ExecRuntime::new(&profile.home, true, access.clone());
            let audit = Arc::new(Audit::new(profile.home.join("audit.log"), 1_000_000, 1).0);
            exec.attach_audit(audit.clone());
            let rt = ScheduledGrantRuntime::open(&profile.home, 0, exec, Box::new(|_| true));
            rt.connection(true);
            Self {
                rt,
                access,
                id,
                audit,
                profile,
                _temp: temp,
            }
        }
        fn store(&self, revision: u64) -> Store {
            Store {
                home: self.profile.home.clone(),
                keys: Arc::new(PlatformKeyStore),
                revision,
                key: None,
                backend: "unused",
                anchor: Box::new(|_| true),
            }
        }
        fn path(&self) -> PathBuf {
            self.profile.home.join(FILE)
        }
        fn logged(&self, reason: &str) -> bool {
            self.audit
                .recent(None, 100)
                .entries
                .iter()
                .any(|e| e.text.contains(reason))
        }
        async fn add(&self, tier: TimedGrantTier, pattern: SchedulePattern) -> ScheduledGrantView {
            self.rt
                .upsert(draft(&self.id, tier, pattern))
                .await
                .unwrap()
        }
        async fn due(&self, late: i64, drift: i64) {
            self.rt
                .request(move |e, rt| {
                    let now = now_ms();
                    let instant = Instant::now();
                    rt.online_since.store(now - 120000, Ordering::Release);
                    rt.exec_since.store(now - 120000, Ordering::Release);
                    for start in e.next.values_mut() {
                        *start = now - late;
                    }
                    e.last = (instant, now - drift);
                    e.tick(rt, now, instant);
                    Ok(())
                })
                .await
                .unwrap();
        }
        async fn flush(&self) {
            self.rt.request(|_, _| Ok(())).await.unwrap();
        }
    }

    #[test]
    fn phase2_01_rfc4231_case_2_and_3() {
        for (key, msg, tag) in [
            (
                b"Jefe".as_slice(),
                b"what do ya want for nothing?".as_slice(),
                "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
            ),
            (
                &[0xaa; 20],
                &[0xdd; 50],
                "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe",
            ),
        ] {
            assert_eq!(hex(&hmac_sha256(key, msg)), tag);
            assert!(verify_hmac_sha256(key, msg, tag));
            for i in 0..msg.len() {
                let mut changed = msg.to_vec();
                changed[i] ^= 1;
                assert!(!verify_hmac_sha256(key, &changed, tag));
            }
            assert!(!verify_hmac_sha256(key, msg, "zz"));
        }
    }

    #[test]
    fn phase2_02_injected_keys_and_platform_file_round_trip() {
        let temp = Temp::new();
        for keys in [
            &TestKeyStore::default() as &dyn ScheduleKeyStore,
            &PlatformKeyStore,
        ] {
            assert!(keys.key(&temp.0, KeyMode::Load).is_err());
            let k = keys.key(&temp.0, KeyMode::CreateIfMissing).unwrap();
            assert_eq!(k, keys.key(&temp.0, KeyMode::Load).unwrap());
            assert_ne!(k, keys.key(&temp.0, KeyMode::Reset).unwrap());
        }
        let file = temp.0.join(if cfg!(windows) {
            "scheduled-grants.key.dpapi"
        } else {
            "scheduled-grants.key"
        });
        fs::write(&file, b"broken").unwrap();
        assert!(
            PlatformKeyStore
                .key(&temp.0, KeyMode::CreateIfMissing)
                .is_err()
        );
        assert_eq!(fs::read(file).unwrap(), b"broken");
    }

    #[tokio::test]
    async fn phase2_03_tampering_damage_rollback_fail_closed() {
        let f = Fixture::new();
        let mut store = f.store(0);
        assert!(store.save(&[], &[], false).unwrap());
        let bytes = fs::read(f.path()).unwrap();
        let mut bad: SignedScheduleStore = serde_json::from_slice(&bytes).unwrap();
        bad.hmac_hex = hex(&[0; 32]);
        for (raw, min, reason) in [
            (bytes.clone(), 2, "schedule_rollback"),
            (b"{".to_vec(), 1, STORE_ERROR),
            (serde_json::to_vec(&bad).unwrap(), 1, "schedule_signature"),
        ] {
            fs::write(f.path(), &raw).unwrap();
            let e = Engine::load(f.store(min), &f.rt);
            assert!(e.rules.is_empty() && e.error.as_ref().unwrap().contains(reason));
            assert!(e.editable().is_err() && f.logged(reason));
            assert_eq!(fs::read(f.path()).unwrap(), raw);
        }
        fs::remove_file(f.path()).unwrap();
        assert!(Engine::load(f.store(1), &f.rt).error.is_some());
    }

    #[tokio::test]
    async fn phase2_04_explicit_reset_and_signed_recreation() {
        let f = Fixture::new();
        fs::write(f.path(), b"invalid").unwrap();
        let store = f.store(0);
        f.rt.request(move |e, rt| {
            *e = Engine::load(store, rt);
            Ok(())
        })
        .await
        .unwrap();
        assert!(f.rt.snapshot().tampered_alert.is_some());
        assert!(f.rt.reset().await.unwrap().tampered_alert.is_none());
        let v = f.add(Sandbox, once(now_ms() + 900000, 60)).await;
        let mut store = f.store(2);
        assert_eq!(store.load().unwrap().rules[0].view, v);
        assert!(f.rt.reset().await.is_err());
    }

    #[tokio::test]
    async fn phase2_05_scope_survives_identity_and_restart_detects_changes() {
        let f = Fixture::new();
        let v = f.add(Full, recurring(&[1], 0, 600)).await;
        let fp = f.rt.exec.schedule_scope(&f.id).unwrap();
        let update = |exec: bool| {
            f.access
                .update_agent_token_and_reconcile(
                    &f.id,
                    AgentTokenUpdate {
                        note: "new".into(),
                        scopes: AgentTokenScopes { exec, ..scopes() },
                        enabled: true,
                        ..Default::default()
                    },
                    true,
                    || {},
                )
                .unwrap()
        };
        update(true);
        assert!(f.access.update_client_identity(&f.id, "Updated").is_ok());
        let reopened = AccessRuntime::open(&f.profile).0;
        assert_eq!(reopened.exec_scope_fingerprint(&f.id), Some(fp));
        f.due(100, 0).await;
        assert_eq!(
            f.rt.exec.active_timed_grants()[0].schedule_rule_id.as_ref(),
            Some(&v.id)
        );
        f.rt.exec.revoke_scheduled(None, false);
        f.flush().await;
        for i in 0..3 {
            match i {
                0 => {
                    f.access.rotate_agent_token(&f.id, true, |_| {}).unwrap();
                }
                1 => {
                    let root = f.profile.home.join("other");
                    fs::create_dir(&root).unwrap();
                    f.access
                        .save_and_reconcile(policy(&root), true, || {})
                        .unwrap();
                }
                _ => {
                    update(false);
                }
            }
            f.due(0, 0).await;
            assert!(f.rt.exec.active_timed_grants().is_empty());
            assert_eq!(f.rt.snapshot().rules[0].status, PausedGrantChanged);
            assert!(f.logged("scope_changed"));
            assert_eq!(f.rt.status(v.id.clone(), true).await.is_ok(), i != 2);
        }
    }

    #[tokio::test]
    async fn phase2_06_daily_sandbox_multiple_tokens() {
        let f = Fixture::new();
        let p = recurring(&[7, 4, 3, 5, 2, 1, 1, 6], 0, 86400);
        let v = f.add(Sandbox, p.clone()).await;
        assert_eq!(v.pattern, recurring(&[1, 2, 3, 4, 5, 6, 7], 0, 86400));
        let other = issue(&f.access, "second");
        f.rt.upsert(draft(&other, Sandbox, p)).await.unwrap();
        f.due(0, 0).await;
        assert_eq!(f.rt.exec.active_timed_grants().len(), 2);
        f.rt.exec.revoke_scheduled(None, false);
        f.flush().await;
        assert!(
            f.rt.snapshot()
                .rules
                .iter()
                .all(|r| r.status == Enabled && r.idle_windows_count == 0)
        );
    }

    #[tokio::test]
    async fn phase2_07_full_limits_union_midnight_and_week_wrap() {
        let f = Fixture::new();
        let add = |day, minute, sec| {
            f.rt.upsert(draft(&f.id, Full, recurring(&[day], minute, sec)))
        };
        assert!(add(7, 1080, 43201).await.is_err());
        add(7, 1080, 43200).await.unwrap();
        add(1, 0, 3600).await.unwrap();
        for minute in [360, 600, 1079] {
            assert_eq!(
                add(1, minute, 60).await.unwrap_err(),
                "schedule_full_daily_limit"
            );
        }
        add(1, 1080, 43200).await.unwrap();
        assert!(add(2, 360, 61).await.is_err());
        let other = issue(&f.access, "second");
        assert_eq!(
            f.rt.upsert(draft(&other, Full, recurring(&[4], 0, 60)))
                .await
                .unwrap_err(),
            "schedule_full_token_conflict"
        );
    }

    #[tokio::test]
    async fn phase2_08_restart_never_restores_live_window() {
        use chrono::Timelike;
        let f = Fixture::new();
        let t = Local::now() - chrono::Duration::minutes(2);
        let p = recurring(
            &[t.weekday().number_from_monday() as u8],
            (t.hour() * 60 + t.minute()) as u16,
            1800,
        );
        let view = f.add(Sandbox, p.clone()).await;
        f.due(1, 0).await;
        let grant = f.rt.exec.active_timed_grants().pop().unwrap();
        let raw = fs::read_to_string(f.path()).unwrap();
        for secret in [&grant.grant_id, "grant_id", "expires_at_ms"] {
            assert!(!raw.contains(secret));
        }
        let store =
            f.rt.request(move |e, _| {
                Ok(Store {
                    keys: e.store.keys.clone(),
                    home: e.store.home.clone(),
                    revision: e.store.revision,
                    key: None,
                    backend: "unused",
                    anchor: Box::new(|_| true),
                })
            })
            .await
            .unwrap();
        f.rt.exec.revoke_scheduled(None, false);
        let engine = Engine::load(store, &f.rt);
        assert_eq!(engine.next[&view.id], p.next(now_ms()).unwrap());
        assert!(engine.next[&view.id] > now_ms() && f.rt.exec.active_timed_grants().is_empty());
    }

    #[tokio::test]
    async fn phase2_09_clock_jump_late_and_either_deadline() {
        let f = Fixture::new();
        f.add(Sandbox, recurring(&[1], 0, 600)).await;
        for (late, drift, reason) in [(0, 30001, "clock_jump"), (61000, 0, "late")] {
            f.due(late, drift).await;
            assert!(f.rt.exec.active_timed_grants().is_empty());
            assert_eq!(
                f.rt.snapshot().rules[0].last_skipped_reason.as_deref(),
                Some(reason)
            );
            assert!(f.logged(reason));
        }
        for mono in [false, true] {
            f.due(5000, 0).await;
            let g = f.rt.exec.active_timed_grants().pop().unwrap();
            assert!(g.expires_at_ms <= now_ms() as u64 + 595001);
            if mono {
                f.rt.exec
                    .prune_scheduled(Instant::now() + Duration::from_secs(601), now_ms());
            } else {
                f.rt.exec.prune_scheduled(Instant::now(), now_ms() + 601000);
            }
            assert!(f.rt.exec.active_timed_grants().is_empty());
            f.flush().await;
        }
    }

    #[tokio::test]
    async fn phase2_11_alert_mute_dedup_skip_only_once() {
        use chrono::Timelike;
        let f = Fixture::new();
        let sent = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls = sent.clone();
        f.rt.attach_alert(Box::new(move |_| {
            calls.fetch_add(1, Ordering::Relaxed);
        }));
        let t = Local::now() + chrono::Duration::minutes(4);
        let p = recurring(
            &[t.weekday().number_from_monday() as u8],
            (t.hour() * 60 + t.minute()) as u16,
            60,
        );
        let view = f.add(Sandbox, p.clone()).await;
        let mut muted = draft(&f.id, Sandbox, p);
        muted.mute_pre_alert = true;
        let muted = f.rt.upsert(muted).await.unwrap();
        f.flush().await;
        let snap = f.rt.snapshot();
        assert_eq!(snap.upcoming_alerts.len(), 2);
        assert!(
            snap.upcoming_alerts
                .iter()
                .all(|a| (1..=300).contains(&a.starts_in_sec))
        );
        assert!(snap.upcoming_alerts.iter().any(|a| a.muted));
        assert_eq!(sent.load(Ordering::Relaxed), 1);
        f.rt.delete(muted.id).await.unwrap();
        f.rt.status(view.id.clone(), false).await.unwrap();
        f.rt.status(view.id.clone(), true).await.unwrap();
        assert_eq!(sent.load(Ordering::Relaxed), 1);
        let start =
            f.rt.skip_next(view.id.clone(), None)
                .await
                .unwrap()
                .skip_next_start_ms
                .unwrap();
        assert!(f.rt.snapshot().upcoming_alerts.is_empty());
        f.rt.request(move |e, rt| {
            let instant = Instant::now();
            e.last = (instant, start);
            e.tick(rt, start, instant);
            assert!(e.next[&view.id] > start);
            Ok(())
        })
        .await
        .unwrap();
        let v = &f.rt.snapshot().rules[0];
        assert_eq!(v.status, Enabled);
        assert!(v.skip_next_start_ms.is_none());
        assert_eq!(v.last_skipped_reason.as_deref(), Some("skip_next"));
        assert!(f.rt.exec.active_timed_grants().is_empty());
    }

    #[tokio::test]
    async fn phase2_12_idle_both_thresholds_usage_and_resume() {
        let f = Fixture::new();
        let v = f.add(Full, recurring(&[2], 0, 600)).await;
        f.due(1, 0).await;
        f.rt.exec.revoke_scheduled(None, false);
        f.flush().await;
        assert_eq!(f.rt.snapshot().rules[0].idle_windows_count, 1);
        f.rt.request(|e, rt| {
            let v = &e.rules[0].view;
            let id = v.id.clone();
            let start = v.last_activated_at_ms.unwrap();
            let end = v.idle_since_ms.unwrap();
            for day in [1, 2, 3, 14] {
                let rev = e.rules[0].view.rule_revision;
                e.live_window_gen.insert(id.clone(), (start, rev));
                e.finish(rt, &id, 0, start, end + day * DAY);
            }
            assert_eq!(e.rules[0].view.status, Enabled);
            assert_eq!(e.rules[0].view.idle_windows_count, 5);
            let rev = e.rules[0].view.rule_revision;
            e.live_window_gen.insert(id.clone(), (start, rev));
            e.finish(rt, &id, 1, start, end + 15 * DAY);
            assert_eq!(e.rules[0].view.idle_windows_count, 0);
            assert!(e.rules[0].view.idle_since_ms.is_none());
            for day in 16..=21 {
                let rev = e.rules[0].view.rule_revision;
                e.live_window_gen.insert(id.clone(), (start, rev));
                e.finish(rt, &id, 0, start, end + day * DAY);
            }
            assert_eq!(e.rules[0].view.status, Enabled);
            let rev = e.rules[0].view.rule_revision;
            e.live_window_gen.insert(id.clone(), (start, rev));
            e.finish(rt, &id, 0, start, end + 30 * DAY);
            assert_eq!(e.rules[0].view.status, PausedIdle);
            Ok(())
        })
        .await
        .unwrap();
        f.access.rotate_agent_token(&f.id, true, |_| {}).unwrap();
        let restored = f.rt.status(v.id, true).await.unwrap();
        assert!(restored.idle_since_ms.is_none() && restored.idle_windows_count == 0);
        f.due(1, 0).await;
        assert_eq!(f.rt.exec.active_timed_grants().len(), 1);
        f.rt.exec.revoke_scheduled(None, false);
        f.flush().await;
    }

    #[tokio::test]
    async fn phase2_13_remote_read_redacted_and_stop_only() {
        use crate::core::{
            api::{ApiOptions, ApiState, BridgePaths},
            config::BridgeConfig,
            remote_approval::{
                APPROVAL_COOKIE_NAME, APPROVAL_CSRF_HEADER, RemoteApprovalMode,
                RemoteApprovalRuntime,
            },
            remote_approval_api::router,
        };
        use axum::{
            body::{Body, to_bytes},
            http::{Request, StatusCode, header},
        };
        use tower::ServiceExt;
        let f = Fixture::new();
        let home = &f.profile.home;
        let (remote, error) =
            RemoteApprovalRuntime::open(home, true, RemoteApprovalMode::RemotePreferred);
        assert!(error.is_none());
        remote.set_pin("246810").unwrap();
        assert!(remote.has_pin());
        let pair = remote.create_pairing_code("phone").unwrap();
        let (device, cookie) = remote
            .redeem_pairing_code(&pair.code, Some("phone"), Some("test"), |_| {})
            .unwrap();
        let (state, _rx) = ApiState::new(
            BridgeConfig::default(),
            "legacy".into(),
            BridgePaths {
                config: home.join("config.json"),
                token: home.join("token"),
                audit: home.join("remote.log"),
            },
            ApiOptions::default(),
        );
        state.attach_access(f.access.clone());
        state.attach_exec(f.rt.exec.clone());
        state.attach_remote_approval(remote.clone());
        let app = router(state);
        let v = f.add(Full, once(now_ms() + 240000, 600)).await;
        let send = |method: &str, path: &str, invalid: u8| {
            let req = Request::builder()
                .method(method)
                .uri(path)
                .header(header::HOST, "localhost")
                .header(
                    header::ORIGIN,
                    if invalid == 1 {
                        "https://elsewhere"
                    } else {
                        "https://localhost"
                    },
                )
                .header(
                    header::COOKIE,
                    if invalid == 2 {
                        String::new()
                    } else {
                        format!("{APPROVAL_COOKIE_NAME}={cookie}")
                    },
                )
                .header(
                    APPROVAL_CSRF_HEADER,
                    if invalid == 3 {
                        "invalid"
                    } else {
                        &device.csrf_token
                    },
                )
                .body(Body::from(r#"{"abort_running":true}"#))
                .unwrap();
            app.clone().oneshot(req)
        };
        for path in ["/api/state", "/api/poll"] {
            let response = send("GET", path, 0).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["scheduled_grants"][0]["id"], v.id);
            assert_eq!(body["upcoming_alerts"][0]["rule_id"], v.id);
            assert!(!body.to_string().contains("expected_scope_fingerprint"));
            assert!(!body["scheduled_grants"].to_string().contains("ml-sched-"));
        }
        let base = format!("/api/scheduled-grants/{}", v.id);
        for path in [
            "/api/scheduled-grants",
            "/api/scheduled-grants/reset",
            "/api/scheduled-grants/create",
            &base,
            &format!("{base}/edit"),
            &format!("{base}/enable"),
        ] {
            for method in ["POST", "PUT", "PATCH", "DELETE"] {
                assert_eq!(
                    send(method, path, 0).await.unwrap().status(),
                    StatusCode::NOT_FOUND
                );
            }
        }
        for method in ["PUT", "PATCH", "DELETE"] {
            assert_eq!(
                send(method, &format!("{base}/resume"), 0)
                    .await
                    .unwrap()
                    .status(),
                StatusCode::NOT_FOUND
            );
        }
        for invalid in 1..=3 {
            assert!(matches!(
                send("POST", &format!("{base}/pause"), invalid)
                    .await
                    .unwrap()
                    .status(),
                StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED
            ));
            assert!(matches!(
                send("POST", &format!("{base}/resume"), invalid)
                    .await
                    .unwrap()
                    .status(),
                StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED
            ));
        }
        for action in ["skip-next", "pause"] {
            assert_eq!(
                send("POST", &format!("{base}/{action}"), 0)
                    .await
                    .unwrap()
                    .status(),
                StatusCode::OK
            );
            if action == "skip-next" {
                assert!(f.rt.snapshot().rules[0].skip_next_start_ms.is_some());
            }
        }
        assert_eq!(f.rt.snapshot().rules[0].status, PausedUser);
        assert!(f.rt.snapshot().rules[0].paused_remotely);
        // Desktop-paused rule must NOT be remotely resumable.
        f.rt.status(v.id.clone(), true).await.unwrap();
        f.rt.status(v.id.clone(), false).await.unwrap();
        assert_eq!(f.rt.snapshot().rules[0].status, PausedUser);
        assert!(!f.rt.snapshot().rules[0].paused_remotely);
        let send_body = |method: &str, path: &str, body_str: &str| {
            let req = Request::builder()
                .method(method)
                .uri(path)
                .header(header::HOST, "localhost")
                .header(header::ORIGIN, "https://localhost")
                .header(header::COOKIE, format!("{APPROVAL_COOKIE_NAME}={cookie}"))
                .header(APPROVAL_CSRF_HEADER, &device.csrf_token)
                .body(Body::from(body_str.to_owned()))
                .unwrap();
            app.clone().oneshot(req)
        };
        let resp = send_body("POST", &format!("{base}/resume"), r#"{"pin":"246810"}"#)
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let resp_body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        assert!(String::from_utf8_lossy(&resp_body).contains("schedule_resume_requires_desktop"));
        // Re-enable on desktop, set skip-next, then pause remotely and resume remotely:
        // remote pause + resume MUST preserve any future skip_next_start_ms set before pause!
        f.rt.status(v.id.clone(), true).await.unwrap();
        let skipped_view = f.rt.skip_next(v.id.clone(), None).await.unwrap();
        let preserved_skip = skipped_view.skip_next_start_ms;
        assert!(preserved_skip.is_some());
        assert_eq!(
            send("POST", &format!("{base}/pause"), 0)
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert!(f.rt.snapshot().rules[0].paused_remotely);
        assert_eq!(
            send_body("POST", &format!("{base}/resume"), "{}")
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            send_body("POST", &format!("{base}/resume"), r#"{"pin":"000000"}"#)
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            send_body("POST", &format!("{base}/resume"), r#"{"pin":"246810"}"#)
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(f.rt.snapshot().rules[0].status, Enabled);
        assert!(!f.rt.snapshot().rules[0].paused_remotely);
        assert_eq!(f.rt.snapshot().rules[0].skip_next_start_ms, preserved_skip);
        // Clear skip via desktop re-enable path for the subsequent fire test.
        f.rt.status(v.id.clone(), false).await.unwrap();
        f.rt.status(v.id.clone(), true).await.unwrap();
        // Remote resume must reject exec_disabled (403), scope-changed while PausedUser (409),
        // and PausedGrantChanged (409), and must never overwrite scope fingerprint.
        assert_eq!(
            send("POST", &format!("{base}/pause"), 0)
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(f.rt.snapshot().rules[0].status, PausedUser);
        assert!(f.rt.snapshot().rules[0].paused_remotely);
        f.rt.exec.set_enabled(false);
        assert_eq!(
            send_body("POST", &format!("{base}/resume"), r#"{"pin":"246810"}"#)
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        f.rt.exec.set_enabled(true);
        let alt_root = f.profile.home.join("alt_scope");
        fs::create_dir(&alt_root).unwrap();
        f.access
            .save_and_reconcile(policy(&alt_root), true, || {})
            .unwrap();
        let resp = send_body("POST", &format!("{base}/resume"), r#"{"pin":"246810"}"#)
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let resp_body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        assert!(String::from_utf8_lossy(&resp_body).contains("schedule_scope_changed"));
        assert_eq!(f.rt.snapshot().rules[0].status, PausedUser);
        // Restore original scope so fingerprint matches again, then resume remotely.
        f.access
            .save_and_reconcile(policy(&f.profile.home), true, || {})
            .unwrap();
        assert_eq!(
            send_body("POST", &format!("{base}/resume"), r#"{"pin":"246810"}"#)
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(f.rt.snapshot().rules[0].status, Enabled);
        // Trigger PausedGrantChanged via token rotation, then confirm remote resume refuses it.
        f.access.rotate_agent_token(&f.id, true, |_| {}).unwrap();
        f.due(0, 0).await;
        assert_eq!(f.rt.snapshot().rules[0].status, PausedGrantChanged);
        let resp = send_body("POST", &format!("{base}/resume"), r#"{"pin":"246810"}"#)
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let resp_body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        assert!(String::from_utf8_lossy(&resp_body).contains("schedule_resume_requires_desktop"));
        // Desktop re-enables (re-binding fingerprint), then fire and test emergency-stop.
        f.rt.status(v.id.clone(), true).await.unwrap();
        f.due(0, 0).await;
        assert_eq!(f.rt.exec.active_timed_grants().len(), 1);
        assert_eq!(
            send("POST", "/api/scheduled-grants/emergency-stop", 0)
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(f.rt.snapshot().rules[0].status, PausedUser);
        assert!(!f.rt.snapshot().rules[0].paused_remotely);
        assert!(f.rt.exec.active_timed_grants().is_empty());
        // Emergency-stopped rule must NOT be remotely resumable.
        let resp = send_body("POST", &format!("{base}/resume"), r#"{"pin":"246810"}"#)
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let resp_body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        assert!(String::from_utf8_lossy(&resp_body).contains("schedule_resume_requires_desktop"));
        // Full-tier remote resume must fail closed (403 pin_not_configured) if desktop PIN is cleared.
        f.rt.status(v.id, true).await.unwrap();
        assert_eq!(
            send("POST", &format!("{base}/pause"), 0)
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        remote.clear_pin().unwrap();
        assert_eq!(
            send_body("POST", &format!("{base}/resume"), "{}")
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        // Verify local audit log recorded remote resume and failed PIN attempt.
        let audit_text = fs::read_to_string(home.join("remote.log")).unwrap();
        assert!(audit_text.contains(&format!("{base}/resume")));
        assert!(audit_text.contains("pin_failed:schedule_resume"));
        assert!(audit_text.contains("remote_web:"));
    }

    #[test]
    fn phase2_14_dev_sensitive_paths_deny_read_and_write() {
        let f = Fixture::new();
        for name in [FILE, "scheduled-grants.key", "scheduled-grants.key.dpapi"] {
            let path = f.profile.home.join(name);
            fs::write(&path, b"fixture").unwrap();
            let canonical = fs::canonicalize(&path).unwrap();
            assert!(
                f.access.is_protected_path(&canonical)
                    && f.access.is_write_protected_path(&canonical)
            );
            for op in [Operation::Read, Operation::Write] {
                assert!(f.access.resolve_agent_file(op, "work", name).is_err());
                fs::write(f.profile.home.join("ordinary"), b"test").unwrap();
                assert!(f.access.resolve_agent_file(op, "work", "ordinary").is_ok());
            }
        }
    }

    #[tokio::test]
    async fn phase2_15_once_completed_and_mixed_sliding_union() {
        use chrono::Timelike;
        let f = Fixture::new();
        let t = Local::now() + chrono::Duration::days(2);
        let start = t.timestamp_millis()
            - i64::from(t.second()) * 1000
            - i64::from(t.timestamp_subsec_millis());
        let v = f.add(Full, once(start, 43200)).await;
        assert!(
            f.rt.upsert(draft(&f.id, Full, once(start + 13 * 3600000, 60)))
                .await
                .is_err()
        );
        let before = t - chrono::Duration::hours(1);
        let p = recurring(
            &[before.weekday().number_from_monday() as u8],
            (before.hour() * 60 + before.minute()) as u16,
            3600,
        );
        assert!(f.rt.upsert(draft(&f.id, Full, p)).await.is_err());
        f.due(1, 0).await;
        f.rt.exec.expire_timed_for_test(&f.id);
        assert!(f.rt.exec.active_timed_grants().is_empty());
        f.flush().await;
        let snap = f.rt.snapshot();
        assert_eq!(snap.rules[0].id, v.id);
        assert_eq!(snap.rules[0].status, CompletedOnce);
        // Pausing an already completed one-shot rule must be idempotent and preserve CompletedOnce.
        assert_eq!(
            f.rt.status(v.id, false).await.unwrap().status,
            CompletedOnce
        );
        assert_ne!(
            crate::notifications::SCHEDULE_NOTIFICATION_ID,
            crate::notifications::AGENT_TASK_NOTIFICATION_ID
        );
    }

    #[tokio::test]
    async fn phase2_16_live_alarm_counts_admission_and_preserves_manual_full() {
        use crate::core::{
            exec_policy::{ExecMode, ExecRequest},
            exec_runtime::ApprovalActor,
        };
        let f = Fixture::new();
        let exec = &f.rt.exec;
        let alarm = f.add(Full, once(now_ms() + 1000, 120)).await;
        tokio::time::timeout(Duration::from_secs(10), async {
            while exec.active_timed_grants().is_empty() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            exec.active_timed_grants()[0].schedule_rule_id.as_ref(),
            Some(&alarm.id)
        );
        exec.revoke_scheduled(None, false);
        f.flush().await;
        assert_eq!(f.rt.snapshot().rules[0].status, CompletedOnce);
        let rule = f.add(Full, recurring(&[3], 0, 120)).await;
        f.due(0, 0).await;
        let principal = f.access.principal_by_id(&f.id).unwrap();
        let (_, job) = exec
            .submit(
                &principal,
                ExecRequest {
                    root: "work".into(),
                    mode: if cfg!(windows) {
                        ExecMode::Cmd
                    } else {
                        ExecMode::Sh
                    },
                    command: Some("echo scheduled-fixture".into()),
                    wait_ms: Some(0),
                    ..Default::default()
                },
                f.access.legacy_requests.read().unwrap(),
                "localhost",
            )
            .unwrap();
        assert!(job.approval.is_none());
        tokio::time::timeout(Duration::from_secs(15), async {
            while !exec
                .get_job_for(&f.id, &job.job_id)
                .unwrap()
                .status
                .is_terminal()
            {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            exec.views()
                .recent_execs
                .iter()
                .any(|j| j.job_id == job.job_id && j.approval_source == "timed_full")
        );
        exec.revoke_scheduled(None, false);
        f.flush().await;
        let snap = f.rt.snapshot();
        assert_eq!(snap.rules[1].id, rule.id);
        assert_eq!(snap.rules[1].idle_windows_count, 0);
        let other = issue(&f.access, "manual");
        let gv = f
            .access
            .agent_token_views(true)
            .into_iter()
            .find(|v| v.id == other)
            .unwrap()
            .grant_version;
        let expected=serde_json::from_value(serde_json::json!({"run_id":exec.run_id,"targets":{(other.clone()):{"grant_version":gv,"grant_id":null}}})).unwrap();
        let manual = exec
            .grant_timed_auto_approve_batch(
                &[other],
                Full,
                900,
                ApprovalActor::LocalDesktop,
                &expected,
            )
            .unwrap();
        f.due(0, 0).await;
        assert!(f.logged("active_grant_conflict"));
        f.rt.emergency_stop(false).await.unwrap();
        let live = exec.active_timed_grants();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].grant_id, manual[0].grant_id);
    }

    #[tokio::test]
    async fn phase2_03_anchor_failure_and_live_tampering() {
        let f = Fixture::new();
        f.rt.request(|e, _| {
            e.store.anchor = Box::new(|_| false);
            Ok(())
        })
        .await
        .unwrap();
        let v = f.add(Sandbox, recurring(&[4], 0, 60)).await;
        assert!(f.logged("schedule_anchor_write_failed"));
        f.rt.request(|e, _| {
            e.store.check_current()?;
            Ok(())
        })
        .await
        .unwrap();
        let damaged = b"corrupt";
        fs::write(f.path(), damaged).unwrap();
        f.due(0, 0).await;
        assert!(f.rt.snapshot().tampered_alert.is_some());
        assert!(f.rt.exec.active_timed_grants().is_empty());
        assert!(f.rt.status(v.id, true).await.is_err());
        assert_eq!(fs::read(f.path()).unwrap(), damaged);
    }

    #[tokio::test]
    async fn phase5_p0_01_edit_preserves_pause_skip_idle_and_rejects_stale_submit() {
        let f = Fixture::new();
        let pattern = recurring(&[1, 2, 3, 4, 5], 60, 1800);
        let created = f.add(Full, pattern.clone()).await;
        // Missing expected_revision on edit must be rejected.
        assert_eq!(
            f.rt.upsert(ScheduledGrantDraft {
                id: Some(created.id.clone()),
                label: Some("missing-rev".into()),
                token_id: f.id.clone(),
                tier: Full,
                pattern: pattern.clone(),
                mute_pre_alert: false,
                expected_revision: None,
                expected_updated_at_ms: None,
            })
            .await
            .unwrap_err(),
            "schedule_conflict"
        );
        // Skip next window on enabled rule, then edit label only -> must keep skip_next_start_ms.
        let skipped = f.rt.skip_next(created.id.clone(), None).await.unwrap();
        assert!(skipped.skip_next_start_ms.is_some());
        assert!(skipped.rule_revision > created.rule_revision);
        let renamed =
            f.rt.upsert(ScheduledGrantDraft {
                id: Some(created.id.clone()),
                label: Some("renamed-only".into()),
                token_id: f.id.clone(),
                tier: Full,
                pattern: pattern.clone(),
                mute_pre_alert: true,
                expected_revision: Some(skipped.rule_revision),
                expected_updated_at_ms: Some(skipped.updated_at_ms),
            })
            .await
            .unwrap();
        assert_eq!(renamed.status, Enabled);
        assert_eq!(renamed.skip_next_start_ms, skipped.skip_next_start_ms);
        assert_eq!(renamed.label.as_deref(), Some("renamed-only"));

        // Emergency stop from phone (even within the same millisecond, no sleep) bumps rule_revision;
        // desktop stale edit must be rejected with schedule_conflict.
        let stale_rev = renamed.rule_revision;
        let stale_ts = renamed.updated_at_ms;
        f.rt.emergency_stop(false).await.unwrap();
        let paused = f.rt.snapshot().rules[0].clone();
        assert_eq!(paused.status, PausedUser);
        assert!(paused.rule_revision > stale_rev);
        let err =
            f.rt.upsert(ScheduledGrantDraft {
                id: Some(created.id.clone()),
                label: Some("stale-edit".into()),
                token_id: f.id.clone(),
                tier: Full,
                pattern: pattern.clone(),
                mute_pre_alert: false,
                expected_revision: Some(stale_rev),
                expected_updated_at_ms: Some(stale_ts),
            })
            .await
            .unwrap_err();
        assert_eq!(err, "schedule_conflict");
        assert_eq!(f.rt.snapshot().rules[0].status, PausedUser);

        // Fresh edit on paused rule (metadata or schedule change) must stay PausedUser.
        let edited_paused =
            f.rt.upsert(ScheduledGrantDraft {
                id: Some(created.id.clone()),
                label: Some("paused-still".into()),
                token_id: f.id.clone(),
                tier: Full,
                pattern: recurring(&[1, 3, 5], 120, 1800),
                mute_pre_alert: false,
                expected_revision: Some(paused.rule_revision),
                expected_updated_at_ms: Some(paused.updated_at_ms),
            })
            .await
            .unwrap();
        assert_eq!(edited_paused.status, PausedUser);
    }

    #[tokio::test]
    async fn phase5_p0_02_dst_spring_forward_blocks_24h_full_exceed() {
        use chrono::{FixedOffset, MappedLocalTime, NaiveDate, NaiveDateTime, TimeZone};
        #[derive(Clone, Copy)]
        struct DstTz;
        impl DstTz {
            fn spring_utc() -> NaiveDateTime {
                NaiveDate::from_ymd_opt(2026, 3, 29)
                    .unwrap()
                    .and_hms_opt(2, 0, 0)
                    .unwrap()
            }
            fn fall_utc() -> NaiveDateTime {
                NaiveDate::from_ymd_opt(2026, 10, 25)
                    .unwrap()
                    .and_hms_opt(1, 0, 0)
                    .unwrap()
            }
        }
        impl TimeZone for DstTz {
            type Offset = FixedOffset;
            fn from_offset(offset: &Self::Offset) -> Self {
                let _ = offset;
                DstTz
            }
            fn offset_from_local_date(&self, local: &NaiveDate) -> MappedLocalTime<Self::Offset> {
                self.offset_from_local_datetime(&local.and_hms_opt(0, 0, 0).unwrap())
            }
            fn offset_from_local_datetime(
                &self,
                local: &NaiveDateTime,
            ) -> MappedLocalTime<Self::Offset> {
                let spring = Self::spring_utc();
                let fall_start = NaiveDate::from_ymd_opt(2026, 10, 25)
                    .unwrap()
                    .and_hms_opt(1, 0, 0)
                    .unwrap();
                let fall_end = NaiveDate::from_ymd_opt(2026, 10, 25)
                    .unwrap()
                    .and_hms_opt(2, 0, 0)
                    .unwrap();
                if *local >= spring && *local < spring + chrono::Duration::hours(1) {
                    MappedLocalTime::None
                } else if *local >= fall_start && *local < fall_end {
                    MappedLocalTime::Ambiguous(
                        FixedOffset::east_opt(3600).unwrap(),
                        FixedOffset::east_opt(0).unwrap(),
                    )
                } else if *local >= spring + chrono::Duration::hours(1) && *local < fall_start {
                    MappedLocalTime::Single(FixedOffset::east_opt(3600).unwrap())
                } else {
                    MappedLocalTime::Single(FixedOffset::east_opt(0).unwrap())
                }
            }
            fn offset_from_utc_date(&self, utc: &NaiveDate) -> Self::Offset {
                self.offset_from_utc_datetime(&utc.and_hms_opt(0, 0, 0).unwrap())
            }
            fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> Self::Offset {
                if *utc >= Self::spring_utc() && *utc < Self::fall_utc() {
                    FixedOffset::east_opt(3600).unwrap()
                } else {
                    FixedOffset::east_opt(0).unwrap()
                }
            }
        }

        let sat_start = DstTz
            .from_local_datetime(
                &NaiveDate::from_ymd_opt(2026, 3, 28)
                    .unwrap()
                    .and_hms_opt(4, 0, 0)
                    .unwrap(),
            )
            .single()
            .unwrap()
            .timestamp_millis();
        let sun_start = DstTz
            .from_local_datetime(
                &NaiveDate::from_ymd_opt(2026, 3, 29)
                    .unwrap()
                    .and_hms_opt(4, 0, 0)
                    .unwrap(),
            )
            .single()
            .unwrap()
            .timestamp_millis();
        assert_eq!(sun_start - sat_start, 23 * 3600 * 1000);

        // 1. Saturday before DST has no past usage yet -> must NOT be blocked by future Sunday!
        assert!(!exceeds_full_daily_limit_for_candidate(
            &[],
            sat_start,
            43200
        ));

        // 2. Sunday 23h later with full 12h Saturday usage -> 13h in 24h -> must block!
        let sat_full = vec![FullUsageSpan {
            rule_id: "sch_dst_test".into(),
            start_at_ms: sat_start,
            end_at_ms: sat_start + 12 * 3600 * 1000,
        }];
        assert!(exceeds_full_daily_limit_for_candidate(
            &sat_full, sun_start, 43200
        ));

        // 3. If Saturday window was revoked early after 6h, Sunday is allowed (6h + 1h <= 12h).
        let sat_early_revoked = vec![FullUsageSpan {
            rule_id: "sch_dst_test".into(),
            start_at_ms: sat_start,
            end_at_ms: sat_start + 6 * 3600 * 1000,
        }];
        assert!(!exceeds_full_daily_limit_for_candidate(
            &sat_early_revoked,
            sun_start,
            43200
        ));

        // 4. Fall-back 25h gap and non-DST 24h gap -> both allowed.
        assert!(!exceeds_full_daily_limit_for_candidate(
            &sat_full,
            sat_start + 25 * 3600 * 1000,
            43200
        ));
        assert!(!exceeds_full_daily_limit_for_candidate(
            &sat_full,
            sat_start + DAY,
            43200
        ));

        // 5. Delete rule + restart persistence: past Full usage persists in signed store
        //    so deleting a completed 12h Once rule and restarting cannot bypass 24h cap!
        let f = Fixture::new();
        let v1 = f.add(Full, once(now_ms() + 600_000, 43200)).await;
        f.due(0, 0).await;
        assert_eq!(f.rt.exec.active_timed_grants().len(), 1);
        // Simulate window completed full 12h without early revoke, then rule deleted & store reloaded.
        let v1_id = v1.id.clone();
        f.rt.request(move |e, rt| {
            e.rules.retain(|r| r.view.id != v1_id);
            e.commit(rt, e.rules.clone(), false)
        })
        .await
        .unwrap();
        let store =
            f.rt.request(|e, _| {
                Ok(Store {
                    keys: e.store.keys.clone(),
                    home: e.store.home.clone(),
                    revision: e.store.revision,
                    key: None,
                    backend: "unused",
                    anchor: Box::new(|_| true),
                })
            })
            .await
            .unwrap();
        let reloaded = Engine::load(store, &f.rt);
        assert_eq!(reloaded.full_usage_history.len(), 1);
        assert!(exceeds_full_daily_limit_for_candidate(
            &reloaded.full_usage_history,
            now_ms() + 10 * 60 * 1000,
            43200
        ));
    }

    #[tokio::test]
    async fn phase5b_n_p1_01_pre_edit_finish_callback_never_completes_edited_once() {
        let f = Fixture::new();
        let v = f
            .add(Sandbox, recurring(&[1, 2, 3, 4, 5, 6, 7], 0, 3600))
            .await;
        f.due(0, 0).await;
        let started = f.rt.snapshot().rules[0].last_activated_at_ms.unwrap();
        let cur = f.rt.snapshot().rules[0].clone();
        // Edit live recurring rule into a future Once rule -> old window is revoked,
        // queued finish callback from old window must NOT mark the new future Once CompletedOnce!
        let edited =
            f.rt.upsert(ScheduledGrantDraft {
                id: Some(v.id.clone()),
                label: Some("converted-once".into()),
                token_id: f.id.clone(),
                tier: Sandbox,
                pattern: once(now_ms() + 3_600_000, 1800),
                mute_pre_alert: false,
                expected_revision: Some(cur.rule_revision),
                expected_updated_at_ms: Some(cur.updated_at_ms),
            })
            .await
            .unwrap();
        assert_eq!(edited.status, Enabled);
        // Simulate late queued finish callback from the pre-edit window.
        let id_cb = v.id.clone();
        f.rt.request(move |e, rt| {
            e.finish(rt, &id_cb, 0, started, now_ms());
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(
            f.rt.snapshot().rules[0].status,
            Enabled,
            "stale pre-edit finish callback must not complete edited future Once rule"
        );
    }

    #[tokio::test]
    async fn phase5b_p1_10_lifecycle_offline_lock_blocks_concurrent_online_publish() {
        let f = Fixture::new();
        f.add(Sandbox, recurring(&[1, 2, 3, 4, 5, 6, 7], 0, 3600))
            .await;
        f.due(0, 0).await;
        assert_eq!(f.rt.exec.active_timed_grants().len(), 1);
        // Lock offline (simulating shutdown / suspend_for_update before hook drain).
        f.rt.set_lifecycle_offline(true);
        assert!(f.rt.exec.active_timed_grants().is_empty());
        // Concurrent health publisher tries to mark online -> must be ignored while locked.
        f.rt.connection(true);
        assert!(!f.rt.allows(now_ms() + 60_000));
        f.rt.set_lifecycle_offline(false);
        f.rt.connection(true);
        assert!(f.rt.allows(now_ms() + 60_000));
    }

    #[tokio::test]
    async fn phase5_p1_05_skip_next_expected_start_rejects_started_window() {
        let f = Fixture::new();
        let v = f
            .add(Sandbox, recurring(&[1, 2, 3, 4, 5, 6, 7], 0, 3600))
            .await;
        // Expected start already in the past must return schedule_window_started and NOT skip the next window.
        let past = now_ms() - 1000;
        let err = f.rt.skip_next(v.id.clone(), Some(past)).await.unwrap_err();
        assert_eq!(err, "schedule_window_started");
        assert!(f.rt.snapshot().rules[0].skip_next_start_ms.is_none());
        // Matching future start succeeds.
        let exact = v.pattern.next(now_ms()).unwrap();
        let skipped = f.rt.skip_next(v.id, Some(exact)).await.unwrap();
        assert_eq!(skipped.skip_next_start_ms, Some(exact));
    }

    #[tokio::test]
    async fn phase5c_skip_next_during_live_full_window_preserves_finish_idle_accounting() {
        let f = Fixture::new();
        let v = f
            .add(Full, recurring(&[1, 2, 3, 4, 5, 6, 7], 600, 3600))
            .await;
        f.due(0, 0).await;
        assert_eq!(f.rt.exec.active_timed_grants().len(), 1);
        let started = f.rt.snapshot().rules[0].last_activated_at_ms.unwrap();
        let next_start = v.pattern.next(now_ms()).unwrap();
        // Skip the next occurrence while the current Full window is still active.
        f.rt.skip_next(v.id.clone(), Some(next_start))
            .await
            .unwrap();
        // When the current live window finishes with 0 executions, idle counter MUST still advance!
        let id_cb = v.id.clone();
        f.rt.request(move |e, rt| {
            e.finish(rt, &id_cb, 0, started, started + 3_600_000);
            Ok(())
        })
        .await
        .unwrap();
        let rule =
            f.rt.snapshot()
                .rules
                .into_iter()
                .find(|r| r.id == v.id)
                .unwrap();
        assert_eq!(rule.idle_windows_count, 1);
        assert!(rule.idle_since_ms.is_some());
    }

    #[tokio::test]
    async fn phase5c_legacy_signed_store_without_rule_revision_verifies_cleanly() {
        let f = Fixture::new();
        let v = f.add(Sandbox, once(now_ms() + 600_000, 3600)).await;
        // Build a legacy signed store JSON omitting `"rule_revision"` (pre-62aca2f schema).
        let (home, keys, revision) =
            f.rt.request(|e, _| Ok((e.store.home.clone(), e.store.keys.clone(), e.store.revision)))
                .await
                .unwrap();
        let legacy_rule = Rule {
            view: ScheduledGrantView {
                rule_revision: 0,
                ..v.clone()
            },
            expected_scope_fingerprint: f.rt.exec.schedule_scope(&f.id).unwrap(),
            skip_next_local_date: None,
            consumed_occurrences: Vec::new(),
        };
        let mut signed = SignedScheduleStore {
            version: 1,
            store_revision: revision,
            payload: ScheduleStorePayload {
                rules: vec![legacy_rule],
                full_usage_history: Vec::new(),
            },
            hmac_hex: String::new(),
        };
        let canonical = signed.canonical().unwrap();
        let canonical_str = String::from_utf8_lossy(&canonical);
        assert!(
            !canonical_str.contains("rule_revision")
                && !canonical_str.contains("skip_next_local_date"),
            "zero rule_revision and empty skip_next_local_date must be omitted to keep legacy signed stores valid"
        );
        let (key, _) = keys.key(&home, KeyMode::Load).unwrap();
        signed.hmac_hex = hex(&hmac_sha256(&key, &canonical));
        std::fs::write(home.join(FILE), serde_json::to_vec_pretty(&signed).unwrap()).unwrap();

        let store = Store {
            keys,
            home,
            revision,
            key: None,
            backend: "unused",
            anchor: Box::new(|_| true),
        };
        let reloaded = Engine::load(store, &f.rt);
        assert!(
            reloaded.error.is_none(),
            "unexpected load error: {:?}",
            reloaded.error
        );
        assert_eq!(reloaded.rules.len(), 1);
        assert_eq!(reloaded.rules[0].view.id, v.id);
        assert_eq!(reloaded.rules[0].view.rule_revision, 0);
    }

    #[tokio::test]
    async fn phase5f_shifted_skip_survives_restart_and_prevents_full_activation() {
        use chrono::Timelike;
        for shift in [-3_600_000, 3_600_000] {
            let f = Fixture::new();
            let later = Local::now() + chrono::Duration::hours(6);
            let pattern = recurring(
                &[1, 2, 3, 4, 5, 6, 7],
                (later.hour() * 60 + later.minute()) as u16,
                600,
            );
            let view = f.add(Full, pattern).await;
            let skipped = f.rt.skip_next(view.id.clone(), None).await.unwrap();
            let mut store = f.store(0);
            f.rt.request(move |e, rt| {
                store.keys = e.store.keys.clone();
                let now = now_ms();
                let start = e.next[&view.id];
                // Simulate the previous zone without changing process-wide TZ.
                let old = start + shift;
                e.next.insert(view.id.clone(), old);
                let mut rules = e.rules.clone();
                rules[0].view.skip_next_start_ms = Some(old);
                e.commit(rt, rules, false)?;
                e.utc_offset_sec += (shift / 1000) as i32;
                e.tick(rt, now, Instant::now());
                let v = &e.rules[0].view;
                assert_eq!(v.skip_next_start_ms, Some(start));
                assert_eq!(v.rule_revision, skipped.rule_revision + 1);
                store.revision = e.store.revision;
                let mut loaded = Engine::load(store, rt);
                assert!(loaded.error.is_none());
                assert_eq!(loaded.rules[0].view.skip_next_start_ms, Some(start));
                assert_eq!(loaded.store.revision, e.store.revision);
                let instant = Instant::now();
                loaded.last = (instant, start);
                loaded.tick(rt, start, instant);
                let v = &loaded.rules[0].view;
                assert_eq!(v.last_skipped_reason.as_deref(), Some("skip_next"));
                assert_eq!(v.skip_next_start_ms, None);
                assert_eq!(v.last_activated_at_ms, None);
                assert!(loaded.next[&view.id] > start);
                assert!(rt.exec.active_timed_grants().is_empty());
                *e = loaded;
                Ok(())
            })
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn phase5f_offline_shift_rebinds_skip_but_does_not_repeat_consumed_skip() {
        use chrono::Timelike;
        let f = Fixture::new();
        let later = Local::now() + chrono::Duration::minutes(30);
        let view = f
            .add(
                Full,
                recurring(
                    &[1, 2, 3, 4, 5, 6, 7],
                    (later.hour() * 60 + later.minute()) as u16,
                    600,
                ),
            )
            .await;
        let skipped = f.rt.skip_next(view.id.clone(), None).await.unwrap();
        let next = skipped.skip_next_start_ms.unwrap();
        let target_date = local_date_of(next, &Local).unwrap();
        let yesterday_date = local_date_of(next - DAY, &Local).unwrap();

        // Both early and late updated_at_ms on the prior day (including the P1-01 westward
        // offline shift case where updated_at_ms falls before the rule's local HH:MM in the
        // new zone) must preserve the skipped local date, skip the Full window at due time,
        // and resume normally on the next occurrence.
        for updated_offset in [DAY - 1_800_000, DAY + 1_800_000] {
            let mut store = f.store(0);
            let id = view.id.clone();
            let target_date = target_date.clone();
            f.rt.request(move |e, rt| {
                let mut rules = e.rules.clone();
                rules[0].view.skip_next_start_ms = Some(next - 3_600_000);
                rules[0].view.updated_at_ms = next - updated_offset;
                rules[0].view.last_activated_at_ms = None;
                rules[0].skip_next_local_date = Some(target_date);
                rules[0].consumed_occurrences.clear();
                e.commit(rt, rules, false)?;
                store.keys = e.store.keys.clone();
                let mut loaded = Engine::load(store, rt);
                assert!(loaded.error.is_none());
                assert_eq!(loaded.next[&id], next);
                assert_eq!(loaded.rules[0].view.skip_next_start_ms, Some(next));
                // Fire at the skipped target minute: must skip and never activate Full.
                let instant = Instant::now();
                loaded.last = (instant, next);
                loaded.tick(rt, next, instant);
                assert!(rt.exec.active_timed_grants().is_empty());
                assert_eq!(
                    loaded.rules[0].view.last_skipped_reason.as_deref(),
                    Some("skip_next")
                );
                assert_eq!(loaded.rules[0].view.skip_next_start_ms, None);
                assert_eq!(loaded.rules[0].skip_next_local_date, None);
                // The next occurrence (next day) must be scheduled without skip and activate cleanly when due.
                let following = loaded.next[&id];
                assert!(following > next);
                let resume_at = now_ms();
                loaded.next.insert(id.clone(), resume_at);
                loaded.last = (instant, resume_at);
                loaded.tick(rt, resume_at, instant);
                assert_eq!(rt.exec.active_timed_grants().len(), 1);
                assert_eq!(loaded.rules[0].view.last_skipped_reason, None);
                rt.exec.revoke_scheduled(None, false);
                *e = loaded;
                Ok(())
            })
            .await
            .unwrap();
        }

        // An already-past skipped local date (yesterday) must be cleared without skipping today.
        let mut store = f.store(0);
        let id = view.id.clone();
        f.rt.request(move |e, rt| {
            let mut rules = e.rules.clone();
            rules[0].view.skip_next_start_ms = Some(next - DAY);
            rules[0].view.last_activated_at_ms = None;
            rules[0].skip_next_local_date = Some(yesterday_date);
            rules[0].consumed_occurrences.clear();
            e.commit(rt, rules, false)?;
            store.keys = e.store.keys.clone();
            *e = Engine::load(store, rt);
            assert!(e.error.is_none());
            assert_eq!(e.next[&id], next);
            assert_eq!(e.rules[0].view.skip_next_start_ms, None);
            assert_eq!(e.rules[0].skip_next_local_date, None);
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn phase5g_legacy_ambiguous_full_skip_fails_closed_on_reload() {
        use chrono::Timelike;
        let f = Fixture::new();
        let later = Local::now() + chrono::Duration::minutes(30);
        let view = f
            .add(
                Full,
                recurring(
                    &[1, 2, 3, 4, 5, 6, 7],
                    (later.hour() * 60 + later.minute()) as u16,
                    600,
                ),
            )
            .await;
        let mut store = f.store(0);
        let id = view.id.clone();
        f.rt.request(move |e, rt| {
            let mut rules = e.rules.clone();
            // Simulate a legacy signed Full rule without skip_next_local_date whose UTC skip
            // fell 1 hour behind now (ambiguous offline westward shift vs elapsed window).
            rules[0].view.skip_next_start_ms = Some(now_ms() - 3_600_000);
            rules[0].skip_next_local_date = None;
            e.commit(rt, rules, false)?;
            store.keys = e.store.keys.clone();
            *e = Engine::load(store, rt);
            assert!(e.error.is_none());
            assert_eq!(e.rules[0].view.status, ScheduleRuleStatus::PausedUser);
            assert_eq!(e.rules[0].view.skip_next_start_ms, None);
            assert_eq!(
                e.rules[0].view.last_skipped_reason.as_deref(),
                Some("tz_skip_uncertain")
            );
            assert!(!e.next.contains_key(&id));
            assert!(rt.exec.active_timed_grants().is_empty());
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn phase5g_legacy_full_skip_boundaries_and_controls() {
        let f = Fixture::new();
        f.add(Full, recurring(&[1, 2, 3, 4, 5, 6, 7], 600, 600))
            .await;
        f.rt.request(|e, _| {
            let base = &e.rules[0];
            let now = now_ms();
            let next = base.view.pattern.next_with_tz(now, &chrono::Utc).unwrap();
            let limit = 26 * 3_600_000;
            for (skip, paused) in [
                (next, false),
                (next - 1, true),
                (next + 1, true),
                (now, true),
                (now - limit, true),
                (now - limit - 1, false),
            ] {
                let mut r = base.clone();
                r.view.skip_next_start_ms = Some(skip);
                let changed = r.reconcile_recurring_skip(now, Some(next), &chrono::Utc);
                assert_eq!(changed, skip != next);
                assert_eq!(r.view.status == PausedUser, paused);
                assert_eq!(r.view.skip_next_start_ms, (skip == next).then_some(next));
                assert_eq!(
                    r.view.rule_revision,
                    base.view.rule_revision + u64::from(changed)
                );
                assert!(!r.reconcile_recurring_skip(now, Some(next), &chrono::Utc));
            }
            let next = base.view.pattern.next(now).unwrap();
            let mut sandbox = base.clone();
            sandbox.view.tier = Sandbox;
            sandbox.view.skip_next_start_ms = Some(next + 1);
            assert!(sandbox.reconcile_recurring_skip(now, Some(next), &Local));
            assert_eq!(sandbox.view.status, Enabled);
            assert_eq!(sandbox.view.skip_next_start_ms, Some(next));
            let mut anchored = base.clone();
            let tomorrow = anchored.view.pattern.next(next).unwrap();
            anchored.skip_next_local_date = local_date_of(tomorrow, &Local);
            anchored.view.skip_next_start_ms = Some(tomorrow - 3_600_000);
            assert!(anchored.reconcile_recurring_skip(now, Some(next), &Local));
            assert_eq!(anchored.view.status, Enabled);
            assert_eq!(anchored.view.skip_next_start_ms, Some(tomorrow));
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn phase5g_legacy_full_equal_instant_across_date_line_is_ambiguous() {
        let f = Fixture::new();
        f.add(Full, recurring(&[1, 2, 3, 4, 5, 6, 7], 600, 600))
            .await;
        f.rt.request(|e, _| {
            for east_hours in [12, 13, 14] {
                let east = chrono::FixedOffset::east_opt(east_hours * 3600).unwrap();
                let west = chrono::FixedOffset::west_opt((24 - east_hours) * 3600).unwrap();
                let skip = east
                    .with_ymd_and_hms(2026, 12, 30, 10, 0, 0)
                    .unwrap()
                    .timestamp_millis();
                let now = skip - 600_000;
                let mut legacy = e.rules[0].clone();
                legacy.view.skip_next_start_ms = Some(skip);
                for tz in [east, west] {
                    let mut r = legacy.clone();
                    let next = r.view.pattern.next_with_tz(now, &tz);
                    assert_eq!(next, Some(skip));
                    assert!(r.reconcile_recurring_skip(now, next, &tz));
                    assert_eq!(r.view.status, PausedUser);
                    assert_eq!(r.view.skip_next_start_ms, None);
                }
                // The same instant is Tuesday in the west and Wednesday in the east.
                // A Tuesday-only rule cannot refer to Wednesday.
                let mut weekly = legacy.clone();
                weekly.view.pattern = recurring(&[2], 600, 600);
                let next = weekly.view.pattern.next_with_tz(now, &west);
                assert_eq!(next, Some(skip));
                assert!(!weekly.reconcile_recurring_skip(now, next, &west));
                assert_eq!(weekly.view.status, Enabled);
                let mut anchored = legacy;
                anchored.skip_next_local_date = local_date_of(skip, &east);
                assert!(anchored.reconcile_recurring_skip(now, Some(skip), &west));
                assert_eq!(anchored.view.status, Enabled);
                assert_eq!(anchored.view.skip_next_start_ms, Some(skip + DAY));
            }
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn phase5g_legacy_full_early_westward_restart_never_consumes_tomorrows_skip() {
        use chrono::Timelike;
        let f = Fixture::new();
        let later = Local::now() + chrono::Duration::minutes(30);
        let rule = f
            .add(
                Full,
                recurring(
                    &[1, 2, 3, 4, 5, 6, 7],
                    (later.hour() * 60 + later.minute()) as u16,
                    600,
                ),
            )
            .await;
        let mut first = f.store(0);
        let mut second = f.store(0);
        f.rt.request(move |e, rt| {
            let today = e.next[&rule.id];
            let tomorrow = rule.pattern.next(today).unwrap();
            // In the previous zone today's HH:MM has passed. After moving west
            // it is still ahead, but the user selected tomorrow's occurrence.
            let old_zone = chrono::FixedOffset::east_opt(
                Local
                    .timestamp_millis_opt(today)
                    .single()
                    .unwrap()
                    .offset()
                    .local_minus_utc()
                    + 3600,
            )
            .unwrap();
            let mut rules = e.rules.clone();
            let v = &mut rules[0].view;
            v.updated_at_ms = today - 3_000_000;
            v.created_at_ms = v.updated_at_ms - 1;
            v.skip_next_start_ms = v.pattern.next_with_tz(v.updated_at_ms, &old_zone);
            let old = v.skip_next_start_ms.unwrap();
            assert!(old > today);
            assert_eq!(
                local_date_of(old, &old_zone),
                local_date_of(tomorrow, &Local)
            );
            e.commit(rt, rules, false)?;
            first.keys = e.store.keys.clone();
            second.keys = e.store.keys.clone();
            *e = Engine::load(first, rt);
            assert!(e.error.is_none());
            assert_eq!(e.rules[0].view.status, PausedUser);
            assert_eq!(
                e.rules[0].view.last_skipped_reason.as_deref(),
                Some("tz_skip_uncertain")
            );
            assert!(!e.next.contains_key(&rule.id));
            let instant = Instant::now();
            e.last = (instant, today);
            e.tick(rt, today, instant);
            *e = Engine::load(second, rt);
            assert!(e.error.is_none());
            assert_eq!(e.rules[0].view.status, PausedUser);
            assert!(!e.next.contains_key(&rule.id));
            e.last = (instant, tomorrow);
            e.tick(rt, tomorrow, instant);
            assert!(rt.exec.active_timed_grants().is_empty());
            assert_eq!(e.rules[0].view.last_activated_at_ms, None);
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn phase5g_legacy_full_live_shift_pauses_and_drains_active_window() {
        let f = Fixture::new();
        let view = f
            .add(Full, recurring(&[1, 2, 3, 4, 5, 6, 7], 600, 600))
            .await;
        f.due(0, 0).await;
        assert_eq!(f.rt.exec.active_timed_grants().len(), 1);
        let id = view.id.clone();
        f.rt.request(move |e, rt| {
            let mut rules = e.rules.clone();
            rules[0].view.skip_next_start_ms = Some(e.next[&id] + 3_600_000);
            e.commit(rt, rules, false)?;
            e.utc_offset_sec += 3600;
            e.tick(rt, now_ms(), Instant::now());
            assert_eq!(e.rules[0].view.status, PausedUser);
            assert!(!e.next.contains_key(&id));
            assert!(!e.live_window_gen.contains_key(&id));
            assert!(rt.exec.active_timed_grants().is_empty());
            Ok(())
        })
        .await
        .unwrap();
        f.flush().await;
        assert_eq!(f.rt.snapshot().rules[0].status, PausedUser);
        let resumed = f.rt.status(view.id, true).await.unwrap();
        assert_eq!(resumed.status, Enabled);
        assert_eq!(resumed.skip_next_start_ms, None);
    }

    #[tokio::test]
    async fn phase5f_offset_change_rebinds_live_generation_and_fails_closed_on_store_error() {
        let f = Fixture::new();
        let view = f
            .add(Full, recurring(&[1, 2, 3, 4, 5, 6, 7], 600, 600))
            .await;
        f.due(0, 0).await;
        assert_eq!(f.rt.exec.active_timed_grants().len(), 1);
        f.rt.skip_next(view.id.clone(), None).await.unwrap();
        f.rt.request(move |e, rt| {
            for corrupt in [false, true] {
                let shifted = e.next[&view.id] + 3_600_000;
                e.rules[0].view.skip_next_start_ms = Some(shifted);
                e.next.insert(view.id.clone(), shifted);
                if corrupt {
                    fs::write(e.store.home.join(FILE), b"bad").unwrap();
                }
                e.utc_offset_sec += 3600;
                e.tick(rt, now_ms(), Instant::now());
                if !corrupt {
                    assert_eq!(e.live_window_gen[&view.id].1, e.rules[0].view.rule_revision);
                    assert_eq!(rt.exec.active_timed_grants().len(), 1);
                }
            }
            assert!(e.error.is_some());
            assert!(e.next.is_empty());
            assert!(rt.exec.active_timed_grants().is_empty());
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn runtime_utc_offset_change_recomputes_enabled_recurring_next() {
        let f = Fixture::new();
        let rec = f
            .add(Sandbox, recurring(&[1, 2, 3, 4, 5, 6, 7], 600, 1800))
            .await;
        let one = f.add(Sandbox, once(now_ms() + 7_200_000, 1800)).await;
        let rec_id = rec.id.clone();
        let one_id = one.id.clone();
        f.rt.request(move |e, rt| {
            let now = now_ms();
            let one_before = *e.next.get(&one_id).unwrap();
            e.next.insert(rec_id.clone(), 0);
            let shifted = e.utc_offset_sec.wrapping_add(3600);
            e.sync_utc_offset(rt, now, shifted);
            assert_eq!(e.utc_offset_sec, shifted);
            assert_eq!(e.next.get(&rec_id).copied(), rec.pattern.next(now));
            assert_eq!(e.next.get(&one_id).copied(), Some(one_before));
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn v080_audit_04_clock_rollback_restart_dedups_activation_and_skip() {
        let f = Fixture::new();
        let rec = f
            .add(Full, recurring(&[1, 2, 3, 4, 5, 6, 7], 540, 3600))
            .await;
        let skip_rule = f
            .add(Sandbox, recurring(&[1, 2, 3, 4, 5, 6, 7], 600, 3600))
            .await;
        let rec_id = rec.id.clone();
        let skip_id = skip_rule.id.clone();
        let (rec_start, skip_start, store) =
            f.rt.request(move |e, rt| {
                let rec_start = e.next[&rec_id];
                let skip_start = e.next[&skip_id];
                // Consume skip on skip_rule, and activate rec at its exact scheduled start.
                e.rules
                    .iter_mut()
                    .find(|r| r.view.id == skip_id)
                    .unwrap()
                    .view
                    .skip_next_start_ms = Some(skip_start);
                rt.online_since
                    .store(rec_start.min(skip_start) - 120_000, Ordering::Release);
                rt.exec_since
                    .store(rec_start.min(skip_start) - 120_000, Ordering::Release);
                let inst = Instant::now();
                e.last = (inst, rec_start);
                e.tick(rt, rec_start, inst);
                e.last = (inst, skip_start);
                e.tick(rt, skip_start, inst);
                assert_eq!(
                    e.rules
                        .iter()
                        .find(|r| r.view.id == rec_id)
                        .unwrap()
                        .view
                        .last_activated_at_ms,
                    Some(rec_start)
                );
                assert_eq!(
                    e.rules
                        .iter()
                        .find(|r| r.view.id == skip_id)
                        .unwrap()
                        .view
                        .last_skipped_reason
                        .as_deref(),
                    Some("skip_next")
                );
                Ok((
                    rec_start,
                    skip_start,
                    Store {
                        keys: e.store.keys.clone(),
                        home: e.store.home.clone(),
                        revision: e.store.revision,
                        key: None,
                        backend: "unused",
                        anchor: Box::new(|_| true),
                    },
                ))
            })
            .await
            .unwrap();
        // Simulate clock rollback before rec_start / skip_start and reload from signed store:
        // neither occurrence may be scheduled again.
        let reloaded = Engine::load(store, &f.rt);
        let rolled_back_rec = reloaded.rules.iter().find(|r| r.view.id == rec.id).unwrap();
        let rolled_back_skip = reloaded
            .rules
            .iter()
            .find(|r| r.view.id == skip_rule.id)
            .unwrap();
        assert!(rolled_back_rec.has_consumed(rec_start));
        assert!(rolled_back_skip.has_consumed(skip_start));
        assert!(rolled_back_rec.next_unconsumed(rec_start - 60_000).unwrap() > rec_start);
        assert!(
            rolled_back_skip
                .next_unconsumed(skip_start - 60_000)
                .unwrap()
                > skip_start
        );
        // Even if the host was offline at a skipped occurrence, the skipped slot must still be consumed.
        let offline_rule = f
            .add(Sandbox, recurring(&[1, 2, 3, 4, 5, 6, 7], 660, 3600))
            .await;
        let off_id = offline_rule.id.clone();
        f.rt.request(move |e, rt| {
            let off_start = e.next[&off_id];
            e.rules
                .iter_mut()
                .find(|r| r.view.id == off_id)
                .unwrap()
                .view
                .skip_next_start_ms = Some(off_start);
            rt.online_since.store(i64::MAX, Ordering::Release);
            let inst = Instant::now();
            e.last = (inst, off_start);
            e.tick(rt, off_start, inst);
            let r = e.rules.iter().find(|r| r.view.id == off_id).unwrap();
            assert_eq!(r.view.last_skipped_reason.as_deref(), Some("offline"));
            assert!(r.has_consumed(off_start));
            assert!(r.next_unconsumed(off_start - 60_000).unwrap() > off_start);
            Ok(())
        })
        .await
        .unwrap();
    }
}
