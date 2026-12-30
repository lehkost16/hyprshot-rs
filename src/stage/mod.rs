//! Editor and Pin launch adapters connecting host config/state with `slate-stage`.

pub mod external;
pub mod save;

use anyhow::Result;
use slate_core::ImageDocument;
use slate_stage::{EditorInput, EditorOptions};
use std::path::PathBuf;

use crate::config::{Config, get_screenshots_dir};

pub fn pin_document(document: ImageDocument, debug: bool, config: &Config) -> Result<()> {
    pin_document_with_gif(document, None, debug, config)
}

pub fn pin_document_with_gif(
    document: ImageDocument,
    animated_gif_bytes: Option<Vec<u8>>,
    debug: bool,
    config: &Config,
) -> Result<()> {
    edit(
        EditorInput::Document(document),
        None,
        None,
        debug,
        config,
        true,
        animated_gif_bytes,
    )
}

pub fn edit_files(paths: Vec<PathBuf>, debug: bool, config: &Config) -> Result<()> {
    edit(
        EditorInput::Files(paths),
        None,
        None,
        debug,
        config,
        false,
        None,
    )
}

pub fn view_files(paths: Vec<PathBuf>, debug: bool, config: &Config) -> Result<()> {
    edit(
        EditorInput::Files(paths),
        None,
        None,
        debug,
        config,
        true,
        None,
    )
}

pub fn edit_document(document: ImageDocument, debug: bool, config: &Config) -> Result<()> {
    edit(
        EditorInput::Document(document),
        None,
        None,
        debug,
        config,
        false,
        None,
    )
}

pub fn pin_file(
    path: PathBuf,
    target_monitor: Option<&str>,
    target_pos: Option<(i32, i32)>,
    debug: bool,
    config: &Config,
) -> Result<()> {
    edit(
        EditorInput::Files(vec![path]),
        target_monitor,
        target_pos,
        debug,
        config,
        true,
        None,
    )
}

fn edit(
    input: EditorInput,
    target_monitor: Option<&str>,
    target_pos: Option<(i32, i32)>,
    debug: bool,
    config: &Config,
    start_pinned: bool,
    animated_gif_bytes: Option<Vec<u8>>,
) -> Result<()> {
    let state_path = crate::editor_state::path()?;
    let initial = crate::editor_state::load(&state_path)?;
    let monitor = target_monitor
        .and_then(|name| {
            crate::platform::compositor::query_all_monitors()
                .ok()
                .and_then(|list| list.into_iter().find(|m| m.name == name))
        })
        .or_else(|| crate::platform::compositor::focused_monitor().ok());
    #[cfg(target_os = "windows")]
    let initial_physical_pos = target_pos.and_then(|(lx, ly)| {
        let m = monitor.as_ref()?;
        let (phys_x, phys_y, _, _) =
            crate::platform::windows::display::physical_monitor_rect(&m.name)?;
        let scale = m.scale.max(0.25);
        Some((
            phys_x + (lx as f64 * scale).round() as i32,
            phys_y + (ly as f64 * scale).round() as i32,
        ))
    });
    #[cfg(not(target_os = "windows"))]
    let initial_physical_pos = {
        let _ = target_pos;
        None
    };
    let initial_monitor_logical_origin = if cfg!(target_os = "windows") {
        monitor.as_ref().map(|m| (m.x as f32, m.y as f32))
    } else {
        None
    };
    let state = slate_stage::run(
        input,
        EditorOptions {
            preferences: config.editor.clone(),
            tool_state: initial.clone(),
            save_preferences: slate_ui::SavePreferences {
                file_type: config.capture.file_type.clone(),
                jpeg_quality: config.capture.jpeg_quality.clamp(1, 100) as u8,
                png_level: config.capture.png_level.clamp(0, 9) as u8,
                filename_template: config.capture.filename_template.clone(),
            },
            ocr_preferences: config.ocr.clone(),
            output_directory: get_screenshots_dir(config, debug)?,
            notifications: config.capture.notification,
            notification_timeout: config.capture.notification_timeout,
            start_pinned,
            display_scale: monitor.as_ref().map(|m| m.scale as f32),
            screen_size: monitor.as_ref().map(|m| (m.width as f32, m.height as f32)),
            query_screen_size: Some(std::sync::Arc::new(|| {
                crate::platform::compositor::current_window_monitor_size(std::process::id())
            })),
            initial_physical_pos,
            initial_monitor_logical_origin,
            animated_gif_bytes,
        },
    )?;
    crate::editor_state::save_changes(&state_path, &initial, &state)?;
    Ok(())
}
