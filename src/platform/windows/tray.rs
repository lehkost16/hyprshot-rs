//! Windows System Tray (`tray-icon` + Win32 message pump) and native global hotkeys (`global-hotkey`).

use anyhow::Result;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::str::FromStr as _;
use std::time::Duration;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIconBuilder};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, OpenEventW, SetEvent, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
};

use crate::capture::session::{self, SessionLock};
use crate::config::Config;
use crate::platform::windows::process::CREATE_NO_WINDOW;

const HOTKEY_RELOAD_EVENT: &str = "Local\\slate-reload-hotkeys\0";

struct EventGuard(HANDLE);

impl Drop for EventGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CloseHandle(self.0) };
        }
    }
}

fn reload_event_name() -> Vec<u16> {
    HOTKEY_RELOAD_EVENT.encode_utf16().collect()
}

/// Signals the running Windows tray to reload hotkeys immediately after saving settings.
pub fn notify_hotkeys_changed() {
    let name = reload_event_name();
    let ev = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) };
    if !ev.is_null() {
        unsafe {
            SetEvent(ev);
            CloseHandle(ev);
        }
    }
}

pub fn is_autostart_enabled() -> bool {
    crate::platform::windows::autostart::is_autostart_enabled()
}

pub fn set_autostart_enabled(enabled: bool) -> Result<()> {
    crate::platform::windows::autostart::set_autostart_enabled(enabled)
}

pub fn is_tray_running() -> bool {
    let Ok(lock_path) = session::state_path("tray.state") else {
        return false;
    };
    SessionLock::acquire(&lock_path).is_err()
}

pub fn spawn_tray_detached() -> std::result::Result<(), String> {
    if is_tray_running() {
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|e| format!("无法获取程序路径: {e}"))?;
    Command::new(exe)
        .arg("tray")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("启动托盘失败: {e}"))
}

fn spawn_action(subcmd: &str) {
    if let Ok(exe) = std::env::current_exe()
        && let Ok(mut child) = Command::new(exe)
            .arg(subcmd)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

fn build_tray_icon() -> Result<Icon> {
    // Load the embedded full-color app icon at the exact DPI tray size so it stays legible on any taskbar.
    if let Ok(icon) = Icon::from_resource_name("IDI_ICON1", None) {
        return Ok(icon);
    }
    let img = image::load_from_memory_with_format(
        include_bytes!("../../../resources/slate.ico"),
        image::ImageFormat::Ico,
    )?
    .resize_exact(32, 32, image::imageops::FilterType::Lanczos3)
    .to_rgba8();
    Ok(Icon::from_rgba(img.into_raw(), 32, 32)?)
}

fn register_hotkey(mgr: &GlobalHotKeyManager, label: &str, spec: &str) -> Option<HotKey> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }
    let Some((mods, key)) = slate_ui::parse_hotkey_spec(trimmed) else {
        eprintln!("Warning: invalid hotkey spec for {label}: {trimmed:?}");
        return None;
    };
    let mut normalized = mods.join("+");
    if !normalized.is_empty() {
        normalized.push('+');
    }
    normalized.push_str(&key);
    let hk = match HotKey::from_str(&normalized) {
        Ok(hk) => hk,
        Err(err) => {
            eprintln!("Warning: failed to parse hotkey {label} ({normalized:?}): {err}");
            return None;
        }
    };
    if let Err(err) = mgr.register(hk) {
        eprintln!("Warning: failed to register hotkey {label} ({normalized:?}): {err}");
        return None;
    }
    Some(hk)
}

#[derive(Default)]
struct RegisteredHotkeys {
    capture: Option<HotKey>,
    record: Option<HotKey>,
    longshot: Option<HotKey>,
    ocr: Option<HotKey>,
}

impl RegisteredHotkeys {
    fn register(mgr: &GlobalHotKeyManager, config: &Config) -> Self {
        Self {
            capture: register_hotkey(mgr, "capture", &config.hotkeys.capture),
            record: register_hotkey(mgr, "record", &config.hotkeys.record),
            longshot: register_hotkey(mgr, "longshot", &config.hotkeys.longshot),
            ocr: register_hotkey(mgr, "ocr", &config.hotkeys.ocr),
        }
    }

