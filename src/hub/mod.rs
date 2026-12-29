//! Bridges root CLI/config/session state with the standalone GPUI Hub window.

use anyhow::{Context, Result};
use slate_hub::{
    HealthCheckItem, HubAction, HubConfig, HubExternalTool, HubOptions, HubRecentItem,
    HubRuntimeStatus, HubTab, RecentKind,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, SystemTime};

use crate::capture::session;
use crate::config::{self, Config, ExternalToolConfig};

fn hub_tab_key(tab: HubTab) -> &'static str {
    match tab {
        HubTab::Capture => "capture",
        HubTab::History => "history",
        HubTab::Settings => "settings",
    }
}

fn try_focus_existing_hub(initial_tab: HubTab) -> bool {
    let cmd = slate_core::StageIpcCommand::ActivateTab {
        id: hub_tab_key(initial_tab).to_string(),
    };
    if slate_core::send_hub_ipc(&cmd) {
        if let Some(pid) = session::singleton_pid("hub.json") {
            let _ = crate::platform::compositor::focus_window_by_pid(pid);
        }
        return true;
    }
    // If another Hub instance just spawned and hasn't bound `hub.sock` yet, wait briefly before yielding.
    if let Some(pid) = session::singleton_pid("hub.json") {
        for _ in 0..8 {
            sleep(Duration::from_millis(35));
            if slate_core::send_hub_ipc(&cmd) {
                let _ = crate::platform::compositor::focus_window_by_pid(pid);
                return true;
            }
        }
        let _ = crate::platform::compositor::focus_window_by_pid(pid);
        return true;
    }
    false
}

pub fn quit_running_windows() {
    let sent_hub = slate_core::send_hub_ipc(&slate_core::StageIpcCommand::Close);
    let sent_note = slate_core::send_stage_ipc(&slate_core::StageIpcCommand::Close);
    if sent_hub || sent_note {
        // Give GPUI windows a short window to flush workspace state and exit cleanly via IPC.
        for _ in 0..12 {
            let hub_alive = session::singleton_pid("hub.json").is_some();
            let note_alive = session::singleton_pid("note.json").is_some();
            if !hub_alive && !note_alive {
                break;
            }
            sleep(Duration::from_millis(25));
        }
    }
    for singleton in ["hub.json", "note.json", "voice.json"] {
        let _ = session::try_stop_singleton(singleton);
    }
}

pub fn run_scheduled_cleanup_if_enabled(config: &Config) -> slate_core::CleanupReport {
    if !config.capture.auto_cleanup {
        return slate_core::CleanupReport::default();
    }
    run_cleanup_for_days(config, config.capture.auto_cleanup_days.max(1))
}

fn run_cleanup_for_days(config: &Config, retention_days: u32) -> slate_core::CleanupReport {
    let s_dir = config::get_screenshots_dir(config, false).unwrap_or_else(|_| PathBuf::from("."));
    let r_dir = config::get_recordings_dir(config, false).unwrap_or_else(|_| PathBuf::from("."));
    let favs = slate_core::load_favorites();
    slate_core::cleanup_expired_media_in_dirs(
        &[s_dir.as_path(), r_dir.as_path()],
        retention_days,
        &favs,
        slate_core::now_unix_secs(),
    )
}

