//! Fullscreen interactive capture studio and clipboard pinning workflows.

pub mod longshot;
#[cfg(target_os = "linux")]
pub mod process;
pub mod record;
pub mod session;
pub mod voice;

use anyhow::{Context, Result};
use chrono::Local;
use image::RgbaImage;
use notify_rust::Notification;
use slate_capture::{
    CaptureMode, CaptureMonitorOverlay, CaptureOutcome, CaptureOverlayOptions, GlobalRect,
};
use slate_core::{ImageDocument, ImageSource};
use slate_ui::CaptureRuntimePrefs;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::cli::default_filename_for;
use crate::config::{self, Config};
use crate::platform::compositor::MonitorInfo;
use crate::platform::geometry::Geometry;
use crate::stage;
use crate::stage::external::{self, ExternalOptions};
use crate::stage::save;

#[derive(Debug, Clone, Copy, Default)]
pub struct OcrRunOptions {
    pub open_window: Option<bool>,
    pub print_stdout: bool,
}

pub fn resolve_ocr_open_window(
    config_open_window: bool,
    cli_open_window: Option<bool>,
    cli_stdout: bool,
    overlay_override: Option<bool>,
) -> bool {
    if let Some(force) = overlay_override {
        return force;
    }
    if let Some(force) = cli_open_window {
        return force;
    }
    if cli_stdout {
        return false;
    }
    config_open_window
}

pub fn run_smart_capture(mode: CaptureMode, debug: bool, config: &Config) -> Result<()> {
    run_smart_capture_with_options(mode, debug, config, OcrRunOptions::default())
}

