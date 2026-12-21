//! macOS Menu Bar tray (`tray-icon` + `muda`), `Accessory` activation policy (no Dock icon),
//! and built-in Carbon global hotkeys (`global-hotkey`, no Accessibility permission required).

use anyhow::Result;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class};
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate};
use objc2_foundation::{NSObject, NSObjectProtocol};

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "HyshotTrayDelegate"]
    struct HyshotTrayDelegate;

    unsafe impl NSObjectProtocol for HyshotTrayDelegate {}

    unsafe impl NSApplicationDelegate for HyshotTrayDelegate {
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn should_handle_reopen(&self, _sender: &NSApplication, has_visible: bool) -> bool {
            if !has_visible {
                spawn_action("studio");
            }
            false
        }
    }
);

impl HyshotTrayDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let alloc = mtm.alloc::<Self>();
        unsafe { objc2::msg_send![alloc, init] }
    }
}
use std::process::{Command, Stdio};
use std::str::FromStr as _;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIconBuilder};

use crate::capture_session::{self, SessionLock};
use crate::config::Config;

pub fn is_autostart_enabled() -> bool {
    crate::macos::autostart::is_autostart_enabled()
}

pub fn set_autostart_enabled(enabled: bool) -> Result<()> {
    crate::macos::autostart::set_autostart_enabled(enabled)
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

fn build_tray_icon() -> Result<Icon> {
    // 32x32 crisp monochrome aperture mark suitable for macOS menu bar.
    let size = 32usize;
    let mut rgba = vec![0u8; size * size * 4];
    let c = 15.5f32;
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - c;
            let dy = y as f32 - c;
            let r = (dx * dx + dy * dy).sqrt();
            let on_ring = (10.0..=13.5).contains(&r);
            let on_dot = r <= 4.0;
            let alpha = if on_ring || on_dot { 255u8 } else { 0u8 };
            let off = (y * size + x) * 4;
            rgba[off] = 255;
            rgba[off + 1] = 255;
            rgba[off + 2] = 255;
            rgba[off + 3] = alpha;
        }
    }
    Ok(Icon::from_rgba(rgba, size as u32, size as u32)?)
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

    let _delegate = if let Some(mtm) = MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        let delegate = HyshotTrayDelegate::new(mtm);
        let proto: &ProtocolObject<dyn NSApplicationDelegate> =
            ProtocolObject::from_ref(&*delegate);
        app.setDelegate(Some(proto));
        Some(delegate)
    } else {
        None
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

    let _tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_icon(build_tray_icon()?)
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

    let id_capture = item_capture.id().clone();
    let id_record = item_record.id().clone();
    let id_longshot = item_longshot.id().clone();
    let id_ocr = item_ocr.id().clone();
    let id_studio = item_studio.id().clone();
    let id_settings = item_settings.id().clone();
    let id_quit = item_quit.id().clone();
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |ev| {
        if ev.id == id_capture {
            spawn_action("capture");
        } else if ev.id == id_record {
            spawn_action("record");
        } else if ev.id == id_longshot {
            spawn_action("longshot");
        } else if ev.id == id_ocr {
            spawn_action("ocr");
        } else if ev.id == id_studio {
            spawn_action("studio");
        } else if ev.id == id_settings {
            spawn_action("settings");
        } else if ev.id == id_quit {
            if let Some(mtm) = MainThreadMarker::new() {
                NSApplication::sharedApplication(mtm).terminate(None);
            } else {
                std::process::exit(0);
            }
        }
    })));

    GlobalHotKeyEvent::set_event_handler(Some(move |ev: GlobalHotKeyEvent| {
        if ev.state != HotKeyState::Pressed {
            return;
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
    }));

    // Run the full AppKit event loop so status-item clicks, menus, hotkeys, and reopen events dispatch natively.
    let _hotkey_mgr = hotkey_mgr;
    if let Some(mtm) = MainThreadMarker::new() {
        NSApplication::sharedApplication(mtm).run();
    }
    Ok(())
}
