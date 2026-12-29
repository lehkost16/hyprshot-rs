//! Native Wayland System Tray via org.kde.StatusNotifierItem + com.canonical.dbusmenu.

use anyhow::{Context, Result};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use zbus::{
    MatchRule,
    blocking::{Connection, MessageIterator},
    interface,
    object_server::SignalEmitter,
    zvariant::{ObjectPath, OwnedValue, Value},
};

use crate::capture::session::{self, SessionLock};

const ID_CAPTURE: i32 = 1;
const ID_PIN: i32 = 2;
const ID_RECORD: i32 = 3;
const ID_LONGSHOT: i32 = 4;
const ID_SEP_1: i32 = 5;
const ID_STUDIO: i32 = 7;
const ID_SETTINGS: i32 = 8;
const ID_SEP_2: i32 = 9;
const ID_QUIT: i32 = 10;
const ID_COLOR: i32 = 11;
const ID_OCR: i32 = 12;
const ID_SCAN: i32 = 13;
const ID_NOTE: i32 = 15;
const ID_NOTE_APPEND: i32 = 16;
const ID_NOTE_EMPTY: i32 = 17;
const ID_VOICE: i32 = 19;

fn root_menu_ids() -> &'static [i32] {
    &[
        // 舞台
        ID_PIN,
        ID_NOTE,
        ID_NOTE_APPEND,
        ID_NOTE_EMPTY,
        ID_SEP_1,
        // 采集与工具
        ID_CAPTURE,
        ID_RECORD,
        ID_LONGSHOT,
        ID_VOICE,
        ID_COLOR,
        ID_OCR,
        ID_SCAN,
        ID_SEP_2,
        // 中枢
        ID_STUDIO,
        ID_SETTINGS,
        ID_QUIT,
    ]
}

static MENU_REVISION: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

pub fn autostart_desktop_path() -> Option<PathBuf> {
    let config_dir = dirs::config_dir()?;
    Some(config_dir.join("autostart").join("slate-tray.desktop"))
}

pub fn is_autostart_enabled() -> bool {
    autostart_desktop_path().is_some_and(|p| p.exists())
}

