//! Windows System Tray (`tray-icon` + Win32 message pump) and native global hotkeys (`global-hotkey`).

use anyhow::Result;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::process::{Command, Stdio};
use std::str::FromStr as _;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIconBuilder};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
};

use crate::capture_session::{self, SessionLock};
use crate::config::Config;

pub fn is_autostart_enabled() -> bool {
    crate::windows::autostart::is_autostart_enabled()
}

pub fn set_autostart_enabled(enabled: bool) -> Result<()> {
    crate::windows::autostart::set_autostart_enabled(enabled)
}

pub fn is_tray_running() -> bool {
    let Ok(lock_path) = capture_session::state_path("tray.state") else {
        return false;
    };
    SessionLock::acquire(&lock_path).is_err()
}

pub fn spawn_tray_detached() {
    if is_tray_running() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe)
            .arg("tray")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

fn spawn_action(subcmd: &str) {
    if let Ok(exe) = std::env::current_exe()
        && let Ok(mut child) = Command::new(exe)
            .arg(subcmd)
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

fn windows_taskbar_uses_dark_theme() -> bool {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0"
        .encode_utf16()
        .collect();
    let value_name: Vec<u16> = "SystemUsesLightTheme\0".encode_utf16().collect();
    let mut data: u32 = 0;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value_name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut data).cast(),
            &raw mut size,
        )
    };
    if status != 0 { true } else { data == 0 }
}

fn build_tray_icon(is_dark_taskbar: bool) -> Result<Icon> {
    let size = 32u32;
    let rgba = hyshot_editor::renderer::render_app_icon_rgba_for_theme(size, is_dark_taskbar);
    Ok(Icon::from_rgba(rgba, size, size)?)
}

fn register_hotkey(mgr: &GlobalHotKeyManager, spec: &str) -> Option<u32> {
    let (mods, key) = hyshot_editor::parse_hotkey_spec(spec)?;
    let mut normalized = mods.join("+");
    if !normalized.is_empty() {
        normalized.push('+');
    }
    normalized.push_str(&key);
    let hk = HotKey::from_str(&normalized).ok()?;
    let id = hk.id();
    mgr.register(hk).ok()?;
    Some(id)
}

pub fn run_tray(debug: bool) -> Result<()> {
    let lock_path = capture_session::state_path("tray.state")?;
    let _lock = match SessionLock::acquire(&lock_path) {
        Ok(lock) => lock,
        Err(_) => {
            if debug {
                eprintln!("Hyshot tray is already running");
            }
            return Ok(());
        }
    };

    let menu = Menu::new();
    let item_capture = MenuItem::new("智能截图", true, None);
    let item_record = MenuItem::new("区域录屏", true, None);
    let item_longshot = MenuItem::new("滚动长截图", true, None);
    let item_ocr = MenuItem::new("文字识别 (OCR)", true, None);
    let item_studio = MenuItem::new("打开工作台", true, None);
    let item_settings = MenuItem::new("设置…", true, None);
    let item_quit = MenuItem::new("退出 Hyshot", true, None);

    menu.append(&item_capture)?;
    menu.append(&item_record)?;
    menu.append(&item_longshot)?;
    menu.append(&item_ocr)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&item_studio)?;
    menu.append(&item_settings)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&item_quit)?;

    let mut is_dark_taskbar = windows_taskbar_uses_dark_theme();
    let mut last_theme_check = std::time::Instant::now();
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_icon(build_tray_icon(is_dark_taskbar)?)
        .with_tooltip("Hyshot")
        .build()?;

    let config = Config::load().unwrap_or_default();
    let hotkey_mgr = GlobalHotKeyManager::new().ok();
    let hk_capture = hotkey_mgr
        .as_ref()
        .and_then(|m| register_hotkey(m, &config.hotkeys.capture));
    let hk_record = hotkey_mgr
        .as_ref()
        .and_then(|m| register_hotkey(m, &config.hotkeys.record));
    let hk_longshot = hotkey_mgr
        .as_ref()
        .and_then(|m| register_hotkey(m, &config.hotkeys.longshot));
    let hk_ocr = hotkey_mgr
        .as_ref()
        .and_then(|m| register_hotkey(m, &config.hotkeys.ocr));

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        while unsafe { PeekMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
            unsafe {
                TranslateMessage(&raw const msg);
                DispatchMessageW(&raw const msg);
            }
        }

        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if ev.id == item_capture.id() {
                spawn_action("capture");
            } else if ev.id == item_record.id() {
                spawn_action("record");
            } else if ev.id == item_longshot.id() {
                spawn_action("longshot");
            } else if ev.id == item_ocr.id() {
                spawn_action("ocr");
            } else if ev.id == item_studio.id() {
                spawn_action("studio");
            } else if ev.id == item_settings.id() {
                spawn_action("settings");
            } else if ev.id == item_quit.id() {
                return Ok(());
            }
        }

        while let Ok(ev) = GlobalHotKeyEvent::receiver().try_recv() {
            if ev.state != HotKeyState::Pressed {
                continue;
            }
            if Some(ev.id) == hk_capture {
                spawn_action("capture");
            } else if Some(ev.id) == hk_record {
                spawn_action("record");
            } else if Some(ev.id) == hk_longshot {
                spawn_action("longshot");
            } else if Some(ev.id) == hk_ocr {
                spawn_action("ocr");
            }
        }

        if last_theme_check.elapsed() >= std::time::Duration::from_secs(2) {
            last_theme_check = std::time::Instant::now();
            let now_dark = windows_taskbar_uses_dark_theme();
            if now_dark != is_dark_taskbar
                && let Ok(icon) = build_tray_icon(now_dark)
            {
                let _ = tray.set_icon(Some(icon));
                is_dark_taskbar = now_dark;
            }
        }

        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}
