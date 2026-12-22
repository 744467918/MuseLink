//! 跨平台桌面系统通知封装：
//! - Windows：通过 `tauri-winrt-notification` 发送原生 WinRT Toast，挂载左侧应用图标（`appLogoOverride`），
//!   并在当前用户 `HKCU\Software\Classes\AppUserModelId` 注册应用名与顶栏图标，保证安装版与便携版一致呈现 MuseLink 标识；
//! - Linux：向 `tauri-plugin-notification` 传入本地落盘 PNG 图标路径（Freedesktop D-Bus 规范）；
//! - macOS：沿用 `tauri-plugin-notification`（系统自动使用 `.app` 图标）。

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::profile::RuntimeProfile;

const NOTIFICATION_ICON_PNG: &[u8] = include_bytes!("../icons/128x128.png");
const NOTIFICATION_ICON_FILENAME: &str = "notification-icon.png";
const PROD_AUMID: &str = "io.github.aenvo.muselink";
const DEV_AUMID: &str = "io.github.aenvo.muselink.dev";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NotificationAction {
    FocusMain,
    OpenTasks { task_id: Option<String> },
    OpenUpdatePrompt,
}

#[derive(Debug, Clone)]
pub(crate) struct NotificationPayload {
    pub id: i32,
    pub title: String,
    pub body: String,
    pub action: NotificationAction,
}

#[derive(Debug, Clone)]
struct NotificationConfig {
    #[allow(dead_code)]
    icon_path: Option<PathBuf>,
    #[cfg(windows)]
    app_id: String,
}

static CONFIG: OnceLock<NotificationConfig> = OnceLock::new();

/// 在应用启动阶段初始化通知资源：
/// 1. 将内置 128×128 PNG 图标落盘到应用数据目录的固定路径（仅首次或内容变更时写入）；
/// 2. 在 Windows 上写入当前用户 HKCU AUMID（无需管理员权限），确保安装版、便携版与开发态顶栏均显示 MuseLink 图标与名称。
pub(crate) fn init(profile: &RuntimeProfile) {
    let icon_path = materialize_icon_in_dir(&profile.home).ok();
    #[cfg(windows)]
    let app_id = {
        let aumid = windows_aumid(profile.is_development()).to_owned();
        let display_name = if profile.is_development() {
            "MuseLink (Dev)"
        } else {
            "MuseLink"
        };
        if let Some(path) = icon_path.as_deref() {
            let _ = register_hkcu_aumid(&aumid, display_name, path);
        }
        aumid
    };
    let _ = CONFIG.set(NotificationConfig {
        icon_path,
        #[cfg(windows)]
        app_id,
    });
}

#[cfg(any(windows, test))]
fn windows_aumid(is_development: bool) -> &'static str {
    if is_development {
        DEV_AUMID
    } else {
        PROD_AUMID
    }
}

/// 去除 Windows `\\?\` 扩展路径前缀，避免 WinRT Toast XML `file:///` 无法加载图标。
fn normalize_toast_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(raw) = path.to_str()
            && let Some(stripped) = raw.strip_prefix(r"\\?\")
            && !stripped.starts_with("UNC\\")
        {
            return PathBuf::from(stripped);
        }
    }
    path
}

fn materialize_icon_in_dir(dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let target = normalize_toast_path(dir.join(NOTIFICATION_ICON_FILENAME));
    if let Ok(existing) = std::fs::read(&target)
        && existing == NOTIFICATION_ICON_PNG
    {
        return Ok(target);
    }
    let tmp = dir.join(format!("{NOTIFICATION_ICON_FILENAME}.tmp"));
    std::fs::write(&tmp, NOTIFICATION_ICON_PNG)?;
    if let Err(err) = std::fs::rename(&tmp, &target) {
        // 目标被短时占用时退回直接覆写，仍保持尽力落盘
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(&target, NOTIFICATION_ICON_PNG).map_err(|_| err)?;
    }
    Ok(target)
}

#[cfg(not(target_os = "macos"))]
fn resolve_icon_path() -> Option<PathBuf> {
    if let Some(cfg) = CONFIG.get() {
        return cfg.icon_path.clone();
    }
    materialize_icon_in_dir(&std::env::temp_dir().join("muselink")).ok()
}

pub(crate) fn dispatch_action(app: &AppHandle, action: &NotificationAction) {
    match action {
        NotificationAction::FocusMain => focus_main_window(app),
        NotificationAction::OpenTasks { task_id } => {
            focus_main_window(app);
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.emit("navigate-to-tasks", task_id.clone());
            }
        }
        NotificationAction::OpenUpdatePrompt => {
            crate::updater::open_update_prompt(app);
        }
    }
}

fn focus_main_window(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            // 若此前处于全屏 Space，先清除 CanJoinAllSpaces 让 macOS 在激活时自动切回主窗口所在桌面
            if let Some(window) = handle.get_webview_window("main") {
                let _ = window.set_visible_on_all_workspaces(false);
            }
            let _ = crate::tray::open_main(&handle);
        });
    }
    #[cfg(not(target_os = "macos"))]
    {
        crate::tray::show_main(app);
    }
}