pub fn set_autostart_enabled(enabled: bool) -> Result<()> {
    let path = autostart_desktop_path().context("Cannot determine autostart directory")?;
    if enabled {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let exe = std::env::current_exe()
            .ok()
            .and_then(|p| p.to_str().map(str::to_string))
            .unwrap_or_else(|| "slate".to_string());
        let exe_escaped = exe.replace('\\', "\\\\").replace('"', "\\\"");
        let contents = format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=Slate Tray\n\
             Name[zh_CN]=Slate 托盘\n\
             Comment=Slate desktop ephemeral stage system tray\n\
             Exec=\"{exe_escaped}\" tray\n\
             Icon=slate\n\
             Terminal=false\n\
             X-GNOME-Autostart-enabled=true\n"
        );
        fs::write(&path, contents)?;
    } else if path.exists() {
        fs::remove_file(&path)?;
    }
    Ok(())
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

    let quit = Arc::new((Mutex::new(false), Condvar::new()));
    let conn = Connection::session().context("Failed to connect to session D-Bus")?;
    let service_name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
    conn.request_name(service_name.as_str())
        .context("Failed to request StatusNotifierItem bus name")?;

    let initial_dark = detect_dark_tray_theme(&conn);
    let shared_pixmap = Arc::new(Mutex::new(build_slate_icon_pixmaps(initial_dark)));
    let sni = StatusNotifierItem {
        icon_pixmap: shared_pixmap.clone(),
    };
    let menu = DBusMenu { quit: quit.clone() };

    conn.object_server()
        .at("/StatusNotifierItem", sni)
        .context("Failed to register /StatusNotifierItem")?;
    conn.object_server()
        .at("/MenuBar", menu)
        .context("Failed to register /MenuBar")?;

    // Watch freedesktop appearance changes so the tray pixmap adapts live when switching light/dark mode.
    if let Ok(rule) = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.portal.Settings")
        .and_then(|b| b.member("SettingChanged"))
        .and_then(|b| b.arg(0, "org.freedesktop.appearance"))
        .and_then(|b| b.arg(1, "color-scheme"))
        .map(|b| b.build())
    {
        let theme_conn = conn.clone();
        let theme_pixmap = shared_pixmap.clone();
        if let Ok(mut stream) = MessageIterator::for_match_rule(rule, &theme_conn, Some(4)) {
            let mut last_dark = initial_dark;
            std::thread::Builder::new()
                .name("slate-tray-theme".into())
                .spawn(move || {
                    while let Some(Ok(msg)) = stream.next() {
                        let Ok((_, _, val)) =
                            msg.body().deserialize::<(String, String, OwnedValue)>()
                        else {
                            continue;
                        };
                        let Some(is_dark) = color_scheme_value_is_dark(&val) else {
                            continue;
                        };
                        if is_dark == last_dark {
                            continue;
                        }
                        last_dark = is_dark;
                        if let Ok(mut guard) = theme_pixmap.lock() {
                            *guard = build_slate_icon_pixmaps(is_dark);
                        }
                        if let Ok(iface_ref) = theme_conn
                            .object_server()
                            .interface::<_, StatusNotifierItem>("/StatusNotifierItem")
                        {
                            let emitter = iface_ref.signal_emitter();
                            let _ = zbus::block_on(async {
                                let sni = iface_ref.get();
                                let _ = sni.icon_pixmap_changed(emitter).await;
                                StatusNotifierItem::new_icon(emitter).await
                            });
                        }
                    }
                })
                .ok();
        }
    }

    // Subscribe before the initial watcher check so StatusNotifierWatcher restarts
    // between check and wait cannot be missed.
    if let Ok(rule) = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.DBus")
        .and_then(|b| b.member("NameOwnerChanged"))
        .and_then(|b| b.arg(0, "org.kde.StatusNotifierWatcher"))
        .map(|b| b.build())
    {
        let watch_conn = conn.clone();
        let reg_conn = conn.clone();
        let watch_service = service_name.clone();
        if let Ok(mut stream) = MessageIterator::for_match_rule(rule, &watch_conn, Some(4)) {
            let mut registered_owner: Option<String> = None;
            sync_watcher_registration(&reg_conn, &watch_service, &mut registered_owner, debug);
            std::thread::Builder::new()
                .name("slate-tray-watcher".into())
                .spawn(move || {
                    while let Some(Ok(_)) = stream.next() {
                        sync_watcher_registration(
                            &reg_conn,
                            &watch_service,
                            &mut registered_owner,
                            debug,
                        );
                    }
                })
                .ok();
        } else {
            let mut registered_owner: Option<String> = None;
            sync_watcher_registration(&conn, &service_name, &mut registered_owner, debug);
        }
    } else {
        let mut registered_owner: Option<String> = None;
        sync_watcher_registration(&conn, &service_name, &mut registered_owner, debug);
    }

    // Periodically run expired-media cleanup in the background when enabled in settings.
    let cleanup_quit = quit.clone();
    std::thread::Builder::new()
        .name("slate-tray-cleanup".into())
        .spawn(move || {
            let (lock, cvar) = &*cleanup_quit;
            let mut wait_secs = 15u64;
            loop {
                let guard = lock.lock().unwrap_or_else(|p| p.into_inner());
                let (guard, _) = cvar
                    .wait_timeout(guard, std::time::Duration::from_secs(wait_secs))
                    .unwrap_or_else(|p| p.into_inner());
                if *guard {
                    break;
                }
                drop(guard);
                if let Ok(cfg) = crate::config::Config::load() {
                    let _ = crate::hub::run_scheduled_cleanup_if_enabled(&cfg);
                }
                wait_secs = 6 * 3600;
            }
        })
        .ok();

    let (lock, cvar) = &*quit;
    let mut done = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    while !*done {
        done = cvar
            .wait(done)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
    }
    drop(done);

    crate::hub::quit_running_windows();

    Ok(())
}

fn watcher_owner(conn: &Connection) -> Option<String> {
    conn.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "GetNameOwner",
        &("org.kde.StatusNotifierWatcher",),
    )
    .ok()
    .and_then(|msg| msg.body().deserialize::<String>().ok())
}

fn sync_watcher_registration(
    conn: &Connection,
    service_name: &str,
    registered_owner: &mut Option<String>,
    debug: bool,
) {
    let current_owner = watcher_owner(conn);
    if current_owner.is_none() {
        *registered_owner = None;
        return;
    }
    if current_owner == *registered_owner {
        return;
    }
    let res = conn.call_method(
        Some("org.kde.StatusNotifierWatcher"),
        "/StatusNotifierWatcher",
        Some("org.kde.StatusNotifierWatcher"),
        "RegisterStatusNotifierItem",
        &(service_name,),
    );
    match res {
        Ok(_) => {
            *registered_owner = current_owner;
        }
        Err(err) if debug => {
            eprintln!("Warning: StatusNotifierWatcher registration returned: {err}");
        }
        Err(_) => {}
    }
}

