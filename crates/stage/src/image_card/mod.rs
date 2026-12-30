pub mod view;

use anyhow::Result;
use gpui::{
    AppContext, Application, Bounds, WindowBackgroundAppearance, WindowBounds, WindowDecorations,
    WindowKind, WindowOptions, px, size,
};
use slate_core::ImageDocument;
use slate_ui::assets::SlateAssets;
use slate_ui::config::{EditorPreferences, EditorToolState};
use slate_ui::image_save::SavePreferences;
use slate_ui::ocr::OcrPreferences;
use slate_ui::renderer;
use slate_ui::ui::layout::{dock_layout, fit_image_to_screen, secondary_toolbar_width_for_tool};
use slate_ui::window_ext;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use view::EditorView;

pub enum EditorInput {
    Files(Vec<PathBuf>),
    Document(ImageDocument),
}

/// Optional callback returning the active monitor's exact logical `(width, height)`.
pub type MonitorSizeQuery = std::sync::Arc<dyn Fn() -> Option<(f32, f32)> + Send + Sync>;

pub struct EditorOptions {
    pub preferences: EditorPreferences,
    pub tool_state: EditorToolState,
    pub save_preferences: SavePreferences,
    pub ocr_preferences: OcrPreferences,
    pub output_directory: PathBuf,
    pub notifications: bool,
    pub notification_timeout: u32,
    pub start_pinned: bool,
    pub display_scale: Option<f32>,
    pub screen_size: Option<(f32, f32)>,
    pub query_screen_size: Option<MonitorSizeQuery>,
    pub initial_physical_pos: Option<(i32, i32)>,
    pub initial_monitor_logical_origin: Option<(f32, f32)>,
    pub animated_gif_bytes: Option<Vec<u8>>,
}

pub fn run(input: EditorInput, options: EditorOptions) -> Result<EditorToolState> {
    let (doc, explicit_siblings) = match input {
        EditorInput::Document(document) => (document, None),
        EditorInput::Files(mut paths) => {
            if paths.is_empty()
                && let Some(picked) = rfd::FileDialog::new()
                    .add_filter("Image", &["png", "jpg", "jpeg", "webp", "bmp", "gif"])
                    .pick_files()
            {
                paths = picked;
            }
            let Some(first) = paths.first().cloned() else {
                return Ok(options.tool_state);
            };
            // Decode only the active file upfront so multi-file CLI launches stay within the 256 MiB budget.
            let doc = ImageDocument::from_file_with_budget(&first, slate_core::MAX_IMAGE_BYTES)?;
            let siblings = (paths.len() > 1).then_some(paths);
            (doc, siblings)
        }
    };
    renderer::prewarm_fonts();

    let source_path = match doc.source() {
        slate_core::ImageSource::File(p) | slate_core::ImageSource::Stitched(p)
            if p.is_file()
                && !p
                    .to_string_lossy()
                    .replace('\\', "/")
                    .contains("/slate/handoff/") =>
        {
            Some(p.clone())
        }
        _ => None,
    };
    let initial_animated = options
        .animated_gif_bytes
        .as_deref()
        .and_then(renderer::decode_animated_gif_bytes)
        .or_else(|| {
            source_path
                .as_deref()
                .and_then(renderer::decode_animated_render_image)
        });
    let raw_image = doc.pixels().clone();
    let has_compositor_scale = options
        .display_scale
        .is_some_and(|s| s.is_finite() && s > 0.25);
    let display_scale = crate::shell::sanitize_display_scale(options.display_scale);
    // At 100% zoom, 1 image pixel maps to 1 physical pixel on the source monitor (`logical = round(physical / source_scale)`).
    let (logical_img_w, logical_img_h) =
        crate::shell::logical_image_size(raw_image.width(), raw_image.height(), 1.0, display_scale);

    let final_tool_state = Arc::new(Mutex::new(options.tool_state.clone()));
    let result_state = final_tool_state.clone();

    let app = Application::new().with_assets(SlateAssets);
    app.run(move |cx| {
        let output_dir = options.output_directory;
        let preferences = options.preferences;
        let tool_state = options.tool_state;
        let save_preferences = options.save_preferences;
        let ocr_preferences = options.ocr_preferences;
        let notifications = options.notifications;
        let timeout = options.notification_timeout;
        let start_pinned = options.start_pinned;

        let screen_size = options
            .screen_size
            .filter(|(w, h)| w.is_finite() && h.is_finite() && *w > 100.0 && *h > 100.0)
            .or_else(|| {
                cx.displays().first().map(|d| {
                    let b = d.bounds();
                    (f32::from(b.size.width), f32::from(b.size.height))
                })
            })
            .unwrap_or((1920.0, 1080.0));

        let (_, _, fit_scale) =
            fit_image_to_screen(logical_img_w, logical_img_h, screen_size.0, screen_size.1);
        // Recompute from source pixels so initial window bounds match `EditorView::current_dock()` without double rounding.
        let (fitted_w, fitted_h) = crate::shell::logical_image_size(
            raw_image.width(),
            raw_image.height(),
            fit_scale,
            display_scale,
        );
        // Match EditorView defaulting to drag/move mode until the user picks an annotation tool.
        let initial_tool = None;
        let initial_sec_w = secondary_toolbar_width_for_tool(initial_tool);
        let dock = dock_layout(fitted_w, fitted_h, initial_sec_w, !start_pinned);

        let initial_physical_pos = options.initial_physical_pos;
        let initial_monitor_origin = options.initial_monitor_logical_origin;
        let display_id = initial_monitor_origin.and_then(|(ox, oy)| {
            window_ext::resolve_display_id(
                &cx.displays(),
                "",
                Some((ox, oy, screen_size.0, screen_size.1)),
            )
        });
        let screen_bounds = if let Some((ox, oy)) = initial_monitor_origin {
            Bounds::new(
                gpui::point(
                    px(ox + ((screen_size.0 - dock.window_width) * 0.5).max(0.0)),
                    px(oy + ((screen_size.1 - dock.window_height) * 0.5).max(0.0)),
                ),
                size(px(dock.window_width), px(dock.window_height)),
            )
        } else {
            Bounds::centered(
                display_id,
                size(px(dock.window_width), px(dock.window_height)),
                cx,
            )
        };
        let initial_phys_size = (
            (dock.window_width as f64 * display_scale as f64)
                .round()
                .max(1.0) as i32,
            (dock.window_height as f64 * display_scale as f64)
                .round()
                .max(1.0) as i32,
        );

        let final_tool_state_ref = final_tool_state.clone();
        let query_screen_size = options.query_screen_size;
        let _ = cx.open_window(
            WindowOptions {
                display_id,
                window_bounds: Some(WindowBounds::Windowed(screen_bounds)),
                // Local GPUI Wayland patch uses window_min_size for initial toplevel size.
                window_min_size: Some(size(px(dock.window_width), px(dock.window_height))),
                app_id: Some(slate_core::paths::APP_ID.into()),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some(slate_core::paths::APP_NAME.into()),
                    ..Default::default()
                }),
                window_background: WindowBackgroundAppearance::Transparent,
                window_decorations: Some(WindowDecorations::Client),
                kind: WindowKind::PopUp,
                is_resizable: true,
                focus: true,
                ..Default::default()
            },
            |window, cx| {
                if start_pinned {
                    window_ext::configure_floating_window(window);
                    if let Some((px_x, px_y)) = initial_physical_pos {
                        window_ext::position_floating_window_physical(
                            window,
                            px_x,
                            px_y,
                            initial_phys_size.0,
                            initial_phys_size.1,
                        );
                    }
                    #[cfg(target_os = "windows")]
                    window.activate_window();
                }
                cx.new(|cx| {
                    let mut view = EditorView::new(
                        cx,
                        raw_image.clone(),
                        source_path,
                        output_dir,
                        preferences,
                        tool_state,
                        save_preferences,
                        ocr_preferences,
                        notifications,
                        timeout,
                        fit_scale,
                        display_scale,
                        has_compositor_scale,
                        Some(final_tool_state_ref),
                    );
                    view.set_screen_size(screen_size);
                    if let Some(query) = query_screen_size {
                        view.set_screen_size_query(query);
                    }
                    if let Some(siblings) = explicit_siblings {
                        view.set_initial_siblings(siblings);
                    }
                    if start_pinned {
                        view.set_pinned_initial();
                    }
                    if let Some(anim) = initial_animated {
                        view.set_initial_animated(anim);
                    }
                    view.observe_window_scale(window, cx);
                    view
                })
            },
        );
        cx.activate(true);
    });

    let state = result_state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    Ok(state)
}