pub fn run(initial_tab: HubTab, debug: bool, config: &Config) -> Result<()> {
    if try_focus_existing_hub(initial_tab) {
        return Ok(());
    }
    let _hub_guard = session::register_current_singleton("hub.json").ok();

    let _ = run_scheduled_cleanup_if_enabled(config);

    let screenshots_dir_resolved =
        config::get_screenshots_dir(config, debug).unwrap_or_else(|_| PathBuf::from("."));
    let recordings_dir_resolved =
        config::get_recordings_dir(config, debug).unwrap_or_else(|_| PathBuf::from("."));

    let recording_active = session::has_live_session("record.json");
    let longshot_active = session::has_live_session("longshot.json");
    let voice_active = session::singleton_pid("voice.json").is_some();
    let tray_running = crate::platform::tray::is_tray_running();
    let tray_autostart = crate::platform::tray::is_autostart_enabled();

    let recent_items =
        collect_recent_items(&screenshots_dir_resolved, &recordings_dir_resolved, 120);
    let health_checks = run_health_checks(config);
    let base_config = config.clone();

    let on_save = Arc::new(move |hub_cfg: &HubConfig| -> Result<()> {
        let mut updated = if Config::exists() {
            Config::load().unwrap_or_else(|_| base_config.clone())
        } else {
            base_config.clone()
        };
        let prev_hotkeys = updated.hotkeys.clone();
        let prev_stage = updated.stage.clone();
        apply_hub_config(&mut updated, hub_cfg);
        updated.stage.sanitize();
        updated.record.sanitize();
        updated.ocr.sanitize();
        updated.voice.sanitize();
        updated.save().context("Failed to write config.toml")?;
        if updated.stage != prev_stage {
            slate_core::apply_stage_defaults_to_workspace(
                updated.stage.note_tint(),
                updated.stage.default_font_size,
                updated.stage.default_opacity,
                updated.stage.default_monospace,
            );
            let _ = slate_core::send_stage_ipc(&slate_core::StageIpcCommand::Reload);
        }
        #[cfg(target_os = "windows")]
        if updated.hotkeys != prev_hotkeys {
            crate::platform::tray::notify_hotkeys_changed();
        }
        #[cfg(not(target_os = "windows"))]
        let _ = prev_hotkeys;
        Ok(())
    });

    let on_open_path = Arc::new(|path: &Path| {
        if !path.exists() && path.extension().is_none() {
            let _ = fs::create_dir_all(path);
        }
        crate::stage::save::open_path(path);
    });

    let on_copy_image = Arc::new(|path: &Path| -> Result<()> {
        let bytes = fs::read(path).with_context(|| format!("无法读取图片 {}", path.display()))?;
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return slate_ui::clipboard::copy_png_bytes_to_clipboard(&bytes);
        }
        if slate_ui::renderer::is_gif_magic(&bytes) {
            return slate_ui::clipboard::copy_gif_bytes_to_clipboard(&bytes);
        }
        let img = image::load_from_memory(&bytes)
            .with_context(|| format!("无法解析图片 {}", path.display()))?
            .to_rgba8();
        slate_ui::clipboard::copy_to_clipboard(&img)
    });

    let on_delete_file = Arc::new(|path: &Path| -> Result<()> {
        anyhow::ensure!(path.is_file(), "目标不是有效文件");
        fs::remove_file(path).with_context(|| format!("删除失败: {}", path.display()))?;
        Ok(())
    });

    let on_toggle_tray_autostart = Arc::new(crate::platform::tray::set_autostart_enabled);
    let on_launch_tray = Arc::new(crate::platform::tray::spawn_tray_detached);
    let on_refresh_recent =
        Arc::new(|s_dir: &Path, r_dir: &Path| collect_recent_items(s_dir, r_dir, 120));
    let on_refresh_status = Arc::new(|| {
        (
            session::has_live_session("record.json"),
            session::has_live_session("longshot.json"),
            session::singleton_pid("voice.json").is_some(),
            crate::platform::tray::is_tray_running(),
        )
    });
    let on_dispatch_detached =
        Arc::new(move |action: HubAction| spawn_hub_action(action, debug, false));
    let on_decode_video_preview: slate_hub::DecodeVideoPreviewCallback =
        Arc::new(|path: &Path, max_w: u32, max_h: u32| {
            #[cfg(target_os = "linux")]
            {
                crate::capture::record::libav_sink::decode_video_preview_frames(path, max_w, max_h)
                    .and_then(|frames| slate_ui::renderer::rgba_frames_to_render_image(&frames))
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = (path, max_w, max_h);
                None
            }
        });
    let cleanup_cfg = config.clone();
    let on_run_cleanup: slate_hub::RunCleanupCallback = Arc::new(move |days: u32| {
        let cfg = Config::load().unwrap_or_else(|_| cleanup_cfg.clone());
        run_cleanup_for_days(&cfg, days.max(1))
    });

    let screen_size = crate::platform::compositor::focused_monitor()
        .ok()
        .map(|m| (m.width as f32, m.height as f32));

    let catalog_items = build_catalog_items(&recent_items);
    let action = slate_hub::run_hub(HubOptions {
        initial_tab,
        screen_size,
        config: to_hub_config(config),
        default_config: to_hub_config(&Config::default()),
        status: HubRuntimeStatus {
            recording_active,
            longshot_active,
            voice_active,
            tray_running,
            tray_autostart,
            ocr_available: slate_ui::ocr::is_available_for(&config.ocr),
            translator_available: slate_ui::ocr::is_translator_available(),
            screenshots_dir_resolved,
            recordings_dir_resolved,
            recent_items,
            catalog_items,
            health_checks,
        },
        on_save,
        on_open_path,
        on_copy_image,
        on_delete_file,
        on_refresh_recent,
        on_refresh_status,
        on_dispatch_detached,
        on_toggle_tray_autostart,
        on_launch_tray,
        on_decode_video_preview,
        on_run_cleanup,
    })?;

    // Release singleton lock before spawning a follow-up action so a new Hub can open cleanly.
    drop(_hub_guard);

    if let Some(action) = action {
        spawn_hub_action(action, debug, true)?;
    }

    Ok(())
}