#[cfg(test)]
fn reap_children_vec(children: &mut Vec<std::process::Child>) {
    children.retain_mut(|child| matches!(child.try_wait(), Ok(None)));
}

fn spawn_action(args: &[&str]) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if let Ok(mut child) = Command::new(exe)
        .args(args)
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

type IconPixmaps = Vec<(i32, i32, Vec<u8>)>;

struct StatusNotifierItem {
    icon_pixmap: Arc<Mutex<IconPixmaps>>,
}

#[interface(name = "org.kde.StatusNotifierItem")]
impl StatusNotifierItem {
    #[zbus(property)]
    fn category(&self) -> &'static str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &'static str {
        "slate"
    }

    #[zbus(property)]
    fn title(&self) -> &'static str {
        "Slate"
    }

    #[zbus(property)]
    fn status(&self) -> &'static str {
        "Active"
    }

    // Return empty `IconName` so hosts (Waybar, KDE, Swaybar, GNOME) use the adaptive
    // light/dark `IconPixmap` instead of overriding it with the dark squircle app launcher icon.
    #[zbus(property)]
    fn icon_name(&self) -> &'static str {
        ""
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        self.icon_pixmap
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'static> {
        ObjectPath::from_static_str_unchecked("/MenuBar")
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[allow(clippy::type_complexity)]
    #[zbus(property)]
    fn tool_tip(
        &self,
    ) -> (
        &'static str,
        Vec<(i32, i32, Vec<u8>)>,
        &'static str,
        &'static str,
    ) {
        ("slate", Vec::new(), "Slate", "左键智能截图 · 右键快捷菜单")
    }

    fn activate(&self, _x: i32, _y: i32) {
        spawn_action(&["capture"]);
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {
        spawn_action(&["studio"]);
    }

    fn context_menu(&self, _x: i32, _y: i32) {}

    fn scroll(&self, _delta: i32, _orientation: &str) {}
}

struct DBusMenu {
    quit: Arc<(Mutex<bool>, Condvar)>,
}

fn owned_str(s: &str) -> OwnedValue {
    Value::from(s).try_into().expect("string to OwnedValue")
}

fn owned_bool(b: bool) -> OwnedValue {
    Value::from(b).try_into().expect("bool to OwnedValue")
}

fn menu_item_props(id: i32) -> HashMap<String, OwnedValue> {
    let mut map = HashMap::new();
    match id {
        0 => {
            map.insert("children-display".into(), owned_str("submenu"));
        }
        ID_PIN => {
            map.insert("label".into(), owned_str("贴剪贴板浮卡"));
            map.insert("enabled".into(), owned_bool(true));
            map.insert("visible".into(), owned_bool(true));
        }
        ID_NOTE => {
            map.insert("label".into(), owned_str("工作便贴"));
            map.insert("enabled".into(), owned_bool(true));
            map.insert("visible".into(), owned_bool(true));
        }
        ID_NOTE_APPEND => {
            map.insert("label".into(), owned_str("追加剪贴板到便贴"));
            map.insert("enabled".into(), owned_bool(true));
            map.insert("visible".into(), owned_bool(true));
        }
        ID_NOTE_EMPTY => {
            map.insert("label".into(), owned_str("新建空白便贴"));
            map.insert("enabled".into(), owned_bool(true));
            map.insert("visible".into(), owned_bool(true));
        }
        ID_CAPTURE => {
            map.insert("label".into(), owned_str("智能截图"));
            map.insert("enabled".into(), owned_bool(true));
            map.insert("visible".into(), owned_bool(true));
        }
        ID_RECORD => {
            let active = session::has_live_session("record.json");
            map.insert(
                "label".into(),
                owned_str(if active {
                    "停止录屏"
                } else {
                    "区域录屏"
                }),
            );
            map.insert("enabled".into(), owned_bool(true));
            map.insert("visible".into(), owned_bool(true));
        }
        ID_LONGSHOT => {
            let active = session::has_live_session("longshot.json");
            map.insert(
                "label".into(),
                owned_str(if active {
                    "停止长图"
                } else {
                    "滚动长图"
                }),
            );
            map.insert("enabled".into(), owned_bool(true));
            map.insert("visible".into(), owned_bool(true));
        }
        ID_VOICE => {
            let active = session::singleton_pid("voice.json").is_some();
            map.insert(
                "label".into(),
                owned_str(if active {
                    "停止速记"
                } else {
                    "语音速记"
                }),
            );
            map.insert("enabled".into(), owned_bool(true));
            map.insert("visible".into(), owned_bool(true));
        }
        ID_COLOR => {
            map.insert("label".into(), owned_str("屏幕取色"));
            map.insert("enabled".into(), owned_bool(true));
            map.insert("visible".into(), owned_bool(true));
        }
        ID_OCR => {
            map.insert("label".into(), owned_str("识字翻译"));
            map.insert("enabled".into(), owned_bool(true));
            map.insert("visible".into(), owned_bool(true));
        }
        ID_SCAN => {
            map.insert("label".into(), owned_str("扫码识别"));
            map.insert("enabled".into(), owned_bool(true));
            map.insert("visible".into(), owned_bool(true));
        }
        ID_SEP_1 | ID_SEP_2 => {
            map.insert("type".into(), owned_str("separator"));
            map.insert("visible".into(), owned_bool(true));
        }
        ID_STUDIO => {
            map.insert("label".into(), owned_str("打开 Slate 舞台"));
            map.insert("enabled".into(), owned_bool(true));
            map.insert("visible".into(), owned_bool(true));
        }
        ID_SETTINGS => {
            map.insert("label".into(), owned_str("偏好设置"));
            map.insert("enabled".into(), owned_bool(true));
            map.insert("visible".into(), owned_bool(true));
        }
        ID_QUIT => {
            map.insert("label".into(), owned_str("退出托盘"));
            map.insert("enabled".into(), owned_bool(true));
            map.insert("visible".into(), owned_bool(true));
        }
        _ => {}
    }
    map
}

