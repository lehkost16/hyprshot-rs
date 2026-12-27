//! Bridges root CLI/config/session state with the standalone GPUI Hub window.

use anyhow::{Context, Result};
use hyshot_editor::{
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

use crate::capture_session;
use crate::config::{self, Config, ExternalToolConfig};

pub fn run(initial_tab: HubTab, debug: bool, config: &Config) -> Result<()> {
    let screenshots_dir_resolved =
        config::get_screenshots_dir(config, debug).unwrap_or_else(|_| PathBuf::from("."));
    let recordings_dir_resolved =
        config::get_recordings_dir(config, debug).unwrap_or_else(|_| PathBuf::from("."));

    let recording_active = capture_session::has_live_session("record.json");
    let longshot_active = capture_session::has_live_session("longshot.json");
    let tray_running = crate::tray::is_tray_running();
    let tray_autostart = crate::tray::is_autostart_enabled();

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
        apply_hub_config(&mut updated, hub_cfg);
        updated.record.sanitize();
        updated.ocr.sanitize();
        updated.save().context("Failed to write config.toml")?;
        #[cfg(target_os = "windows")]
        if updated.hotkeys != prev_hotkeys {
            crate::tray::notify_hotkeys_changed();
        }
        #[cfg(not(target_os = "windows"))]
        let _ = prev_hotkeys;
        Ok(())
    });

    let on_open_path = Arc::new(|path: &Path| {
        if !path.exists() && path.extension().is_none() {
            let _ = fs::create_dir_all(path);
        }
        crate::save::open_path(path);
    });

    let on_copy_image = Arc::new(|path: &Path| -> Result<()> {
        let bytes = fs::read(path).with_context(|| format!("无法读取图片 {}", path.display()))?;
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return hyshot_editor::clipboard::copy_png_bytes_to_clipboard(&bytes);
        }
        if hyshot_editor::renderer::is_gif_magic(&bytes) {
            return hyshot_editor::clipboard::copy_gif_bytes_to_clipboard(&bytes);
        }
        let img = image::load_from_memory(&bytes)
            .with_context(|| format!("无法解析图片 {}", path.display()))?
            .to_rgba8();
        hyshot_editor::clipboard::copy_to_clipboard(&img)
    });

    let on_delete_file = Arc::new(|path: &Path| -> Result<()> {
        anyhow::ensure!(path.is_file(), "目标不是有效文件");
        fs::remove_file(path).with_context(|| format!("删除失败: {}", path.display()))?;
        Ok(())
    });

    let on_toggle_tray_autostart = Arc::new(crate::tray::set_autostart_enabled);
    let on_launch_tray = Arc::new(crate::tray::spawn_tray_detached);
    let on_refresh_recent =
        Arc::new(|s_dir: &Path, r_dir: &Path| collect_recent_items(s_dir, r_dir, 120));
    let on_refresh_status = Arc::new(|| {
        (
            capture_session::has_live_session("record.json"),
            capture_session::has_live_session("longshot.json"),
            crate::tray::is_tray_running(),
        )
    });
    let on_dispatch_detached =
        Arc::new(move |action: HubAction| spawn_hub_action(action, debug, false));

    let screen_size = crate::compositor::focused_monitor()
        .ok()
        .map(|m| (m.width as f32, m.height as f32));

    let action = hyshot_editor::run_hub(HubOptions {
        initial_tab,
        screen_size,
        config: to_hub_config(config),
        default_config: to_hub_config(&Config::default()),
        status: HubRuntimeStatus {
            recording_active,
            longshot_active,
            tray_running,
            tray_autostart,
            ocr_available: hyshot_editor::ocr::is_available_for(&config.ocr),
            translator_available: hyshot_editor::ocr::is_translator_available(),
            screenshots_dir_resolved,
            recordings_dir_resolved,
            recent_items,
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
    })?;

    if let Some(action) = action {
        spawn_hub_action(action, debug, true)?;
    }

    Ok(())
}

