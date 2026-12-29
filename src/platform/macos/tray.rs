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
    #[name = "SlateTrayDelegate"]
    struct SlateTrayDelegate;

    unsafe impl NSObjectProtocol for SlateTrayDelegate {}

    unsafe impl NSApplicationDelegate for SlateTrayDelegate {
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn should_handle_reopen(&self, _sender: &NSApplication, has_visible: bool) -> bool {
            if !has_visible {
                spawn_action("studio");
            }
            false
        }
    }
);

impl SlateTrayDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let alloc = mtm.alloc::<Self>();
        unsafe { objc2::msg_send![alloc, init] }
    }
}
use std::process::{Command, Stdio};
use std::str::FromStr as _;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIconBuilder};

use crate::capture::session::{self, SessionLock};
use crate::config::Config;

pub fn is_autostart_enabled() -> bool {
    crate::platform::macos::autostart::is_autostart_enabled()
}

pub fn set_autostart_enabled(enabled: bool) -> Result<()> {
    crate::platform::macos::autostart::set_autostart_enabled(enabled)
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
    // 44x44 monochrome alpha mask (2x Retina for 22pt menu bar); macOS tints template images for light/dark bars.
    let size = 44u32;
    let rgba = slate_ui::renderer::render_app_mark_rgba(size, [0, 0, 0, 255], [0, 0, 0, 255]);
    Ok(Icon::from_rgba(rgba, size, size)?)
}

fn register_hotkey(mgr: &GlobalHotKeyManager, spec: &str) -> Option<u32> {
    let (mods, key) = slate_ui::parse_hotkey_spec(spec)?;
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

    let _delegate = if let Some(mtm) = MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        let delegate = SlateTrayDelegate::new(mtm);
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
        .with_icon_templated(build_tray_icon()?)
        .with_tooltip("Slate")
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
    let id_voice = item_voice.id().clone();
    let id_note = item_note.id().clone();
    let id_pin = item_pin.id().clone();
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
        } else if ev.id == id_voice {
            spawn_action("voice");
        } else if ev.id == id_note {
            spawn_action("note");
        } else if ev.id == id_pin {
            spawn_action("pin");
        } else if ev.id == id_studio {
            spawn_action("studio");
        } else if ev.id == id_settings {
            spawn_action("settings");
        } else if ev.id == id_quit {
            crate::hub::quit_running_windows();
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