/// Spawns a Hub action in a fresh process. Fullscreen captures wait briefly after Hub closes
/// so the Wayland compositor finishes unmapping the Hub window before grabbing frames.
fn spawn_hub_action(action: HubAction, debug: bool, wait_for_unmap: bool) -> Result<()> {
    if let HubAction::OpenPath(path) = action {
        crate::stage::save::open_path(&path);
        return Ok(());
    }

    if wait_for_unmap
        && !action.is_detached()
        && !(cfg!(target_os = "linux") && matches!(action, HubAction::Record | HubAction::Longshot))
    {
        // Clear compositor `windowsOut` animations cleanly before grabbing frames.
        sleep(Duration::from_millis(380));
    }

    let exe = std::env::current_exe().context("Cannot locate slate executable")?;
    let mut cmd = Command::new(exe);
    if debug {
        cmd.arg("--debug");
    }

    match action {
        HubAction::SmartCapture => {
            cmd.arg("capture");
        }
        HubAction::SmartCaptureDelayed(secs) => {
            cmd.args(["capture", "--delay", &secs.to_string()]);
        }
        HubAction::ColorPicker => {
            cmd.arg("color");
        }
        HubAction::Ocr => {
            cmd.arg("ocr");
        }
        HubAction::OcrWindow => {
            cmd.args(["ocr", "--window"]);
        }
        HubAction::OcrFile(path) => {
            cmd.args(["ocr-result", "--file"]).arg(path);
        }
        HubAction::ScanQr => {
            cmd.arg("scan");
        }
        HubAction::GenerateQr(Some(text)) => {
            cmd.arg("qr").arg(text);
        }
        HubAction::GenerateQr(None) => {
            cmd.arg("qr");
        }
        HubAction::PinClipboard => {
            cmd.arg("pin");
        }
        HubAction::PinText(text) => {
            cmd.args(["pin", "--text"]).arg(text);
        }
        HubAction::VoiceNote => {
            cmd.arg("voice");
        }
        HubAction::StickyNote => {
            cmd.arg("note");
        }
        HubAction::NewEmptyStickyNote => {
            cmd.args(["note", "--empty"]);
        }
        HubAction::StickyNoteTab(id) => {
            cmd.args(["note", "--tab"]).arg(id);
        }
        HubAction::AppendClipboardToNote(id) => {
            slate_core::activate_sticky_tab(&id);
            cmd.args(["note", "--append"]);
        }
        HubAction::AnnotateNoteCard(text) => {
            let trimmed = text.trim();
            anyhow::ensure!(!trimmed.is_empty(), "便贴内容为空");
            let rgba = slate_ui::renderer::render_text_card(trimmed);
            let path = slate_stage::shell::stage_handoff_png(&rgba, "hub-note")?;
            cmd.arg("edit").arg(path);
        }
        HubAction::PinFile(path) => {
            cmd.arg("pin").arg(path);
        }
        HubAction::Longshot => {
            cmd.arg("longshot");
        }
        HubAction::Record => {
            cmd.arg("record");
        }
        HubAction::AbortSession(kind) => {
            cmd.args(["abort-session", "--kind", &kind]);
        }
        HubAction::External(name) => {
            cmd.arg("external").arg(name);
        }
        HubAction::EditFile(path) => {
            cmd.arg("edit").arg(path);
        }
        HubAction::OpenPath(_) => unreachable!(),
    }

    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(if debug {
            Stdio::inherit()
        } else {
            Stdio::null()
        })
        .spawn()
        .context("Failed to launch selected capture action")?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });

    Ok(())
}