impl EditorInput {
    pub fn decode(self) -> Result<Vec<ImageDocument>> {
        match self {
            EditorInput::Document(document) => Ok(vec![document]),
            EditorInput::Files(mut paths) => {
                if paths.is_empty()
                    && let Some(picked) = rfd::FileDialog::new()
                        .add_filter("Image", &["png", "jpg", "jpeg", "webp", "bmp", "gif"])
                        .pick_files()
                {
                    paths = picked;
                }
                let mut documents = Vec::with_capacity(paths.len());
                let mut remaining = slate_core::MAX_IMAGE_BYTES;
                for path in paths {
                    let doc = ImageDocument::from_file_with_budget(&path, remaining)?;
                    let bytes = u64::from(doc.pixels().width())
                        .saturating_mul(u64::from(doc.pixels().height()))
                        .saturating_mul(4);
                    remaining = remaining.saturating_sub(bytes);
                    documents.push(doc);
                }
                Ok(documents)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slate_core::ImageSource;

    #[test]
    fn memory_input_preserves_dimensions_and_rgba() {
        let source =
            image::RgbaImage::from_fn(7, 3, |x, y| image::Rgba([x as u8, y as u8, 200, 112]));
        let mut png_bytes = Vec::new();
        source
            .write_to(
                &mut std::io::Cursor::new(&mut png_bytes),
                image::ImageFormat::Png,
            )
            .unwrap();

        let document = ImageDocument::from_png(
            &png_bytes,
            ImageSource::Capture(slate_core::LogicalRect::new(-7, 3, 7, 3).unwrap()),
        )
        .unwrap();
        let shared = document.pixels().clone();
        let mut decoded = EditorInput::Document(document).decode().unwrap();
        let decoded = decoded.pop().unwrap();
        assert_eq!(decoded.pixels().as_ref(), &source);
        assert!(std::sync::Arc::ptr_eq(decoded.pixels(), &shared));
    }

    #[test]
    fn invalid_image_fails_before_initialization() {
        assert!(
            ImageDocument::from_png(b"not a png", ImageSource::File("bad.png".into())).is_err()
        );
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("missing.png");
        let error = EditorInput::Files(vec![path]).decode().unwrap_err();
        assert!(error.to_string().contains("missing.png"));
    }

    #[test]
    fn file_input_preserves_pixels() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("image with spaces.png");
        let source = image::RgbaImage::from_pixel(4, 2, image::Rgba([10, 20, 30, 255]));
        source.save(&path).unwrap();
        let decoded = EditorInput::Files(vec![path]).decode().unwrap();
        assert_eq!(decoded[0].pixels().as_ref(), &source);
    }
}