pub fn run_smart_capture_with_options(
    mode: CaptureMode,
    debug: bool,
    config: &Config,
    ocr_opts: OcrRunOptions,
) -> Result<()> {
    let (raw_app, raw_title) = crate::platform::compositor::active_window_info();
    // Ignore Slate's own Hub window when triggered from Studio so %a/%t stay clean.
    let (active_app, active_title) =
        if raw_app.eq_ignore_ascii_case("slate") || raw_app.eq_ignore_ascii_case("slate-studio") {
            (String::new(), String::new())
        } else {
            (raw_app, raw_title)
        };
    let (monitors, initial_monitor, snap_hit_provider) = capture_session_monitors()?;
    let external_tools: Vec<String> = config.external.keys().cloned().collect();
    let qr_available = slate_ui::qr::is_available();
    let ocr_available = slate_ui::ocr::is_available_for(&config.ocr);
    let state_path = crate::editor_state::path()?;
    let initial_tool_state = crate::editor_state::load(&state_path).unwrap_or_default();
    let initial_prefs = to_capture_prefs(config);

    let (outcome, updated_tool_state, updated_prefs) =
        slate_capture::run_capture_overlay(CaptureOverlayOptions {
            mode,
            monitors,
            initial_monitor,
            external_tools,
            qr_available,
            ocr_available,
            editor_preferences: config.editor.clone(),
            tool_state: initial_tool_state.clone(),
            prefs: initial_prefs.clone(),
            snap_hit_provider,
        })?;
    let _ =
        crate::editor_state::save_changes(&state_path, &initial_tool_state, &updated_tool_state);

    let Some(outcome) = outcome else {
        return Ok(());
    };

    let effective_config = apply_and_persist_capture_prefs(config, &initial_prefs, &updated_prefs);
    let config = &effective_config;

    let silent = !config.capture.notification;
    let notif_timeout = config.capture.notification_timeout;

    match outcome {
        CaptureOutcome::ScanQr { image } => {
            let _ = slate_ui::qr::scan_and_notify(&image, !silent, notif_timeout)?;
            Ok(())
        }
        CaptureOutcome::Ocr { image, open_window } => {
            let primary = config.ocr.primary_preset();
            if !slate_ui::ocr::is_preset_installed(primary) && config.ocr.auto_download && !silent {
                let _ = Notification::new()
                    .summary("正在下载 OCR 模型")
                    .body(&format!("首次使用 {}，正在自动下载…", primary.label()))
                    .timeout(notif_timeout as i32)
                    .appname("Slate")
                    .show();
            }
            match slate_ui::ocr::recognize_image_with_prefs(&image, &config.ocr) {
                Ok(lines) if lines.is_empty() => {
                    if !silent {
                        let _ = Notification::new()
                            .summary("未识别到文字")
                            .body("所选区域内没有检测到可识别的文本")
                            .timeout(notif_timeout as i32)
                            .appname("Slate")
                            .show();
                    }
                    Ok(())
                }
                Ok(lines) => {
                    let joined = lines.join("\n");
                    if ocr_opts.print_stdout {
                        use std::io::Write;
                        let mut out = std::io::stdout().lock();
                        let _ = writeln!(out, "{joined}");
                        let _ = out.flush();
                    }
                    let copy_res = slate_ui::clipboard::copy_text_to_clipboard(&joined);
                    if let Err(ref err) = copy_res {
                        eprintln!("Warning: failed to copy OCR text to clipboard: {err}");
                    }
                    let should_open_window = resolve_ocr_open_window(
                        config.ocr.open_result_window,
                        ocr_opts.open_window,
                        ocr_opts.print_stdout,
                        open_window,
                    );
                    if should_open_window {
                        return run_ocr_result_action(lines, debug, config);
                    }
                    if !silent {
                        let preview = slate_ui::ocr::truncate_preview(&joined, 120);
                        let (summary, body) = match &copy_res {
                            Ok(()) => (format!("已复制 {} 行文字", lines.len()), preview),
                            Err(err) => {
                                ("复制识别结果失败".to_string(), format!("{err} · {preview}"))
                            }
                        };
                        match slate_ui::ocr::write_temp_text_file(&joined) {
                            Ok(tmp_path) => {
                                slate_ui::notify::spawn_ocr_notification(
                                    &summary,
                                    &body,
                                    notif_timeout,
                                    &tmp_path,
                                );
                            }
                            Err(err) => {
                                eprintln!(
                                    "Warning: failed to stage OCR temp file for notification: {err}"
                                );
                                slate_ui::notify::send(&summary, body, "edit-copy", notif_timeout);
                            }
                        }
                    }
                    copy_res
                }
                Err(err) => {
                    if !silent {
                        let _ = Notification::new()
                            .summary("OCR 识别失败")
                            .body(&err.to_string())
                            .timeout(notif_timeout as i32)
                            .appname("Slate")
                            .show();
                    }
                    Err(err)
                }
            }
        }
        CaptureOutcome::PickColor(color_str) => {
            slate_core::color_history::record_color_str(&color_str);
            let copy_res = slate_ui::clipboard::copy_text_to_clipboard(&color_str);
            if !silent {
                let (summary, body) = match &copy_res {
                    Ok(()) => ("色值已复制", color_str.clone()),
                    Err(err) => ("复制色值失败", format!("{color_str} ({err})")),
                };
                let _ = Notification::new()
                    .summary(summary)
                    .body(&body)
                    .timeout(notif_timeout as i32)
                    .appname("Slate")
                    .show();
            }
            copy_res
        }
        CaptureOutcome::PinClipboard => spawn_detached_self(&["pin"], None, debug),
        CaptureOutcome::OpenGallery => spawn_detached_self(&["gallery"], None, debug),
        CaptureOutcome::OpenSettings => spawn_detached_self(&["settings"], None, debug),
        CaptureOutcome::Copy { image, .. } => {
            let png = encode_fast_png(&image)?;
            save::save_image(&png, None, silent, notif_timeout)
        }
        CaptureOutcome::Save { image, .. } => {
            let encoded = encode_rgba_for_config(&image, &config.capture)?;
            let clipboard_png = if config.capture.file_type.eq_ignore_ascii_case("png") {
                None
            } else {
                encode_fast_png(&image).ok()
            };
            let save_dir = config::get_screenshots_dir(config, debug)?;
            let save_dir = config::ensure_directory(&save_dir.to_string_lossy())?;
            let filename = default_filename_for(
                Local::now(),
                &config.capture,
                &active_app,
                &active_title,
                Some(&save_dir),
            );
            let save_fullpath = save_dir.join(filename);
            save::save_image_with_clipboard(
                &encoded,
                clipboard_png.as_deref(),
                Some(&save_fullpath),
                silent,
                notif_timeout,
            )
        }
        CaptureOutcome::Pin { image, rect } => {
            let path = write_handoff_png(&image)?;
            spawn_pin_at_rect(&path, &image, rect, debug)
        }
        CaptureOutcome::Record(rect) => {
            record::handle_record(debug, config, Some(global_to_geometry(rect)?))
        }
        CaptureOutcome::Longshot(rect) => {
            let mut effective_cfg = config.clone();
            effective_cfg.longshot.direction =
                slate_ui::normalize_longshot_direction_key(&config.longshot.direction).to_string();
            longshot::handle_longshot(debug, &effective_cfg, Some(global_to_geometry(rect)?))
        }
        CaptureOutcome::External { name, image, rect } => {
            let tool = config
                .external
                .get(&name)
                .ok_or_else(|| anyhow::anyhow!("Unknown external tool '{name}'"))?;
            let png = encode_fast_png(&image)?;
            let geo = global_to_geometry(rect)?;
            external::run(
                &tool.command,
                &png,
                geo,
                ExternalOptions {
                    debug,
                    silent,
                    notification_timeout: notif_timeout,
                },
            )
        }
    }
}