fn run_health_checks(config: &Config) -> Vec<HealthCheckItem> {
    #[cfg(target_os = "macos")]
    {
        let (capture_proto, capture_ok) = crate::platform::screen_capture::probe_capture_protocol();
        let input_ok = crate::capture::record::input_overlay::is_evdev_readable();
        vec![
            HealthCheckItem {
                name: format!("屏幕录制权限（{capture_proto}）"),
                ok: capture_ok,
            },
            HealthCheckItem {
                name: "输入监控权限（键位浮层）".to_string(),
                ok: input_ok,
            },
            HealthCheckItem {
                name: "系统剪贴板".to_string(),
                ok: slate_ui::clipboard::is_available(),
            },
            HealthCheckItem {
                name: "离线文字识别".to_string(),
                ok: slate_ui::ocr::is_available_for(&config.ocr),
            },
        ]
    }
    #[cfg(target_os = "windows")]
    {
        let (capture_proto, capture_ok) = crate::platform::screen_capture::probe_capture_protocol();
        let mf_ok = crate::platform::windows::mf_sink::is_available();
        vec![
            HealthCheckItem {
                name: format!("屏幕捕获（{capture_proto}）"),
                ok: capture_ok,
            },
            HealthCheckItem {
                name: "系统剪贴板".to_string(),
                ok: slate_ui::clipboard::is_available(),
            },
            HealthCheckItem {
                name: "视频编码器（MP4 录屏）".to_string(),
                ok: mf_ok,
            },
            HealthCheckItem {
                name: "离线文字识别".to_string(),
                ok: slate_ui::ocr::is_available_for(&config.ocr),
            },
        ]
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let wayland_ok = std::env::var_os("WAYLAND_DISPLAY").is_some();
        let (capture_proto, capture_ok) = crate::platform::screen_capture::probe_capture_protocol();
        let wl_clip_ok = slate_ui::clipboard::is_available();
        let backend_name = crate::platform::compositor::active_backend_name();

        vec![
            HealthCheckItem {
                name: format!("屏幕捕获（{capture_proto}）"),
                ok: capture_ok,
            },
            HealthCheckItem {
                name: format!("桌面合成器（{backend_name}）"),
                ok: wayland_ok,
            },
            HealthCheckItem {
                name: "系统剪贴板".to_string(),
                ok: wl_clip_ok,
            },
            HealthCheckItem {
                name: "离线文字识别".to_string(),
                ok: slate_ui::ocr::is_available_for(&config.ocr),
            },
            HealthCheckItem {
                name: "离线语音速记".to_string(),
                ok: slate_ui::asr::is_available_for(&config.voice),
            },
        ]
    }
}