pub(crate) fn send(app: &AppHandle, payload: NotificationPayload) {
    #[cfg(windows)]
    {
        send_windows(app, payload);
    }
    #[cfg(not(windows))]
    {
        send_plugin(app, &payload);
    }
}

fn send_plugin(app: &AppHandle, payload: &NotificationPayload) {
    let mut builder = app
        .notification()
        .builder()
        .id(payload.id)
        .title(&payload.title)
        .body(&payload.body);
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(icon_path) = resolve_icon_path()
        && let Some(path_str) = icon_path.to_str()
    {
        builder = builder.icon(path_str);
    }
    let _ = builder.show();
}

#[cfg(windows)]
fn send_windows(app: &AppHandle, payload: NotificationPayload) {
    let app_handle = app.clone();
    let app_id = CONFIG
        .get()
        .map(|cfg| cfg.app_id.clone())
        .unwrap_or_else(|| PROD_AUMID.to_owned());
    let icon_path = resolve_icon_path();

    tauri::async_runtime::spawn_blocking(move || {
        use tauri_winrt_notification::{Duration, IconCrop, Sound, Toast};

        let mut toast = Toast::new(&app_id)
            .title(&payload.title)
            .text1(&payload.body)
            .sound(Some(Sound::Default))
            .duration(Duration::Short);

        if let Some(path) = icon_path.as_deref() {
            toast = toast.icon(path, IconCrop::Square, "MuseLink");
        }

        let click_handle = app_handle.clone();
        let click_action = payload.action.clone();
        toast = toast.on_activated(move |_| {
            dispatch_action(&click_handle, &click_action);
            Ok(())
        });

        if toast.show().is_err() {
            // 若 WinRT Toast 异常失败，静默回退至 Tauri 插件兜底，不丢失通知
            send_plugin(&app_handle, &payload);
        }
    });
}

#[cfg(windows)]
fn register_hkcu_aumid(aumid: &str, display_name: &str, icon_path: &Path) -> Result<(), u32> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
        RegCreateKeyExW, RegSetValueExW,
    };

    fn to_wide_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    unsafe fn set_reg_sz(hkey: HKEY, name: &str, value: &OsStr) -> Result<(), u32> {
        let wide_name = to_wide_null(OsStr::new(name));
        let wide_val = to_wide_null(value);
        let byte_len = u32::try_from(wide_val.len() * std::mem::size_of::<u16>()).unwrap_or(0);
        let status = unsafe {
            RegSetValueExW(
                hkey,
                wide_name.as_ptr(),
                0,
                REG_SZ,
                wide_val.as_ptr().cast::<u8>(),
                byte_len,
            )
        };
        if status == 0 { Ok(()) } else { Err(status) }
    }

    let subkey = format!(r"Software\Classes\AppUserModelId\{aumid}");
    let wide_subkey = to_wide_null(OsStr::new(&subkey));
    let mut hkey: HKEY = std::ptr::null_mut();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            wide_subkey.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        )
    };
    if status != 0 {
        return Err(status);
    }

    let result = unsafe {
        set_reg_sz(hkey, "DisplayName", OsStr::new(display_name))
            .and_then(|_| set_reg_sz(hkey, "IconUri", icon_path.as_os_str()))
            .and_then(|_| set_reg_sz(hkey, "IconBackgroundColor", OsStr::new("0")))
    };
    unsafe {
        RegCloseKey(hkey);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn materialize_icon_writes_and_reuses_embedded_png() {
        let dir = std::env::temp_dir().join(format!(
            "muselink-notif-icon-{}",
            crate::core::token::generate()
        ));
        let path = materialize_icon_in_dir(&dir).expect("should write icon");
        assert!(path.is_file());
        assert_eq!(std::fs::read(&path).unwrap(), NOTIFICATION_ICON_PNG);
        assert!(
            !path.to_string_lossy().starts_with(r"\\?\"),
            "toast icon path must not keep verbatim prefix"
        );

        // Overwrite with stale bytes and verify materialization refreshes it cleanly.
        std::fs::write(&path, b"stale").unwrap();
        let refreshed = materialize_icon_in_dir(&dir).expect("should refresh stale icon");
        assert_eq!(refreshed, path);
        assert_eq!(std::fs::read(&path).unwrap(), NOTIFICATION_ICON_PNG);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn windows_aumid_separates_prod_and_dev_profiles() {
        assert_eq!(windows_aumid(false), PROD_AUMID);
        assert_eq!(windows_aumid(true), DEV_AUMID);
        assert_ne!(windows_aumid(false), windows_aumid(true));
    }

    #[cfg(windows)]
    #[test]
    fn normalize_toast_path_strips_verbatim_drive_prefix_only() {
        assert_eq!(
            normalize_toast_path(PathBuf::from(r"\\?\C:\Users\Alice\icon.png")),
            PathBuf::from(r"C:\Users\Alice\icon.png")
        );
        assert_eq!(
            normalize_toast_path(PathBuf::from(r"C:\Users\Alice\icon.png")),
            PathBuf::from(r"C:\Users\Alice\icon.png")
        );
    }
}