/// Opens the fullscreen Capture Studio as a region picker for Recording or Longshot,
/// returning the selected geometry along with any inline preference updates.
pub fn pick_region_via_studio(
    mode: CaptureMode,
    config: &Config,
) -> Result<Option<(Geometry, Config)>> {
    #[cfg(target_os = "linux")]
    let (monitors, initial_monitor, snap_hit_provider) =
        if matches!(mode, CaptureMode::Record | CaptureMode::Longshot) {
            live_session_monitors()?
        } else {
            capture_session_monitors()?
        };
    #[cfg(not(target_os = "linux"))]
    let (monitors, initial_monitor, snap_hit_provider) = capture_session_monitors()?;
    let external_tools: Vec<String> = config.external.keys().cloned().collect();
    let initial_prefs = to_capture_prefs(config);

    let (outcome, _, updated_prefs) = slate_capture::run_capture_overlay(CaptureOverlayOptions {
        mode,
        monitors,
        initial_monitor,
        external_tools,
        qr_available: false,
        ocr_available: false,
        editor_preferences: config.editor.clone(),
        tool_state: slate_ui::EditorToolState::default(),
        prefs: initial_prefs.clone(),
        snap_hit_provider,
    })?;

    match outcome {
        Some(CaptureOutcome::Record(rect)) | Some(CaptureOutcome::Longshot(rect)) => {
            let effective = apply_and_persist_capture_prefs(config, &initial_prefs, &updated_prefs);
            Ok(Some((global_to_geometry(rect)?, effective)))
        }
        _ => Ok(None),
    }
}

fn to_capture_prefs(config: &Config) -> CaptureRuntimePrefs {
    CaptureRuntimePrefs {
        file_type: config.capture.file_type.clone(),
        record_format: config.record.format.clone(),
        record_quality: config.record.quality.clone(),
        record_fps: config.record.fps,
        record_hide_cursor: config.record.hide_cursor,
        record_audio: config.record.audio,
        record_show_keys: config.record.show_keys,
        record_keys_position: config.record.keys_position.clone(),
        record_after_save: config.record.after_save.clone(),
        longshot_fps: config.longshot.fps,
        longshot_after_save: config.longshot.after_save.clone(),
        longshot_direction: config.longshot.direction.clone(),
    }
}

fn apply_and_persist_capture_prefs(
    base: &Config,
    initial: &CaptureRuntimePrefs,
    updated: &CaptureRuntimePrefs,
) -> Config {
    let mut cfg = base.clone();
    if updated == initial {
        return cfg;
    }
    cfg.capture.file_type = slate_ui::normalize_file_type_key(&updated.file_type).to_string();
    cfg.record.format = updated.record_format.clone();
    cfg.record.quality = updated.record_quality.clone();
    cfg.record.fps = updated.record_fps;
    cfg.record.hide_cursor = updated.record_hide_cursor;
    cfg.record.audio = updated.record_audio;
    cfg.record.show_keys = updated.record_show_keys;
    cfg.record.keys_position = updated.record_keys_position.clone();
    cfg.record.after_save = updated.record_after_save.clone();
    cfg.record.sanitize();
    cfg.longshot.fps = slate_ui::effective_longshot_fps(updated.longshot_fps);
    cfg.longshot.after_save =
        slate_ui::normalize_longshot_after_save_key(&updated.longshot_after_save).to_string();
    cfg.longshot.direction =
        slate_ui::normalize_longshot_direction_key(&updated.longshot_direction).to_string();
    if let Err(err) = cfg.save() {
        eprintln!("Warning: failed to persist inline capture preferences: {err:#}");
    }
    cfg
}