pub(crate) fn to_hub_config(config: &Config) -> HubConfig {
    let external: BTreeMap<String, HubExternalTool> = config
        .external
        .iter()
        .map(|(k, v)| {
            (
                k.clone(),
                HubExternalTool {
                    command: v.command.clone(),
                },
            )
        })
        .collect();

    HubConfig {
        launch: config.app.launch.clone(),
        notification: config.capture.notification,
        file_type: config.capture.file_type.clone(),
        filename_template: config.capture.filename_template.clone(),
        self_timer_seconds: config.capture.self_timer_seconds,
        auto_cleanup: config.capture.auto_cleanup,
        auto_cleanup_days: config.capture.auto_cleanup_days,
        stage: config.stage.clone(),
        editor: config.editor.clone(),
        ocr: config.ocr.clone(),
        voice: config.voice.clone(),
        external,
        longshot_fps: config.longshot.fps,
        longshot_after_save: config.longshot.after_save.clone(),
        longshot_direction: config.longshot.direction.clone(),
        record_hide_cursor: config.record.hide_cursor,
        record_fps: config.record.fps,
        record_quality: config.record.quality.clone(),
        record_audio: config.record.audio,
        record_show_keys: config.record.show_keys,
        record_keys_position: config.record.keys_position.clone(),
        record_format: config.record.format.clone(),
        record_after_save: config.record.after_save.clone(),
        hotkeys_capture: config.hotkeys.capture.clone(),
        hotkeys_record: config.hotkeys.record.clone(),
        hotkeys_longshot: config.hotkeys.longshot.clone(),
        hotkeys_ocr: config.hotkeys.ocr.clone(),
    }
}

pub(crate) fn apply_hub_config(config: &mut Config, hub: &HubConfig) {
    config.app.launch = hub.launch.clone();
    config.capture.notification = hub.notification;
    config.capture.file_type = hub.file_type.clone();
    config.capture.filename_template = hub.filename_template.clone();
    config.capture.self_timer_seconds = hub.self_timer_seconds;
    config.capture.auto_cleanup = hub.auto_cleanup;
    config.capture.auto_cleanup_days = hub.auto_cleanup_days.clamp(1, 365);
    config.stage = hub.stage.clone();
    config.stage.sanitize();
    config.editor = hub.editor.clone();
    config.ocr = hub.ocr.clone();
    config.ocr.sanitize();
    config.voice = hub.voice.clone();
    config.voice.sanitize();
    config.external = hub
        .external
        .iter()
        .map(|(name, tool)| {
            (
                name.clone(),
                ExternalToolConfig {
                    command: tool.command.clone(),
                },
            )
        })
        .collect();
    config.longshot.fps = hub.longshot_fps;
    config.longshot.after_save =
        slate_ui::normalize_longshot_after_save_key(&hub.longshot_after_save).to_string();
    config.longshot.direction =
        slate_ui::normalize_longshot_direction_key(&hub.longshot_direction).to_string();
    config.record.hide_cursor = hub.record_hide_cursor;
    config.record.fps = hub.record_fps;
    config.record.quality = hub.record_quality.clone();
    config.record.audio = hub.record_audio;
    config.record.show_keys = hub.record_show_keys;
    config.record.keys_position =
        slate_ui::normalize_record_keys_position_key(&hub.record_keys_position).to_string();
    config.record.format = hub.record_format.clone();
    config.record.after_save =
        slate_ui::normalize_record_after_save_key(&hub.record_after_save).to_string();
    if hub.hotkeys_capture.trim().is_empty()
        || slate_ui::parse_hotkey_spec(&hub.hotkeys_capture).is_some()
    {
        config.hotkeys.capture = hub.hotkeys_capture.trim().to_string();
    }
    if hub.hotkeys_record.trim().is_empty()
        || slate_ui::parse_hotkey_spec(&hub.hotkeys_record).is_some()
    {
        config.hotkeys.record = hub.hotkeys_record.trim().to_string();
    }
    if hub.hotkeys_longshot.trim().is_empty()
        || slate_ui::parse_hotkey_spec(&hub.hotkeys_longshot).is_some()
    {
        config.hotkeys.longshot = hub.hotkeys_longshot.trim().to_string();
    }
    if hub.hotkeys_ocr.trim().is_empty() || slate_ui::parse_hotkey_spec(&hub.hotkeys_ocr).is_some()
    {
        config.hotkeys.ocr = hub.hotkeys_ocr.trim().to_string();
    }
}