    fn unregister_all(&mut self, mgr: &GlobalHotKeyManager) {
        for slot in [
            &mut self.capture,
            &mut self.record,
            &mut self.longshot,
            &mut self.ocr,
        ] {
            if let Some(hk) = slot.take() {
                let _ = mgr.unregister(hk);
            }
        }
    }
}

pub fn run_tray(debug: bool) -> Result<()> {
    let lock_path = session::state_path("tray.state")?;
    let _lock = match SessionLock::acquire(&lock_path) {
        Ok(lock) => lock,
        Err(_) => {
            if debug {
                eprintln!("Slate tray is already running");
            }
            return Ok(());
        }
    };

    let menu = Menu::new();
    let item_capture = MenuItem::new("智能截图", true, None);
    let item_record = MenuItem::new("区域录屏", true, None);
    let item_longshot = MenuItem::new("滚动长图", true, None);
    let item_voice = MenuItem::new("语音速记", true, None);
    let item_note = MenuItem::new("工作便贴", true, None);
    let item_pin = MenuItem::new("贴剪贴板", true, None);
    let item_studio = MenuItem::new("打开工作台", true, None);
    let item_settings = MenuItem::new("偏好设置", true, None);
    let item_quit = MenuItem::new("退出", true, None);

    menu.append(&item_capture)?;
    menu.append(&item_record)?;
    menu.append(&item_longshot)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&item_voice)?;
    menu.append(&item_note)?;
    menu.append(&item_pin)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&item_studio)?;
    menu.append(&item_settings)?;
    menu.append(&item_quit)?;

    let _tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_icon(build_tray_icon()?)
        .with_tooltip("Slate")
        .build()?;

    let config = Config::load().unwrap_or_default();
    let hotkey_mgr = match GlobalHotKeyManager::new() {
        Ok(mgr) => Some(mgr),
        Err(err) => {
            eprintln!("Warning: failed to initialize global hotkey manager: {err}");
            None
        }
    };
    let mut hotkeys = hotkey_mgr
        .as_ref()
        .map(|m| RegisteredHotkeys::register(m, &config))
        .unwrap_or_default();
    let reload_name = reload_event_name();
    let reload_event =
        EventGuard(unsafe { CreateEventW(std::ptr::null(), 0, 0, reload_name.as_ptr()) });

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        while unsafe { PeekMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
            unsafe {
                TranslateMessage(&raw const msg);
                DispatchMessageW(&raw const msg);
            }
        }

        // Event-driven reload triggered by Settings UI (zero disk polling).
        if let Some(mgr) = hotkey_mgr.as_ref()
            && !reload_event.0.is_null()
            && unsafe { WaitForSingleObject(reload_event.0, 0) } == WAIT_OBJECT_0
            && let Ok(next_cfg) = Config::load()
        {
            hotkeys.unregister_all(mgr);
            hotkeys = RegisteredHotkeys::register(mgr, &next_cfg);
        }

        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if ev.id == item_capture.id() {
                spawn_action("capture");
            } else if ev.id == item_record.id() {
                spawn_action("record");
            } else if ev.id == item_longshot.id() {
                spawn_action("longshot");
            } else if ev.id == item_voice.id() {
                spawn_action("voice");
            } else if ev.id == item_note.id() {
                spawn_action("note");
            } else if ev.id == item_pin.id() {
                spawn_action("pin");
            } else if ev.id == item_studio.id() {
                spawn_action("studio");
            } else if ev.id == item_settings.id() {
                spawn_action("settings");
            } else if ev.id == item_quit.id() {
                crate::hub::quit_running_windows();
                return Ok(());
            }
        }

        while let Ok(ev) = GlobalHotKeyEvent::receiver().try_recv() {
            if ev.state != HotKeyState::Pressed {
                continue;
            }
            if hotkeys.capture.map(|h| h.id()) == Some(ev.id) {
                spawn_action("capture");
            } else if hotkeys.record.map(|h| h.id()) == Some(ev.id) {
                spawn_action("record");
            } else if hotkeys.longshot.map(|h| h.id()) == Some(ev.id) {
                spawn_action("longshot");
            } else if hotkeys.ocr.map(|h| h.id()) == Some(ev.id) {
                spawn_action("ocr");
            }
        }

        std::thread::sleep(Duration::from_millis(25));
    }
}