fn child_node(id: i32) -> OwnedValue {
    let tuple: (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>) =
        (id, menu_item_props(id), Vec::new());
    Value::from(tuple)
        .try_into()
        .expect("menu tuple to OwnedValue")
}

#[interface(name = "com.canonical.dbusmenu")]
impl DBusMenu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn text_direction(&self) -> &'static str {
        "ltr"
    }

    #[zbus(property)]
    fn status(&self) -> &'static str {
        "normal"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    #[allow(clippy::type_complexity)]
    fn get_layout(
        &self,
        parent_id: i32,
        _recursion_depth: i32,
        _property_names: Vec<String>,
    ) -> (u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>)) {
        let revision = MENU_REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if parent_id == 0 {
            let children: Vec<OwnedValue> =
                root_menu_ids().iter().copied().map(child_node).collect();
            (revision, (0, menu_item_props(0), children))
        } else {
            (
                revision,
                (parent_id, menu_item_props(parent_id), Vec::new()),
            )
        }
    }

    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        _property_names: Vec<String>,
    ) -> Vec<(i32, HashMap<String, OwnedValue>)> {
        ids.into_iter()
            .map(|id| (id, menu_item_props(id)))
            .collect()
    }

    fn get_property(&self, id: i32, name: String) -> OwnedValue {
        menu_item_props(id)
            .remove(&name)
            .unwrap_or_else(|| owned_str(""))
    }

    fn event(&self, id: i32, event_id: String, _data: OwnedValue, _timestamp: u32) {
        if event_id != "clicked" {
            return;
        }
        match id {
            ID_PIN => spawn_action(&["pin"]),
            ID_NOTE => spawn_action(&["note"]),
            ID_NOTE_APPEND => spawn_action(&["note", "--append"]),
            ID_NOTE_EMPTY => spawn_action(&["note", "--empty"]),
            ID_CAPTURE => spawn_action(&["capture"]),
            ID_RECORD => spawn_action(&["record"]),
            ID_LONGSHOT => spawn_action(&["longshot"]),
            ID_VOICE => spawn_action(&["voice"]),
            ID_COLOR => spawn_action(&["color"]),
            ID_OCR => spawn_action(&["ocr"]),
            ID_SCAN => spawn_action(&["scan"]),
            ID_STUDIO => spawn_action(&["studio"]),
            ID_SETTINGS => spawn_action(&["settings"]),
            ID_QUIT => {
                let (lock, cvar) = &*self.quit;
                let mut done = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                *done = true;
                cvar.notify_all();
            }
            _ => {}
        }
    }

    fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
        for (id, event_id, data, ts) in events {
            self.event(id, event_id, data, ts);
        }
        Vec::new()
    }

    fn about_to_show(&self, _id: i32) -> bool {
        true
    }

    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }
}

fn color_scheme_value_is_dark(value: &OwnedValue) -> Option<bool> {
    let raw = match &**value {
        Value::U32(v) => *v,
        Value::Value(inner) => match &**inner {
            Value::U32(v) => *v,
            _ => return None,
        },
        _ => return None,
    };
    match raw {
        1 => Some(true),  // prefer-dark
        2 => Some(false), // prefer-light
        _ => None,
    }
}