fn build_catalog_items(recent_items: &[HubRecentItem]) -> Vec<slate_core::StageItem> {
    let media = recent_items
        .iter()
        .map(HubRecentItem::to_stage_item)
        .collect();
    slate_core::StageCatalog::from_media_and_workspace(media).into_items()
}

fn collect_recent_items(
    screenshots_dir: &Path,
    recordings_dir: &Path,
    limit: usize,
) -> Vec<HubRecentItem> {
    let mut entries: Vec<(SystemTime, HubRecentItem)> = Vec::new();
    let same_dir = screenshots_dir == recordings_dir;
    let dirs: Vec<(&Path, bool)> = if same_dir {
        vec![(screenshots_dir, false)]
    } else {
        vec![(screenshots_dir, false), (recordings_dir, true)]
    };

    for (dir, is_recordings_dir) in dirs {
        let Ok(read_dir) = fs::read_dir(dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            let Some(name) = path
                .file_name()
                .and_then(|s| s.to_str())
                .map(str::to_string)
            else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let Some(kind) = classify_media_item(&path, is_recordings_dir, same_dir) else {
                continue;
            };
            #[cfg(target_os = "linux")]
            if kind == RecentKind::Video
                && path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("mp4"))
                && let Some(poster) = slate_ui::video_poster_path(&path)
                && !poster.exists()
                && let Some(rgba) =
                    crate::capture::record::libav_sink::decode_first_video_frame_rgba(&path, 480)
            {
                crate::capture::record::sink::write_video_poster(
                    &poster,
                    rgba.as_raw(),
                    rgba.width(),
                    rgba.height(),
                );
            }
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let modified_secs = modified
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let size_bytes = meta.len();
            let size_label = format_file_size(size_bytes);
            entries.push((
                modified,
                HubRecentItem {
                    path,
                    name,
                    kind,
                    age_label: slate_core::format_relative_age_secs(modified_secs),
                    size_label,
                    modified_secs,
                    size_bytes,
                },
            ));
        }
    }

    entries.sort_by_key(|b| std::cmp::Reverse(b.0));
    entries
        .into_iter()
        .take(limit)
        .map(|(_, item)| item)
        .collect()
}

fn format_file_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if (bytes as f64) < MB {
        format!("{:.0} KB", bytes as f64 / KB)
    } else {
        format!("{:.1} MB", bytes as f64 / MB)
    }
}