/// Spawns a Hub action in a fresh process. Fullscreen captures wait briefly after Hub closes
/// so the Wayland compositor finishes unmapping the Hub window before grabbing frames.
fn spawn_hub_action(action: HubAction, debug: bool, wait_for_unmap: bool) -> Result<()> {
    if let HubAction::OpenPath(path) = action {
        crate::save::open_path(&path);
        return Ok(());
    }

    if wait_for_unmap && !action.is_detached() {
        // Clear compositor `windowsOut` animations cleanly before grabbing frames.
        sleep(Duration::from_millis(380));
    }

    let exe = std::env::current_exe().context("Cannot locate hyshot executable")?;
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
        HubAction::StickyNote => {
            cmd.arg("note");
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
        let (capture_proto, capture_ok) = crate::screen_capture::probe_capture_protocol();
        let input_ok = crate::record::input_overlay::is_evdev_readable();
        vec![
            HealthCheckItem {
                name: format!("{capture_proto} 屏幕录制权限"),
                ok: capture_ok,
            },
            HealthCheckItem {
                name: "输入监控权限 (键位浮层)".to_string(),
                ok: input_ok,
            },
            HealthCheckItem {
                name: "Pasteboard 剪贴板".to_string(),
                ok: hyshot_editor::clipboard::is_available(),
            },
            HealthCheckItem {
                name: "OCR (built-in)".to_string(),
                ok: hyshot_editor::ocr::is_available_for(&config.ocr),
            },
        ]
    }
    #[cfg(target_os = "windows")]
    {
        let (capture_proto, capture_ok) = crate::screen_capture::probe_capture_protocol();
        let mf_ok = crate::windows::mf_sink::is_available();
        vec![
            HealthCheckItem {
                name: capture_proto.to_string(),
                ok: capture_ok,
            },
            HealthCheckItem {
                name: "Windows Clipboard".to_string(),
                ok: hyshot_editor::clipboard::is_available(),
            },
            HealthCheckItem {
                name: "Media Foundation (MP4 录屏)".to_string(),
                ok: mf_ok,
            },
            HealthCheckItem {
                name: "OCR (built-in)".to_string(),
                ok: hyshot_editor::ocr::is_available_for(&config.ocr),
            },
        ]
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let wayland_ok = std::env::var_os("WAYLAND_DISPLAY").is_some();
        let (capture_proto, capture_ok) = crate::screen_capture::probe_capture_protocol();
        let wl_clip_ok = hyshot_editor::clipboard::is_available();
        let backend_name = crate::compositor::active_backend_name();

        vec![
            HealthCheckItem {
                name: capture_proto.to_string(),
                ok: capture_ok,
            },
            HealthCheckItem {
                name: format!("Compositor ({backend_name})"),
                ok: wayland_ok,
            },
            HealthCheckItem {
                name: "Wayland Clipboard".to_string(),
                ok: wl_clip_ok,
            },
            HealthCheckItem {
                name: "OCR (built-in)".to_string(),
                ok: hyshot_editor::ocr::is_available_for(&config.ocr),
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
        editor: config.editor.clone(),
        ocr: config.ocr.clone(),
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
    config.editor = hub.editor.clone();
    config.ocr = hub.ocr.clone();
    config.ocr.sanitize();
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
        hyshot_editor::normalize_longshot_after_save_key(&hub.longshot_after_save).to_string();
    config.longshot.direction =
        hyshot_editor::normalize_longshot_direction_key(&hub.longshot_direction).to_string();
    config.record.hide_cursor = hub.record_hide_cursor;
    config.record.fps = hub.record_fps;
    config.record.quality = hub.record_quality.clone();
    config.record.audio = hub.record_audio;
    config.record.show_keys = hub.record_show_keys;
    config.record.keys_position =
        hyshot_editor::normalize_record_keys_position_key(&hub.record_keys_position).to_string();
    config.record.format = hub.record_format.clone();
    config.record.after_save =
        hyshot_editor::normalize_record_after_save_key(&hub.record_after_save).to_string();
    if hub.hotkeys_capture.trim().is_empty()
        || hyshot_editor::parse_hotkey_spec(&hub.hotkeys_capture).is_some()
    {
        config.hotkeys.capture = hub.hotkeys_capture.trim().to_string();
    }
    if hub.hotkeys_record.trim().is_empty()
        || hyshot_editor::parse_hotkey_spec(&hub.hotkeys_record).is_some()
    {
        config.hotkeys.record = hub.hotkeys_record.trim().to_string();
    }
    if hub.hotkeys_longshot.trim().is_empty()
        || hyshot_editor::parse_hotkey_spec(&hub.hotkeys_longshot).is_some()
    {
        config.hotkeys.longshot = hub.hotkeys_longshot.trim().to_string();
    }
    if hub.hotkeys_ocr.trim().is_empty()
        || hyshot_editor::parse_hotkey_spec(&hub.hotkeys_ocr).is_some()
    {
        config.hotkeys.ocr = hub.hotkeys_ocr.trim().to_string();
    }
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
                && let Some(poster) = hyshot_editor::video_poster_path(&path)
                && !poster.exists()
                && let Some(rgba) =
                    crate::record::libav_sink::decode_first_video_frame_rgba(&path, 480)
            {
                crate::record::sink::write_video_poster(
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
                    age_label: format_relative_age(modified),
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

fn format_relative_age(modified: SystemTime) -> String {
    let elapsed = SystemTime::now()
        .duration_since(modified)
        .unwrap_or_default()
        .as_secs();
    if elapsed < 60 {
        "刚刚".to_string()
    } else if elapsed < 3600 {
        format!("{} 分钟前", elapsed / 60)
    } else if elapsed < 86_400 {
        format!("{} 小时前", elapsed / 3600)
    } else {
        format!("{} 天前", elapsed / 86_400)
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
        hub.editor.exit_after_copy = true;
        hub.ocr.model_priority = vec!["v6-small".into(), "v6-medium".into(), "v6-tiny".into()];
        hub.ocr.auto_download = false;
        hub.ocr.open_result_window = true;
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
        assert!(config.editor.exit_after_copy);
        assert_eq!(
            config.ocr.model_priority,
            vec!["v6-small", "v6-medium", "v6-tiny"]
        );
        assert!(!config.ocr.auto_download);
        assert!(config.ocr.open_result_window);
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