fn detect_dark_tray_theme(conn: &Connection) -> bool {
    let portal = conn
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.Settings"),
            "Read",
            &("org.freedesktop.appearance", "color-scheme"),
        )
        .ok()
        .and_then(|msg| msg.body().deserialize::<OwnedValue>().ok())
        .and_then(|val| color_scheme_value_is_dark(&val));
    portal.unwrap_or_else(|| slate_ui::ui::theme::StudioTheme::detect().is_dark)
}

/// Renders the refined Slate mark into antialiased 32×32 and 64×64 ARGB32
/// pixmaps tuned for light or dark panels on both standard and HiDPI Wayland bars.
fn build_slate_icon_pixmaps(is_dark_bg: bool) -> Vec<(i32, i32, Vec<u8>)> {
    vec![
        slate_ui::renderer::render_app_icon_argb32_for_theme(32, is_dark_bg),
        slate_ui::renderer::render_app_icon_argb32_for_theme(64, is_dark_bg),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_icon_pixmap_adapts_to_light_and_dark_themes() {
        let light = build_slate_icon_pixmaps(false);
        let dark = build_slate_icon_pixmaps(true);
        for (pixmaps, expect_bright) in [(light, false), (dark, true)] {
            assert_eq!(pixmaps.len(), 2);
            for ((w, h, bytes), expected) in pixmaps.iter().zip([32i32, 64i32]) {
                assert_eq!((*w, *h), (expected, expected));
                assert_eq!(bytes.len(), (*w * *h * 4) as usize);
                // Outer corner pixel and hollow center pixel are transparent; stroke pixels are drawn.
                assert_eq!(bytes[0], 0);
                let center_off = (((*h / 2) * *w + (*w / 2)) * 4) as usize;
                assert_eq!(bytes[center_off], 0);
                let (sum, count) = bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .fold((0u64, 0u64), |acc, px| {
                        if px[0] > 200 {
                            (
                                acc.0 + px[1] as u64 + px[2] as u64 + px[3] as u64,
                                acc.1 + 3,
                            )
                        } else {
                            acc
                        }
                    });
                assert!(count > 0);
                let avg_luma = sum / count;
                if expect_bright {
                    assert!(
                        avg_luma > 180,
                        "dark-bar icon should be bright, got {avg_luma}"
                    );
                } else {
                    assert!(
                        avg_luma < 120,
                        "light-bar icon should be dark, got {avg_luma}"
                    );
                }
            }
        }
    }

    #[test]
    fn tray_menu_groups_match_slate_stage_layout() {
        let ids = root_menu_ids();
        assert_eq!(
            ids,
            &[
                ID_PIN,
                ID_NOTE,
                ID_NOTE_APPEND,
                ID_NOTE_EMPTY,
                ID_SEP_1,
                ID_CAPTURE,
                ID_RECORD,
                ID_LONGSHOT,
                ID_VOICE,
                ID_COLOR,
                ID_OCR,
                ID_SCAN,
                ID_SEP_2,
                ID_STUDIO,
                ID_SETTINGS,
                ID_QUIT,
            ]
        );
        let label_of = |id: i32| -> String {
            let props = menu_item_props(id);
            props
                .get("label")
                .and_then(|v| String::try_from(v.clone()).ok())
                .unwrap_or_default()
        };
        assert_eq!(label_of(ID_PIN), "贴剪贴板浮卡");
        assert_eq!(label_of(ID_NOTE), "工作便贴");
        assert_eq!(label_of(ID_NOTE_APPEND), "追加剪贴板到便贴");
        assert_eq!(label_of(ID_NOTE_EMPTY), "新建空白便贴");
        assert_eq!(label_of(ID_CAPTURE), "智能截图");
        assert_eq!(label_of(ID_VOICE), "语音速记");
        assert_eq!(label_of(ID_COLOR), "屏幕取色");
        assert_eq!(label_of(ID_OCR), "识字翻译");
        assert_eq!(label_of(ID_SCAN), "扫码识别");
        assert_eq!(label_of(ID_STUDIO), "打开 Slate 舞台");
        assert_eq!(label_of(ID_SETTINGS), "偏好设置");
        assert_eq!(label_of(ID_QUIT), "退出托盘");
    }

    #[test]
    fn reap_children_drops_exited_processes() {
        let child = Command::new("true").spawn().expect("spawn true");
        let mut children = vec![child];
        for _ in 0..50 {
            reap_children_vec(&mut children);
            if children.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(children.is_empty(), "exited child should be reaped");
    }
}