fn classify_media_item(path: &Path, is_recordings_dir: bool, same_dir: bool) -> Option<RecentKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "gif"
            if (is_recordings_dir && !same_dir)
                || path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| n.starts_with("record_")) =>
        {
            Some(RecentKind::Video)
        }
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" => Some(RecentKind::Image),
        "mp4" | "webm" | "mkv" => Some(RecentKind::Video),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hub_config_roundtrip_preserves_editable_fields() {
        let mut config = Config::default();
        assert!(!config.app.launch_to_tray());
        let mut hub = to_hub_config(&config);
        hub.launch = "tray".into();
        hub.file_type = "jpeg".into();
        hub.record_fps = 60;
        hub.record_format = "mp4".into();
        hub.record_show_keys = true;
        hub.record_keys_position = "bottom-right".into();
        hub.record_after_save = "open".into();
        hub.longshot_after_save = "edit".into();
        hub.stage.default_tint = "Sage".into();
        hub.stage.default_font_size = 16.0;
        hub.stage.default_opacity = 0.88;
        hub.stage.default_monospace = true;
        hub.stage.auto_format_clipboard = false;
        hub.editor.exit_after_copy = true;
        hub.ocr.model_priority = vec!["v6-small".into(), "v6-medium".into(), "v6-tiny".into()];
        hub.ocr.auto_download = false;
        hub.ocr.open_result_window = true;
        hub.voice.language = "en".into();
        hub.voice.auto_download = false;
        hub.voice.default_target = "copy".into();
        hub.auto_cleanup = true;
        hub.auto_cleanup_days = 14;
        hub.external.insert(
            "qr".into(),
            HubExternalTool {
                command: "zbarimg {path}".into(),
            },
        );
        apply_hub_config(&mut config, &hub);

        assert!(config.app.launch_to_tray());
        assert_eq!(config.capture.file_type, "jpeg");
        assert_eq!(config.record.fps, 60);
        assert_eq!(config.record.format, "mp4");
        assert!(config.record.show_keys);
        assert_eq!(config.record.keys_position, "bottom-right");
        assert_eq!(config.record.after_save, "open");
        assert_eq!(config.longshot.after_save, "edit");
        assert_eq!(config.stage.default_tint, "Sage");
        assert_eq!(config.stage.default_font_size, 16.0);
        assert_eq!(config.stage.default_opacity, 0.88);
        assert!(config.stage.default_monospace);
        assert!(!config.stage.auto_format_clipboard);
        assert!(config.editor.exit_after_copy);
        assert_eq!(
            config.ocr.model_priority,
            vec!["v6-small", "v6-medium", "v6-tiny"]
        );
        assert!(!config.ocr.auto_download);
        assert!(config.ocr.open_result_window);
        assert_eq!(config.voice.language, "en");
        assert!(!config.voice.auto_download);
        assert_eq!(config.voice.default_target, "copy");
        assert!(config.capture.auto_cleanup);
        assert_eq!(config.capture.auto_cleanup_days, 14);
        assert_eq!(config.external["qr"].command, "zbarimg {path}");
    }

    #[test]
    fn recent_items_skip_hidden_temp_files_and_sort_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let rec_dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".hidden.recording.mp4"), b"tmp").unwrap();
        fs::write(dir.path().join("notes.txt"), b"txt").unwrap();
        fs::write(dir.path().join("shot.png"), b"png").unwrap();
        fs::write(dir.path().join("anim.gif"), b"gif").unwrap();
        fs::write(dir.path().join("record_same_dir.gif"), b"gif").unwrap();
        fs::write(dir.path().join("clip.mp4"), b"mp4").unwrap();
        fs::write(rec_dir.path().join("capture.gif"), b"gif").unwrap();

        let items = collect_recent_items(dir.path(), dir.path(), 6);
        assert_eq!(items.len(), 4);
        assert!(
            items
                .iter()
                .any(|i| i.name == "shot.png" && i.kind == RecentKind::Image)
        );
        assert!(
            items
                .iter()
                .any(|i| i.name == "anim.gif" && i.kind == RecentKind::Image)
        );
        assert!(
            items
                .iter()
                .any(|i| i.name == "record_same_dir.gif" && i.kind == RecentKind::Video)
        );
        assert!(
            items
                .iter()
                .any(|i| i.name == "clip.mp4" && i.kind == RecentKind::Video)
        );

        let split_items = collect_recent_items(dir.path(), rec_dir.path(), 8);
        assert!(
            split_items
                .iter()
                .any(|i| i.name == "capture.gif" && i.kind == RecentKind::Video)
        );
    }
}