#[allow(clippy::too_many_arguments)]
pub fn run_pin(
    image_path: Option<PathBuf>,
    text: Option<String>,
    force_table: bool,
    image_card: bool,
    raw_image: bool,
    target_monitor: Option<&str>,
    target_pos: Option<(i32, i32)>,
    debug: bool,
    config: &Config,
) -> Result<()> {
    if let Some(path) = image_path {
        return stage::pin_file(path, target_monitor, target_pos, debug, config);
    }

    if let Some(text) = text {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            if image_card {
                let rgba = slate_ui::renderer::render_text_card(trimmed);
                let doc =
                    ImageDocument::new(rgba, ImageSource::File(PathBuf::from("pin-text.png")))?;
                return stage::pin_document(doc, debug, config);
            }
            return run_ephemeral_sticky_pin(Some(text), None, force_table, config);
        }
    }

    if raw_image && let Some(bytes) = read_clipboard_image() {
        let dyn_img = image::load_from_memory(&bytes).context("剪贴板图片格式无法解析")?;
        let rgba = dyn_img.to_rgba8();
        let gif_bytes = slate_ui::renderer::is_gif_magic(&bytes).then_some(bytes);
        let doc = ImageDocument::new(rgba, ImageSource::File(PathBuf::from("clipboard.png")))?;
        return stage::pin_document_with_gif(doc, gif_bytes, debug, config);
    }

    let clipboard_html = (!image_card)
        .then(slate_ui::clipboard::read_html_from_clipboard)
        .flatten()
        .filter(|h| slate_core::ParsedTable::from_html(h).is_some());
    let clipboard_text = slate_ui::clipboard::read_text_from_clipboard();

    // Spreadsheets (Excel, WPS, Feishu, Sheets) place BOTH a bitmap and TSV/HTML text on the clipboard.
    // Open them as an independent ephemeral Table Pin card (use `--raw-image` to pin the raw bitmap instead).
    if !image_card
        && (clipboard_html.is_some()
            || clipboard_text.as_deref().is_some_and(|t| {
                !t.trim().is_empty()
                    && (force_table || slate_core::is_likely_tabular_clipboard_text(t))
            }))
    {
        return run_ephemeral_sticky_pin(clipboard_text, clipboard_html, force_table, config);
    }

    if let Some(bytes) = read_clipboard_image() {
        let dyn_img = image::load_from_memory(&bytes).context("剪贴板图片格式无法解析")?;
        let rgba = dyn_img.to_rgba8();
        let gif_bytes = slate_ui::renderer::is_gif_magic(&bytes).then_some(bytes);
        let doc = ImageDocument::new(rgba, ImageSource::File(PathBuf::from("clipboard.png")))?;
        return stage::pin_document_with_gif(doc, gif_bytes, debug, config);
    }

    if let Some(text) = clipboard_text {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            if image_card {
                let rgba = slate_ui::renderer::render_text_card(trimmed);
                let doc = ImageDocument::new(
                    rgba,
                    ImageSource::File(PathBuf::from("clipboard-text.png")),
                )?;
                return stage::pin_document(doc, debug, config);
            }
            return run_ephemeral_sticky_pin(Some(text), None, force_table, config);
        }
    }

    if config.capture.notification {
        let _ = Notification::new()
            .summary("剪贴板为空")
            .body("请先复制图片、文本或表格后再使用贴图/便贴功能")
            .timeout(config.capture.notification_timeout as i32)
            .appname("Slate")
            .show();
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn run_sticky_note(
    text: Option<String>,
    from_clipboard: bool,
    append: bool,
    force_table: bool,
    empty: bool,
    tab: Option<String>,
    serve: bool,
    debug: bool,
    config: &Config,
) -> Result<()> {
    if serve {
        let _guard = crate::capture::session::register_current_singleton("note.json").ok();
        let screen_size = crate::platform::compositor::focused_monitor()
            .ok()
            .map(|m| (m.width as f32, m.height as f32));
        return slate_stage::run_sticky_note_window(slate_stage::StickyNoteOptions {
            screen_size,
            query_window_position: Some(Arc::new(|| {
                crate::platform::compositor::window_position_by_pid(std::process::id())
            })),
            stage_preferences: config.stage.clone(),
            ephemeral: None,
        });
    }

    if let Some(tab_id) = tab {
        slate_core::activate_sticky_tab(&tab_id);
        if slate_core::send_note_ipc(&slate_core::NoteIpcCommand::ActivateTab { id: tab_id }) {
            return Ok(());
        }
        return spawn_sticky_note_daemon(debug);
    }

    if append {
        let raw = text.or_else(slate_ui::clipboard::read_text_from_clipboard);
        if let Some(addition) = raw.filter(|s| !s.trim().is_empty()) {
            if slate_core::send_note_ipc(&slate_core::NoteIpcCommand::Append {
                text: addition.clone(),
            }) {
                return Ok(());
            }
            slate_core::append_sticky_workspace(&addition);
        }
        return spawn_sticky_note_daemon(debug);
    }

    let has_explicit = empty || from_clipboard || text.is_some() || force_table;
    if !has_explicit {
        // Prefer graceful IPC close so the live window saves coordinates and shuts down cleanly.
        if slate_core::send_note_ipc(&slate_core::NoteIpcCommand::Close) {
            return Ok(());
        }
        snapshot_live_note_position();
        if crate::capture::session::try_stop_singleton("note.json").unwrap_or(false) {
            return Ok(());
        }
        // Only seed from clipboard when the saved workspace is completely empty.
        if !slate_core::sticky_workspace_has_content() {
            let clip_html = slate_ui::clipboard::read_html_from_clipboard()
                .filter(|h| slate_core::ParsedTable::from_html(h).is_some());
            let clip_text = slate_ui::clipboard::read_text_from_clipboard();
            if clip_html.is_some() || clip_text.as_deref().is_some_and(|t| !t.trim().is_empty()) {
                slate_core::seed_sticky_workspace(clip_text, clip_html, false, false);
            }
        }
        return spawn_sticky_note_daemon(debug);
    }

    if empty {
        launch_sticky_note_with_seed(None, None, force_table, true, debug)
    } else if let Some(t) = text {
        launch_sticky_note_with_seed(Some(t), None, force_table, false, debug)
    } else {
        let clip_html = slate_ui::clipboard::read_html_from_clipboard()
            .filter(|h| slate_core::ParsedTable::from_html(h).is_some());
        let clip_text = slate_ui::clipboard::read_text_from_clipboard();
        launch_sticky_note_with_seed(clip_text, clip_html, force_table, false, debug)
    }
}

fn run_ephemeral_sticky_pin(
    text: Option<String>,
    html: Option<String>,
    force_table: bool,
    config: &Config,
) -> Result<()> {
    let screen_size = crate::platform::compositor::focused_monitor()
        .ok()
        .map(|m| (m.width as f32, m.height as f32));
    slate_stage::run_sticky_note_window(slate_stage::StickyNoteOptions {
        screen_size,
        query_window_position: None,
        stage_preferences: config.stage.clone(),
        ephemeral: Some(slate_stage::EphemeralPinSeed {
            content: text.unwrap_or_default(),
            html,
            force_table,
        }),
    })
}

fn snapshot_live_note_position() {
    if let Some(pid) = crate::capture::session::singleton_pid("note.json")
        && let Some(pos) = crate::platform::compositor::window_position_by_pid(pid)
    {
        slate_core::set_sticky_workspace_position(Some(pos));
    }
}

fn launch_sticky_note_with_seed(
    text: Option<String>,
    html: Option<String>,
    force_table: bool,
    force_empty: bool,
    debug: bool,
) -> Result<()> {
    slate_core::seed_sticky_workspace(text, html, force_table, force_empty);
    if slate_core::send_note_ipc(&slate_core::NoteIpcCommand::Reload) {
        return Ok(());
    }
    snapshot_live_note_position();
    let _ = crate::capture::session::try_stop_singleton("note.json");
    spawn_sticky_note_daemon(debug)
}

pub(crate) fn spawn_sticky_note_daemon_public(debug: bool) -> Result<()> {
    spawn_sticky_note_daemon(debug)
}

pub(crate) fn spawn_detached_self_public(args: &[&str], debug: bool) -> Result<()> {
    spawn_detached_self(args, None, debug)
}

fn spawn_sticky_note_daemon(debug: bool) -> Result<()> {
    if let Ok(exe) = std::env::current_exe() {
        let saved = slate_core::sticky_workspace_position();
        let monitors = crate::platform::compositor::query_all_monitors().ok();
        let (target_mon, local_pos) = if let (Some((mon_name, lx, ly)), Some(list)) =
            (saved.as_ref(), monitors.as_ref())
            && let Some(m) = list.iter().find(|m| &m.name == mon_name)
        {
            let cx = (*lx).clamp(0, (m.width - 120).max(0));
            let cy = (*ly).clamp(0, (m.height - 80).max(0));
            (Some(m.clone()), Some((cx, cy)))
        } else {
            (crate::platform::compositor::focused_monitor().ok(), None)
        };
        if crate::platform::compositor::spawn_sticky_note(
            &exe,
            target_mon.as_ref(),
            local_pos,
            debug,
        ) {
            return Ok(());
        }
    }
    spawn_detached_self(&["note", "--serve"], None, debug)
}

pub fn run_ocr_result_from_file(
    file: &std::path::Path,
    delete_after: bool,
    debug: bool,
    config: &Config,
) -> Result<()> {
    let lines = if file.extension().and_then(|s| s.to_str()) == Some("txt") {
        let text = fs::read_to_string(file)
            .with_context(|| format!("无法读取识别结果文件: {}", file.display()))?;
        if delete_after {
            let _ = fs::remove_file(file);
        }
        text.lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect()
    } else {
        let rgba = image::open(file)
            .with_context(|| format!("无法读取待识别图片: {}", file.display()))?
            .to_rgba8();
        if delete_after {
            let _ = fs::remove_file(file);
        }
        slate_ui::ocr::recognize_image_with_prefs(&rgba, &config.ocr)?
    };
    if lines.is_empty() {
        if config.capture.notification {
            let _ = Notification::new()
                .summary("未识别到文字")
                .body("当前图像中没有检测到可识别的文本")
                .timeout(config.capture.notification_timeout as i32)
                .appname("Slate")
                .show();
        }
        return Ok(());
    }

    let joined = lines.join("\n");
    if let Err(err) = slate_ui::clipboard::copy_text_to_clipboard(&joined) {
        eprintln!("Warning: failed to copy OCR text to clipboard: {err}");
    }
    run_ocr_result_action(lines, debug, config)
}

fn run_ocr_result_action(lines: Vec<String>, debug: bool, config: &Config) -> Result<()> {
    match slate_ui::run_ocr_result_window(lines)? {
        Some(slate_ui::OcrWindowAction::PinQr(text)) => run_qr_pin(Some(text), debug, config),
        Some(slate_ui::OcrWindowAction::PinNote(text)) => {
            launch_sticky_note_with_seed(Some(text), None, false, false, debug)
        }
        None => Ok(()),
    }
}

pub fn run_qr_pin(text: Option<String>, debug: bool, config: &Config) -> Result<()> {
    let content = match text {
        Some(t) => t,
        None => match slate_ui::clipboard::read_text_from_clipboard() {
            Some(t) => t,
            None => {
                if config.capture.notification {
                    let _ = Notification::new()
                        .summary("剪贴板中没有文本")
                        .body("请先复制文本或传入参数再生成二维码")
                        .timeout(config.capture.notification_timeout as i32)
                        .appname("Slate")
                        .show();
                }
                return Ok(());
            }
        },
    };

    let trimmed = content.trim();
    if trimmed.is_empty() {
        anyhow::bail!("无法为空文本生成二维码");
    }

    let rgba = slate_ui::qr::encode_qr_card(trimmed)?;
    let doc = ImageDocument::new(rgba, ImageSource::File(PathBuf::from("qr-code.png")))?;
    stage::pin_document(doc, debug, config)
}

fn read_clipboard_image() -> Option<Vec<u8>> {
    slate_ui::clipboard::read_image_from_clipboard()
}

#[cfg(target_os = "linux")]
fn live_session_monitors() -> Result<(
    Vec<CaptureMonitorOverlay>,
    String,
    Option<slate_capture::SnapHitFn>,
)> {
    let monitors = crate::platform::compositor::query_all_monitors()?;
    let initial_monitor = crate::platform::compositor::focused_monitor_in(&monitors)
        .map(|m| m.name)
        .unwrap_or_else(|| monitors.first().map(|m| m.name.clone()).unwrap_or_default());
    let (captured_res, (mut candidates_map, hit_session)) = std::thread::scope(|s| {
        let win_handle = s.spawn(|| {
            let (windows, windows_titles) =
                crate::platform::compositor::window_candidates_and_titles(&monitors);
            let session = Arc::new(crate::platform::a11y::SnapHitSession::new(
                &monitors,
                &windows,
                &windows_titles,
            ));
            (windows, Some(session))
        });
        let cap_res = crate::platform::screen_capture::capture_monitors(&monitors);
        let cands = win_handle.join().unwrap_or_default();
        (cap_res, cands)
    });
    let mut captured_map = captured_res?;
    let mut overlays = Vec::with_capacity(monitors.len());
    for monitor in &monitors {
        let Some(background) = captured_map.remove(&monitor.name) else {
            continue;
        };
        let monitor_candidates = candidates_map.remove(&monitor.name).unwrap_or_default();
        #[cfg(target_os = "windows")]
        let physical_bounds =
            crate::platform::windows::display::physical_monitor_rect(&monitor.name);
        #[cfg(not(target_os = "windows"))]
        let physical_bounds = None;
        overlays.push(CaptureMonitorOverlay {
            name: monitor.name.clone(),
            background: Some(Arc::new(background)),
            display_scale: monitor.scale as f32,
            monitor_x: monitor.x,
            monitor_y: monitor.y,
            logical_width: monitor.width as f32,
            logical_height: monitor.height as f32,
            physical_bounds,
            window_candidates: monitor_candidates,
        });
    }

    if overlays.is_empty() {
        anyhow::bail!("Failed to capture any enabled Wayland output");
    }
    let snap_hit_provider: Option<slate_capture::SnapHitFn> = hit_session
        .map(|session| Arc::new(move |mon: &str, x: f32, y: f32| session.hit_test(mon, x, y)) as _);
    Ok((overlays, initial_monitor, snap_hit_provider))
}

fn capture_session_monitors() -> Result<(
    Vec<CaptureMonitorOverlay>,
    String,
    Option<slate_capture::SnapHitFn>,
)> {
    let monitors = crate::platform::compositor::query_all_monitors()?;
    let initial_monitor = crate::platform::compositor::focused_monitor_in(&monitors)
        .map(|m| m.name)
        .unwrap_or_else(|| monitors.first().map(|m| m.name.clone()).unwrap_or_default());

    let (captured_res, (mut candidates_map, hit_session)) = std::thread::scope(|s| {
        let win_handle = s.spawn(|| {
            let (windows, window_titles) =
                crate::platform::compositor::window_candidates_and_titles(&monitors);
            let session = Arc::new(crate::platform::a11y::SnapHitSession::new(
                &monitors,
                &windows,
                &window_titles,
            ));
            (windows, Some(session))
        });
        let cap_res = crate::platform::screen_capture::capture_monitors(&monitors);
        let cands = win_handle.join().unwrap_or_default();
        (cap_res, cands)
    });
    let mut captured_map = captured_res?;
    let mut overlays = Vec::with_capacity(monitors.len());

    for monitor in &monitors {
        let Some(background) = captured_map.remove(&monitor.name) else {
            continue;
        };
        let monitor_candidates = candidates_map.remove(&monitor.name).unwrap_or_default();
        #[cfg(target_os = "windows")]
        let physical_bounds =
            crate::platform::windows::display::physical_monitor_rect(&monitor.name);
        #[cfg(not(target_os = "windows"))]
        let physical_bounds = None;
        overlays.push(CaptureMonitorOverlay {
            name: monitor.name.clone(),
            background: Some(Arc::new(background)),
            display_scale: monitor.scale as f32,
            monitor_x: monitor.x,
            monitor_y: monitor.y,
            logical_width: monitor.width as f32,
            logical_height: monitor.height as f32,
            physical_bounds,
            window_candidates: monitor_candidates,
        });
    }

    if overlays.is_empty() {
        anyhow::bail!("Failed to capture any enabled Wayland output");
    }
    let snap_hit_provider: Option<slate_capture::SnapHitFn> = hit_session
        .map(|session| Arc::new(move |mon: &str, x: f32, y: f32| session.hit_test(mon, x, y)) as _);
    Ok((overlays, initial_monitor, snap_hit_provider))
}

fn global_to_geometry(rect: GlobalRect) -> Result<Geometry> {
    Geometry::new(rect.x, rect.y, rect.w.max(1), rect.h.max(1))
}

fn encode_fast_png(image: &RgbaImage) -> Result<Vec<u8>> {
    crate::platform::utils::encode_captured_rgba(
        image.as_raw(),
        image.width(),
        image.height(),
        "png",
        100,
        1,
    )
}

fn encode_rgba_for_config(
    image: &RgbaImage,
    capture: &crate::config::CaptureConfig,
) -> Result<Vec<u8>> {
    crate::platform::utils::encode_captured_rgba(
        image.as_raw(),
        image.width(),
        image.height(),
        &capture.file_type,
        capture.jpeg_quality,
        capture.png_level,
    )
}

fn write_handoff_png(image: &RgbaImage) -> Result<PathBuf> {
    let dir = crate::platform::utils::runtime_state_path("handoff");
    fs::create_dir_all(&dir)?;
    if let Ok(entries) = fs::read_dir(&dir) {
        let mut files: Vec<(SystemTime, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                let m = e.metadata().ok()?.modified().ok()?;
                Some((m, p))
            })
            .collect();
        files.sort_by_key(|b| std::cmp::Reverse(b.0));
        for (_, old) in files.into_iter().skip(8) {
            let _ = fs::remove_file(old);
        }
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = dir.join(format!("capture-{}-{stamp}.png", std::process::id()));
    let bytes = encode_fast_png(image)?;
    fs::write(&path, bytes)?;
    Ok(path)
}

fn spawn_pin_at_rect(
    path: &std::path::Path,
    image: &RgbaImage,
    rect: GlobalRect,
    debug: bool,
) -> Result<()> {
    let geo = global_to_geometry(rect)?;
    let target_monitor = crate::platform::compositor::query_all_monitors()
        .ok()
        .and_then(|monitors| {
            crate::platform::compositor::find_best_monitor_for_geometry(&monitors, &geo).cloned()
        });

    if let Some(monitor) = target_monitor.as_ref() {
        let (local_x, local_y) =
            compute_pin_monitor_position(monitor, rect, image.width(), image.height());
        let exe = std::env::current_exe().context("Cannot locate slate executable")?;
        if crate::platform::compositor::spawn_pin_at_rect(
            &exe, path, monitor, local_x, local_y, debug,
        ) {
            return Ok(());
        }
    }

    if let Some(monitor) = target_monitor.as_ref() {
        spawn_detached_self(&["pin", "--monitor", &monitor.name], Some(path), debug)
    } else {
        spawn_detached_self(&["pin"], Some(path), debug)
    }
}

fn compute_pin_monitor_position(
    monitor: &MonitorInfo,
    rect: GlobalRect,
    image_w: u32,
    image_h: u32,
) -> (i32, i32) {
    let scale = monitor.scale.max(0.25);
    let pin_w = (image_w as f64 / scale).round().max(1.0) as i32;
    let pin_h = (image_h as f64 / scale).round().max(1.0) as i32;
    // If beautify padding enlarged the image beyond `rect`, keep the screenshot aligned with `rect`.
    let pad_x = (pin_w - rect.w).max(0) / 2;
    let pad_y = (pin_h - rect.h).max(0) / 2;
    let max_x = (monitor.width - pin_w).max(0);
    let max_y = (monitor.height - pin_h).max(0);
    let local_x = (rect.x - monitor.x - pad_x).clamp(0, max_x);
    let local_y = (rect.y - monitor.y - pad_y).clamp(0, max_y);
    (local_x, local_y)
}

fn spawn_detached_self(
    sub_args: &[&str],
    file_arg: Option<&std::path::Path>,
    debug: bool,
) -> Result<()> {
    let exe = std::env::current_exe().context("Cannot locate slate executable")?;
    let mut cmd = Command::new(exe);
    if debug {
        cmd.arg("--debug");
    }
    cmd.args(sub_args);
    if let Some(path) = file_arg {
        cmd.arg(path);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(if debug {
            Stdio::inherit()
        } else {
            Stdio::null()
        })
        .spawn()
        .context("Failed to launch follow-up slate action")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_monitor_position_maps_negative_origin_and_beautify_padding() {
        let dp2 = MonitorInfo {
            name: "DP-2".into(),
            scale: 1.5,
            x: -256,
            y: -1440,
            width: 2560,
            height: 1440,
        };
        let rect = GlobalRect {
            x: -56,
            y: -1240,
            w: 400,
            h: 200,
        };
        // Normal 1:1 pin at 1.5x -> image is 600x300, lands at exact monitor-local (200, 200).
        assert_eq!(
            compute_pin_monitor_position(&dp2, rect, 600, 300),
            (200, 200)
        );
        // Beautify adds 60 logical px on each side (image 780x480 -> logical 520x320): shifts by -60,-60.
        assert_eq!(
            compute_pin_monitor_position(&dp2, rect, 780, 480),
            (140, 140)
        );
        // Edge selection clamps safely inside the monitor instead of going negative.
        let top_left = GlobalRect {
            x: -246,
            y: -1430,
            w: 400,
            h: 200,
        };
        assert_eq!(
            compute_pin_monitor_position(&dp2, top_left, 780, 480),
            (0, 0)
        );
    }

    #[test]
    fn ocr_window_precedence_avoids_conflicting_flags() {
        // Default follows config.
        assert!(!resolve_ocr_open_window(false, None, false, None));
        assert!(resolve_ocr_open_window(true, None, false, None));
        // --stdout skips blocking window unless --window explicitly requests it.
        assert!(!resolve_ocr_open_window(true, None, true, None));
        assert!(resolve_ocr_open_window(false, Some(true), true, None));
        // Explicit CLI --window / --no-window override config.
        assert!(resolve_ocr_open_window(false, Some(true), false, None));
        assert!(!resolve_ocr_open_window(true, Some(false), false, None));
        // Capture overlay Shift+O override always wins.
        assert!(resolve_ocr_open_window(
            false,
            Some(false),
            true,
            Some(true)
        ));
        assert!(!resolve_ocr_open_window(
            true,
            Some(true),
            false,
            Some(false)
        ));
    }
}
