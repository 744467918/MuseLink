//! 跨设备远程审批鉴权、一次性配对码、独立审批 PIN、设备会话（仅落盘加盐哈希）与在线连接租约。
//! 安全边界：
//! 1. 与 Muse agent-token (`mfa_`) 完全隔离，绝不互相接受；
//! 2. 磁盘仅存加盐单向哈希，即使沙箱进程读取 `~/.muse-bridge` 也无法恢复会话 Cookie 或 PIN；
//! 3. 针对反代后 `ConnectInfo` 统一为 `127.0.0.1` 的场景，提供独立全局防爆破限流与锁定。

use std::collections::{BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, RwLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use super::access::reject_reparse_ancestors;
use super::audit::now_iso;
use super::token;

pub(crate) const REMOTE_APPROVAL_FILE: &str = "remote-approval.json";
pub(crate) const APPROVAL_COOKIE_NAME: &str = "ml_approval_sid";
pub(crate) const APPROVAL_CSRF_HEADER: &str = "x-muselink-csrf";

const STORE_VERSION: u32 = 1;
const MAX_STORE_BYTES: u64 = 128 * 1024;
const MAX_DEVICES: usize = 16;
const MAX_LABEL_CHARS: usize = 32;
const PAIRING_TTL: Duration = Duration::from_secs(3 * 60);
const PAIRING_FAIL_LIMIT: u32 = 5;
const PAIRING_LOCKOUT: Duration = Duration::from_secs(60);
const PIN_FAIL_LIMIT: u32 = 5;
const PIN_LOCKOUT: Duration = Duration::from_secs(5 * 60);
const PIN_HASH_ROUNDS: u32 = 100_000;
const UNAUTH_RATE_WINDOW: Duration = Duration::from_secs(60);
const UNAUTH_RATE_LIMIT: u32 = 30;
const LAST_SEEN_FLUSH_INTERVAL: Duration = Duration::from_secs(60);
const CLIENT_RECONNECT_GRACE: Duration = Duration::from_secs(6);
const SESSION_PREFIX: &str = "mas_";
const PAIRING_ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RemoteApprovalMode {
    /// A 机审批页在线（SSE 活跃）时 B 机不抢焦点置顶；无远程端在线时自动回退 B 机置顶弹窗。
    #[default]
    RemotePreferred,
    /// 仅远程审批，B 机永不主动抢焦点置顶，且禁止在本机桌面端放行（本机仅可查看或拒绝）。
    RemoteOnly,
    /// 双端同时提醒（B 机置顶弹窗 + A 机实时推送，谁先确认算谁）。
    Both,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoteApprovalDeviceRecord {
    id: String,
    label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    platform: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    icon: Option<String>,
    session_salt: String,
    session_hash: String,
    created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_seen_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PinRecord {
    salt: String,
    hash: String,
    updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoteApprovalStore {
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pin: Option<PinRecord>,
    #[serde(default)]
    devices: Vec<RemoteApprovalDeviceRecord>,
}

#[derive(Debug, Clone)]
struct LoadedDevice {
    record: RemoteApprovalDeviceRecord,
    salt_bytes: Vec<u8>,
    digest: [u8; 32],
}

#[derive(Debug, Clone)]
struct LoadedPin {
    record: PinRecord,
    salt_bytes: Vec<u8>,
    digest: [u8; 32],
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteApprovalDeviceView {
    pub id: String,
    pub label: String,
    pub platform: String,
    pub note: String,
    pub icon: Option<String>,
    pub created_at: String,
    pub last_seen_at: Option<String>,
    pub online: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingPairingView {
    pub label: String,
    pub created_at: String,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct IssuedPairingCode {
    pub code: String,
    pub label: String,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteApprovalSnapshot {
    pub enabled: bool,
    pub mode: RemoteApprovalMode,
    pub has_pin: bool,
    pub pin_locked_until_ms: Option<u64>,
    pub active_clients: usize,
    pub devices: Vec<RemoteApprovalDeviceView>,
    pub pending_pairing: Option<PendingPairingView>,
}

#[derive(Debug, Clone)]
pub(crate) struct AuthenticatedRemoteDevice {
    pub device_id: String,
    pub label: String,
    pub csrf_token: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PairError {
    Disabled,
    Locked(u64),
    InvalidCode,
    DeviceLimit,
    SaveFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PinVerifyError {
    Missing,
    Invalid,
    Locked,
}

struct PendingPairing {
    code_hash: [u8; 32],
    label: String,
    created_at: String,
    expires_at: Instant,
    expires_at_ms: u64,
}

impl PendingPairing {
    fn is_expired(&self, now: Instant, now_ms: u64) -> bool {
        self.expires_at <= now || (self.expires_at_ms > 0 && now_ms >= self.expires_at_ms)
    }
}

struct AuthLimitState {
    unauth_window: (Instant, u32),
    pairing_failures: u32,
    pairing_locked_until: Option<Instant>,
    pin_failures: u32,
    pin_locked_until: Option<Instant>,
    pin_locked_until_ms: Option<u64>,
}

impl Default for AuthLimitState {
    fn default() -> Self {
        Self {
            unauth_window: (Instant::now(), 0),
            pairing_failures: 0,
            pairing_locked_until: None,
            pin_failures: 0,
            pin_locked_until: None,
            pin_locked_until_ms: None,
        }
    }
}

struct StoreState {
    pin: Option<LoadedPin>,
    devices: Vec<LoadedDevice>,
    last_seen_flush: Option<Instant>,
}

enum Presence {
    Connected(usize),
    Grace(Instant),
}

impl Presence {
    fn online(&self, now: Instant) -> bool {
        match self {
            Self::Connected(_) => true,
            Self::Grace(until) => *until > now,
        }
    }
}

pub(crate) struct ActiveClientGuard {
    pub(crate) became_online: bool,
    runtime: Arc<RemoteApprovalRuntime>,
    device_id: String,
    grace_on_drop: bool,
}

impl Drop for ActiveClientGuard {
    fn drop(&mut self) {
        let mut clients = self.runtime.clients.lock().unwrap();
        let Some(Presence::Connected(count)) = clients.get_mut(&self.device_id) else {
            return;
        };
        if *count > 1 {
            *count -= 1;
            return;
        }
        if !self.grace_on_drop || !self.runtime.is_enabled() {
            clients.remove(&self.device_id);
            drop(clients);
            self.runtime.emit_change();
            return;
        }
        let id = self.device_id.clone();
        let until = Instant::now() + CLIENT_RECONNECT_GRACE;
        clients.insert(id.clone(), Presence::Grace(until));
        drop(clients);

        let weak = Arc::downgrade(&self.runtime);
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep_until(until.into()).await;
            if let Some(runtime) = weak.upgrade() {
                runtime.expire_lease(&id, until);
            }
        });
    }
}

pub(crate) struct RemoteApprovalRuntime {
    store_path: PathBuf,
    enabled: AtomicBool,
    mode: RwLock<RemoteApprovalMode>,
    store: RwLock<StoreState>,
    pending_pairing: Mutex<Option<PendingPairing>>,
    limits: Mutex<AuthLimitState>,
    /// Serializes PIN checks so that the failure counter and the lockout are
    /// decided one attempt at a time (see `verify_pin_if_configured`).
    pin_verify: Mutex<()>,
    clients: Mutex<HashMap<String, Presence>>,
    on_change: std::sync::OnceLock<Arc<dyn Fn() + Send + Sync>>,
}

impl RemoteApprovalRuntime {
    pub(crate) fn open(
        home: &Path,
        initial_enabled: bool,
        initial_mode: RemoteApprovalMode,
    ) -> (Arc<Self>, Option<String>) {
        let store_path = home.join(REMOTE_APPROVAL_FILE);
        let (pin, devices, err) = match load_store(&store_path) {
            Ok((pin, devices)) => (pin, devices, None),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (None, Vec::new(), None),
            Err(_) => (
                None,
                Vec::new(),
                Some(crate::profile::msg(
                    "无法安全读取远程审批设备配置，远程审批已保持关闭",
                    "Could not read the remote approval device configuration safely; remote approval stayed off",
                    "リモート承認デバイスの設定を安全に読み取れなかったため、リモート承認はオフのままです",
                    "원격 승인 기기 구성을 안전하게 읽지 못해 원격 승인이 꺼진 상태로 유지되었습니다",
                )),
            ),
        };
        let enabled = initial_enabled && err.is_none();
        (
            Arc::new(Self {
                store_path,
                enabled: AtomicBool::new(enabled),
                mode: RwLock::new(initial_mode),
                store: RwLock::new(StoreState {
                    pin,
                    devices,
                    last_seen_flush: None,
                }),
                pending_pairing: Mutex::new(None),
                limits: Mutex::new(AuthLimitState::default()),
                pin_verify: Mutex::new(()),
                clients: Mutex::new(HashMap::new()),
                on_change: std::sync::OnceLock::new(),
            }),
            err,
        )
    }

    pub(crate) fn attach_change_listener(&self, listener: Arc<dyn Fn() + Send + Sync>) {
        let _ = self.on_change.set(listener);
    }

    fn emit_change(&self) {
        if let Some(listener) = self.on_change.get() {
            listener();
        }
    }

    pub(crate) fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    pub(crate) fn mode(&self) -> RemoteApprovalMode {
        *self.mode.read().unwrap()
    }

    pub(crate) fn set_config(&self, enabled: bool, mode: RemoteApprovalMode) {
        self.enabled.store(enabled, Ordering::Release);
        *self.mode.write().unwrap() = mode;
        if !enabled {
            *self.pending_pairing.lock().unwrap() = None;
            // Keep outstanding poll guards counted until they drop. Otherwise
            // after a quick re-enable an old guard can drop a new connection.
            self.clients
                .lock()
                .unwrap()
                .retain(|_, p| matches!(p, Presence::Connected(_)));
        }
        self.emit_change();
    }

    fn online_device_ids(&self, now: Instant) -> BTreeSet<String> {
        if !self.is_enabled() {
            return BTreeSet::new();
        }
        // Reading a snapshot must never consume the timer's expiry notification.
        self.clients
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, state)| state.online(now))
            .map(|(id, _)| id.clone())
            .collect()
    }

    fn expire_lease(&self, device_id: &str, deadline: Instant) {
        let mut clients = self.clients.lock().unwrap();
        if matches!(clients.get(device_id), Some(Presence::Grace(current)) if *current == deadline && *current <= Instant::now())
        {
            clients.remove(device_id);
            drop(clients);
            self.emit_change();
        }
    }

    pub(crate) fn has_active_client(&self) -> bool {
        !self.online_device_ids(Instant::now()).is_empty()
    }

    /// 决定本机桌面审批弹窗是否应该抢占焦点置顶弹出。
    pub(crate) fn should_popup_local_desktop(&self) -> bool {
        if !self.is_enabled() {
            return true;
        }
        match self.mode() {
            RemoteApprovalMode::Both => true,
            RemoteApprovalMode::RemoteOnly => false,
            RemoteApprovalMode::RemotePreferred => !self.has_active_client(),
        }
    }

    /// 是否处于「仅远程审批」激活状态；激活时本机桌面端禁止放行（仅允许拒绝）。
    pub(crate) fn is_remote_only_active(&self) -> bool {
        self.is_enabled() && self.mode() == RemoteApprovalMode::RemoteOnly
    }

    #[cfg(test)]
    pub(crate) fn register_active_client(self: &Arc<Self>, device_id: &str) -> ActiveClientGuard {
        self.register_active_client_inner(device_id, false)
    }

    /// 长轮询连接注册：单次长轮询返回后保留短重连宽限（6s），避免轮询间隙 B 机弹窗误闪。
    pub(crate) fn register_active_client_with_grace(
        self: &Arc<Self>,
        device_id: &str,
    ) -> ActiveClientGuard {
        self.register_active_client_inner(device_id, true)
    }

    fn register_active_client_inner(
        self: &Arc<Self>,
        device_id: &str,
        grace_on_drop: bool,
    ) -> ActiveClientGuard {
        let mut clients = self.clients.lock().unwrap();
        let now = Instant::now();
        let became_online = !clients
            .get(device_id)
            .is_some_and(|state| state.online(now));
        match clients.get_mut(device_id) {
            Some(Presence::Connected(count)) => *count += 1,
            _ => {
                clients.insert(device_id.to_owned(), Presence::Connected(1));
            }
        }
        drop(clients);
        if became_online {
            self.emit_change();
        }
        ActiveClientGuard {
            runtime: Arc::clone(self),
            device_id: device_id.to_owned(),
            grace_on_drop,
            became_online,
        }
    }

    pub(crate) fn mark_device_offline(&self, device_id: &str) {
        self.clients.lock().unwrap().remove(device_id);
        self.emit_change();
    }

    pub(crate) fn snapshot(&self) -> RemoteApprovalSnapshot {
        let now = Instant::now();
        let now_ms = epoch_ms_after(Duration::ZERO);
        let pending_pairing = {
            let mut guard = self.pending_pairing.lock().unwrap();
            if guard.as_ref().is_some_and(|p| p.is_expired(now, now_ms)) {
                *guard = None;
            }
            guard.as_ref().map(|p| PendingPairingView {
                label: p.label.clone(),
                created_at: p.created_at.clone(),
                expires_at_ms: p.expires_at_ms,
            })
        };
        let pin_locked_until_ms = {
            let mut limits = self.limits.lock().unwrap();
            if limits.pin_locked_until.is_some_and(|until| until <= now) {
                limits.pin_locked_until = None;
                limits.pin_locked_until_ms = None;
                limits.pin_failures = 0;
            }
            limits.pin_locked_until_ms
        };
        let online_ids = self.online_device_ids(now);
        let active_clients = online_ids.len();
        let store = self.store.read().unwrap();
        let devices = store
            .devices
            .iter()
            .map(|d| RemoteApprovalDeviceView {
                id: d.record.id.clone(),
                label: d.record.label.clone(),
                platform: d.record.platform.clone(),
                note: d.record.note.clone(),
                icon: d.record.icon.clone(),
                created_at: d.record.created_at.clone(),
                last_seen_at: d.record.last_seen_at.clone(),
                online: online_ids.contains(&d.record.id),
            })
            .collect();
        RemoteApprovalSnapshot {
            enabled: self.is_enabled(),
            mode: self.mode(),
            has_pin: store.pin.is_some(),
            pin_locked_until_ms,
            active_clients,
            devices,
            pending_pairing,
        }
    }

    pub(crate) fn has_pin(&self) -> bool {
        self.store.read().unwrap().pin.is_some()
    }

    /// 设置或更新独立审批 PIN（4-32 位非控制字符），磁盘仅存高迭代加盐哈希；设置后同时清除 PIN 锁定。
    pub(crate) fn set_pin(&self, raw_pin: &str) -> Result<(), String> {
        let pin = validate_pin(raw_pin)?;
        let (salt_bytes, salt_hex) = random_salt();
        let (digest, hash_hex) = hash_pin(&salt_bytes, pin);
        let record = PinRecord {
            salt: salt_hex,
            hash: hash_hex,
            updated_at: now_iso(),
        };
        let loaded = LoadedPin {
            record,
            salt_bytes,
            digest,
        };
        let _attempt = self.pin_verify.lock().unwrap_or_else(|e| e.into_inner());
        let mut store = self.store.write().unwrap();
        save_store(&self.store_path, Some(&loaded), &store.devices)
            .map_err(|_| crate::profile::msg("无法保存独立审批 PIN，原配置仍有效", "Could not save the separate approval PIN; the original configuration is still valid", "独立承認 PIN を保存できませんでした。元の設定は引き続き有効です", "독립 승인 PIN을 저장하지 못했습니다. 기존 구성은 계속 유효합니다"))?;
        store.pin = Some(loaded);
        drop(store);
        {
            let mut limits = self.limits.lock().unwrap();
            limits.pin_failures = 0;
            limits.pin_locked_until = None;
            limits.pin_locked_until_ms = None;
        }
        drop(_attempt);
        self.emit_change();
        Ok(())
    }

    pub(crate) fn clear_pin(&self) -> Result<(), String> {
        let _attempt = self.pin_verify.lock().unwrap_or_else(|e| e.into_inner());
        let mut store = self.store.write().unwrap();
        if store.pin.is_none() {
            return Ok(());
        }
        save_store(&self.store_path, None, &store.devices)
            .map_err(|_| crate::profile::msg("无法清除独立审批 PIN，原配置仍有效", "Could not clear the separate approval PIN; the original configuration is still valid", "独立承認 PIN を削除できませんでした。元の設定は引き続き有効です", "독립 승인 PIN을 지우지 못했습니다. 기존 구성은 계속 유효합니다"))?;
        store.pin = None;
        drop(store);
        {
            let mut limits = self.limits.lock().unwrap();
            limits.pin_failures = 0;
            limits.pin_locked_until = None;
            limits.pin_locked_until_ms = None;
        }
        drop(_attempt);
        self.emit_change();
        Ok(())
    }

    /// 校验独立审批 PIN；若未设置 PIN 则直接通过；连续错误达到上限时触发全局锁定。
    pub(crate) fn verify_pin_if_configured(
        &self,
        supplied: Option<&str>,
    ) -> Result<(), PinVerifyError> {
        if self.store.read().unwrap().pin.is_none() {
            return Ok(());
        }
        let Some(raw) = supplied.map(str::trim).filter(|s| !s.is_empty()) else {
            // A missing PIN is not a guess: report the lockout if one is
            // active, otherwise ask for the PIN, without touching the counter.
            let now = Instant::now();
            let limits = self.limits.lock().unwrap();
            return Err(
                if limits.pin_locked_until.is_some_and(|until| until > now) {
                    PinVerifyError::Locked
                } else {
                    PinVerifyError::Missing
                },
            );
        };
        // The slow hash below used to run between the lockout check and the
        // failure update, so a burst of parallel requests could all pass the
        // check and try far more than PIN_FAIL_LIMIT candidates. Holding this
        // lock for the whole attempt makes every guess see the result of the
        // previous one. The stored PIN and the clock are read after the lock is
        // taken, so a queued attempt never uses a stale hash or lockout state.
        let _attempt = self.pin_verify.lock().unwrap_or_else(|e| e.into_inner());
        let pin_entry = {
            let store = self.store.read().unwrap();
            let Some(pin) = store.pin.as_ref() else {
                return Ok(());
            };
            pin.clone()
        };
        let now = Instant::now();
        {
            let mut limits = self.limits.lock().unwrap();
            if limits.pin_locked_until.is_some_and(|until| until > now) {
                return Err(PinVerifyError::Locked);
            }
            if limits.pin_locked_until.is_some_and(|until| until <= now) {
                limits.pin_locked_until = None;
                limits.pin_locked_until_ms = None;
                limits.pin_failures = 0;
            }
        }
        let (candidate, _) = hash_pin(&pin_entry.salt_bytes, raw);
        if pin_entry.digest.ct_eq(&candidate).unwrap_u8() == 1 {
            let mut limits = self.limits.lock().unwrap();
            limits.pin_failures = 0;
            limits.pin_locked_until = None;
            limits.pin_locked_until_ms = None;
            Ok(())
        } else {
            let mut limits = self.limits.lock().unwrap();
            limits.pin_failures = limits.pin_failures.saturating_add(1);
            if limits.pin_failures >= PIN_FAIL_LIMIT {
                limits.pin_locked_until = Some(now + PIN_LOCKOUT);
                limits.pin_locked_until_ms = Some(epoch_ms_after(PIN_LOCKOUT));
                drop(limits);
                self.emit_change();
                return Err(PinVerifyError::Locked);
            }
            Err(PinVerifyError::Invalid)
        }
    }

    /// B 机本地生成 3 分钟有效的一次性配对码（仅存于内存，明文仅展示一次）。
    pub(crate) fn create_pairing_code(&self, raw_label: &str) -> Result<IssuedPairingCode, String> {
        if !self.is_enabled() {
            return Err(crate::profile::msg(
                "请先开启跨设备远程审批",
                "Enable cross-device remote approval first",
                "先にクロスデバイスリモート承認を有効にしてください",
                "먼저 기기 간 원격 승인을 활성화하세요",
            ));
        }
        let label = sanitize_label(raw_label)?;
        if self.store.read().unwrap().devices.len() >= MAX_DEVICES {
            return Err(crate::profile::msgf(
                "最多只能绑定 {} 台审批设备，请先移除不用的设备",
                "At most {} approval devices can be bound; remove unused devices first",
                "承認デバイスは最大 {} 台まで登録できます。不要なデバイスを先に削除してください",
                "승인 기기는 최대 {}대까지 연결할 수 있습니다. 사용하지 않는 기기를 먼저 제거하세요",
                &[&MAX_DEVICES],
            ));
        }
        let code = generate_pairing_code();
        let normalized = normalize_pairing_code(&code);
        let code_hash: [u8; 32] = Sha256::digest(normalized.as_bytes()).into();
        let now = Instant::now();
        let expires_at = now + PAIRING_TTL;
        let expires_at_ms = epoch_ms_after(PAIRING_TTL);
        {
            // Lock `pending_pairing` before `limits` consistently everywhere so
            // creating a new code and redeeming/failing an old one never race.
            let mut guard = self.pending_pairing.lock().unwrap();
            let mut limits = self.limits.lock().unwrap();
            *guard = Some(PendingPairing {
                code_hash,
                label: label.clone(),
                created_at: now_iso(),
                expires_at,
                expires_at_ms,
            });
            limits.pairing_failures = 0;
            limits.pairing_locked_until = None;
        }
        self.emit_change();
        Ok(IssuedPairingCode {
            code,
            label,
            expires_at_ms,
        })
    }

    pub(crate) fn cancel_pairing_code(&self) {
        if self.pending_pairing.lock().unwrap().take().is_some() {
            self.emit_change();
        }
    }

    /// 全局未鉴权请求限流（防止经 127.0.0.1 本地反代后绕过按 IP 限流）。
    pub(crate) fn allow_unauth_attempt(&self) -> bool {
        let now = Instant::now();
        let mut limits = self.limits.lock().unwrap();
        if now.duration_since(limits.unauth_window.0) >= UNAUTH_RATE_WINDOW {
            limits.unauth_window = (now, 0);
        }
        limits.unauth_window.1 = limits.unauth_window.1.saturating_add(1);
        limits.unauth_window.1 <= UNAUTH_RATE_LIMIT
    }

    /// A 机浏览器提交一次性配对码，兑换独立高熵设备会话（明文通过 HttpOnly Cookie 返回，本机只存加盐哈希）。
    /// - B 机生成配对码时填写的可选备注保存为本机 `note`（不被远端覆盖）；
    /// - A 机提交的设备名保存为 `label`（A 机可随时改名同步刷新）；
    /// - A 机提交的系统/浏览器信息保存为 `platform` 标签。
    pub(crate) fn redeem_pairing_code(
        &self,
        raw_code: &str,
        client_label: Option<&str>,
        client_platform: Option<&str>,
        protect_secret: impl FnOnce(&str),
    ) -> Result<(AuthenticatedRemoteDevice, String), PairError> {
        if !self.is_enabled() {
            return Err(PairError::Disabled);
        }
        let normalized = normalize_pairing_code(raw_code);
        let candidate_hash: [u8; 32] = Sha256::digest(normalized.as_bytes()).into();

        // Serialize lockout check, code verification, consumption, and failure
        // recording under `pending_pairing -> limits` so parallel pairing
        // guesses cannot slip past `PAIRING_FAIL_LIMIT` or race with lockout.
        let local_note = {
            let mut guard = self.pending_pairing.lock().unwrap();
            let mut limits = self.limits.lock().unwrap();
            let now = Instant::now();
            if let Some(until) = limits.pairing_locked_until
                && until > now
            {
                let remaining = until.saturating_duration_since(now).as_secs().max(1);
                return Err(PairError::Locked(remaining));
            }
            if limits
                .pairing_locked_until
                .is_some_and(|until| until <= now)
            {
                limits.pairing_locked_until = None;
                limits.pairing_failures = 0;
            }
            let now_ms = epoch_ms_after(Duration::ZERO);
            if guard.as_ref().is_some_and(|p| p.is_expired(now, now_ms)) {
                *guard = None;
            }
            let matched = guard
                .as_ref()
                .is_some_and(|pending| pending.code_hash.ct_eq(&candidate_hash).unwrap_u8() == 1);
            if !matched {
                limits.pairing_failures = limits.pairing_failures.saturating_add(1);
                if limits.pairing_failures >= PAIRING_FAIL_LIMIT {
                    limits.pairing_locked_until = Some(now + PAIRING_LOCKOUT);
                    // 连续失败立即销毁当前配对码，要求在 B 机重新生成
                    *guard = None;
                    drop(limits);
                    drop(guard);
                    self.emit_change();
                    return Err(PairError::Locked(PAIRING_LOCKOUT.as_secs()));
                }
                return Err(PairError::InvalidCode);
            }
            let consumed = guard.take().unwrap();
            limits.pairing_failures = 0;
            limits.pairing_locked_until = None;
            consumed.label
        };

        let effective_platform = client_platform
            .and_then(|p| sanitize_label(p).ok())
            .unwrap_or_default();
        let effective_label = client_label
            .and_then(|l| sanitize_label(l).ok())
            .filter(|l| !l.is_empty())
            .or_else(|| (!effective_platform.is_empty()).then(|| effective_platform.clone()))
            .or_else(|| (!local_note.is_empty()).then(|| local_note.clone()))
            .unwrap_or_else(|| "Remote Browser".to_owned());

        let session_secret = format!("{SESSION_PREFIX}{}", token::generate());
        let (salt_bytes, salt_hex) = random_salt();
        let (digest, hash_hex) = hash_session(&salt_bytes, &session_secret);
        let device_id = format!("rad_{}", &token::generate()[..12]);
        let now_str = now_iso();
        let record = RemoteApprovalDeviceRecord {
            id: device_id.clone(),
            label: effective_label.clone(),
            platform: effective_platform,
            note: local_note,
            icon: None,
            session_salt: salt_hex,
            session_hash: hash_hex,
            created_at: now_str.clone(),
            last_seen_at: Some(now_str),
        };
        let loaded = LoadedDevice {
            record,
            salt_bytes,
            digest,
        };

        {
            let mut store = self.store.write().unwrap();
            if store.devices.len() >= MAX_DEVICES {
                return Err(PairError::DeviceLimit);
            }
            let mut next = store.devices.clone();
            next.push(loaded);
            if save_store(&self.store_path, store.pin.as_ref(), &next).is_err() {
                return Err(PairError::SaveFailed);
            }
            store.devices = next;
        }
        protect_secret(&session_secret);
        self.emit_change();
        let csrf_token = derive_csrf_token(&session_secret);
        Ok((
            AuthenticatedRemoteDevice {
                device_id,
                label: effective_label,
                csrf_token,
            },
            session_secret,
        ))
    }

    /// 校验审批会话 Cookie（常数时间，拒绝任何非 `mas_` 令牌）。
    pub(crate) fn authenticate_cookie(
        &self,
        cookie_header: Option<&str>,
    ) -> Option<AuthenticatedRemoteDevice> {
        if !self.is_enabled() {
            return None;
        }
        let secret = extract_cookie(cookie_header, APPROVAL_COOKIE_NAME)?;
        if !secret.starts_with(SESSION_PREFIX) {
            return None;
        }
        let matched = {
            let store = self.store.read().unwrap();
            let mut found = None;
            for dev in &store.devices {
                let (digest, _) = hash_session(&dev.salt_bytes, secret);
                if dev.digest.ct_eq(&digest).unwrap_u8() == 1 {
                    found = Some((dev.record.id.clone(), dev.record.label.clone()));
                }
            }
            found
        }?;
        self.touch_device_last_seen(&matched.0);
        Some(AuthenticatedRemoteDevice {
            device_id: matched.0,
            label: matched.1,
            csrf_token: derive_csrf_token(secret),
        })
    }

    pub(crate) fn device_exists(&self, device_id: &str) -> bool {
        self.is_enabled()
            && self
                .store
                .read()
                .unwrap()
                .devices
                .iter()
                .any(|d| d.record.id == device_id)
    }

    fn touch_device_last_seen(&self, device_id: &str) {
        let now_str = now_iso();
        let mut store = self.store.write().unwrap();
        let Some(dev) = store.devices.iter_mut().find(|d| d.record.id == device_id) else {
            return;
        };
        dev.record.last_seen_at = Some(now_str);
        let now = Instant::now();
        let should_flush = store
            .last_seen_flush
            .is_none_or(|prev| now.duration_since(prev) >= LAST_SEEN_FLUSH_INTERVAL);
        if should_flush {
            store.last_seen_flush = Some(now);
            let _ = save_store(&self.store_path, store.pin.as_ref(), &store.devices);
        }
    }

    /// B 机本地编辑已配对设备的备注与展示图标（仅本机可见，不被远端覆盖）。
    pub(crate) fn update_device_note(
        &self,
        device_id: &str,
        raw_note: &str,
        raw_icon: Option<&str>,
    ) -> Result<bool, String> {
        let note = sanitize_label(raw_note)?;
        let icon = match raw_icon {
            Some(v) => Some(sanitize_device_icon(v)?),
            None => None,
        };
        let mut store = self.store.write().unwrap();
        let mut next = store.devices.clone();
        let Some(entry) = next.iter_mut().find(|d| d.record.id == device_id) else {
            return Ok(false);
        };
        let next_icon = match icon {
            Some(parsed) => parsed,
            None => entry.record.icon.clone(),
        };
        if entry.record.note == note && entry.record.icon == next_icon {
            return Ok(true);
        }
        entry.record.note = note;
        entry.record.icon = next_icon;
        save_store(&self.store_path, store.pin.as_ref(), &next)
            .map_err(|_| crate::profile::msg("无法保存审批设备备注，原配置仍有效", "Could not save the approval device note; the original configuration is still valid", "承認デバイスのメモを保存できませんでした。元の設定は引き続き有効です", "승인 기기 메모를 저장하지 못했습니다. 기존 구성은 계속 유효합니다"))?;
        store.devices = next;
        drop(store);
        self.emit_change();
        Ok(true)
    }

    /// 远程审批端（A 机）修改自身展示名称并立即同步刷新到 B 机列表。
    pub(crate) fn rename_device_from_client(
        &self,
        device_id: &str,
        raw_label: &str,
    ) -> Result<String, String> {
        let label = sanitize_label(raw_label)?;
        if label.is_empty() {
            return Err(crate::profile::msg(
                "设备名称不能为空",
                "The device name cannot be empty",
                "デバイス名を空にすることはできません",
                "기기 이름은 비워 둘 수 없습니다",
            ));
        }
        let mut store = self.store.write().unwrap();
        let mut next = store.devices.clone();
        let Some(entry) = next.iter_mut().find(|d| d.record.id == device_id) else {
            return Err("device_not_found".into());
        };
        if entry.record.label != label {
            entry.record.label = label.clone();
            save_store(&self.store_path, store.pin.as_ref(), &next).map_err(|_| {
                crate::profile::msg(
                    "无法更新审批设备名称",
                    "Could not update the approval device name",
                    "承認デバイス名を更新できませんでした",
                    "승인 기기 이름을 업데이트하지 못했습니다",
                )
            })?;
            store.devices = next;
            drop(store);
            self.emit_change();
        }
        Ok(label)
    }

    pub(crate) fn revoke_device(&self, device_id: &str) -> Result<bool, String> {
        let mut store = self.store.write().unwrap();
        let before = store.devices.len();
        let mut next = store.devices.clone();
        next.retain(|d| d.record.id != device_id);
        if next.len() == before {
            return Ok(false);
        }
        save_store(&self.store_path, store.pin.as_ref(), &next).map_err(|_| {
            crate::profile::msg(
                "无法移除该审批设备，原配置仍有效",
                "Could not remove this approval device; the original configuration is still valid",
                "この承認デバイスを削除できませんでした。元の設定は引き続き有効です",
                "이 승인 기기를 제거하지 못했습니다. 기존 구성은 계속 유효합니다",
            )
        })?;
        store.devices = next;
        drop(store);
        self.clients.lock().unwrap().remove(device_id);
        self.emit_change();
        Ok(true)
    }

    pub(crate) fn revoke_all_devices(&self) -> Result<usize, String> {
        let mut store = self.store.write().unwrap();
        let count = store.devices.len();
        if count == 0 {
            return Ok(0);
        }
        save_store(&self.store_path, store.pin.as_ref(), &[]).map_err(|_| {
            crate::profile::msg(
                "无法撤销审批设备，原配置仍有效",
                "Could not revoke the approval device; the original configuration is still valid",
                "承認デバイスを取り消せませんでした。元の設定は引き続き有効です",
                "승인 기기를 취소하지 못했습니다. 기존 구성은 계속 유효합니다",
            )
        })?;
        store.devices.clear();
        drop(store);
        self.clients.lock().unwrap().clear();
        self.emit_change();
        Ok(count)
    }
}

pub(crate) fn derive_csrf_token(session_secret: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"muselink-approval-csrf-v1:");
    hasher.update(session_secret.as_bytes());
    let digest = hasher.finalize();
    digest[..16].iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn extract_cookie<'a>(header: Option<&'a str>, name: &str) -> Option<&'a str> {
    let header = header?;
    for part in header.split(';') {
        let trimmed = part.trim();
        if let Some((k, v)) = trimmed.split_once('=')
            && k.trim() == name
        {
            let value = v.trim();
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

fn generate_pairing_code() -> String {
    let mut bytes = [0u8; 12];
    getrandom::getrandom(&mut bytes).expect(&crate::profile::msg(
        "系统随机源不可用",
        "The system randomness source is unavailable",
        "システムの乱数ソースが利用できません",
        "시스템 난수 소스를 사용할 수 없습니다",
    ));
    let chars: Vec<char> = bytes
        .iter()
        .map(|b| PAIRING_ALPHABET[(b & 0x1F) as usize] as char)
        .collect();
    format!(
        "{}-{}-{}",
        chars[0..4].iter().collect::<String>(),
        chars[4..8].iter().collect::<String>(),
        chars[8..12].iter().collect::<String>()
    )
}

fn normalize_pairing_code(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

fn random_salt() -> (Vec<u8>, String) {
    let mut buf = [0u8; 16];
    getrandom::getrandom(&mut buf).expect(&crate::profile::msg(
        "系统随机源不可用",
        "The system randomness source is unavailable",
        "システムの乱数ソースが利用できません",
        "시스템 난수 소스를 사용할 수 없습니다",
    ));
    let hex = buf.iter().map(|b| format!("{b:02x}")).collect();
    (buf.to_vec(), hex)
}

fn decode_hex_bytes(hex: &str, expected_len: usize) -> Option<Vec<u8>> {
    if hex.len() != expected_len * 2 {
        return None;
    }
    let bytes = hex.as_bytes();
    let mut out = Vec::with_capacity(expected_len);
    for i in 0..expected_len {
        let hi = (bytes[i * 2] as char).to_digit(16)?;
        let lo = (bytes[i * 2 + 1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}

fn hash_session(salt: &[u8], secret: &str) -> ([u8; 32], String) {
    let mut hasher = Sha256::new();
    hasher.update(b"muselink-approval-sid-v1:");
    hasher.update(salt);
    hasher.update(b":");
    hasher.update(secret.as_bytes());
    let digest: [u8; 32] = hasher.finalize().into();
    let hex = digest.iter().map(|b| format!("{b:02x}")).collect();
    (digest, hex)
}

fn hash_pin(salt: &[u8], pin: &str) -> ([u8; 32], String) {
    let mut state: [u8; 32] = {
        let mut h = Sha256::new();
        h.update(b"muselink-approval-pin-v1:");
        h.update(salt);
        h.update(b":");
        h.update(pin.as_bytes());
        h.finalize().into()
    };
    for _ in 1..PIN_HASH_ROUNDS {
        let mut h = Sha256::new();
        h.update(salt);
        h.update(state);
        state = h.finalize().into();
    }
    let hex = state.iter().map(|b| format!("{b:02x}")).collect();
    (state, hex)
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

fn sanitize_device_icon(raw: &str) -> Result<Option<String>, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" => Ok(None),
        "phone" => Ok(Some("phone".to_owned())),
        "computer" => Ok(Some("computer".to_owned())),
        _ => Err(crate::profile::msg(
            "不支持的设备图标类型",
            "Unsupported device icon type",
            "未対応のデバイスアイコン種別です",
            "지원되지 않는 기기 아이콘 유형입니다",
        )),
    }
}

fn sanitize_label(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.chars().count() > MAX_LABEL_CHARS {
        return Err(crate::profile::msg(
            "设备备注长度不能超过 32 个字符",
            "The device note cannot exceed 32 characters",
            "デバイスのメモは 32 文字以内にしてください",
            "기기 메모는 32자를 초과할 수 없습니다",
        ));
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || is_bidi_or_invisible_spoof(c))
    {
        return Err(crate::profile::msg(
            "设备备注包含不允许的控制字符",
            "The device note contains disallowed control characters",
            "デバイスのメモに許可されていない制御文字が含まれています",
            "기기 메모에 허용되지 않는 제어 문자가 포함되어 있습니다",
        ));
    }
    Ok(trimmed.to_owned())
}

fn validate_pin(raw: &str) -> Result<&str, String> {
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if !(4..=32).contains(&len) {
        return Err(crate::profile::msg(
            "独立审批 PIN 长度须为 4 至 32 个字符",
            "The separate approval PIN must be 4 to 32 characters",
            "独立承認 PIN は 4〜32 文字にしてください",
            "독립 승인 PIN은 4~32자여야 합니다",
        ));
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || is_bidi_or_invisible_spoof(c))
    {
        return Err(crate::profile::msg(
            "独立审批 PIN 包含不允许的控制字符",
            "The separate approval PIN contains disallowed control characters",
            "独立承認 PIN に許可されていない制御文字が含まれています",
            "독립 승인 PIN에 허용되지 않는 제어 문자가 포함되어 있습니다",
        ));
    }
    Ok(trimmed)
}

fn load_store(path: &Path) -> io::Result<(Option<LoadedPin>, Vec<LoadedDevice>)> {
    if path
        .symlink_metadata()
        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    {
        return Err(io::ErrorKind::NotFound.into());
    }
    reject_reparse_ancestors(path).map_err(io::Error::other)?;
    let bytes = token::load_bytes_limited(path, MAX_STORE_BYTES)?;
    let text = String::from_utf8(bytes).map_err(|_| io::Error::other("invalid store utf8"))?;
    let store: RemoteApprovalStore =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(io::Error::other)?;
    if store.version != STORE_VERSION {
        return Err(io::Error::other(
            "unsupported remote approval store version",
        ));
    }
    if store.devices.len() > MAX_DEVICES {
        return Err(io::Error::other("too many remote approval devices"));
    }
    let pin = match store.pin {
        Some(record) => {
            let salt_bytes = decode_hex_bytes(&record.salt, 16)
                .ok_or_else(|| io::Error::other("invalid pin salt"))?;
            let hash_bytes = decode_hex_bytes(&record.hash, 32)
                .ok_or_else(|| io::Error::other("invalid pin hash"))?;
            let digest: [u8; 32] = hash_bytes.try_into().unwrap();
            Some(LoadedPin {
                record,
                salt_bytes,
                digest,
            })
        }
        None => None,
    };
    let mut seen = BTreeSet::new();
    let mut devices = Vec::with_capacity(store.devices.len());
    for record in store.devices {
        if record.id.trim().is_empty() || record.id.len() > 64 || !seen.insert(record.id.clone()) {
            return Err(io::Error::other("invalid or duplicate device id"));
        }
        sanitize_label(&record.label).map_err(io::Error::other)?;
        sanitize_label(&record.platform).map_err(io::Error::other)?;
        sanitize_label(&record.note).map_err(io::Error::other)?;
        if let Some(icon) = record.icon.as_deref() {
            sanitize_device_icon(icon).map_err(io::Error::other)?;
        }
        let salt_bytes = decode_hex_bytes(&record.session_salt, 16)
            .ok_or_else(|| io::Error::other("invalid session salt"))?;
        let hash_bytes = decode_hex_bytes(&record.session_hash, 32)
            .ok_or_else(|| io::Error::other("invalid session hash"))?;
        let digest: [u8; 32] = hash_bytes.try_into().unwrap();
        devices.push(LoadedDevice {
            record,
            salt_bytes,
            digest,
        });
    }
    Ok((pin, devices))
}

fn save_store(path: &Path, pin: Option<&LoadedPin>, devices: &[LoadedDevice]) -> io::Result<()> {
    reject_reparse_ancestors(path).map_err(io::Error::other)?;
    if pin.is_none() && devices.is_empty() {
        match std::fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        }
    }
    let store = RemoteApprovalStore {
        version: STORE_VERSION,
        pin: pin.map(|p| p.record.clone()),
        devices: devices.iter().map(|d| d.record.clone()).collect(),
    };
    let bytes = serde_json::to_vec_pretty(&store).map_err(io::Error::other)?;
    token::save_bytes(path, &bytes)
}

fn epoch_ms_after(delta: Duration) -> u64 {
    SystemTime::now()
        .checked_add(delta)
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("muse-remote-apr-{}", token::generate()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn pairing_stores_only_salted_hashes_and_locks_after_failures() {
        let home = temp_home();
        let (rt, err) =
            RemoteApprovalRuntime::open(&home, true, RemoteApprovalMode::RemotePreferred);
        assert!(err.is_none());

        let issued = rt.create_pairing_code("MacBook").unwrap();
        assert_eq!(issued.code.len(), 14); // XXXX-XXXX-XXXX

        // 连续输错 5 次立即锁定并烧毁当前配对码
        for _ in 0..4 {
            assert_eq!(
                rt.redeem_pairing_code("WRONG-CODE-0000", None, None, |_| {})
                    .unwrap_err(),
                PairError::InvalidCode
            );
        }
        assert_eq!(
            rt.redeem_pairing_code("WRONG-CODE-0000", None, None, |_| {})
                .unwrap_err(),
            PairError::Locked(PAIRING_LOCKOUT.as_secs())
        );
        assert!(rt.snapshot().pending_pairing.is_none());

        // B 机重新生成配对码后解锁并可单次兑换成功（忽略连字符与大小写）；本机备注不被远端设备名覆盖
        let issued2 = rt.create_pairing_code("主力电脑").unwrap();
        let lower_no_dash = issued2.code.replace('-', "").to_ascii_lowercase();
        let (dev, sid) = rt
            .redeem_pairing_code(
                &lower_no_dash,
                Some("办公室"),
                Some("macOS · Chrome"),
                |_| {},
            )
            .unwrap();
        assert_eq!(dev.label, "办公室");
        assert!(sid.starts_with(SESSION_PREFIX));
        let snap = rt.snapshot();
        assert_eq!(snap.devices[0].label, "办公室");
        assert_eq!(snap.devices[0].platform, "macOS · Chrome");
        assert_eq!(snap.devices[0].note, "主力电脑");

        // A 机改名刷新 label，B 机编辑备注刷新 note，互不覆盖
        assert_eq!(
            rt.rename_device_from_client(&dev.device_id, "书房 Mac")
                .unwrap(),
            "书房 Mac"
        );
        assert!(
            rt.update_device_note(&dev.device_id, "我的笔记本", Some("computer"))
                .unwrap()
        );
        let snap2 = rt.snapshot();
        assert_eq!(snap2.devices[0].label, "书房 Mac");
        assert_eq!(snap2.devices[0].note, "我的笔记本");
        assert_eq!(snap2.devices[0].icon.as_deref(), Some("computer"));

        // 同一配对码二次兑换失败
        assert_eq!(
            rt.redeem_pairing_code(&issued2.code, None, None, |_| {})
                .unwrap_err(),
            PairError::InvalidCode
        );

        // 磁盘中绝不出现明文 session secret
        let raw_file = std::fs::read_to_string(home.join(REMOTE_APPROVAL_FILE)).unwrap();
        assert!(!raw_file.contains(&sid));
        assert!(!raw_file.contains(&dev.csrf_token));

        // 鉴权校验 Cookie 有效，拒绝 agent-token 格式
        let cookie = format!("{APPROVAL_COOKIE_NAME}={sid}");
        let authed = rt.authenticate_cookie(Some(&cookie)).unwrap();
        assert_eq!(authed.device_id, dev.device_id);
        assert_eq!(authed.csrf_token, dev.csrf_token);
        assert!(
            rt.authenticate_cookie(Some(&format!("{APPROVAL_COOKIE_NAME}=mfa_fake")))
                .is_none()
        );

        // 重载后设备仍有效，移除后立即失效
        let (reopened, err2) =
            RemoteApprovalRuntime::open(&home, true, RemoteApprovalMode::RemotePreferred);
        assert!(err2.is_none());
        assert!(reopened.authenticate_cookie(Some(&cookie)).is_some());
        assert!(reopened.revoke_device(&dev.device_id).unwrap());
        assert!(reopened.authenticate_cookie(Some(&cookie)).is_none());

        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn pin_hashes_on_disk_and_enforces_lockout_and_local_reset() {
        let home = temp_home();
        let (rt, _) = RemoteApprovalRuntime::open(&home, true, RemoteApprovalMode::RemotePreferred);
        assert!(rt.verify_pin_if_configured(None).is_ok());

        rt.set_pin("246810").unwrap();
        let raw = std::fs::read_to_string(home.join(REMOTE_APPROVAL_FILE)).unwrap();
        assert!(!raw.contains("246810"));

        assert_eq!(
            rt.verify_pin_if_configured(None).unwrap_err(),
            PinVerifyError::Missing
        );
        assert!(rt.verify_pin_if_configured(Some("246810")).is_ok());

        for _ in 0..4 {
            assert_eq!(
                rt.verify_pin_if_configured(Some("000000")).unwrap_err(),
                PinVerifyError::Invalid
            );
        }
        assert_eq!(
            rt.verify_pin_if_configured(Some("000000")).unwrap_err(),
            PinVerifyError::Locked
        );
        // 锁定期间即使输入正确 PIN 也被拒绝
        assert_eq!(
            rt.verify_pin_if_configured(Some("246810")).unwrap_err(),
            PinVerifyError::Locked
        );
        // B 机清除 PIN 立即解锁
        rt.clear_pin().unwrap();
        assert!(rt.verify_pin_if_configured(None).is_ok());

        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn parallel_pin_guesses_cannot_exceed_the_failure_limit() {
        let home = temp_home();
        let (rt, _) = RemoteApprovalRuntime::open(&home, true, RemoteApprovalMode::RemotePreferred);
        rt.set_pin("4821").unwrap();

        // 23 simultaneous wrong guesses plus a correct guess fired right after
        // PIN_FAIL_LIMIT wrong guesses complete. Before attempts were
        // serialized all of them passed the lockout check together, so the
        // correct guess succeeded although the limit is 5 failures. Using a
        // condvar instead of a fixed sleep avoids debug-mode hash_pin timing
        // flakes on busy CI runners (where <5 hashes in 300ms would let the
        // correct guess arrive early and reset pin_failures to 0).
        let wrong_attempts = 23usize;
        let attempts = wrong_attempts + 1;
        let barrier = Arc::new(std::sync::Barrier::new(wrong_attempts));
        let done_wrong = Arc::new((Mutex::new(0usize), std::sync::Condvar::new()));
        let order = Arc::new(Mutex::new(Vec::new()));
        let mut handles: Vec<_> = (0..wrong_attempts)
            .map(|i| {
                let rt = Arc::clone(&rt);
                let barrier = Arc::clone(&barrier);
                let done_wrong = Arc::clone(&done_wrong);
                let order = Arc::clone(&order);
                std::thread::spawn(move || {
                    barrier.wait();
                    let guess = format!("{:04}", 1000 + i);
                    let result = rt.verify_pin_if_configured(Some(&guess));
                    order.lock().unwrap().push((guess, result));
                    let (lock, cvar) = &*done_wrong;
                    let mut count = lock.lock().unwrap();
                    *count += 1;
                    if *count >= PIN_FAIL_LIMIT as usize {
                        cvar.notify_all();
                    }
                })
            })
            .collect();
        {
            let rt = Arc::clone(&rt);
            let done_wrong = Arc::clone(&done_wrong);
            let order = Arc::clone(&order);
            handles.push(std::thread::spawn(move || {
                let (lock, cvar) = &*done_wrong;
                let mut count = lock.lock().unwrap();
                while *count < PIN_FAIL_LIMIT as usize {
                    count = cvar.wait(count).unwrap();
                }
                drop(count);
                let guess = "4821".to_owned();
                let result = rt.verify_pin_if_configured(Some(&guess));
                order.lock().unwrap().push((guess, result));
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        let results = order.lock().unwrap();
        let invalid = results
            .iter()
            .filter(|(_, r)| *r == Err(PinVerifyError::Invalid))
            .count();
        let locked = results
            .iter()
            .filter(|(_, r)| *r == Err(PinVerifyError::Locked))
            .count();
        assert_eq!(invalid, (PIN_FAIL_LIMIT - 1) as usize);
        assert_eq!(locked, attempts - invalid);
        assert!(results.iter().all(|(_, r)| r.is_err()));
        assert!(rt.snapshot().pin_locked_until_ms.is_some());
        drop(results);

        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn parallel_pairing_guesses_cannot_exceed_the_failure_limit() {
        let home = temp_home();
        let (rt, _) = RemoteApprovalRuntime::open(&home, true, RemoteApprovalMode::RemotePreferred);
        let issued = rt.create_pairing_code("race-test").unwrap();

        // Fire PAIRING_FAIL_LIMIT wrong guesses concurrently followed by the
        // real code: once the failure limit is reached the pending code must
        // already be destroyed and locked before any later attempt checks it.
        let wrong_count = PAIRING_FAIL_LIMIT as usize;
        let barrier = Arc::new(std::sync::Barrier::new(wrong_count));
        let results = Arc::new(Mutex::new(Vec::new()));
        let handles: Vec<_> = (0..wrong_count)
            .map(|i| {
                let rt = Arc::clone(&rt);
                let barrier = Arc::clone(&barrier);
                let results = Arc::clone(&results);
                std::thread::spawn(move || {
                    barrier.wait();
                    let guess = format!("WRNG-{i:04}");
                    let res = rt.redeem_pairing_code(&guess, Some("Attacker"), None, |_| {});
                    results.lock().unwrap().push(res.is_err());
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert!(results.lock().unwrap().iter().all(|&is_err| is_err));
        assert!(rt.snapshot().pending_pairing.is_none());
        assert!(matches!(
            rt.redeem_pairing_code(&issued.code, Some("LateValid"), None, |_| {}),
            Err(PairError::Locked(_))
        ));

        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn routing_policy_respects_active_sse_lease() {
        let home = temp_home();
        let (rt, _) = RemoteApprovalRuntime::open(&home, true, RemoteApprovalMode::RemotePreferred);
        assert!(rt.should_popup_local_desktop());
        let previous = rt.register_active_client("rad_demo");
        rt.set_config(false, RemoteApprovalMode::RemotePreferred);
        assert!(!rt.has_active_client());
        rt.set_config(true, RemoteApprovalMode::RemotePreferred);
        let guard = rt.register_active_client("rad_demo");
        drop(previous);
        assert!(!rt.should_popup_local_desktop());
        rt.set_config(true, RemoteApprovalMode::Both);
        assert!(rt.should_popup_local_desktop());
        rt.set_config(true, RemoteApprovalMode::RemoteOnly);
        assert!(!rt.should_popup_local_desktop());
        drop(guard);
        rt.set_config(true, RemoteApprovalMode::RemotePreferred);
        assert!(rt.should_popup_local_desktop());
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn pending_pairing_expires_when_wall_clock_passes_deadline_during_sleep() {
        let home = temp_home();
        let (rt, _) = RemoteApprovalRuntime::open(&home, true, RemoteApprovalMode::Both);
        let issued = rt.create_pairing_code("Phone").unwrap();
        // Simulate host sleep: monotonic `expires_at` is still in the future, while
        // wall-clock `expires_at_ms` is already in the past.
        {
            let mut guard = rt.pending_pairing.lock().unwrap();
            guard.as_mut().unwrap().expires_at_ms = 1;
        }
        assert!(rt.snapshot().pending_pairing.is_none());
        assert!(matches!(
            rt.redeem_pairing_code(&issued.code, Some("Phone"), None, |_| {}),
            Err(PairError::InvalidCode)
        ));
        let _ = std::fs::remove_dir_all(home);
    }
}
