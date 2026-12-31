use crate::shell::{logical_image_size, logical_scale_for_display, sanitize_display_scale};
use gpui::{
    App, Bounds, Context, CursorStyle, Entity, FocusHandle, Focusable, Hsla, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render,
    RenderImage, ScrollWheelEvent, Window, div, img, linear_color_stop, linear_gradient, point,
    prelude::*, px, rgb, rgba, size, svg,
};
use image::{RgbaImage, imageops};
use slate_core::ImageDocument;
use slate_ui::annotations::{
    Annotation, AnnotationHandle, ArrowStyle, PALETTE, ToolGroupState, ToolKind,
    resolve_tool_defaults, tool_display_label, tool_shows_size_picker, tool_size_spec,
};
use slate_ui::clipboard::{
    copy_png_bytes_to_clipboard, copy_to_clipboard, read_image_from_clipboard,
};
use slate_ui::config::{EditorPreferences, EditorToolState, ToolSettings};
use slate_ui::drag;
use slate_ui::image_save::{SavePreferences, save_image_with_prefs};
use slate_ui::notify;
use slate_ui::ocr::{self, OcrLine, OcrPreferences, OcrRect};
use slate_ui::qr;
use slate_ui::renderer::{
    BeautifyAspect, BeautifyBackdrop, BeautifyConfig, BeautifyPreset, CombineSide,
    beautify_image_with_config, beautify_layout_metrics, combine_images,
    decode_animated_render_image, fast_copy_rgba_to_pixmap, pixmap_to_render_image,
    pixmap_to_rgba_image, render_annotation, render_annotation_hover,
    render_annotation_selection_with_style, render_composed_image, rgba_to_render_image,
};
use slate_ui::ui::annotation_bar::{
    bar_divider, color_swatch, delete_action_pill, segmented_chip_toggle, size_dot_btn,
    sub_icon_toggle, tool_identity_pill, variant_trough,
};
use slate_ui::ui::layout::{
    BEAUTIFY_INSPECTOR_WIDTH, DockLayout, dock_layout_with_inspector, selection_toolbar_width,
};
use slate_ui::ui::primitives::{
    ButtonSize, ButtonVariant, hairline_divider, inspector_section_label, segmented_item,
    segmented_trough, studio_button,
};
use slate_ui::ui::text_input::{TextEditor, TextEditorEvent};
use slate_ui::ui::theme::{self, StudioTheme};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tiny_skia::Pixmap;

#[derive(Clone)]
struct EditorSnapshot {
    base_image: Arc<RgbaImage>,
    annotations: Vec<Annotation>,
}

pub struct EditorView {
    focus_handle: FocusHandle,
    base_image: Arc<RgbaImage>,
    committed_pixmap: Pixmap,
    cached_render_image: Arc<RenderImage>,
    animated_source: Option<(Arc<RgbaImage>, Arc<RenderImage>)>,
    image_generation: u64,
    cache_dirty: bool,
    annotations: Vec<Annotation>,
    undo_stack: Vec<EditorSnapshot>,
    redo_stack: Vec<EditorSnapshot>,
    current_drawing: Option<Annotation>,

    // Tool & appearance state
    theme: StudioTheme,
    active_tool: Option<ToolKind>,
    tool_groups: ToolGroupState,
    selected_annotation: Option<usize>,
    dragging_handle: Option<AnnotationHandle>,
    dragging_annotation: Option<Point<f32>>,
    drag_annotation_snapshot_taken: bool,
    last_nudge_at: Option<(usize, Instant)>,
    editing_text_index: Option<usize>,
    beautify_enabled: bool,
    beautify_config: BeautifyConfig,
    beautify_backdrop: Option<((u32, u32, BeautifyConfig), BeautifyBackdrop)>,
    combine_bar_open: bool,
    current_color: [u8; 4],
    stroke_width: f32,
    marker_straight_mode: bool,

    text_editor: Entity<TextEditor>,
    is_text_typing: bool,
    text_origin: Point<f32>,

    // Window Zoom (1.0 = 100% = 1:1 physical pixels on the active display) & Pin ergonomics
    zoom: f32,
    pin_opacity: f32,
    opacity_before_ghost: Option<f32>,
    click_through_locked: bool,
    hover_resize_edge: Option<PinResizeEdge>,
    hover_annotation_index: Option<usize>,
    hover_handle: Option<AnnotationHandle>,
    resize_drag: Option<PinResizeState>,
    /// Immutable source-monitor scale used to keep annotation pixel widths consistent across monitors.
    source_scale: f32,
    scale_sync: ScaleSync,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    query_screen_size: Option<super::MonitorSizeQuery>,
    toolbar_visible: bool,
    context_menu_pos: Option<Point<f32>>,
    qr_available: bool,
    ocr_available: bool,
    last_ocr_text: Option<String>,
    ocr_lines: Vec<OcrLine>,
    ocr_selection: Option<OcrTextSelection>,
    ocr_select_active: bool,
    ocr_dragging: bool,
    source_path: Option<PathBuf>,
    sibling_files: Vec<PathBuf>,
    sibling_index: Option<usize>,
    screen_size: (f32, f32),
    status_banner: Option<(String, bool)>,
    status_gen: u64,
    needs_resize: bool,

    output_dir: PathBuf,
    pub preferences: EditorPreferences,
    pub tool_state: EditorToolState,
    save_preferences: SavePreferences,
    ocr_preferences: OcrPreferences,
    final_tool_state: Option<Arc<Mutex<EditorToolState>>>,
    notifications: bool,
    notification_timeout: u32,
}

impl Focusable for EditorView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EditorView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cx: &mut Context<Self>,
        base_image: Arc<RgbaImage>,
        source_path: Option<PathBuf>,
        output_dir: PathBuf,
        preferences: EditorPreferences,
        tool_state: EditorToolState,
        save_preferences: SavePreferences,
        ocr_preferences: OcrPreferences,
        notifications: bool,
        notification_timeout: u32,
        initial_zoom: f32,
        display_scale: f32,
        has_initial_compositor_scale: bool,
        final_tool_state: Option<Arc<Mutex<EditorToolState>>>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let width = base_image.width();
        let height = base_image.height();
        let mut committed_pixmap =
            Pixmap::new(width, height).expect("Failed to create tiny-skia pixmap");
        fast_copy_rgba_to_pixmap(&base_image, &mut committed_pixmap);
        let cached_render_image = rgba_to_render_image(&base_image);
        let (sibling_files, sibling_index) = source_path
            .as_deref()
            .map(discover_sibling_images)
            .unwrap_or_default();

        let default_tool =
            ToolKind::from_config_value(&preferences.active_tool).unwrap_or(ToolKind::Rectangle);
        let tool_groups = ToolGroupState::from_default_tool(default_tool);
        let marker_straight_mode = preferences.marker_pen_straight_mode;

        let (initial_width, initial_color) = resolve_tool_defaults(default_tool, &tool_state);
        let theme = StudioTheme::detect_with_ui_scale();

        let text_editor = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.apply_theme(&theme);
            ed
        });
        cx.subscribe(
            &text_editor,
            |this: &mut EditorView, _, event: &TextEditorEvent, cx| match event {
                TextEditorEvent::Commit => this.commit_text(cx),
                TextEditorEvent::Cancel => this.cancel_text(cx),
                TextEditorEvent::Changed => {}
            },
        )
        .detach();

        let mut this = Self {
            focus_handle,
            base_image,
            committed_pixmap,
            cached_render_image,
            animated_source: None,
            image_generation: 0,
            cache_dirty: false,
            annotations: Vec::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            current_drawing: None,

            theme,
            // Default to drag/move mode on open; keep `tool_groups` initialized from preferences.
            active_tool: None,
            tool_groups,
            selected_annotation: None,
            dragging_handle: None,
            dragging_annotation: None,
            drag_annotation_snapshot_taken: false,
            last_nudge_at: None,
            editing_text_index: None,
            beautify_enabled: false,
            beautify_config: BeautifyConfig::from_preset(BeautifyPreset::Porcelain),
            beautify_backdrop: None,
            combine_bar_open: false,
            current_color: initial_color,
            stroke_width: initial_width,
            marker_straight_mode,

            text_editor,
            is_text_typing: false,
            text_origin: Point::new(0.0, 0.0),

            zoom: initial_zoom,
            pin_opacity: 1.0,
            opacity_before_ghost: None,
            click_through_locked: false,
            hover_resize_edge: None,
            hover_annotation_index: None,
            hover_handle: None,
            resize_drag: None,
            source_scale: sanitize_display_scale(Some(display_scale)),
            scale_sync: ScaleSync::new(display_scale, has_initial_compositor_scale),
            query_screen_size: None,
            toolbar_visible: true,
            context_menu_pos: None,
            qr_available: qr::is_available(),
            ocr_available: ocr::is_available_for(&ocr_preferences),
            last_ocr_text: None,
            ocr_lines: Vec::new(),
            ocr_selection: None,
            ocr_select_active: false,
            ocr_dragging: false,
            source_path,
            sibling_files,
            sibling_index,
            screen_size: (1920.0, 1080.0),
            status_banner: None,
            status_gen: 0,
            needs_resize: false,

            output_dir,
            preferences,
            tool_state,
            save_preferences,
            ocr_preferences,
            final_tool_state,
            notifications,
            notification_timeout,
        };
        this.save_active_tool_settings();
        this
    }

    pub fn set_initial_siblings(&mut self, files: Vec<PathBuf>) {
        if !files.is_empty() {
            self.sibling_files = files;
            self.sibling_index = Some(0);
        }
    }

    fn show_status(&mut self, message: impl Into<String>, is_error: bool, cx: &mut Context<Self>) {
        self.show_status_for(message, is_error, Duration::from_secs(3), cx);
    }

    fn show_status_for(
        &mut self,
        message: impl Into<String>,
        is_error: bool,
        duration: Duration,
        cx: &mut Context<Self>,
    ) {
        self.status_gen = self.status_gen.wrapping_add(1);
        let token = self.status_gen;
        self.status_banner = Some((message.into(), is_error));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(duration).await;
            let _ = this.update(cx, |view, cx| {
                if view.status_gen == token {
                    view.status_banner = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn set_pinned_initial(&mut self) {
        self.toolbar_visible = false;
        self.active_tool = None;
    }

    pub fn set_initial_animated(&mut self, anim: Arc<RenderImage>) {
        if anim.frame_count() > 1 {
            self.animated_source = Some((self.base_image.clone(), anim.clone()));
            self.cached_render_image = anim;
            self.cache_dirty = false;
        }
    }

    pub fn set_screen_size(&mut self, screen_size: (f32, f32)) {
        if screen_size.0.is_finite() && screen_size.1.is_finite() {
            self.screen_size = screen_size;
        }
    }

    pub fn set_screen_size_query(&mut self, query: super::MonitorSizeQuery) {
        self.query_screen_size = Some(query);
    }

    /// Observes compositor scale changes ahead of `frame()` so `pending_resize` commits atomically.
    pub fn observe_window_scale(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.observe_window_bounds(window, |this, window, _cx| {
            if this.resize_drag.is_some() {
                return;
            }
            let (changed, is_initial) = this
                .scale_sync
                .observe(window.scale_factor(), Instant::now());
            if changed {
                if is_initial {
                    this.source_scale = this.scale_sync.scale;
                }
                // Avoid calling `set_input_region` here: it commits early before `frame()` drains `pending_resize`.
                let dock = this.current_dock();
                window.resize(size(px(dock.window_width), px(dock.window_height)));
            }
        })
        .detach();
    }

    pub fn save_active_tool_settings(&mut self) {
        if let Some(tool) = self.active_tool {
            self.tool_state.tool_settings.insert(
                tool.name().to_string(),
                ToolSettings {
                    stroke_width: Some(self.stroke_width),
                    stroke_color_rgba: Some(self.current_color),
                },
            );
        }
        if let Some(shared) = &self.final_tool_state
            && let Ok(mut lock) = shared.lock()
        {
            *lock = self.tool_state.clone();
        }
    }

    pub fn apply_tool_settings(&mut self, tool: ToolKind) {
        let (width, color) = resolve_tool_defaults(tool, &self.tool_state);
        self.stroke_width = width;
        self.current_color = color;
    }

    pub fn toggle_tool(&mut self, tool: ToolKind, window: &mut Window) {
        let new_tool = if self.active_tool == Some(tool) {
            None
        } else {
            Some(tool)
        };
        self.set_active_tool(new_tool, window);
    }

    pub fn toggle_shape_group(&mut self, window: &mut Window) {
        let new_tool = self.tool_groups.toggle_shape(self.active_tool);
        self.set_active_tool(new_tool, window);
    }

    pub fn toggle_connector_group(&mut self, window: &mut Window) {
        let new_tool = self.tool_groups.toggle_connector(self.active_tool);
        self.set_active_tool(new_tool, window);
    }

    pub fn toggle_pen_group(&mut self, window: &mut Window) {
        let new_tool = self.tool_groups.toggle_pen(self.active_tool);
        self.set_active_tool(new_tool, window);
    }

    pub fn switch_tool_variant(&mut self, tool: ToolKind, window: &mut Window) {
        self.save_active_tool_settings();
        self.tool_groups.record_tool(tool);
        self.active_tool = Some(tool);
        // Reload tool's calibrated width so switching variants never leaks sizes across tools.
        self.stroke_width = resolve_tool_defaults(tool, &self.tool_state).0;
        self.save_active_tool_settings();
        self.sync_window_size(window);
    }

    pub fn adjust_active_tool_size(&mut self, delta_steps: i32, cx: &mut Context<Self>) -> bool {
        if delta_steps == 0 {
            return false;
        }
        let Some(tool) = self.active_tool else {
            return false;
        };
        if !tool_shows_size_picker(tool) {
            return false;
        }
        let Some(spec) = tool_size_spec(tool) else {
            return false;
        };
        let next = spec.adjust(self.stroke_width, delta_steps);
        if (next - self.stroke_width).abs() < 1e-3 {
            return false;
        }
        self.stroke_width = next;
        self.save_active_tool_settings();
        if self.is_text_typing {
            let font_px = self.live_text_font_size(next);
            self.text_editor.update(cx, |ed, _| ed.font_size = font_px);
        }
        true
    }

    pub fn set_active_tool(&mut self, new_tool: Option<ToolKind>, window: &mut Window) {
        self.save_active_tool_settings();
        self.active_tool = new_tool;
        self.context_menu_pos = None;
        if new_tool.is_some() {
            self.ocr_select_active = false;
            self.ocr_selection = None;
            self.ocr_dragging = false;
            self.hover_resize_edge = None;
            self.hover_annotation_index = None;
            self.hover_handle = None;
            self.resize_drag = None;
            self.selected_annotation = None;
            self.dragging_handle = None;
            self.dragging_annotation = None;
            self.drag_annotation_snapshot_taken = false;
            self.last_nudge_at = None;
            self.cache_dirty = true;
        }
        if let Some(tool) = new_tool {
            self.combine_bar_open = false;
            self.tool_groups.record_tool(tool);
            self.apply_tool_settings(tool);
        }
        self.sync_window_size(window);
    }

    pub fn secondary_toolbar_width(&self) -> f32 {
        let tool_w = slate_ui::ui::layout::secondary_toolbar_width_for_tool(self.active_tool);
        if tool_w > 0.0 {
            tool_w
        } else if self.active_tool.is_none()
            && let Some(ann) = self
                .selected_annotation
                .and_then(|idx| self.annotations.get(idx))
        {
            let has_color = matches!(
                ann,
                Annotation::Rectangle { .. }
                    | Annotation::Ellipse { .. }
                    | Annotation::Line { .. }
                    | Annotation::Arrow { .. }
                    | Annotation::Freehand { .. }
                    | Annotation::Highlight { .. }
                    | Annotation::Text { .. }
                    | Annotation::Badge { .. }
            );
            let is_arrow = matches!(ann, Annotation::Arrow { .. });
            selection_toolbar_width(has_color, is_arrow)
        } else if self.combine_bar_open {
            392.0
        } else {
            0.0
        }
    }

    fn effective_scale(&self) -> f32 {
        logical_scale_for_display(self.zoom, self.scale_sync.scale)
    }

    fn live_text_font_size(&self, logical_font_size: f32) -> f32 {
        logical_font_size * self.source_scale * self.effective_scale()
    }

    /// Returns `(display_w, display_h, card_offset_x, card_offset_y)` in physical image pixels.
    fn display_pixel_metrics(&self) -> (u32, u32, u32, u32) {
        let sw = self.base_image.width();
        let sh = self.base_image.height();
        if self.beautify_enabled {
            let (ow, oh, cx, cy, _) = beautify_layout_metrics(sw, sh, self.beautify_config);
            (ow, oh, cx, cy)
        } else {
            (sw, sh, 0, 0)
        }
    }

    pub fn current_dock(&self) -> DockLayout {
        let (disp_w, disp_h, _, _) = self.display_pixel_metrics();
        let (img_w, img_h) = logical_image_size(disp_w, disp_h, self.zoom, self.scale_sync.scale);
        let sec_w = self.secondary_toolbar_width();
        let inspector_w = if self.beautify_enabled {
            BEAUTIFY_INSPECTOR_WIDTH
        } else {
            0.0
        };
        dock_layout_with_inspector(
            img_w,
            img_h,
            sec_w,
            inspector_w,
            self.toolbar_visible && !self.click_through_locked,
        )
    }

    fn update_click_through_input_region(&self, window: &mut Window) {
        if self.click_through_locked {
            let dock = self.current_dock();
            // Keep only the top-right 28x28 unlock badge interactive; anchored to image width.
            let rx = (dock.image_width - 36.0).max(0.0);
            let unlock_rect = Bounds::new(point(px(rx), px(8.0)), size(px(28.0), px(28.0)));
            slate_ui::window_ext::set_input_region(window, Some(&[unlock_rect]));
        }
    }

    fn apply_click_through_region(&self, window: &mut Window) {
        if self.click_through_locked {
            slate_ui::window_ext::configure_floating_window(window);
            #[cfg(not(target_os = "windows"))]
            slate_ui::window_ext::set_click_through(window, true);
            self.update_click_through_input_region(window);
        } else {
            #[cfg(not(target_os = "windows"))]
            slate_ui::window_ext::set_click_through(window, false);
            slate_ui::window_ext::set_input_region(window, None);
            slate_ui::window_ext::configure_floating_window(window);
        }
    }

    fn toggle_click_through(&mut self, window: &mut Window) {
        self.click_through_locked = !self.click_through_locked;
        self.context_menu_pos = None;
        if self.click_through_locked {
            self.opacity_before_ghost = Some(self.pin_opacity);
            self.pin_opacity = ghost_opacity_on_enter(self.pin_opacity);
            self.active_tool = None;
            self.ocr_select_active = false;
            self.ocr_selection = None;
            self.ocr_dragging = false;
            self.hover_resize_edge = None;
            self.hover_annotation_index = None;
            self.hover_handle = None;
            self.resize_drag = None;
        } else if let Some(prev) = self.opacity_before_ghost.take() {
            self.pin_opacity = prev;
        }
        self.apply_click_through_region(window);
        self.sync_window_size(window);
    }

    pub fn sync_window_size(&self, window: &mut Window) {
        let dock = self.current_dock();
        window.resize(size(px(dock.window_width), px(dock.window_height)));
        self.update_click_through_input_region(window);
    }

    fn recompute_fit_zoom(&mut self) {
        #[cfg(target_os = "linux")]
        self.refresh_screen_size_from_query();
        let (lw, lh) = logical_image_size(
            self.base_image.width(),
            self.base_image.height(),
            1.0,
            self.scale_sync.scale,
        );
        let (_, _, fit_scale) = slate_ui::ui::layout::fit_image_to_screen(
            lw,
            lh,
            self.screen_size.0,
            self.screen_size.1,
        );
        self.zoom = fit_scale;
    }

    #[cfg(target_os = "linux")]
    fn refresh_screen_size_from_query(&mut self) {
        if let Some(query) = &self.query_screen_size
            && let Some((w, h)) = query()
            && w.is_finite()
            && h.is_finite()
            && w > 100.0
            && h > 100.0
        {
            self.screen_size = (w, h);
        }
    }

    /// Re-aligns `display_scale` to the active monitor and resets view to `fit_scale` on explicit user action.
    fn reset_view_to_fit(&mut self, window: &mut Window) {
        let live_scale = window.scale_factor();
        if live_scale.is_finite() && live_scale > 0.25 {
            self.scale_sync.reset(live_scale);
        }
        #[cfg(not(target_os = "linux"))]
        if let Some(d) = window.display() {
            let s = d.bounds().size;
            let (w, h) = (f32::from(s.width), f32::from(s.height));
            if w.is_finite() && h.is_finite() && w > 100.0 && h > 100.0 {
                self.screen_size = (w, h);
            }
        }
        self.recompute_fit_zoom();
        self.pin_opacity = 1.0;
        self.sync_window_size(window);
    }

    fn begin_window_move(&mut self, window: &mut Window) {
        self.scale_sync.unlock();
        window.start_window_move();
    }

    fn begin_drag_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_text_typing {
            self.commit_text(cx);
        }
        self.context_menu_pos = None;
        if self.annotations.is_empty()
            && !self.beautify_enabled
            && let Some(path) = self.source_path.as_deref()
            && path.is_file()
            && drag::begin_file_drag(window, path, Some(&self.base_image))
        {
            return;
        }
        let composed = self.final_export_image(false);
        let _ = crate::shell::begin_card_image_drag(window, &composed);
    }

    fn combine_with_image(&mut self, extra: RgbaImage, side: CombineSide) {
        self.push_undo_snapshot();
        let current = if self.annotations.is_empty() {
            (*self.base_image).clone()
        } else {
            render_composed_image(&self.base_image, &self.annotations)
        };
        let joined = combine_images(&current, &extra, side, 12);
        self.base_image = Arc::new(joined);
        self.animated_source = None;
        self.annotations.clear();
        self.selected_annotation = None;
        self.hover_annotation_index = None;
        self.hover_handle = None;
        self.dragging_handle = None;
        self.dragging_annotation = None;
        self.image_generation = self.image_generation.wrapping_add(1);
        self.update_committed();
        self.needs_resize = true;
    }

    fn combine_from_file(&mut self, side: CombineSide, cx: &mut Context<Self>) {
        self.show_status("正在选择拼接图片…", false, cx);
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let path = rfd::FileDialog::new()
                        .set_title("选择要拼接的图片")
                        .add_filter("图片", &["png", "jpg", "jpeg", "webp", "bmp"])
                        .pick_file()?;
                    Some(image::open(&path).map(|img| img.to_rgba8()))
                })
                .await;
            let _ = this.update(cx, |view, cx| match loaded {
                Some(Ok(rgba)) => {
                    view.combine_with_image(rgba, side);
                    view.show_status("已拼接图片", false, cx);
                }
                Some(Err(err)) => {
                    view.show_status(format!("读取图片失败：{err}"), true, cx);
                }
                None => {
                    view.status_banner = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn combine_from_clipboard(&mut self, side: CombineSide, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let bytes = read_image_from_clipboard()?;
                    Some(image::load_from_memory(&bytes).map(|img| img.to_rgba8()))
                })
                .await;
            let _ = this.update(cx, |view, cx| match loaded {
                Some(Ok(rgba)) => {
                    view.combine_with_image(rgba, side);
                    view.show_status("已从剪贴板拼接", false, cx);
                }
                Some(Err(err)) => view.show_status(format!("剪贴板图像无效：{err}"), true, cx),
                None => view.show_status("剪贴板中没有可用图片", true, cx),
            });
        })
        .detach();
    }

    fn dragging_annotation_index(&self) -> Option<usize> {
        (self.dragging_annotation.is_some() || self.dragging_handle.is_some())
            .then_some(self.selected_annotation)
            .flatten()
    }

    fn update_committed(&mut self) {
        let width = self.base_image.width();
        let height = self.base_image.height();
        if self.committed_pixmap.width() != width || self.committed_pixmap.height() != height {
            self.committed_pixmap =
                Pixmap::new(width, height).expect("Failed to create tiny-skia pixmap");
        }
        fast_copy_rgba_to_pixmap(&self.base_image, &mut self.committed_pixmap);
        let dragging_idx = self.dragging_annotation_index();
        for (idx, ann) in self.annotations.iter().enumerate() {
            if self.editing_text_index == Some(idx) || dragging_idx == Some(idx) {
                continue;
            }
            render_annotation(&mut self.committed_pixmap, &self.base_image, ann);
        }
        self.cache_dirty = true;
    }

    fn rebuild_cache(&mut self, window: &mut Window) {
        let show_animated = self.annotations.is_empty()
            && self.current_drawing.is_none()
            && self.selected_annotation.is_none()
            && !self.beautify_enabled;
        let next_image = if show_animated
            && let Some((src_base, anim)) = &self.animated_source
            && Arc::ptr_eq(&self.base_image, src_base)
        {
            anim.clone()
        } else {
            let active_drag = self
                .dragging_annotation_index()
                .filter(|&idx| self.editing_text_index != Some(idx))
                .and_then(|idx| self.annotations.get(idx));
            let active_hover = self
                .hover_annotation_index
                .filter(|&idx| {
                    self.editing_text_index != Some(idx) && self.selected_annotation != Some(idx)
                })
                .and_then(|idx| self.annotations.get(idx));
            let active_sel = self
                .selected_annotation
                .filter(|&idx| self.editing_text_index != Some(idx))
                .and_then(|idx| self.annotations.get(idx));
            let has_overlay = active_drag.is_some()
                || self.current_drawing.is_some()
                || active_hover.is_some()
                || active_sel.is_some();
            if self.beautify_enabled && !has_overlay {
                let composed = pixmap_to_rgba_image(&self.committed_pixmap);
                let key = (composed.width(), composed.height(), self.beautify_config);
                if self
                    .beautify_backdrop
                    .as_ref()
                    .is_none_or(|(k, _)| *k != key)
                {
                    self.beautify_backdrop =
                        BeautifyBackdrop::prepare(key.0, key.1, key.2).map(|b| (key, b));
                }
                if let Some((_, backdrop)) = &self.beautify_backdrop {
                    pixmap_to_render_image(backdrop.compose_pixmap(&composed))
                } else {
                    let beautified = beautify_image_with_config(&composed, self.beautify_config);
                    rgba_to_render_image(&beautified)
                }
            } else {
                let mut pixmap = self.committed_pixmap.clone();
                if let Some(ann) = active_drag {
                    // Draw only the active dragged annotation over the cached static layer for smooth 1:1 dragging.
                    render_annotation(&mut pixmap, &self.base_image, ann);
                }
                if let Some(cur) = &self.current_drawing {
                    render_annotation(&mut pixmap, &self.base_image, cur);
                }
                if let Some(ann) = active_hover {
                    render_annotation_hover(&mut pixmap, ann, self.source_scale, self.theme.accent);
                }
                if let Some(ann) = active_sel {
                    render_annotation_selection_with_style(
                        &mut pixmap,
                        ann,
                        self.source_scale,
                        self.theme.accent,
                        self.dragging_handle.or(self.hover_handle),
                    );
                }
                if self.beautify_enabled {
                    let composed = pixmap_to_rgba_image(&pixmap);
                    let key = (composed.width(), composed.height(), self.beautify_config);
                    if self
                        .beautify_backdrop
                        .as_ref()
                        .is_none_or(|(k, _)| *k != key)
                    {
                        self.beautify_backdrop =
                            BeautifyBackdrop::prepare(key.0, key.1, key.2).map(|b| (key, b));
                    }
                    if let Some((_, backdrop)) = &self.beautify_backdrop {
                        pixmap_to_render_image(backdrop.compose_pixmap(&composed))
                    } else {
                        let beautified =
                            beautify_image_with_config(&composed, self.beautify_config);
                        rgba_to_render_image(&beautified)
                    }
                } else {
                    self.beautify_backdrop = None;
                    pixmap_to_render_image(pixmap)
                }
            }
        };
        let old = std::mem::replace(&mut self.cached_render_image, next_image);
        let retained_anim = self
            .animated_source
            .as_ref()
            .is_some_and(|(_, anim)| Arc::ptr_eq(&old, anim))
            || Arc::ptr_eq(&old, &self.cached_render_image);
        if !retained_anim {
            let _ = window.drop_image(old);
        }
        self.cache_dirty = false;
    }

    fn push_undo_snapshot(&mut self) {
        const MAX_UNDO_ITEMS: usize = 48;
        const MAX_UNDO_BYTES: u64 = 256 * 1024 * 1024;
        self.undo_stack.push(EditorSnapshot {
            base_image: self.base_image.clone(),
            annotations: self.annotations.clone(),
        });
        while self.undo_stack.len() > MAX_UNDO_ITEMS {
            self.undo_stack.remove(0);
        }
        // Bound total distinct raster snapshots so repeated rotates/combines cannot exhaust RAM.
        loop {
            if self.undo_stack.len() <= 1 {
                break;
            }
            let mut seen = HashSet::new();
            let mut bytes = 0u64;
            for snap in &self.undo_stack {
                let ptr = Arc::as_ptr(&snap.base_image) as usize;
                if seen.insert(ptr) {
                    bytes = bytes.saturating_add(snap.base_image.as_raw().len() as u64);
                }
            }
            if bytes <= MAX_UNDO_BYTES {
                break;
            }
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    fn recolor_selected(&mut self, color: [u8; 4]) -> bool {
        let Some(idx) = self.selected_annotation else {
            return false;
        };
        let Some(ann) = self.annotations.get(idx) else {
            return false;
        };
        let mut preview = ann.clone();
        if !preview.set_color(color) {
            return false;
        }
        self.push_undo_snapshot();
        self.annotations[idx] = preview;
        self.current_color = color;
        self.update_committed();
        true
    }

    fn restyle_selected_arrow(&mut self, style: ArrowStyle) -> bool {
        let Some(idx) = self.selected_annotation else {
            return false;
        };
        let Some(ann) = self.annotations.get(idx) else {
            return false;
        };
        let mut preview = ann.clone();
        if !preview.set_arrow_style(style) {
            return false;
        }
        self.push_undo_snapshot();
        self.annotations[idx] = preview;
        self.tool_groups.arrow_style = style;
        self.update_committed();
        true
    }

    fn delete_selected_annotation(&mut self, window: &mut Window) -> bool {
        let Some(idx) = self.selected_annotation else {
            return false;
        };
        if idx >= self.annotations.len() {
            self.selected_annotation = None;
            return false;
        }
        self.push_undo_snapshot();
        self.annotations.remove(idx);
        self.selected_annotation = None;
        self.hover_annotation_index = None;
        self.hover_handle = None;
        self.dragging_handle = None;
        self.dragging_annotation = None;
        self.last_nudge_at = None;
        self.update_committed();
        self.sync_window_size(window);
        true
    }

    fn rotate_90_cw(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_text_typing {
            self.commit_text(cx);
        }
        self.context_menu_pos = None;
        let composed = render_composed_image(&self.base_image, &self.annotations);
        self.push_undo_snapshot();
        self.base_image = Arc::new(imageops::rotate90(&composed));
        self.animated_source = None;
        self.image_generation = self.image_generation.wrapping_add(1);
        self.annotations.clear();
        self.clear_ocr_data();
        self.selected_annotation = None;
        self.hover_annotation_index = None;
        self.hover_handle = None;
        self.dragging_handle = None;
        self.dragging_annotation = None;
        self.update_committed();
        self.sync_window_size(window);
    }

    fn flip_horizontal(&mut self, cx: &mut Context<Self>) {
        if self.is_text_typing {
            self.commit_text(cx);
        }
        self.context_menu_pos = None;
        let composed = render_composed_image(&self.base_image, &self.annotations);
        self.push_undo_snapshot();
        self.base_image = Arc::new(imageops::flip_horizontal(&composed));
        self.animated_source = None;
        self.image_generation = self.image_generation.wrapping_add(1);
        self.annotations.clear();
        self.clear_ocr_data();
        self.selected_annotation = None;
        self.hover_annotation_index = None;
        self.hover_handle = None;
        self.dragging_handle = None;
        self.dragging_annotation = None;
        self.update_committed();
    }

    fn scan_qr_code(&mut self, cx: &mut Context<Self>) {
        if self.is_text_typing {
            self.commit_text(cx);
        }
        self.context_menu_pos = None;
        let composed = render_composed_image(&self.base_image, &self.annotations);
        let notifications = self.notifications;
        let timeout = self.notification_timeout;
        self.show_status("正在扫描二维码…", false, cx);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { qr::scan_and_notify(&composed, notifications, timeout) })
                .await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(Some(text)) => {
                    let preview: String = text.chars().take(36).collect();
                    view.show_status(format!("已复制二维码：{preview}"), false, cx);
                }
                Ok(None) => view.show_status("未检测到二维码", true, cx),
                Err(err) => view.show_status(format!("扫码失败：{err}"), true, cx),
            });
        })
        .detach();
    }

    fn clear_ocr_data(&mut self) {
        self.ocr_lines.clear();
        self.ocr_selection = None;
        self.ocr_select_active = false;
        self.ocr_dragging = false;
    }

    fn open_ocr_result_window(text: &str) {
        match ocr::write_temp_text_file(text) {
            Ok(tmp_path) => {
                if let Ok(exe) = std::env::current_exe()
                    && let Ok(mut child) = std::process::Command::new(exe)
                        .args(["ocr-result", "--delete-after", "--file"])
                        .arg(&tmp_path)
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn()
                {
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                } else {
                    let _ = std::fs::remove_file(&tmp_path);
                }
            }
            Err(err) => {
                eprintln!("Warning: failed to stage OCR temp file: {err}");
            }
        }
    }

    fn copy_ocr_text(&mut self, text: &str, label: &str, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        match slate_ui::clipboard::copy_text_to_clipboard(text) {
            Ok(()) => self.show_status(label, false, cx),
            Err(err) => self.show_status_for(
                format!("OCR 复制失败：{err}"),
                true,
                Duration::from_secs(6),
                cx,
            ),
        }
    }

    fn recognize_text_ocr(&mut self, cx: &mut Context<Self>) {
        if self.is_text_typing {
            self.commit_text(cx);
        }
        self.context_menu_pos = None;
        let composed = render_composed_image(&self.base_image, &self.annotations);
        let ocr_prefs = self.ocr_preferences.clone();
        let open_result_window = ocr_prefs.open_result_window;
        let notifications = self.notifications;
        let timeout = self.notification_timeout;
        self.show_status("正在识别文字…", false, cx);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let lines = ocr::recognize_lines_with_prefs(&composed, &ocr_prefs)?;
                    if lines.is_empty() {
                        return Ok::<(Vec<OcrLine>, String, Option<String>), anyhow::Error>((
                            Vec::new(),
                            String::new(),
                            None,
                        ));
                    }
                    let joined = lines
                        .iter()
                        .map(|line| line.text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let copy_err = slate_ui::clipboard::copy_text_to_clipboard(&joined)
                        .err()
                        .map(|err| err.to_string());
                    if ocr_prefs.open_result_window {
                        Self::open_ocr_result_window(&joined);
                    } else if notifications {
                        let preview = ocr::truncate_preview(&joined, 120);
                        let (summary, body) = match &copy_err {
                            None => (format!("已复制 {} 行文字", lines.len()), preview),
                            Some(err) => {
                                ("复制识别结果失败".to_string(), format!("{err} · {preview}"))
                            }
                        };
                        match ocr::write_temp_text_file(&joined) {
                            Ok(tmp_path) => {
                                slate_ui::notify::spawn_ocr_notification(
                                    &summary, &body, timeout, &tmp_path,
                                );
                            }
                            Err(err) => {
                                eprintln!("Warning: failed to stage OCR temp file: {err}");
                                slate_ui::notify::send(&summary, body, "edit-copy", timeout);
                            }
                        }
                    }
                    Ok((lines, joined, copy_err))
                })
                .await;
            let _ = this.update(cx, |view, cx| match res {
                Ok((lines, _, _)) if lines.is_empty() => {
                    view.last_ocr_text = None;
                    view.clear_ocr_data();
                    view.show_status("未检测到文字", true, cx);
                }
                Ok((lines, text, Some(err))) => {
                    view.ocr_lines = lines;
                    view.ocr_selection = None;
                    view.ocr_dragging = false;
                    view.ocr_select_active = true;
                    view.active_tool = None;
                    view.last_ocr_text = (!text.trim().is_empty()).then_some(text);
                    view.show_status_for(
                        format!("OCR 复制失败：{err}"),
                        true,
                        Duration::from_secs(8),
                        cx,
                    );
                }
                Ok((lines, text, None)) if open_result_window => {
                    let count = lines.len();
                    view.ocr_lines = lines;
                    view.ocr_selection = None;
                    view.ocr_dragging = false;
                    view.ocr_select_active = true;
                    view.active_tool = None;
                    view.last_ocr_text = (!text.trim().is_empty()).then_some(text);
                    view.show_status_for(
                        format!("已识别 {count} 行 · 已复制全文"),
                        false,
                        Duration::from_secs(5),
                        cx,
                    );
                }
                Ok((lines, text, None)) => {
                    let count = lines.len();
                    view.ocr_lines = lines;
                    view.ocr_selection = None;
                    view.ocr_dragging = false;
                    view.ocr_select_active = true;
                    view.active_tool = None;
                    view.last_ocr_text = (!text.trim().is_empty()).then_some(text);
                    view.show_status_for(
                        format!("已复制 {count} 行 · 可直接拖选"),
                        false,
                        Duration::from_secs(5),
                        cx,
                    );
                }
                Err(err) => {
                    view.show_status(format!("OCR 识别失败：{err}"), true, cx);
                }
            });
        })
        .detach();
    }

    fn convert_text_to_note_card(&mut self, text: String, cx: &mut Context<Self>) {
        if text.trim().is_empty() {
            return;
        }
        self.context_menu_pos = None;
        self.last_ocr_text = None;
        self.clear_ocr_data();
        let launched = if let Some(tab_id) =
            slate_core::seed_sticky_workspace(Some(text.clone()), None, false, false)
        {
            crate::shell::spawn_self_detached(["note", "--tab", &tab_id])
        } else {
            crate::shell::spawn_self_detached(["pin", "--text", &text])
        };
        if launched {
            self.show_status("已转为工作便贴", false, cx);
        } else {
            self.show_status("打开工作便贴失败", true, cx);
        }
    }

    fn switch_sibling(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.sibling_files.len() <= 1 {
            return;
        }
        let Some(cur_idx) = self.sibling_index else {
            return;
        };
        let len = self.sibling_files.len() as isize;
        let next_idx = ((cur_idx as isize + delta).rem_euclid(len)) as usize;
        if next_idx == cur_idx {
            return;
        }
        let target = self.sibling_files[next_idx].clone();
        let Ok(doc) = ImageDocument::from_file(&target) else {
            return;
        };
        if self.is_text_typing {
            self.cancel_text(cx);
        }
        self.base_image = doc.pixels().clone();
        self.animated_source =
            decode_animated_render_image(&target).map(|anim| (self.base_image.clone(), anim));
        self.image_generation = self.image_generation.wrapping_add(1);
        self.source_path = Some(target);
        self.sibling_index = Some(next_idx);
        self.annotations.clear();
        self.clear_ocr_data();
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.current_drawing = None;
        self.selected_annotation = None;
        self.hover_annotation_index = None;
        self.hover_handle = None;
        self.dragging_annotation = None;
        self.editing_text_index = None;
        self.beautify_enabled = false;
        self.combine_bar_open = false;
        self.context_menu_pos = None;
        self.recompute_fit_zoom();
        self.update_committed();
        self.rebuild_cache(window);
        self.sync_window_size(window);
    }

    fn final_export_image(&self, force_beautify: bool) -> RgbaImage {
        let composed = render_composed_image(&self.base_image, &self.annotations);
        if force_beautify || self.beautify_enabled {
            beautify_image_with_config(&composed, self.beautify_config)
        } else {
            composed
        }
    }

    pub fn commit_text(&mut self, cx: &mut Context<Self>) {
        if !self.is_text_typing {
            return;
        }
        let text = self.text_editor.read(cx).content.trim().to_string();
        let font_sz = if self.stroke_width >= 12.0 {
            self.stroke_width
        } else {
            28.0
        };
        let color = self.text_editor.read(cx).color;
        if let Some(edit_idx) = self.editing_text_index.take() {
            if edit_idx < self.annotations.len() {
                self.push_undo_snapshot();
                if text.is_empty() {
                    self.annotations.remove(edit_idx);
                    self.selected_annotation = None;
                } else {
                    self.annotations[edit_idx] = Annotation::Text {
                        pos: self.text_origin,
                        text,
                        color,
                        font_size: font_sz * self.source_scale,
                    };
                    self.selected_annotation = Some(edit_idx);
                }
                self.update_committed();
            }
        } else if !text.is_empty() {
            self.push_undo_snapshot();
            self.annotations.push(Annotation::Text {
                pos: self.text_origin,
                text,
                color,
                font_size: font_sz * self.source_scale,
            });
            self.update_committed();
        }
        self.is_text_typing = false;
        self.text_editor.update(cx, |ed, _| ed.reset(""));
        self.cache_dirty = true;
        cx.notify();
    }

    pub fn cancel_text(&mut self, cx: &mut Context<Self>) {
        self.is_text_typing = false;
        if self.editing_text_index.take().is_some() {
            self.update_committed();
        }
        self.text_editor.update(cx, |ed, _| ed.reset(""));
        self.cache_dirty = true;
        cx.notify();
    }

    fn to_image_coords(&self, pos: Point<Pixels>) -> Point<f32> {
        let pos_x: f32 = pos.x.into();
        let pos_y: f32 = pos.y.into();
        let eff = self.effective_scale();
        let (_, _, card_x, card_y) = self.display_pixel_metrics();
        Point::new(pos_x / eff - card_x as f32, pos_y / eff - card_y as f32)
    }

    pub fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_text_typing {
            self.cancel_text(cx);
        }
        if let Some(prev) = self.undo_stack.pop() {
            let old_dims = (self.base_image.width(), self.base_image.height());
            let cur = EditorSnapshot {
                base_image: std::mem::replace(&mut self.base_image, prev.base_image),
                annotations: std::mem::replace(&mut self.annotations, prev.annotations),
            };
            self.redo_stack.push(cur);
            self.selected_annotation = None;
            self.hover_annotation_index = None;
            self.hover_handle = None;
            self.dragging_handle = None;
            self.dragging_annotation = None;
            self.last_nudge_at = None;
            self.editing_text_index = None;
            self.clear_ocr_data();
            self.update_committed();
            if (self.base_image.width(), self.base_image.height()) != old_dims {
                self.sync_window_size(window);
            }
        }
    }

    pub fn redo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_text_typing {
            self.cancel_text(cx);
        }
        if let Some(next) = self.redo_stack.pop() {
            let old_dims = (self.base_image.width(), self.base_image.height());
            let cur = EditorSnapshot {
                base_image: std::mem::replace(&mut self.base_image, next.base_image),
                annotations: std::mem::replace(&mut self.annotations, next.annotations),
            };
            self.undo_stack.push(cur);
            self.selected_annotation = None;
            self.hover_annotation_index = None;
            self.hover_handle = None;
            self.dragging_handle = None;
            self.dragging_annotation = None;
            self.last_nudge_at = None;
            self.editing_text_index = None;
            self.clear_ocr_data();
            self.update_committed();
            if (self.base_image.width(), self.base_image.height()) != old_dims {
                self.sync_window_size(window);
            }
        }
    }

    pub fn copy_and_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.copy_with_beautify(false, window, cx);
    }

    fn copy_with_beautify(
        &mut self,
        force_beautify: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_text_typing {
            self.commit_text(cx);
        }
        self.context_menu_pos = None;
        let final_image = self.final_export_image(force_beautify);
        match copy_to_clipboard(&final_image) {
            Ok(()) => {
                if self.preferences.exit_after_copy {
                    if self.notifications {
                        notify::copied(self.notification_timeout);
                    }
                    window.remove_window();
                    cx.quit();
                } else {
                    self.show_status("已复制到剪贴板", false, cx);
                }
            }
            Err(err) => {
                self.show_status(format!("复制失败：{err}"), true, cx);
            }
        }
    }

    pub fn save_and_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_text_typing {
            self.commit_text(cx);
        }
        self.context_menu_pos = None;
        let final_image = self.final_export_image(false);
        match save_image_with_prefs(&final_image, &self.output_dir, &self.save_preferences) {
            Ok((saved_path, saved_png)) => {
                let _ = match saved_png {
                    Some(png) => copy_png_bytes_to_clipboard(&png),
                    None => copy_to_clipboard(&final_image),
                };
                if self.preferences.exit_after_save {
                    if self.notifications {
                        notify::saved(&saved_path, self.notification_timeout);
                    }
                    window.remove_window();
                    cx.quit();
                } else {
                    let name = saved_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("已保存");
                    self.show_status(format!("已存入舞台 {name}"), false, cx);
                }
            }
            Err(err) => {
                self.show_status(format!("保存失败：{err}"), true, cx);
            }
        }
    }
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(self.theme.rem_size_px()));

        if self.needs_resize {
            self.needs_resize = false;
            self.sync_window_size(window);
        }
        if self.cache_dirty {
            self.rebuild_cache(window);
        }

        let t = &self.theme;
        let hover_fill = t.ctl_hover();
        let accent = t.accent;
        let eff = self.effective_scale();
        let (disp_w, disp_h, card_x, card_y) = self.display_pixel_metrics();
        let (img_w, img_h) = logical_image_size(disp_w, disp_h, self.zoom, self.scale_sync.scale);
        let dock = self.current_dock();

        let active_tool = self.active_tool;
        let cur_color = self.current_color;
        let stroke_width = self.stroke_width;
        let zoom_pct = (self.zoom * 100.0).round() as i32;

        let show_shape_switch = matches!(
            active_tool,
            Some(ToolKind::Rectangle | ToolKind::Ellipse | ToolKind::Spotlight)
        );
        let show_connector_switch = matches!(active_tool, Some(ToolKind::Arrow | ToolKind::Line));
        let show_pen_switch = matches!(active_tool, Some(ToolKind::Freehand | ToolKind::Highlight));
        let size_spec = active_tool
            .filter(|&t| tool_shows_size_picker(t))
            .and_then(tool_size_spec);
        let show_palette = matches!(
            active_tool,
            Some(ToolKind::Rectangle)
                | Some(ToolKind::Ellipse)
                | Some(ToolKind::Line)
                | Some(ToolKind::Arrow)
                | Some(ToolKind::Freehand)
                | Some(ToolKind::Highlight)
                | Some(ToolKind::Text)
                | Some(ToolKind::Badge)
        );
        let canvas_cursor = if self.dragging_handle.is_some() {
            CursorStyle::Crosshair
        } else if self.dragging_annotation.is_some() {
            CursorStyle::ClosedHand
        } else if !self.click_through_locked
            && self.active_tool != Some(ToolKind::Eraser)
            && self.hover_handle.is_some()
        {
            CursorStyle::Crosshair
        } else if !self.click_through_locked
            && self.active_tool != Some(ToolKind::Eraser)
            && self.hover_annotation_index.is_some()
        {
            CursorStyle::PointingHand
        } else if self.ocr_select_active && self.ocr_dragging {
            CursorStyle::IBeam
        } else if self.active_tool.is_none() && !self.click_through_locked {
            self.resize_drag
                .as_ref()
                .map(|d| d.edge)
                .or(self.hover_resize_edge)
                .map_or(CursorStyle::OpenHand, PinResizeEdge::cursor_style)
        } else if self.active_tool.is_none() {
            CursorStyle::OpenHand
        } else if self.active_tool == Some(ToolKind::Text) {
            CursorStyle::IBeam
        } else {
            CursorStyle::Crosshair
        };
        let opacity_pct = (self.pin_opacity * 100.0).round() as i32;
        let has_tool_attrs =
            slate_ui::ui::layout::secondary_toolbar_width_for_tool(active_tool) > 0.0;
        let show_select_bar = active_tool.is_none() && self.selected_annotation.is_some();
        let show_combine_bar = !has_tool_attrs && !show_select_bar && self.combine_bar_open;

        let is_text_typing = self.is_text_typing;
        if !is_text_typing && !self.focus_handle.is_focused(window) {
            self.focus_handle.focus(window);
        }
        let pointer_in_window = window.is_window_hovered();
        let show_top_hud = self.click_through_locked
            || dock.primary_visible
            || pointer_in_window
            || self.resize_drag.is_some()
            || self.context_menu_pos.is_some();
        let show_info_pill = !self.toolbar_visible
            && !self.click_through_locked
            && self.source_path.is_some()
            && pointer_in_window;

        div()
            .when(!is_text_typing, |d| d.track_focus(&self.focus_handle))
            .relative()
            .size_full()
            .cursor(canvas_cursor)
            .bg(rgba(0x00000000))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _ev: &MouseDownEvent, window, _cx| {
                    this.context_menu_pos = None;
                    this.begin_window_move(window);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    if this.current_drawing.is_some() {
                        this.current_drawing = None;
                        this.cache_dirty = true;
                        cx.notify();
                        return;
                    }
                    if this.is_text_typing {
                        this.cancel_text(cx);
                        return;
                    }
                    if this.selected_annotation.is_some() {
                        this.selected_annotation = None;
                        this.hover_annotation_index = None;
                        this.hover_handle = None;
                        this.dragging_handle = None;
                        this.dragging_annotation = None;
                        this.cache_dirty = true;
                        this.sync_window_size(window);
                        cx.notify();
                        return;
                    }
                    if this.active_tool.is_some() {
                        this.set_active_tool(None, window);
                        cx.notify();
                        return;
                    }
                    let pos = Point::new(f32::from(ev.position.x), f32::from(ev.position.y));
                    this.context_menu_pos = Some(pos);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    if this.context_menu_pos.is_some() {
                        this.context_menu_pos = None;
                        cx.notify();
                        return;
                    }
                    if !ev.modifiers.alt
                        && !this.click_through_locked
                        && this.active_tool.is_none()
                        && this.ocr_select_active
                    {
                        let p = this.to_image_coords(ev.position);
                        let hit_margin = (4.0 / eff).max(3.0);
                        if let Some(hit) = hit_test_ocr_char(&this.ocr_lines, p.x, p.y, hit_margin)
                        {
                            if ev.click_count >= 2 {
                                let last = this.ocr_lines[hit.line_idx]
                                    .char_spans
                                    .len()
                                    .saturating_sub(1);
                                this.ocr_selection = Some(OcrTextSelection {
                                    anchor: OcrCharRef {
                                        line_idx: hit.line_idx,
                                        char_idx: 0,
                                    },
                                    focus: OcrCharRef {
                                        line_idx: hit.line_idx,
                                        char_idx: last,
                                    },
                                });
                                this.ocr_dragging = false;
                            } else {
                                this.ocr_selection = Some(OcrTextSelection {
                                    anchor: hit,
                                    focus: hit,
                                });
                                this.ocr_dragging = true;
                            }
                            cx.notify();
                            return;
                        }
                        if this.ocr_selection.take().is_some() {
                            cx.notify();
                        }
                    }
                    if !ev.modifiers.alt
                        && !this.click_through_locked
                        && this.active_tool != Some(ToolKind::Eraser)
                    {
                        let p = this.to_image_coords(ev.position);
                        let hit_margin = (10.0 / eff).max(8.0);
                        let prev_sel = this.selected_annotation;
                        // Allow selecting, moving, resizing, and editing annotations directly even with a drawing tool active.
                        if let Some(sel_idx) = this.selected_annotation
                            && let Some(ann) = this.annotations.get(sel_idx)
                            && let Some(handle) = ann.hit_handle(p, (10.0 / eff).max(10.0))
                        {
                            if this.is_text_typing {
                                this.commit_text(cx);
                            }
                            this.dragging_handle = Some(handle);
                            this.dragging_annotation = None;
                            this.drag_annotation_snapshot_taken = false;
                            this.last_nudge_at = None;
                            // Bake static annotations once without the dragged one so mouse moves stay fast.
                            this.update_committed();
                            cx.notify();
                            return;
                        }
                        if let Some(idx) = Annotation::hit_index_for_mode(
                            &this.annotations,
                            p,
                            hit_margin,
                            this.active_tool.is_some(),
                        ) {
                            let idx = if this.is_text_typing {
                                this.commit_text(cx);
                                let Some(refreshed) = Annotation::hit_index_for_mode(
                                    &this.annotations,
                                    p,
                                    hit_margin,
                                    this.active_tool.is_some(),
                                ) else {
                                    return;
                                };
                                refreshed
                            } else {
                                idx
                            };
                            if ev.click_count >= 2
                                && let Some(Annotation::Text {
                                    pos,
                                    text,
                                    color,
                                    font_size,
                                    ..
                                }) = this.annotations.get(idx).cloned()
                            {
                                let logical_sz =
                                    (font_size / this.source_scale.max(0.25)).max(12.0);
                                let font_px = this.live_text_font_size(logical_sz);
                                this.selected_annotation = Some(idx);
                                this.dragging_handle = None;
                                this.dragging_annotation = None;
                                this.editing_text_index = Some(idx);
                                this.is_text_typing = true;
                                this.text_origin = pos;
                                this.current_color = color;
                                this.stroke_width = logical_sz;
                                this.update_committed();
                                this.text_editor.update(cx, |ed, _| {
                                    ed.reset(&text);
                                    ed.color = color;
                                    ed.font_size = font_px;
                                    ed.placeholder = "输入文字…".to_string();
                                });
                                this.text_editor.read(cx).focus_handle.focus(window);
                                window.prevent_default();
                                window.invalidate_character_coordinates();
                            } else {
                                this.selected_annotation = Some(idx);
                                this.dragging_handle = None;
                                this.dragging_annotation = Some(p);
                                this.drag_annotation_snapshot_taken = false;
                                this.last_nudge_at = None;
                                this.update_committed();
                            }
                            if this.active_tool.is_none() && prev_sel != this.selected_annotation {
                                this.sync_window_size(window);
                            }
                            cx.notify();
                            return;
                        }
                        if this.selected_annotation.take().is_some() {
                            this.hover_annotation_index = None;
                            this.hover_handle = None;
                            this.dragging_handle = None;
                            this.dragging_annotation = None;
                            this.last_nudge_at = None;
                            this.cache_dirty = true;
                            if this.active_tool.is_none() {
                                this.sync_window_size(window);
                            }
                            cx.notify();
                        }
                    }
                    // Double-clicking empty canvas in drag mode toggles the inline annotation toolbar.
                    if ev.click_count >= 2 && this.active_tool.is_none() {
                        this.toolbar_visible = !this.toolbar_visible;
                        this.sync_window_size(window);
                        cx.notify();
                        return;
                    }
                    if ev.modifiers.alt || this.active_tool.is_none() {
                        if !ev.modifiers.alt
                            && !this.click_through_locked
                            && let Some(edge) = hit_test_pin_resize_edge(
                                f32::from(ev.position.x),
                                f32::from(ev.position.y),
                                img_w,
                                img_h,
                            )
                        {
                            this.hover_resize_edge = Some(edge);
                            this.resize_drag = Some(PinResizeState {
                                edge,
                                start_zoom: this.zoom,
                                start_img_w: img_w,
                                start_img_h: img_h,
                                start_x: f32::from(ev.position.x),
                                start_y: f32::from(ev.position.y),
                            });
                            cx.notify();
                            return;
                        }
                        this.begin_window_move(window);
                        return;
                    }

                    let p = this.to_image_coords(ev.position);

                    if this.is_text_typing && this.active_tool != Some(ToolKind::Text) {
                        this.commit_text(cx);
                    }

                    match this.active_tool {
                        Some(ToolKind::Badge) => {
                            this.push_undo_snapshot();
                            let number = Annotation::next_badge_number(&this.annotations);
                            let badge = Annotation::Badge {
                                pos: p,
                                number,
                                color: this.current_color,
                                radius: this.stroke_width.clamp(10.0, 36.0) * this.source_scale,
                            };
                            this.annotations.push(badge);
                            this.update_committed();
                        }
                        Some(ToolKind::Text) => {
                            if this.is_text_typing {
                                this.commit_text(cx);
                            }
                            this.editing_text_index = None;
                            this.is_text_typing = true;
                            this.text_origin = p;
                            let font_sz = if this.stroke_width >= 12.0 {
                                this.stroke_width
                            } else {
                                28.0
                            };
                            let col = this.current_color;
                            let font_px = this.live_text_font_size(font_sz);
                            this.text_editor.update(cx, |ed, _| {
                                ed.reset("");
                                ed.color = col;
                                ed.font_size = font_px;
                                ed.placeholder = "输入文字…".to_string();
                            });
                            this.text_editor.read(cx).focus_handle.focus(window);
                            window.prevent_default();
                            window.invalidate_character_coordinates();
                            this.cache_dirty = true;
                        }
                        Some(tool) => {
                            this.current_drawing = Annotation::start_drawing_styled(
                                tool,
                                p,
                                this.current_color,
                                this.stroke_width,
                                this.marker_straight_mode,
                                this.tool_groups.arrow_style,
                                this.source_scale,
                            );
                        }
                        None => {}
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, window, cx| {
                if let Some(drag) = this.resize_drag {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.resize_drag = None;
                        cx.notify();
                        return;
                    }
                    let dx = f32::from(ev.position.x) - drag.start_x;
                    let dy = f32::from(ev.position.y) - drag.start_y;
                    let next_zoom = compute_edge_resize_zoom(
                        drag.edge,
                        drag.start_zoom,
                        drag.start_img_w,
                        drag.start_img_h,
                        dx,
                        dy,
                    );
                    if (next_zoom - this.zoom).abs() > 1e-4 {
                        this.zoom = next_zoom;
                        this.sync_window_size(window);
                        cx.notify();
                    }
                    return;
                }
                if this.ocr_dragging && this.ocr_selection.is_some() {
                    let p = this.to_image_coords(ev.position);
                    if let Some(focus) = nearest_ocr_char_for_drag(&this.ocr_lines, p.x, p.y)
                        && let Some(sel) = &mut this.ocr_selection
                    {
                        sel.focus = focus;
                        cx.notify();
                    }
                    return;
                }
                if let Some(handle) = this.dragging_handle
                    && let Some(idx) = this.selected_annotation
                    && idx < this.annotations.len()
                {
                    let p = this.to_image_coords(ev.position);
                    if !this.drag_annotation_snapshot_taken {
                        this.push_undo_snapshot();
                        this.drag_annotation_snapshot_taken = true;
                    }
                    this.annotations[idx].drag_handle(handle, p, ev.modifiers.shift);
                    this.cache_dirty = true;
                    cx.notify();
                    return;
                }
                if let Some(last_p) = this.dragging_annotation
                    && let Some(idx) = this.selected_annotation
                    && idx < this.annotations.len()
                {
                    let p = this.to_image_coords(ev.position);
                    let dx = p.x - last_p.x;
                    let dy = p.y - last_p.y;
                    if dx.abs() > 0.1 || dy.abs() > 0.1 {
                        if !this.drag_annotation_snapshot_taken {
                            this.push_undo_snapshot();
                            this.drag_annotation_snapshot_taken = true;
                        }
                        this.annotations[idx].translate_in_place(dx, dy);
                        this.dragging_annotation = Some(p);
                        this.cache_dirty = true;
                        cx.notify();
                    }
                    return;
                }
                if !this.click_through_locked
                    && this.context_menu_pos.is_none()
                    && this.active_tool != Some(ToolKind::Eraser)
                    && this.current_drawing.is_none()
                {
                    let p = this.to_image_coords(ev.position);
                    let next_hover_handle = this
                        .selected_annotation
                        .and_then(|idx| this.annotations.get(idx))
                        .and_then(|ann| ann.hit_handle(p, (10.0 / eff).max(10.0)));
                    let next_hover_ann = if next_hover_handle.is_none() {
                        Annotation::hit_index_for_mode(
                            &this.annotations,
                            p,
                            (10.0 / eff).max(8.0),
                            this.active_tool.is_some(),
                        )
                    } else {
                        None
                    };
                    let next_hover_edge = if this.active_tool.is_some()
                        || next_hover_handle.is_some()
                        || next_hover_ann.is_some()
                    {
                        None
                    } else {
                        hit_test_pin_resize_edge(
                            f32::from(ev.position.x),
                            f32::from(ev.position.y),
                            img_w,
                            img_h,
                        )
                    };
                    let canvas_hover_changed = next_hover_handle != this.hover_handle
                        || next_hover_ann != this.hover_annotation_index;
                    if canvas_hover_changed || next_hover_edge != this.hover_resize_edge {
                        this.hover_handle = next_hover_handle;
                        this.hover_annotation_index = next_hover_ann;
                        this.hover_resize_edge = next_hover_edge;
                        if canvas_hover_changed {
                            this.cache_dirty = true;
                        }
                        cx.notify();
                    }
                } else {
                    let edge_cleared = this.hover_resize_edge.take().is_some();
                    let ann_cleared = this.hover_annotation_index.take().is_some();
                    let handle_cleared = this.hover_handle.take().is_some();
                    if edge_cleared || ann_cleared || handle_cleared {
                        if ann_cleared || handle_cleared {
                            this.cache_dirty = true;
                        }
                        cx.notify();
                    }
                }
                if this.current_drawing.is_some() {
                    let p = this.to_image_coords(ev.position);
                    if let Some(drawing) = &mut this.current_drawing {
                        drawing.update_drawing_constrained(p, ev.modifiers.shift);
                    }
                    this.cache_dirty = true;
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _ev: &MouseUpEvent, window, cx| {
                    if this.ocr_dragging {
                        this.ocr_dragging = false;
                        cx.notify();
                        return;
                    }
                    if this.resize_drag.take().is_some() {
                        let (changed, _) = this
                            .scale_sync
                            .observe(window.scale_factor(), Instant::now());
                        if changed {
                            this.sync_window_size(window);
                        }
                        cx.notify();
                        return;
                    }
                    if this.dragging_handle.is_some() || this.dragging_annotation.is_some() {
                        this.dragging_handle = None;
                        this.dragging_annotation = None;
                        this.drag_annotation_snapshot_taken = false;
                        // Bake the moved/resized annotation back into `committed_pixmap` in exact z-order.
                        this.update_committed();
                        cx.notify();
                        return;
                    }
                    if let Some(mut drawing) = this.current_drawing.take() {
                        drawing.finalize_drawing();
                        this.push_undo_snapshot();
                        this.annotations.push(drawing);
                        this.update_committed();
                        if this.preferences.auto_deactivate_tool_after_draw
                            && !matches!(
                                this.active_tool,
                                Some(ToolKind::Badge | ToolKind::Eraser)
                            )
                        {
                            this.set_active_tool(None, window);
                        }
                        cx.notify();
                    }
                }),
            )
            .on_scroll_wheel(cx.listener(move |this, ev: &ScrollWheelEvent, window, cx| {
                let delta = match ev.delta {
                    // GPUI emits SCROLL_LINES (3.0) per mouse wheel detent; 0.04 yields ~12% per step.
                    gpui::ScrollDelta::Lines(l) => l.y * 0.04,
                    gpui::ScrollDelta::Pixels(p) => {
                        let py: f32 = p.y.into();
                        py * 0.002
                    }
                };
                if ev.modifiers.shift {
                    let dir = if delta > 0.0 {
                        1
                    } else if delta < 0.0 {
                        -1
                    } else {
                        0
                    };
                    if this.adjust_active_tool_size(dir, cx) {
                        cx.notify();
                    }
                    return;
                }
                if ev.modifiers.control || ev.modifiers.platform {
                    let step = if delta > 0.0 {
                        0.05
                    } else if delta < 0.0 {
                        -0.05
                    } else {
                        0.0
                    };
                    let next = (this.pin_opacity + step).clamp(0.20, 1.0);
                    if (next - this.pin_opacity).abs() > 1e-4 {
                        this.pin_opacity = next;
                        cx.notify();
                    }
                    return;
                }
                let old_zoom = this.zoom;
                let new_zoom = apply_zoom_delta(old_zoom, delta);
                if (new_zoom - old_zoom).abs() > 1e-4 {
                    this.zoom = new_zoom;
                    this.sync_window_size(window);
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                let key = ev.keystroke.key.as_str();
                let ctrl = ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform;
                let step = if ev.keystroke.modifiers.shift {
                    10.0
                } else {
                    1.0
                };

                if ctrl {
                    match key {
                        "z" | "Z" => {
                            if ev.keystroke.modifiers.shift {
                                this.redo(window, cx);
                            } else {
                                this.undo(window, cx);
                            }
                            cx.notify();
                            return;
                        }
                        "u" | "U" => {
                            this.undo(window, cx);
                            cx.notify();
                            return;
                        }
                        "y" | "Y" => {
                            this.redo(window, cx);
                            cx.notify();
                            return;
                        }
                        "r" | "R" => {
                            this.rotate_90_cw(window, cx);
                            cx.notify();
                            return;
                        }
                        "h" | "H" => {
                            this.flip_horizontal(cx);
                            cx.notify();
                            return;
                        }
                        "a" | "A" if this.ocr_select_active && !this.ocr_lines.is_empty() => {
                            let last_line = this.ocr_lines.len() - 1;
                            let last_char = this.ocr_lines[last_line]
                                .char_spans
                                .len()
                                .saturating_sub(1);
                            this.ocr_selection = Some(OcrTextSelection {
                                anchor: OcrCharRef {
                                    line_idx: 0,
                                    char_idx: 0,
                                },
                                focus: OcrCharRef {
                                    line_idx: last_line,
                                    char_idx: last_char,
                                },
                            });
                            cx.notify();
                            return;
                        }
                        "c" | "C" => {
                            if this.ocr_select_active
                                && let Some(sel) = &this.ocr_selection
                            {
                                let selected = selected_ocr_text(&this.ocr_lines, sel);
                                if !selected.is_empty() {
                                    let count = selected.chars().count();
                                    this.copy_ocr_text(
                                        &selected,
                                        &format!("已复制选中 {count} 字"),
                                        cx,
                                    );
                                    return;
                                }
                            }
                            if ev.keystroke.modifiers.shift {
                                this.copy_with_beautify(true, window, cx);
                            } else {
                                this.copy_and_quit(window, cx);
                            }
                            return;
                        }
                        "s" | "S" => {
                            this.save_and_quit(window, cx);
                            return;
                        }
                        "l" | "L" => {
                            this.toggle_click_through(window);
                            cx.notify();
                            return;
                        }
                        "0" => {
                            this.reset_view_to_fit(window);
                            cx.notify();
                            return;
                        }
                        _ => {}
                    }
                }

                if this.is_text_typing {
                    match key {
                        "enter" | "Return" => {
                            this.commit_text(cx);
                            return;
                        }
                        "escape" | "Escape" => {
                            this.cancel_text(cx);
                            return;
                        }
                        _ => return,
                    }
                }

                if key == "escape" || key == "Escape" {
                    if this.context_menu_pos.is_some() {
                        this.context_menu_pos = None;
                        cx.notify();
                    } else if this.ocr_select_active {
                        this.ocr_select_active = false;
                        this.ocr_selection = None;
                        this.ocr_dragging = false;
                        cx.notify();
                    } else if this.selected_annotation.is_some() {
                        this.selected_annotation = None;
                        this.hover_annotation_index = None;
                        this.hover_handle = None;
                        this.dragging_handle = None;
                        this.dragging_annotation = None;
                        this.last_nudge_at = None;
                        this.cache_dirty = true;
                        this.sync_window_size(window);
                        cx.notify();
                    } else if this.active_tool.is_some() {
                        this.set_active_tool(None, window);
                        cx.notify();
                    } else {
                        window.remove_window();
                        cx.quit();
                    }
                    return;
                }

                if matches!(key, "delete" | "Delete" | "backspace" | "Backspace")
                    && this.selected_annotation.is_some()
                {
                    if this.delete_selected_annotation(window) {
                        cx.notify();
                    }
                    return;
                }

                if let Some(idx) = this.selected_annotation
                    && idx < this.annotations.len()
                    && matches!(
                        key,
                        "left"
                            | "ArrowLeft"
                            | "right"
                            | "ArrowRight"
                            | "up"
                            | "ArrowUp"
                            | "down"
                            | "ArrowDown"
                    )
                {
                    let (dx, dy) = match key {
                        "left" | "ArrowLeft" => (-step, 0.0),
                        "right" | "ArrowRight" => (step, 0.0),
                        "up" | "ArrowUp" => (0.0, -step),
                        _ => (0.0, step),
                    };
                    let s = this.source_scale;
                    let now = Instant::now();
                    let should_snapshot = this.last_nudge_at.is_none_or(|(last_idx, at)| {
                        last_idx != idx || now.duration_since(at) > Duration::from_millis(600)
                    });
                    if should_snapshot {
                        this.push_undo_snapshot();
                    }
                    this.last_nudge_at = Some((idx, now));
                    this.annotations[idx].translate_in_place(dx * s, dy * s);
                    this.update_committed();
                    cx.notify();
                    return;
                }

                match key {
                    "v" | "V" => {
                        this.set_active_tool(None, window);
                        cx.notify();
                        return;
                    }
                    "e" | "E" => {
                        this.toolbar_visible = !this.toolbar_visible;
                        this.sync_window_size(window);
                        cx.notify();
                        return;
                    }
                    "[" => {
                        if this.adjust_active_tool_size(-1, cx) {
                            cx.notify();
                        }
                        return;
                    }
                    "]" => {
                        if this.adjust_active_tool_size(1, cx) {
                            cx.notify();
                        }
                        return;
                    }
                    "1" => {
                        this.toggle_shape_group(window);
                        cx.notify();
                        return;
                    }
                    "2" => {
                        this.toggle_connector_group(window);
                        cx.notify();
                        return;
                    }
                    "3" => {
                        this.toggle_pen_group(window);
                        cx.notify();
                        return;
                    }
                    "5" => {
                        this.toggle_tool(ToolKind::Mosaic, window);
                        cx.notify();
                        return;
                    }
                    "left" | "ArrowLeft" | "pageup" | "PageUp" => {
                        this.switch_sibling(-1, window, cx);
                        cx.notify();
                        return;
                    }
                    "right" | "ArrowRight" | "pagedown" | "PageDown" => {
                        this.switch_sibling(1, window, cx);
                        cx.notify();
                        return;
                    }
                    _ => {}
                }

                let tool_toggle = match key {
                    "r" | "R" => Some(ToolKind::Rectangle),
                    "o" | "O" => Some(ToolKind::Ellipse),
                    "a" | "A" => Some(ToolKind::Arrow),
                    "l" | "L" => Some(ToolKind::Line),
                    "p" | "P" => Some(ToolKind::Freehand),
                    "4" | "h" | "H" => Some(ToolKind::Highlight),
                    "m" | "M" | "b" | "B" => Some(ToolKind::Mosaic),
                    "6" | "t" | "T" => Some(ToolKind::Text),
                    "7" | "n" | "N" => Some(ToolKind::Badge),
                    "x" | "X" => Some(ToolKind::Eraser),
                    _ => None,
                };
                if let Some(tool) = tool_toggle {
                    this.toggle_tool(tool, window);
                    cx.notify();
                }
            }))
            // Screenshot Canvas with non-shrinking hairline overlay and Pin opacity
            .child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .top(px(0.0))
                    .w(px(img_w))
                    .h(px(img_h))
                    .opacity(self.pin_opacity)
                    .child({
                        let anim_flag = u64::from(self.cached_render_image.frame_count() > 1);
                        let canvas_id = (self.image_generation << 1) | anim_flag;
                        img(self.cached_render_image.clone())
                            .id(("editor-canvas", canvas_id))
                            .size_full()
                    })
                    .child(
                        // Overlay the hairline so border width never shrinks the 1:1 image viewport.
                        div()
                            .absolute()
                            .inset_0()
                            .border_1()
                            .border_color(t.float_border()),
                    ),
            )
            // Interactive OCR line boxes & character-level selection highlights
            .when(
                self.ocr_select_active && self.active_tool.is_none() && !self.click_through_locked,
                |parent| {
                    let line_border = theme::with_alpha(t.accent, 0.36);
                    let line_bg = theme::with_alpha(t.accent, 0.06);
                    let sel_bg = theme::with_alpha(t.accent, 0.30);
                    let sel_border = theme::with_alpha(t.accent, 0.72);
                    let sel_rects = self
                        .ocr_selection
                        .as_ref()
                        .map(|sel| selected_line_rects(&self.ocr_lines, sel))
                        .unwrap_or_default();
                    parent
                        .children(self.ocr_lines.iter().map(|line| {
                            let x = (line.rect.left + card_x as f32) * eff;
                            let y = (line.rect.top + card_y as f32) * eff;
                            let w = (line.rect.width() * eff).max(2.0);
                            let h = (line.rect.height() * eff).max(2.0);
                            div()
                                .absolute()
                                .left(px(x))
                                .top(px(y))
                                .w(px(w))
                                .h(px(h))
                                .rounded(px(theme::R_MICRO))
                                .bg(line_bg)
                                .border_1()
                                .border_color(line_border)
                                .cursor_text()
                        }))
                        .children(sel_rects.into_iter().map(|rect| {
                            let x = (rect.left + card_x as f32) * eff;
                            let y = (rect.top + card_y as f32) * eff;
                            let w = (rect.width() * eff).max(2.0);
                            let h = (rect.height() * eff).max(2.0);
                            div()
                                .absolute()
                                .left(px(x))
                                .top(px(y))
                                .w(px(w))
                                .h(px(h))
                                .rounded(px(theme::R_MICRO))
                                .bg(sel_bg)
                                .border_1()
                                .border_color(sel_border)
                                .cursor_text()
                        }))
                },
            )
            // Minimal OCR selection action bar (copy selected / full / done)
            .when(self.ocr_select_active, |parent| {
                let selected_text = self
                    .ocr_selection
                    .as_ref()
                    .map(|sel| selected_ocr_text(&self.ocr_lines, sel))
                    .filter(|s| !s.is_empty());
                let full_text = self.last_ocr_text.clone().unwrap_or_default();
                let has_selection = selected_text.is_some();
                let label = if let Some(sel) = &selected_text {
                    format!("已选 {} 字", sel.chars().count())
                } else if let Some((msg, _)) = &self.status_banner {
                    msg.clone()
                } else {
                    "拖选文字 · Ctrl+C 复制".to_string()
                };
                let is_error = !has_selection
                    && self
                        .status_banner
                        .as_ref()
                        .is_some_and(|(_, is_err)| *is_err);
                let (bg, border, fg) = if is_error {
                    (
                        theme::with_alpha(t.danger, 0.94),
                        rgb(t.danger).into(),
                        theme::contrast_fg(t.danger),
                    )
                } else {
                    (t.float_surface(), t.float_border(), t.text_primary)
                };
                let cta_fg = t.accent_fg_safe();
                let copy_sel_text = selected_text;
                let copy_all_text = full_text;

                parent.child(
                    div()
                        .block_mouse_except_scroll()
                        .absolute()
                        .left(px(8.0))
                        .top(px(8.0))
                        .max_w(px((dock.image_width - 16.0).max(160.0)))
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(theme::R_CONTROL))
                        .bg(bg)
                        .border_1()
                        .border_color(border)
                        .shadow(t.float_shadows())
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(12.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(fg))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(div().whitespace_nowrap().child(label))
                        .when_some(copy_sel_text, |row, sel| {
                            let count = sel.chars().count();
                            row.child(
                                div()
                                    .id("ocr-bar-copy-sel")
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .rounded(px(theme::R_BADGE))
                                    .bg(t.primary_pill_bg())
                                    .text_color(rgb(cta_fg))
                                    .whitespace_nowrap()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.copy_ocr_text(
                                            &sel,
                                            &format!("已复制选中 {count} 字"),
                                            cx,
                                        );
                                    }))
                                    .child("复制"),
                            )
                        })
                        .when(!copy_all_text.is_empty(), |row| {
                            row.child(
                                div()
                                    .id("ocr-bar-copy-all")
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .rounded(px(theme::R_BADGE))
                                    .bg(t.ctl_fill())
                                    .border_1()
                                    .border_color(t.border_subtle())
                                    .text_color(rgb(t.text_primary))
                                    .whitespace_nowrap()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.copy_ocr_text(&copy_all_text, "已复制全文", cx);
                                    }))
                                    .child("全文"),
                            )
                        })
                        .child(
                            div()
                                .id("ocr-bar-done")
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded(px(theme::R_BADGE))
                                .bg(if has_selection {
                                    gpui::Background::from(t.ctl_fill())
                                } else {
                                    t.primary_pill_bg()
                                })
                                .text_color(rgb(if has_selection {
                                    t.text_secondary
                                } else {
                                    cta_fg
                                }))
                                .whitespace_nowrap()
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.ocr_select_active = false;
                                    this.ocr_selection = None;
                                    this.ocr_dragging = false;
                                    cx.notify();
                                }))
                                .child("完成"),
                        ),
                )
            })
            // Transient in-window status/error banner (save/copy/OCR/QR feedback)
            .when_some(
                self.status_banner
                    .as_ref()
                    .filter(|_| !self.ocr_select_active),
                |parent, (msg, is_error)| {
                let (bg, border, fg) = if *is_error {
                    (
                        theme::with_alpha(t.danger, 0.94),
                        rgb(t.danger).into(),
                        theme::contrast_fg(t.danger),
                    )
                } else {
                    (t.float_surface(), t.float_border(), t.text_primary)
                };
                let ocr_note_text = self.last_ocr_text.clone();
                let show_convert = ocr_note_text.is_some() && msg.contains("文字");
                parent.child(
                    div()
                        .absolute()
                        .left(px(8.0))
                        .top(px(8.0))
                        .max_w(px((dock.image_width - 140.0).max(200.0)))
                        .px(px(12.0))
                        .py(px(6.0))
                        .rounded(px(theme::R_CONTROL))
                        .bg(bg)
                        .border_1()
                        .border_color(border)
                        .shadow(t.float_shadows())
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(12.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(fg))
                        .child(msg.clone())
                        .when_some(
                            show_convert.then_some(ocr_note_text).flatten(),
                            |row, text| {
                                let cta_fg = t.accent_fg_safe();
                                row.child(
                                    div()
                                        .id("ocr-banner-to-note")
                                        .px(px(8.0))
                                        .py(px(2.0))
                                        .rounded(px(theme::R_BADGE))
                                        .bg(t.primary_pill_bg())
                                        .text_color(rgb(cta_fg))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .whitespace_nowrap()
                                        .cursor_pointer()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.convert_text_to_note_card(text.clone(), cx);
                                        }))
                                        .child("转为工作便贴"),
                                )
                            },
                        ),
                )
            })
            // Live inline text input overlay (WYSIWYG pixel-locked adaptive frame)
            .when(self.is_text_typing, |parent| {
                let x = (self.text_origin.x + card_x as f32) * eff;
                let y = (self.text_origin.y + card_y as f32) * eff;
                let text_col = self.text_editor.read(cx).color;
                let luma = 0.299 * text_col[0] as f32
                    + 0.587 * text_col[1] as f32
                    + 0.114 * text_col[2] as f32;
                let inline_bg = if luma > 165.0 {
                    rgba(theme::INLINE_EDIT_BG_DARK)
                } else {
                    rgba(theme::INLINE_EDIT_BG_LIGHT)
                };
                // Offset by border (1px) + padding (4px / 2px) so text stays pixel-locked on Enter.
                parent.child(
                    div()
                        .occlude()
                        .absolute()
                        .left(px(x - 5.0))
                        .top(px(y - 3.0))
                        .px(px(4.0))
                        .py(px(2.0))
                        .rounded(px(theme::R_BADGE))
                        .bg(inline_bg)
                        .border_1()
                        .border_color(t.focus_ring())
                        .shadow(t.raised_pill_shadows())
                        .child(self.text_editor.clone()),
                )
            })
            // Secondary Attribute Bar (tool attributes, selected-object actions, or combine bar)
            .when(dock.secondary_visible && has_tool_attrs, |parent| {
                let tool_badge = match active_tool {
                    Some(ToolKind::Arrow) => (self.tool_groups.arrow_style.label(), "2"),
                    Some(tool) => tool_display_label(tool),
                    None => ("", ""),
                };
                parent.child(
                    div()
                        .block_mouse_except_scroll()
                        .absolute()
                        .top(px(dock.secondary_y))
                        .left(px(dock.secondary_x))
                        .w(px(dock.secondary_width))
                        .h(px(dock.secondary_height))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(8.0))
                        .px(px(12.0))
                        .bg(t.float_surface())
                        .border_1()
                        .border_color(t.float_border())
                        .rounded(px(theme::R_TROUGH))
                        .shadow(t.card_shadows())
                        // Active tool label & keycap shortcut
                        .child(tool_identity_pill(t, tool_badge.0, tool_badge.1))
                        .child(bar_divider(t, 18.0))
                        // Merged shape variant toggle: Rectangle / Ellipse / Spotlight
                        .when(show_shape_switch, |p| {
                            p.child(
                                variant_trough(t)
                                    .child(tip_wrap(
                                        "tip-sub-rect",
                                        t,
                                        "矩形",
                                        Some("R"),
                                        sub_icon_toggle(
                                            t,
                                            "draw-rectangle.svg",
                                            active_tool == Some(ToolKind::Rectangle),
                                            cx.listener(|this, _, window, cx| {
                                                this.switch_tool_variant(ToolKind::Rectangle, window);
                                                cx.notify();
                                            }),
                                        ),
                                    ))
                                    .child(tip_wrap(
                                        "tip-sub-ellipse",
                                        t,
                                        "椭圆",
                                        Some("O"),
                                        sub_icon_toggle(
                                            t,
                                            "draw-ellipse.svg",
                                            active_tool == Some(ToolKind::Ellipse),
                                            cx.listener(|this, _, window, cx| {
                                                this.switch_tool_variant(ToolKind::Ellipse, window);
                                                cx.notify();
                                            }),
                                        ),
                                    ))
                                    .child(tip_wrap(
                                        "tip-sub-spotlight",
                                        t,
                                        "聚光灯",
                                        None,
                                        sub_icon_toggle(
                                            t,
                                            "spotlight.svg",
                                            active_tool == Some(ToolKind::Spotlight),
                                            cx.listener(|this, _, window, cx| {
                                                this.switch_tool_variant(ToolKind::Spotlight, window);
                                                cx.notify();
                                            }),
                                        ),
                                    )),
                            )
                        })
                        // Merged connector variant toggle: Standard / Curved Arrow + Line
                        .when(show_connector_switch, |p| {
                            let arrow_style = self.tool_groups.arrow_style;
                            p.child(
                                variant_trough(t)
                                    .child(tip_wrap(
                                        "tip-sub-arrow",
                                        t,
                                        "直箭",
                                        Some("A"),
                                        sub_icon_toggle(
                                            t,
                                            "draw-arrow.svg",
                                            active_tool == Some(ToolKind::Arrow)
                                                && arrow_style != ArrowStyle::Curved,
                                            cx.listener(|this, _, window, cx| {
                                                this.tool_groups.arrow_style = ArrowStyle::Standard;
                                                this.switch_tool_variant(ToolKind::Arrow, window);
                                                cx.notify();
                                            }),
                                        ),
                                    ))
                                    .child(tip_wrap(
                                        "tip-sub-arrow-curved",
                                        t,
                                        "弯箭",
                                        None,
                                        sub_icon_toggle(
                                            t,
                                            "arrow-curved.svg",
                                            active_tool == Some(ToolKind::Arrow)
                                                && arrow_style == ArrowStyle::Curved,
                                            cx.listener(|this, _, window, cx| {
                                                this.tool_groups.arrow_style = ArrowStyle::Curved;
                                                this.switch_tool_variant(ToolKind::Arrow, window);
                                                cx.notify();
                                            }),
                                        ),
                                    ))
                                    .child(tip_wrap(
                                        "tip-sub-line",
                                        t,
                                        "直线",
                                        Some("L"),
                                        sub_icon_toggle(
                                            t,
                                            "draw-line.svg",
                                            active_tool == Some(ToolKind::Line),
                                            cx.listener(|this, _, window, cx| {
                                                this.switch_tool_variant(ToolKind::Line, window);
                                                cx.notify();
                                            }),
                                        ),
                                    )),
                            )
                        })
                        .when(show_pen_switch, |p| {
                            p.child(
                                variant_trough(t)
                                    .child(tip_wrap(
                                        "tip-sub-freehand",
                                        t,
                                        "画笔",
                                        Some("P"),
                                        sub_icon_toggle(
                                            t,
                                            "draw-freehand.svg",
                                            active_tool == Some(ToolKind::Freehand),
                                            cx.listener(|this, _, window, cx| {
                                                this.switch_tool_variant(ToolKind::Freehand, window);
                                                cx.notify();
                                            }),
                                        ),
                                    ))
                                    .child(tip_wrap(
                                        "tip-sub-highlight",
                                        t,
                                        "高亮笔",
                                        Some("H"),
                                        sub_icon_toggle(
                                            t,
                                            "draw-highlight.svg",
                                            active_tool == Some(ToolKind::Highlight),
                                            cx.listener(|this, _, window, cx| {
                                                this.switch_tool_variant(ToolKind::Highlight, window);
                                                cx.notify();
                                            }),
                                        ),
                                    )),
                            )
                        })
                        .when(
                            (show_shape_switch || show_connector_switch || show_pen_switch)
                                && (size_spec.is_some() || show_palette),
                            |p| p.child(bar_divider(t, 18.0)),
                        )
                        // Text-only 3-step visual font size dots (S / M / L)
                        .when_some(size_spec, |p, spec| {
                            let dot_sizes = [6.0f32, 9.5, 13.5];
                            let labels = ["小字号", "中字号", "大字号"];
                            let nearest_idx = spec.nearest_preset_index(stroke_width);
                            p.child(variant_trough(t).children(
                                spec.presets.into_iter().zip(dot_sizes).enumerate().map(
                                    |(idx, (w_val, dot_px))| {
                                        tip_wrap(
                                            ("tip-size", idx),
                                            t,
                                            labels[idx.min(2)],
                                            Some("[ / ]"),
                                            size_dot_btn(
                                                t,
                                                dot_px,
                                                nearest_idx == idx,
                                                cx.listener(move |this, _, _, cx| {
                                                    this.stroke_width = w_val;
                                                    this.save_active_tool_settings();
                                                    if this.is_text_typing {
                                                        let font_px =
                                                            this.live_text_font_size(w_val);
                                                        this.text_editor.update(cx, |ed, _| {
                                                            ed.font_size = font_px
                                                        });
                                                    }
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                    },
                                ),
                            ))
                        })
                        .when(size_spec.is_some() && show_palette, |p| {
                            p.child(bar_divider(t, 18.0))
                        })
                        // Curated 6-color concentric high-contrast swatches
                        .when(show_palette, |p| {
                            p.child(div().flex().items_center().gap(px(4.0)).children(
                                PALETTE.iter().map(|&c| {
                                    color_swatch(
                                        t,
                                        c,
                                        c == cur_color,
                                        cx.listener(move |this, _, _, cx| {
                                            this.current_color = c;
                                            this.save_active_tool_settings();
                                            if this.is_text_typing {
                                                this.text_editor.update(cx, |ed, _| {
                                                    ed.color = c;
                                                });
                                            }
                                            cx.notify();
                                        }),
                                    )
                                }),
                            ))
                        }),
                )
            })
            .when(dock.secondary_visible && show_select_bar, |parent| {
                let selected_ann = self
                    .selected_annotation
                    .and_then(|idx| self.annotations.get(idx))
                    .cloned();
                let selected_color = selected_ann.as_ref().and_then(|a| match a {
                    Annotation::Rectangle { color, .. }
                    | Annotation::Ellipse { color, .. }
                    | Annotation::Line { color, .. }
                    | Annotation::Arrow { color, .. }
                    | Annotation::Freehand { color, .. }
                    | Annotation::Highlight { color, .. }
                    | Annotation::Text { color, .. }
                    | Annotation::Badge { color, .. } => Some(*color),
                    _ => None,
                });
                let selected_arrow = selected_ann.as_ref().and_then(|a| match a {
                    Annotation::Arrow { style, .. } => Some(*style),
                    _ => None,
                });
                parent.child(
                    div()
                        .block_mouse_except_scroll()
                        .absolute()
                        .top(px(dock.secondary_y))
                        .left(px(dock.secondary_x))
                        .w(px(dock.secondary_width))
                        .h(px(dock.secondary_height))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(8.0))
                        .px(px(12.0))
                        .bg(t.float_surface())
                        .border_1()
                        .border_color(t.float_border())
                        .rounded(px(theme::R_TROUGH))
                        .shadow(t.card_shadows())
                        .when_some(selected_color, |row, sel_c| {
                            row.child(div().flex().items_center().gap(px(4.0)).children(
                                PALETTE.iter().map(|&c| {
                                    color_swatch(
                                        t,
                                        c,
                                        c == sel_c,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            if this.recolor_selected(c) {
                                                cx.notify();
                                            }
                                        }),
                                    )
                                }),
                            ))
                            .child(bar_divider(t, 18.0))
                        })
                        .when_some(selected_arrow, |row, cur_style| {
                            row.child(
                                variant_trough(t).children(
                                    [(ArrowStyle::Standard, "直箭"), (ArrowStyle::Curved, "弯箭")]
                                        .into_iter()
                                        .map(|(st, lbl)| {
                                            segmented_chip_toggle(
                                                t,
                                                lbl,
                                                cur_style == st,
                                                cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    if this.restyle_selected_arrow(st) {
                                                        cx.notify();
                                                    }
                                                }),
                                            )
                                        }),
                                ),
                            )
                            .child(bar_divider(t, 18.0))
                        })
                        .when(
                            selected_color.is_none() && selected_arrow.is_none(),
                            |row| {
                                row.child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(rgb(t.text_secondary))
                                        .whitespace_nowrap()
                                        .child("拖拽角点缩放 · 方向键微调"),
                                )
                                .child(bar_divider(t, 18.0))
                            },
                        )
                        .child(tip_wrap(
                            "tip-sel-delete",
                            t,
                            "删除选中标注",
                            Some("Delete"),
                            delete_action_pill(
                                t,
                                cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.delete_selected_annotation(window);
                                    cx.notify();
                                }),
                            ),
                        )),
                )
            })
            .when(dock.secondary_visible && show_combine_bar, |parent| {
                parent.child(
                    div()
                        .block_mouse_except_scroll()
                        .absolute()
                        .top(px(dock.secondary_y))
                        .left(px(dock.secondary_x))
                        .w(px(dock.secondary_width))
                        .h(px(dock.secondary_height))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(4.0))
                        .px(px(12.0))
                        .bg(t.float_surface())
                        .border_1()
                        .border_color(t.float_border())
                        .rounded(px(theme::R_TROUGH))
                        .shadow(t.card_shadows())
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(rgb(t.text_primary))
                                .whitespace_nowrap()
                                .child("拼图"),
                        )
                        .child(bar_divider(t, 18.0))
                        .children(
                            [
                                (
                                    "combine-file-r",
                                    CombineSide::Right,
                                    "文件向右",
                                    "选择本地图片拼接到右侧",
                                ),
                                (
                                    "combine-file-b",
                                    CombineSide::Bottom,
                                    "文件向下",
                                    "选择本地图片拼接到底部",
                                ),
                            ]
                            .into_iter()
                            .map(|(id, side, lbl, tip)| {
                                studio_chip(
                                    id,
                                    t,
                                    lbl,
                                    tip,
                                    false,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.combine_from_file(side, cx);
                                        cx.notify();
                                    }),
                                )
                            }),
                        )
                        .child(bar_divider(t, 18.0))
                        .child(studio_chip(
                            "combine-clip-r",
                            t,
                            "剪贴板向右",
                            "粘贴剪贴板图片到右侧",
                            true,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.combine_from_clipboard(CombineSide::Right, cx);
                                cx.notify();
                            }),
                        ))
                        .child(studio_chip(
                            "combine-clip-b",
                            t,
                            "剪贴板向下",
                            "粘贴剪贴板图片到底部",
                            true,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.combine_from_clipboard(CombineSide::Bottom, cx);
                                cx.notify();
                            }),
                        )),
                )
            })
            // Right-Side Beautify Inspector Panel
            .when(dock.inspector_visible, |parent| {
                let cfg = self.beautify_config;
                let close_hover = t.ctl_hover();
                let close_active = t.ctl_active();
                let preset_rows: Vec<&[BeautifyPreset]> = BeautifyPreset::ALL.chunks(2).collect();
                let aspect_rows: Vec<&[BeautifyAspect]> = BeautifyAspect::ALL.chunks(3).collect();
                let copy_tip = if self.preferences.exit_after_copy {
                    "复制成图并关闭"
                } else {
                    "复制成图到剪贴板"
                };
                let save_tip = if self.preferences.exit_after_save {
                    "保存到舞台并关闭"
                } else {
                    "保存到舞台"
                };
                parent.child(
                    div()
                        .block_mouse_except_scroll()
                        .absolute()
                        .top(px(dock.inspector_y))
                        .left(px(dock.inspector_x))
                        .w(px(dock.inspector_width))
                        .h(px(dock.inspector_height))
                        .p(px(16.0))
                        .rounded(px(theme::R_CARD))
                        .bg(rgb(t.bg_surface))
                        .border_1()
                        .border_color(t.float_border())
                        .shadow(t.card_shadows())
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .overflow_hidden()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        // Quiet Inspector Header
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(14.0))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(t.text_primary))
                                        .child("美化"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .id("beautify-reset")
                                                .size(px(28.0))
                                                .rounded(px(theme::R_CONTROL))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(close_hover))
                                                .active(move |s| s.bg(close_active))
                                                .tooltip(crate::shell::card_tooltip(
                                                    t,
                                                    "重置美化参数",
                                                ))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.beautify_config =
                                                        BeautifyConfig::from_preset(
                                                            BeautifyPreset::Porcelain,
                                                        );
                                                    this.cache_dirty = true;
                                                    this.sync_window_size(window);
                                                    cx.notify();
                                                }))
                                                .child(
                                                    svg()
                                                        .path("refresh.svg")
                                                        .size(px(16.0))
                                                        .text_color(rgb(t.text_secondary)),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id("beautify-close")
                                                .size(px(28.0))
                                                .rounded(px(theme::R_CONTROL))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(close_hover))
                                                .active(move |s| s.bg(close_active))
                                                .tooltip(crate::shell::card_tooltip(
                                                    t,
                                                    "关闭美化面板",
                                                ))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.beautify_enabled = false;
                                                    this.cache_dirty = true;
                                                    this.sync_window_size(window);
                                                    cx.notify();
                                                }))
                                                .child(
                                                    svg()
                                                        .path("close.svg")
                                                        .size(px(16.0))
                                                        .text_color(rgb(t.text_secondary)),
                                                ),
                                        ),
                                ),
                        )
                        .child(hairline_divider(t))
                        .child(
                            div()
                                .id("beautify-inspector-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(px(12.0))
                                // Section 1: 2x2 Visual Gradient Swatches
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(8.0))
                                        .child(inspector_section_label(t, "背景风格"))
                                        .children(preset_rows.into_iter().enumerate().map(
                                            |(row_i, chunk)| {
                                                div().w_full().flex().gap(px(8.0)).children(
                                                    chunk.iter().enumerate().map(
                                                        |(col_i, &preset)| {
                                                            let selected = preset == cfg.preset;
                                                            let (c0, c1) =
                                                                preset.gradient_preview_rgb();
                                                            let grad = linear_gradient(
                                                                135.0,
                                                                linear_color_stop(
                                                                    Hsla::from(rgb(c0)),
                                                                    0.0,
                                                                ),
                                                                linear_color_stop(
                                                                    Hsla::from(rgb(c1)),
                                                                    1.0,
                                                                ),
                                                            );
                                                            let hover_b = t.border_strong();
                                                            div()
                                                                .id((
                                                                    "beautify-preset",
                                                                    row_i * 2 + col_i,
                                                                ))
                                                                .flex_1()
                                                                .min_w_0()
                                                                .p(px(4.0))
                                                                .rounded(px(theme::R_CONTROL))
                                                                .bg(if selected {
                                                                    t.segmented_pill_bg()
                                                                } else {
                                                                    t.ctl_fill()
                                                                })
                                                                .border_1()
                                                                .border_color(if selected {
                                                                    rgb(t.accent).into()
                                                                } else {
                                                                    t.border_subtle()
                                                                })
                                                                .flex()
                                                                .flex_col()
                                                                .gap(px(4.0))
                                                                .cursor_pointer()
                                                                .hover(move |s| {
                                                                    s.border_color(if selected {
                                                                        rgb(t.accent).into()
                                                                    } else {
                                                                        hover_b
                                                                    })
                                                                })
                                                                .on_click(cx.listener(
                                                                    move |this, _, window, cx| {
                                                                        this.beautify_config
                                                                            .preset = preset;
                                                                        this.cache_dirty = true;
                                                                        this.sync_window_size(
                                                                            window,
                                                                        );
                                                                        cx.notify();
                                                                    },
                                                                ))
                                                                .child(
                                                                    div()
                                                                        .w_full()
                                                                        .h(px(32.0))
                                                                        .rounded(
                                                                            theme::inner_radius(
                                                                                theme::R_CONTROL,
                                                                                4.0,
                                                                            ),
                                                                        )
                                                                        .bg(grad)
                                                                        .flex()
                                                                        .items_center()
                                                                        .justify_center()
                                                                        .child(
                                                                            // Mini window card silhouette inside gradient
                                                                            div()
                                                                                .w(px(32.0))
                                                                                .h(px(20.0))
                                                                                .rounded(px(theme::R_BADGE))
                                                                                .bg(rgba(0xFFFFFFCC))
                                                                                .border_1()
                                                                                .border_color(rgba(
                                                                                    0xFFFFFFEE,
                                                                                )),
                                                                        ),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_center()
                                                                        .text_size(px(12.0))
                                                                        .font_weight(
                                                                            gpui::FontWeight::MEDIUM,
                                                                        )
                                                                        .text_color(rgb(
                                                                            if selected {
                                                                                t.accent
                                                                            } else {
                                                                                t.text_secondary
                                                                            },
                                                                        ))
                                                                        .child(preset.label()),
                                                                )
                                                        },
                                                    ),
                                                )
                                            },
                                        )),
                                )
                                // Section 2: Padding
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .child(inspector_section_label(t, "留白间距"))
                                                .child(
                                                    div()
                                                        .font_family(t.mono_font())
                                                        .text_size(px(12.0))
                                                        .text_color(rgb(t.text_muted))
                                                        .child(format!("{}%", cfg.padding_pct)),
                                                ),
                                        )
                                        .child(segmented_trough(t).w_full().children(
                                            [
                                                (0u32, "无"),
                                                (5, "窄"),
                                                (9, "标准"),
                                                (16, "宽"),
                                                (22, "大"),
                                            ]
                                            .into_iter()
                                            .map(|(pct, lbl)| {
                                                segmented_item(
                                                    ("beautify-pad", pct),
                                                    t,
                                                    lbl,
                                                    cfg.padding_pct == pct,
                                                    cx.listener(move |this, _, window, cx| {
                                                        this.beautify_config.padding_pct = pct;
                                                        this.cache_dirty = true;
                                                        this.sync_window_size(window);
                                                        cx.notify();
                                                    }),
                                                )
                                                .flex_1()
                                                .text_center()
                                                .px(px(2.0))
                                            }),
                                        )),
                                )
                                // Section 3: Corner Radius
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .child(inspector_section_label(t, "卡片圆角"))
                                                .child(
                                                    div()
                                                        .font_family(t.mono_font())
                                                        .text_size(px(12.0))
                                                        .text_color(rgb(t.text_muted))
                                                        .child(format!(
                                                            "{}px",
                                                            cfg.corner_radius.round() as u32
                                                        )),
                                                ),
                                        )
                                        .child(segmented_trough(t).w_full().children(
                                            [
                                                (0.0f32, "直角"),
                                                (10.0, "柔和"),
                                                (16.0, "标准"),
                                                (26.0, "圆润"),
                                            ]
                                            .into_iter()
                                            .enumerate()
                                            .map(|(i, (rad, lbl))| {
                                                segmented_item(
                                                    ("beautify-rad", i),
                                                    t,
                                                    lbl,
                                                    (cfg.corner_radius - rad).abs() < 1.0,
                                                    cx.listener(move |this, _, _, cx| {
                                                        this.beautify_config.corner_radius = rad;
                                                        this.cache_dirty = true;
                                                        cx.notify();
                                                    }),
                                                )
                                                .flex_1()
                                                .text_center()
                                                .px(px(2.0))
                                            }),
                                        )),
                                )
                                // Section 4: Outer Shadow Depth
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.0))
                                        .child(inspector_section_label(t, "外阴影深度"))
                                        .child(segmented_trough(t).w_full().children(
                                            [(0.0f32, "无"), (0.5, "轻"), (1.0, "标准"), (1.45, "深")]
                                                .into_iter()
                                                .enumerate()
                                                .map(|(i, (sc, lbl))| {
                                                    segmented_item(
                                                        ("beautify-shadow", i),
                                                        t,
                                                        lbl,
                                                        (cfg.shadow_scale - sc).abs() < 0.1,
                                                        cx.listener(move |this, _, _, cx| {
                                                            this.beautify_config.shadow_scale = sc;
                                                            this.cache_dirty = true;
                                                            cx.notify();
                                                        }),
                                                    )
                                                    .flex_1()
                                                    .text_center()
                                                    .px(px(2.0))
                                                }),
                                        )),
                                )
                                // Section 5: Aspect Ratio (All 6) + 3x3 Alignment Dot Grid
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.0))
                                        .child(inspector_section_label(t, "画幅与对齐"))
                                        .child(
                                            div()
                                                .w_full()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .flex_col()
                                                        .gap(px(4.0))
                                                        .children(
                                                            aspect_rows.into_iter().enumerate().map(
                                                                |(ri, chunk)| {
                                                                    div()
                                                                        .w_full()
                                                                        .flex()
                                                                        .gap(px(4.0))
                                                                        .children(
                                                                            chunk
                                                                                .iter()
                                                                                .enumerate()
                                                                                .map(
                                                                                    |(
                                                                                        ci,
                                                                                        &aspect,
                                                                                    )| {
                                                                                        let active =
                                                                                            cfg.aspect
                                                                                                == aspect;
                                                                                        let hov =
                                                                                            t.ctl_hover();
                                                                                        div()
                                                                                            .id((
                                                                                                "beautify-aspect",
                                                                                                ri * 3 + ci,
                                                                                            ))
                                                                                            .flex_1()
                                                                                            .h(px(28.0))
                                                                                            .rounded(px(
                                                                                                theme::R_CONTROL,
                                                                                            ))
                                                                                            .bg(
                                                                                                if active {
                                                                                                    t.segmented_pill_bg()
                                                                                                } else {
                                                                                                    t.ctl_fill()
                                                                                                },
                                                                                            )
                                                                                            .border_1()
                                                                                            .border_color(
                                                                                                if active {
                                                                                                    t.border_strong()
                                                                                                } else {
                                                                                                    t.border_subtle()
                                                                                                },
                                                                                            )
                                                                                            .flex()
                                                                                            .items_center()
                                                                                            .justify_center()
                                                                                            .font_family(
                                                                                                t.mono_font(),
                                                                                            )
                                                                                            .text_size(
                                                                                                px(11.0),
                                                                                            )
                                                                                            .font_weight(
                                                                                                gpui::FontWeight::MEDIUM,
                                                                                            )
                                                                                            .text_color(
                                                                                                rgb(
                                                                                                    if active {
                                                                                                        t.accent
                                                                                                    } else {
                                                                                                        t.text_secondary
                                                                                                    },
                                                                                                ),
                                                                                            )
                                                                                            .cursor_pointer()
                                                                                            .hover(
                                                                                                move |s| {
                                                                                                    s.bg(hov)
                                                                                                },
                                                                                            )
                                                                                            .on_click(
                                                                                                cx.listener(
                                                                                                    move |this,
                                                                                                          _,
                                                                                                          window,
                                                                                                          cx| {
                                                                                                        this.beautify_config
                                                                                                            .aspect = aspect;
                                                                                                        this.cache_dirty =
                                                                                                            true;
                                                                                                        this.sync_window_size(
                                                                                                            window,
                                                                                                        );
                                                                                                        cx.notify();
                                                                                                    },
                                                                                                ),
                                                                                            )
                                                                                            .child(
                                                                                                aspect
                                                                                                    .label(),
                                                                                            )
                                                                                    },
                                                                                ),
                                                                        )
                                                                },
                                                            ),
                                                        ),
                                                )
                                                // 3x3 Visual Canvas Alignment Grid
                                                .child(
                                                    div()
                                                        .p(px(4.0))
                                                        .rounded(px(theme::R_CONTROL))
                                                        .bg(t.ctl_fill())
                                                        .border_1()
                                                        .border_color(t.border_subtle())
                                                        .flex()
                                                        .flex_col()
                                                        .gap(px(4.0))
                                                        .children((0u8..3).map(|row| {
                                                            div().flex().gap(px(4.0)).children(
                                                                (0u8..3).map(|col| {
                                                                    let is_cur =
                                                                        cfg.align == (col, row);
                                                                    let hov = t.ctl_hover();
                                                                    div()
                                                                        .id((
                                                                            "beautify-align",
                                                                            (row * 3 + col) as usize,
                                                                        ))
                                                                        .size(px(16.0))
                                                                        .rounded(px(theme::R_BADGE))
                                                                        .flex()
                                                                        .items_center()
                                                                        .justify_center()
                                                                        .cursor_pointer()
                                                                        .hover(move |s| s.bg(hov))
                                                                        .on_click(cx.listener(
                                                                            move |this, _, _, cx| {
                                                                                this.beautify_config
                                                                                    .align =
                                                                                    (col, row);
                                                                                this.cache_dirty =
                                                                                    true;
                                                                                cx.notify();
                                                                            },
                                                                        ))
                                                                        .child(
                                                                            div()
                                                                                .size(if is_cur {
                                                                                    px(6.0)
                                                                                } else {
                                                                                    px(4.0)
                                                                                })
                                                                                .rounded_full()
                                                                                .bg(rgb(
                                                                                    if is_cur {
                                                                                        t.accent
                                                                                    } else {
                                                                                        t.text_muted
                                                                                    },
                                                                                )),
                                                                        )
                                                                }),
                                                            )
                                                        })),
                                                ),
                                        ),
                                ),
                        )
                        // Inspector Footer Export CTAs
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .gap(px(8.0))
                                .child(
                                    studio_button(
                                        "beautify-copy-cta",
                                        t,
                                        "复制成图",
                                        Some("edit-copy.svg"),
                                        None,
                                        ButtonVariant::Primary,
                                        ButtonSize::Md,
                                        cx.listener(|this, _, window, cx| {
                                            this.copy_and_quit(window, cx);
                                        }),
                                    )
                                    .flex_1()
                                    .tooltip(crate::shell::card_tooltip_with_shortcut(
                                        t,
                                        copy_tip,
                                        Some("Ctrl+C"),
                                    )),
                                )
                                .child(
                                    studio_button(
                                        "beautify-save-cta",
                                        t,
                                        "保存",
                                        Some("document-save.svg"),
                                        None,
                                        ButtonVariant::Secondary,
                                        ButtonSize::Md,
                                        cx.listener(|this, _, window, cx| {
                                            this.save_and_quit(window, cx);
                                        }),
                                    )
                                    .tooltip(crate::shell::card_tooltip_with_shortcut(
                                        t,
                                        save_tip,
                                        Some("Ctrl+S"),
                                    )),
                                ),
                        ),
                )
            })
            // Primary Grouped Toolbar
            .when(dock.primary_visible, |parent| {
                let copy_tip = if self.preferences.exit_after_copy {
                    "复制并关闭"
                } else {
                    "复制到剪贴板"
                };
                let save_tip = if self.preferences.exit_after_save {
                    "保存到舞台并关闭"
                } else {
                    "保存到舞台"
                };
                let cta_fg = t.accent_fg_safe();
                parent.child(
                    div()
                        .block_mouse_except_scroll()
                        .absolute()
                        .top(px(dock.primary_y))
                        .left(px(dock.primary_x))
                        .w(px(dock.primary_width))
                        .h(px(dock.primary_height))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(2.0))
                        .px(px(6.0))
                        .bg(t.float_surface())
                        .border_1()
                        .border_color(t.float_border())
                        .rounded(px(theme::R_CARD))
                        .shadow(t.card_shadows())
                        // Group 1: Merged Shapes, Connectors, Pen, Mosaic, Text, Badge, Eraser
                        .child(toolbar_button(
                            "img-tool-shape",
                            t,
                            self.tool_groups.shape_icon(),
                            "形状（矩形 / 椭圆 / 聚光灯）",
                            Some("1"),
                            ToolGroupState::is_shape_active(active_tool),
                            false,
                            ButtonTone::Default,
                            cx.listener(|this, _, window, cx| {
                                this.toggle_shape_group(window);
                                cx.notify();
                            }),
                        ))
                        .child(toolbar_button(
                            "img-tool-connector",
                            t,
                            self.tool_groups.connector_icon(),
                            "连接线（直箭 / 弯箭 / 直线）",
                            Some("2"),
                            ToolGroupState::is_connector_active(active_tool),
                            false,
                            ButtonTone::Default,
                            cx.listener(|this, _, window, cx| {
                                this.toggle_connector_group(window);
                                cx.notify();
                            }),
                        ))
                        .child(toolbar_button(
                            "img-tool-pen",
                            t,
                            self.tool_groups.pen_icon(),
                            "画笔 / 高亮笔",
                            Some("3"),
                            ToolGroupState::is_pen_active(active_tool),
                            false,
                            ButtonTone::Default,
                            cx.listener(|this, _, window, cx| {
                                this.toggle_pen_group(window);
                                cx.notify();
                            }),
                        ))
                        .child(toolbar_button(
                            "img-tool-mosaic",
                            t,
                            "pixelart-trace.svg",
                            "马赛克遮盖",
                            Some("5"),
                            active_tool == Some(ToolKind::Mosaic),
                            false,
                            ButtonTone::Default,
                            cx.listener(|this, _, window, cx| {
                                this.toggle_tool(ToolKind::Mosaic, window);
                                cx.notify();
                            }),
                        ))
                        .child(toolbar_button(
                            "img-tool-text",
                            t,
                            "draw-text.svg",
                            "文字标注",
                            Some("6"),
                            active_tool == Some(ToolKind::Text),
                            false,
                            ButtonTone::Default,
                            cx.listener(|this, _, window, cx| {
                                this.toggle_tool(ToolKind::Text, window);
                                cx.notify();
                            }),
                        ))
                        .child(toolbar_button(
                            "img-tool-badge",
                            t,
                            "draw-number.svg",
                            "步骤序号",
                            Some("7"),
                            active_tool == Some(ToolKind::Badge),
                            false,
                            ButtonTone::Default,
                            cx.listener(|this, _, window, cx| {
                                this.toggle_tool(ToolKind::Badge, window);
                                cx.notify();
                            }),
                        ))
                        .child(toolbar_button(
                            "img-tool-eraser",
                            t,
                            "eraser.svg",
                            "橡皮擦",
                            Some("X"),
                            active_tool == Some(ToolKind::Eraser),
                            false,
                            ButtonTone::Default,
                            cx.listener(|this, _, window, cx| {
                                this.toggle_tool(ToolKind::Eraser, window);
                                cx.notify();
                            }),
                        ))
                        .child(compact_bar_divider(t))
                        // History, Combine & Beautify
                        .child(toolbar_button(
                            "img-tool-undo",
                            t,
                            "edit-undo.svg",
                            "撤销",
                            Some("Ctrl+Z"),
                            false,
                            self.undo_stack.is_empty(),
                            ButtonTone::Default,
                            cx.listener(|this, _, window, cx| {
                                this.undo(window, cx);
                                cx.notify();
                            }),
                        ))
                        .child(toolbar_button(
                            "img-tool-redo",
                            t,
                            "edit-redo.svg",
                            "重做",
                            Some("Ctrl+Y"),
                            false,
                            self.redo_stack.is_empty(),
                            ButtonTone::Default,
                            cx.listener(|this, _, window, cx| {
                                this.redo(window, cx);
                                cx.notify();
                            }),
                        ))
                        .child(toolbar_button(
                            "img-tool-combine",
                            t,
                            "combine.svg",
                            "拼图",
                            None,
                            self.combine_bar_open,
                            false,
                            ButtonTone::Default,
                            cx.listener(|this, _, window, cx| {
                                this.combine_bar_open = !this.combine_bar_open;
                                if this.combine_bar_open {
                                    this.active_tool = None;
                                    if this.beautify_enabled {
                                        this.beautify_enabled = false;
                                        this.cache_dirty = true;
                                    }
                                }
                                this.sync_window_size(window);
                                cx.notify();
                            }),
                        ))
                        .child(toolbar_button(
                            "img-tool-beautify",
                            t,
                            "frame.svg",
                            "美化卡片",
                            None,
                            self.beautify_enabled,
                            false,
                            ButtonTone::Default,
                            cx.listener(|this, _, window, cx| {
                                this.beautify_enabled = !this.beautify_enabled;
                                if this.beautify_enabled {
                                    this.combine_bar_open = false;
                                }
                                this.cache_dirty = true;
                                this.sync_window_size(window);
                                cx.notify();
                            }),
                        ))
                        .child(compact_bar_divider(t))
                        // Finish: Save & Primary Copy CTA
                        .child(toolbar_button(
                            "img-tool-save",
                            t,
                            "document-save.svg",
                            save_tip,
                            Some("Ctrl+S"),
                            false,
                            false,
                            ButtonTone::Save,
                            cx.listener(|this, _, window, cx| {
                                this.save_and_quit(window, cx);
                            }),
                        ))
                        .child(
                            div()
                                .id("img-card-copy-cta")
                                .size(px(32.0))
                                .rounded(px(theme::R_CONTROL))
                                .bg(t.primary_pill_bg())
                                .shadow(t.accent_cta_shadows())
                                .hover({
                                    let hover_bg = t.primary_pill_hover_bg();
                                    move |s| s.bg(hover_bg)
                                })
                                .active({
                                    let press_bg = t.primary_pill_active_bg();
                                    move |s| s.bg(press_bg)
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .tooltip(crate::shell::card_tooltip_with_shortcut(
                                    t,
                                    copy_tip,
                                    Some("Ctrl+C"),
                                ))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        this.copy_and_quit(window, cx);
                                    }),
                                )
                                .child(
                                    svg()
                                        .path("edit-copy.svg")
                                        .size(px(18.0))
                                        .text_color(rgb(cta_fg)),
                                ),
                        ),
                )
            })
            // Top-right Floating HUD Capsule (anchored to image width even when toolbar overhangs or inspector is open)
            .when(show_top_hud, |parent| {
                if self.click_through_locked {
                    let rx = (dock.image_width - 36.0).max(0.0);
                    let lock_fg = t.accent_fg_safe();
                    return parent.child(
                        div()
                            .id("img-hud-unlock")
                            .block_mouse_except_scroll()
                            .absolute()
                            .top(px(8.0))
                            .left(px(rx))
                            .size(px(28.0))
                            .rounded(px(theme::R_CONTROL))
                            .opacity(if pointer_in_window { 1.0 } else { 0.72 })
                            .bg(t.primary_pill_bg())
                            .shadow(t.accent_cta_shadows())
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .tooltip(crate::shell::card_tooltip_with_shortcut(
                                t,
                                "解除半透明穿透",
                                Some("Ctrl+L"),
                            ))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.toggle_click_through(window);
                                    cx.notify();
                                }),
                            )
                            .child(
                                svg()
                                    .path("lock.svg")
                                    .size(px(16.0))
                                    .text_color(rgb(lock_fg)),
                            ),
                    );
                }
                let hud_span_w = hud_anchor_width(&dock);
                let toggle_tip = if self.toolbar_visible {
                    "收起标注栏"
                } else {
                    "展开标注栏"
                };
                parent.child(
                    div()
                        .absolute()
                        .top(px(8.0))
                        .left(px(0.0))
                        .w(px(hud_span_w))
                        .pr(px(8.0))
                        .flex()
                        .justify_end()
                        .child(
                            div()
                                .block_mouse_except_scroll()
                                .h(px(32.0))
                                .px(px(4.0))
                                .rounded(px(theme::R_CONTROL))
                                .bg(t.float_surface())
                                .border_1()
                                .border_color(t.float_border())
                                .shadow(t.float_shadows())
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .id("img-hud-zoom-reset")
                                        .h(px(24.0))
                                        .px(px(6.0))
                                        .rounded(px(theme::R_BADGE))
                                        .flex()
                                        .items_center()
                                        .font_family(t.mono_font())
                                        .text_size(px(12.0))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(t.text_primary))
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_fill).text_color(rgb(accent)))
                                        .tooltip(crate::shell::card_tooltip_with_shortcut(
                                            t,
                                            "滚轮缩放 · Ctrl+滚轮调不透明度 · 点击还原",
                                            Some("Ctrl+0"),
                                        ))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.reset_view_to_fit(window);
                                                cx.notify();
                                            }),
                                        )
                                        .child(if opacity_pct < 100 {
                                            format!("{zoom_pct}% · {opacity_pct}%")
                                        } else {
                                            format!("{zoom_pct}%")
                                        }),
                                )
                                .child(div().w(px(1.0)).h(px(16.0)).bg(t.border_subtle()))
                                .child(
                                    div()
                                        .id("img-hud-drag")
                                        .size(px(24.0))
                                        .rounded(px(theme::R_BADGE))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_grab()
                                        .hover(move |s| s.bg(hover_fill))
                                        .tooltip(crate::shell::card_tooltip(t, "拖出文件到其他应用"))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.begin_drag_out(window, cx);
                                            }),
                                        )
                                        .child(
                                            svg()
                                                .path("drag-file.svg")
                                                .size(px(16.0))
                                                .text_color(rgb(t.text_secondary)),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("img-hud-hub")
                                        .size(px(24.0))
                                        .rounded(px(theme::R_BADGE))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_fill))
                                        .tooltip(crate::shell::card_tooltip(t, "打开舞台"))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                if !crate::shell::open_or_focus_hub() {
                                                    this.show_status("打开舞台失败", true, cx);
                                                }
                                            }),
                                        )
                                        .child(
                                            svg()
                                                .path("studio-home.svg")
                                                .size(px(16.0))
                                                .text_color(rgb(t.text_secondary)),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("img-hud-lock")
                                        .size(px(24.0))
                                        .rounded(px(theme::R_BADGE))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_fill))
                                        .tooltip(crate::shell::card_tooltip_with_shortcut(
                                            t,
                                            "半透明穿透（置顶对照）",
                                            Some("Ctrl+L"),
                                        ))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.toggle_click_through(window);
                                                cx.notify();
                                            }),
                                        )
                                        .child(
                                            svg()
                                                .path("unlock.svg")
                                                .size(px(16.0))
                                                .text_color(rgb(t.text_secondary)),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("img-hud-toolbar")
                                        .size(px(24.0))
                                        .rounded(px(theme::R_BADGE))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .bg(if !self.toolbar_visible {
                                            t.segmented_pill_bg()
                                        } else {
                                            rgba(0x00000000).into()
                                        })
                                        .when(!self.toolbar_visible, |d| {
                                            d.border_1().border_color(t.border_subtle())
                                        })
                                        .hover(move |s| s.bg(hover_fill))
                                        .tooltip(crate::shell::card_tooltip_with_shortcut(
                                            t,
                                            toggle_tip,
                                            Some("E"),
                                        ))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.toolbar_visible = !this.toolbar_visible;
                                                this.sync_window_size(window);
                                                cx.notify();
                                            }),
                                        )
                                        .child(svg().path("sticky.svg").size(px(16.0)).text_color(
                                            if !self.toolbar_visible {
                                                rgb(t.accent)
                                            } else {
                                                rgb(t.text_secondary)
                                            },
                                        )),
                                ),
                        ),
                )
            })
            // Bottom-left Image Viewer Info Pill when opened as file viewer (auto-hides until hovered)
            .when(show_info_pill, |parent| {
                    let path = self.source_path.as_ref().unwrap();
                    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("image");
                    let w = self.base_image.width();
                    let h = self.base_image.height();
                    let info = if self.sibling_files.len() > 1
                        && let Some(idx) = self.sibling_index
                    {
                        format!(
                            "{}/{} · {w}×{h} · {name}",
                            idx + 1,
                            self.sibling_files.len()
                        )
                    } else {
                        format!("{w}×{h} · {name}")
                    };
                    parent.child(
                        div()
                            .absolute()
                            .left(px(8.0))
                            .bottom(px(8.0))
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(theme::R_CONTROL))
                            .bg(t.float_surface())
                            .border_1()
                            .border_color(t.float_border())
                            .shadow(t.float_shadows())
                            .font_family(t.mono_font())
                            .text_size(px(12.0))
                            .text_color(rgb(t.text_secondary))
                            .child(info),
                    )
                },
            )
            // Right-click Floating Context Menu for Pin / Editor (clamped & scrollable on small cards)
            .when_some(self.context_menu_pos, |parent, pos| {
                let menu_w = 196.0f32.min((dock.window_width - 16.0).max(140.0));
                let item_count =
                    8usize + usize::from(self.qr_available) + usize::from(self.ocr_available);
                let natural_h = 22.0 + item_count as f32 * 32.0;
                let max_h = (dock.window_height - 16.0).max(72.0);
                let clamped_h = natural_h.min(max_h);
                let left = pos
                    .x
                    .min((dock.window_width - menu_w - 8.0).max(8.0))
                    .max(8.0);
                let top = pos
                    .y
                    .min((dock.window_height - clamped_h - 8.0).max(8.0))
                    .max(8.0);
                let toolbar_label = if self.toolbar_visible {
                    "收起标注栏"
                } else {
                    "展开标注栏"
                };

                parent.child(
                    div()
                        .occlude()
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(menu_w))
                        .max_h(px(max_h))
                        .rounded(px(theme::R_CARD))
                        .bg(t.float_surface())
                        .border_1()
                        .border_color(t.float_border())
                        .shadow(t.float_shadows())
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .id("img-context-menu-scroll")
                                .w_full()
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .p(px(4.0))
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(ctx_menu_item(
                                    t,
                                    "edit-copy.svg",
                                    "复制图像",
                                    "Ctrl+C",
                                    false,
                                    cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.copy_and_quit(window, cx);
                                    }),
                                ))
                                .child(ctx_menu_item(
                                    t,
                                    "frame.svg",
                                    "美化复制",
                                    crate::shell::SHORTCUT_COPY_CARD_IMAGE,
                                    false,
                                    cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.copy_with_beautify(true, window, cx);
                                    }),
                                ))
                                .child(ctx_menu_item(
                                    t,
                                    "document-save.svg",
                                    "保存到舞台",
                                    "Ctrl+S",
                                    false,
                                    cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.save_and_quit(window, cx);
                                    }),
                                ))
                                .child(div().h(px(1.0)).mx(px(8.0)).my(px(2.0)).bg(t.border_subtle()))
                                .child(ctx_menu_item(
                                    t,
                                    "rotate-cw.svg",
                                    "旋转 90°",
                                    "Ctrl+R",
                                    false,
                                    cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.rotate_90_cw(window, cx);
                                        cx.notify();
                                    }),
                                ))
                                .child(ctx_menu_item(
                                    t,
                                    "flip-h.svg",
                                    "水平翻转",
                                    "Ctrl+H",
                                    false,
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.flip_horizontal(cx);
                                        cx.notify();
                                    }),
                                ))
                                .when(self.ocr_available, |m| {
                                    let label = if self.ocr_select_active {
                                        "退出选字"
                                    } else {
                                        "识别文字"
                                    };
                                    m.child(ctx_menu_item(
                                        t,
                                        "ocr.svg",
                                        label,
                                        "",
                                        false,
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.context_menu_pos = None;
                                            if this.ocr_select_active {
                                                this.ocr_select_active = false;
                                                this.ocr_selection = None;
                                                this.ocr_dragging = false;
                                            } else {
                                                this.recognize_text_ocr(cx);
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                })
                                .when(self.qr_available, |m| {
                                    m.child(ctx_menu_item(
                                        t,
                                        "qr-code.svg",
                                        "扫描二维码",
                                        "",
                                        false,
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.scan_qr_code(cx);
                                            cx.notify();
                                        }),
                                    ))
                                })
                                .child(div().h(px(1.0)).mx(px(8.0)).my(px(2.0)).bg(t.border_subtle()))
                                .child(ctx_menu_item(
                                    t,
                                    "capture-annotate.svg",
                                    toolbar_label,
                                    "E",
                                    false,
                                    cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.context_menu_pos = None;
                                        this.toolbar_visible = !this.toolbar_visible;
                                        this.sync_window_size(window);
                                        cx.notify();
                                    }),
                                ))
                                .child(ctx_menu_item(
                                    t,
                                    "zoom-original.svg",
                                    "还原视图",
                                    "Ctrl+0",
                                    false,
                                    cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.context_menu_pos = None;
                                        this.reset_view_to_fit(window);
                                        cx.notify();
                                    }),
                                ))
                                .child(ctx_menu_item(
                                    t,
                                    "close.svg",
                                    "关闭浮卡",
                                    "Esc",
                                    true,
                                    cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.context_menu_pos = None;
                                        window.remove_window();
                                        cx.quit();
                                    }),
                                )),
                        ),
                )
            })
    }
}

fn ghost_opacity_on_enter(current: f32) -> f32 {
    if current > 0.85 {
        0.45
    } else {
        current.clamp(0.20, 1.0)
    }
}

fn hud_anchor_width(dock: &DockLayout) -> f32 {
    if dock.toolbar_overhang || dock.inspector_visible {
        dock.image_width.max(204.0).min(dock.window_width)
    } else {
        dock.image_width
    }
}

fn compact_bar_divider(t: &StudioTheme) -> impl IntoElement {
    div()
        .w(px(1.0))
        .h(px(18.0))
        .mx(px(2.0))
        .bg(t.border_subtle())
}

fn tip_wrap(
    id: impl Into<gpui::ElementId>,
    t: &StudioTheme,
    label: &'static str,
    shortcut: Option<&'static str>,
    child: impl IntoElement,
) -> impl IntoElement {
    div()
        .id(id)
        .tooltip(crate::shell::card_tooltip_with_shortcut(t, label, shortcut))
        .child(child)
}

fn ctx_menu_item(
    t: &StudioTheme,
    icon: &'static str,
    label: &'static str,
    shortcut: &'static str,
    danger: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let fg = if danger { t.danger } else { t.text_primary };
    let icon_fg = if danger { t.danger } else { t.text_secondary };
    let hover_bg = t.ctl_hover();
    div()
        .h(px(32.0))
        .px(px(8.0))
        .rounded(px(theme::R_CONTROL))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .on_mouse_down(MouseButton::Left, handler)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(svg().path(icon).size(px(16.0)).text_color(rgb(icon_fg)))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(fg))
                        .whitespace_nowrap()
                        .child(label),
                ),
        )
        .when(!shortcut.is_empty(), |row| {
            row.child(
                div()
                    .font_family(t.mono_font())
                    .text_size(px(12.0))
                    .text_color(rgb(t.text_muted))
                    .whitespace_nowrap()
                    .child(shortcut),
            )
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonTone {
    Default,
    Save,
}

fn studio_chip(
    id: &'static str,
    t: &StudioTheme,
    label: &'static str,
    tip: &'static str,
    active: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let press_bg = t.ctl_active();
    div()
        .id(id)
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(theme::R_CONTROL))
        .bg(if active {
            t.segmented_pill_bg()
        } else {
            t.ctl_fill()
        })
        .border_1()
        .border_color(if active {
            t.border_strong()
        } else {
            t.border_subtle()
        })
        .flex()
        .items_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(press_bg))
        .tooltip(crate::shell::card_tooltip(t, tip))
        .on_mouse_down(MouseButton::Left, handler)
        .text_size(px(12.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(if active { t.accent } else { t.text_secondary }))
        .whitespace_nowrap()
        .child(label)
}

#[allow(clippy::too_many_arguments)]
fn toolbar_button(
    id: &'static str,
    t: &StudioTheme,
    icon_name: &'static str,
    tip: &'static str,
    shortcut: Option<&'static str>,
    is_active: bool,
    is_disabled: bool,
    tone: ButtonTone,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    if tone == ButtonTone::Save {
        let save_hover = theme::with_alpha(t.success, if t.is_dark { 0.24 } else { 0.16 });
        let save_active = theme::with_alpha(t.success, if t.is_dark { 0.32 } else { 0.24 });
        return div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .size(px(32.0))
            .rounded(px(theme::R_CONTROL))
            .bg(theme::with_alpha(
                t.success,
                if t.is_dark { 0.16 } else { 0.10 },
            ))
            .border_1()
            .border_color(theme::with_alpha(
                t.success,
                if t.is_dark { 0.30 } else { 0.24 },
            ))
            .tooltip(crate::shell::card_tooltip_with_shortcut(t, tip, shortcut))
            .when(!is_disabled, |this| {
                this.cursor_pointer()
                    .hover(move |s| s.bg(save_hover))
                    .active(move |s| s.bg(save_active))
                    .on_mouse_down(MouseButton::Left, handler)
            })
            .child(
                svg()
                    .path(icon_name)
                    .size(px(18.0))
                    .text_color(rgb(t.success)),
            )
            .into_any_element();
    }

    let icon_color: Hsla = if is_disabled {
        theme::with_alpha(t.text_muted, 0.42)
    } else if is_active {
        rgb(t.accent).into()
    } else {
        rgb(t.text_primary).into()
    };
    let active_bg = t.segmented_pill_bg();
    let active_border = t.border_strong();
    let hover_bg = if is_active { active_bg } else { t.ctl_hover() };
    let press_bg = t.ctl_active();

    div()
        .id(id)
        .size(px(32.0))
        .rounded(px(theme::R_CONTROL))
        .bg(if !is_disabled && is_active {
            active_bg
        } else {
            rgba(0x00000000).into()
        })
        .border_1()
        .border_color(if !is_disabled && is_active {
            active_border
        } else {
            rgba(0x00000000).into()
        })
        .when(!is_disabled && is_active, |d| {
            d.shadow(t.raised_pill_shadows())
        })
        .flex()
        .items_center()
        .justify_center()
        .tooltip(crate::shell::card_tooltip_with_shortcut(t, tip, shortcut))
        .when(!is_disabled, |d| {
            d.cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .active(move |s| s.bg(press_bg))
                .on_mouse_down(MouseButton::Left, handler)
        })
        .child(svg().path(icon_name).size(px(18.0)).text_color(icon_color))
        .into_any_element()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PinResizeEdge {
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl PinResizeEdge {
    fn cursor_style(self) -> CursorStyle {
        match self {
            Self::Left | Self::Right => CursorStyle::ResizeLeftRight,
            Self::Top | Self::Bottom => CursorStyle::ResizeUpDown,
            Self::TopLeft | Self::BottomRight => CursorStyle::ResizeUpLeftDownRight,
            Self::TopRight | Self::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PinResizeState {
    edge: PinResizeEdge,
    start_zoom: f32,
    start_img_w: f32,
    start_img_h: f32,
    start_x: f32,
    start_y: f32,
}

fn hit_test_pin_resize_edge(x: f32, y: f32, img_w: f32, img_h: f32) -> Option<PinResizeEdge> {
    if img_w < 16.0 || img_h < 16.0 {
        return None;
    }
    if x < 0.0 || x > img_w || y < 0.0 || y > img_h {
        return None;
    }
    let margin = 8.0_f32.min(img_w * 0.25).min(img_h * 0.25);
    let on_left = x <= margin;
    let on_right = x >= img_w - margin;
    let on_top = y <= margin;
    let on_bottom = y >= img_h - margin;
    match (on_left, on_right, on_top, on_bottom) {
        (true, _, true, _) => Some(PinResizeEdge::TopLeft),
        (_, true, true, _) => Some(PinResizeEdge::TopRight),
        (true, _, _, true) => Some(PinResizeEdge::BottomLeft),
        (_, true, _, true) => Some(PinResizeEdge::BottomRight),
        (true, _, _, _) => Some(PinResizeEdge::Left),
        (_, true, _, _) => Some(PinResizeEdge::Right),
        (_, _, true, _) => Some(PinResizeEdge::Top),
        (_, _, _, true) => Some(PinResizeEdge::Bottom),
        _ => None,
    }
}

fn compute_edge_resize_zoom(
    edge: PinResizeEdge,
    start_zoom: f32,
    start_img_w: f32,
    start_img_h: f32,
    dx: f32,
    dy: f32,
) -> f32 {
    let w_delta = match edge {
        PinResizeEdge::Right | PinResizeEdge::TopRight | PinResizeEdge::BottomRight => dx,
        PinResizeEdge::Left | PinResizeEdge::TopLeft | PinResizeEdge::BottomLeft => -dx,
        PinResizeEdge::Top | PinResizeEdge::Bottom => 0.0,
    };
    let h_delta = match edge {
        PinResizeEdge::Bottom | PinResizeEdge::BottomLeft | PinResizeEdge::BottomRight => dy,
        PinResizeEdge::Top | PinResizeEdge::TopLeft | PinResizeEdge::TopRight => -dy,
        PinResizeEdge::Left | PinResizeEdge::Right => 0.0,
    };
    let scale_x = (!matches!(edge, PinResizeEdge::Top | PinResizeEdge::Bottom))
        .then(|| ((start_img_w + w_delta) / start_img_w.max(1.0)).max(0.05));
    let scale_y = (!matches!(edge, PinResizeEdge::Left | PinResizeEdge::Right))
        .then(|| ((start_img_h + h_delta) / start_img_h.max(1.0)).max(0.05));
    let factor = match (scale_x, scale_y) {
        (Some(sx), Some(sy)) => {
            if (sx - 1.0).abs() >= (sy - 1.0).abs() {
                sx
            } else {
                sy
            }
        }
        (Some(sx), None) => sx,
        (None, Some(sy)) => sy,
        (None, None) => 1.0,
    };
    (start_zoom * factor).clamp(0.1, 10.0)
}

fn apply_zoom_delta(old_zoom: f32, delta: f32) -> f32 {
    (old_zoom * delta.clamp(-0.35, 0.35).exp()).clamp(0.1, 10.0)
}

const SCALE_EPS: f32 = 0.01;
const OSCILLATION_BOUNCE_WINDOW: Duration = Duration::from_millis(200);

/// Tracks the active monitor's scale and latches immediate bounce-backs so
/// cross-monitor resizing never oscillates in the boundary dead zone.
#[derive(Debug, Clone)]
struct ScaleSync {
    scale: f32,
    has_initial: bool,
    last_live: Option<f32>,
    last_switch: Option<(f32, Instant)>,
    suppressed: Option<f32>,
}

impl ScaleSync {
    fn new(scale: f32, has_initial: bool) -> Self {
        Self {
            scale: sanitize_display_scale(Some(scale)),
            has_initial,
            last_live: None,
            last_switch: None,
            suppressed: None,
        }
    }

    fn reset(&mut self, live: f32) {
        self.scale = sanitize_display_scale(Some(live));
        self.has_initial = true;
        self.last_live = Some(self.scale);
        self.last_switch = None;
        self.suppressed = None;
    }

    fn unlock(&mut self) {
        self.last_switch = None;
        self.suppressed = None;
    }

    /// Returns `(scale_changed, is_initial_adopt)`.
    fn observe(&mut self, live: f32, now: Instant) -> (bool, bool) {
        if !live.is_finite() || live <= 0.25 {
            return (false, false);
        }
        let Some(prev) = self.last_live else {
            self.last_live = Some(live);
            // Only treat a non-default initial scale (or missing upfront guess) as real;
            // Wayland reports `1.0` on initial configure before `PreferredScale` arrives.
            if (live - self.scale).abs() > SCALE_EPS
                && (!self.has_initial || live > 1.0 + SCALE_EPS)
            {
                let is_initial = !self.has_initial;
                self.scale = live;
                self.has_initial = true;
                return (true, is_initial);
            }
            return (false, false);
        };
        if (live - prev).abs() <= SCALE_EPS {
            return (false, false);
        }
        self.last_live = Some(live);
        if (live - self.scale).abs() <= SCALE_EPS {
            self.suppressed = None;
            return (false, false);
        }
        if self
            .suppressed
            .is_some_and(|s| (live - s).abs() <= SCALE_EPS)
        {
            return (false, false);
        }
        if let Some((from, at)) = self.last_switch
            && (live - from).abs() <= SCALE_EPS
            && now.saturating_duration_since(at) <= OSCILLATION_BOUNCE_WINDOW
        {
            self.last_switch = None;
            self.suppressed = Some(live);
            return (false, false);
        }
        self.suppressed = None;
        self.last_switch = Some((self.scale, now));
        self.scale = live;
        self.has_initial = true;
        (true, false)
    }
}

fn is_supported_image_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif"
            )
        })
}

fn discover_sibling_images(path: &Path) -> (Vec<PathBuf>, Option<usize>) {
    let Some(parent) = path.parent() else {
        return (Vec::new(), None);
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return (Vec::new(), None);
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| !n.starts_with('.'))
                && is_supported_image_ext(p)
        })
        .collect();
    files.sort_by_key(|p| {
        p.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
    });
    let canon_cur = std::fs::canonicalize(path).ok();
    let idx = files.iter().position(|candidate| {
        candidate == path
            || canon_cur
                .as_ref()
                .zip(std::fs::canonicalize(candidate).ok())
                .is_some_and(|(a, b)| a == &b)
    });
    (files, idx)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct OcrCharRef {
    line_idx: usize,
    char_idx: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OcrTextSelection {
    anchor: OcrCharRef,
    focus: OcrCharRef,
}

impl OcrTextSelection {
    fn ordered(self) -> (OcrCharRef, OcrCharRef) {
        if self.anchor <= self.focus {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        }
    }
}

fn nearest_char_in_line(line: &OcrLine, x: f32) -> Option<usize> {
    line.char_spans
        .iter()
        .enumerate()
        .min_by(|(_, (l1, r1)), (_, (l2, r2))| {
            let d1 = if x < *l1 {
                l1 - x
            } else if x > *r1 {
                x - r1
            } else {
                0.0
            };
            let d2 = if x < *l2 {
                l2 - x
            } else if x > *r2 {
                x - r2
            } else {
                0.0
            };
            d1.total_cmp(&d2).then_with(|| {
                let m1 = (l1 + r1) * 0.5;
                let m2 = (l2 + r2) * 0.5;
                (x - m1).abs().total_cmp(&(x - m2).abs())
            })
        })
        .map(|(idx, _)| idx)
}

fn hit_test_ocr_char(lines: &[OcrLine], x: f32, y: f32, margin: f32) -> Option<OcrCharRef> {
    let (line_idx, line) = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| !l.char_spans.is_empty() && l.rect.contains(x, y, margin))
        .min_by(|(_, a), (_, b)| {
            let ay = (a.rect.top + a.rect.bottom) * 0.5;
            let by = (b.rect.top + b.rect.bottom) * 0.5;
            (y - ay).abs().total_cmp(&(y - by).abs())
        })?;
    let char_idx = nearest_char_in_line(line, x)?;
    Some(OcrCharRef { line_idx, char_idx })
}

fn nearest_ocr_char_for_drag(lines: &[OcrLine], x: f32, y: f32) -> Option<OcrCharRef> {
    let (line_idx, line) = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| !l.char_spans.is_empty())
        .min_by(|(_, a), (_, b)| {
            let dy_a = if y < a.rect.top {
                a.rect.top - y
            } else if y > a.rect.bottom {
                y - a.rect.bottom
            } else {
                0.0
            };
            let dy_b = if y < b.rect.top {
                b.rect.top - y
            } else if y > b.rect.bottom {
                y - b.rect.bottom
            } else {
                0.0
            };
            dy_a.total_cmp(&dy_b).then_with(|| {
                let dx_a = if x < a.rect.left {
                    a.rect.left - x
                } else if x > a.rect.right {
                    x - a.rect.right
                } else {
                    0.0
                };
                let dx_b = if x < b.rect.left {
                    b.rect.left - x
                } else if x > b.rect.right {
                    x - b.rect.right
                } else {
                    0.0
                };
                dx_a.total_cmp(&dx_b)
            })
        })?;
    let char_idx = nearest_char_in_line(line, x)?;
    Some(OcrCharRef { line_idx, char_idx })
}

fn selected_ocr_text(lines: &[OcrLine], sel: &OcrTextSelection) -> String {
    let (start, end) = sel.ordered();
    let mut parts = Vec::new();
    for line_idx in start.line_idx..=end.line_idx {
        let Some(line) = lines.get(line_idx) else {
            continue;
        };
        let chars: Vec<char> = line.text.chars().collect();
        if chars.is_empty() {
            continue;
        }
        let s = if line_idx == start.line_idx {
            start.char_idx.min(chars.len() - 1)
        } else {
            0
        };
        let e = if line_idx == end.line_idx {
            end.char_idx.min(chars.len() - 1)
        } else {
            chars.len() - 1
        };
        if s <= e {
            parts.push(chars[s..=e].iter().collect::<String>());
        }
    }
    parts.join("\n")
}

fn selected_line_rects(lines: &[OcrLine], sel: &OcrTextSelection) -> Vec<OcrRect> {
    let (start, end) = sel.ordered();
    let mut rects = Vec::new();
    for line_idx in start.line_idx..=end.line_idx {
        let Some(line) = lines.get(line_idx) else {
            continue;
        };
        if line.char_spans.is_empty() {
            continue;
        }
        let s = if line_idx == start.line_idx {
            start.char_idx.min(line.char_spans.len() - 1)
        } else {
            0
        };
        let e = if line_idx == end.line_idx {
            end.char_idx.min(line.char_spans.len() - 1)
        } else {
            line.char_spans.len() - 1
        };
        if s <= e {
            rects.push(OcrRect {
                left: line.char_spans[s].0,
                top: line.rect.top,
                right: line.char_spans[e].1,
                bottom: line.rect.bottom,
            });
        }
    }
    rects
}

#[cfg(test)]
mod tests {
    use super::*;
    use slate_ui::annotations::PALETTE;
    use slate_ui::ui::layout::dock_layout;

    #[test]
    fn scale_sync_switches_immediately_and_latches_dead_zone_bounce() {
        let t0 = Instant::now();
        let mut s = ScaleSync::new(1.0, true);

        assert_eq!(s.observe(1.0, t0), (false, false));
        assert_eq!(s.observe(1.25, t0), (true, false));
        assert_eq!(s.scale, 1.25);

        // Immediate bounce-back to 1.0 is suppressed; reaching 1.25 clears it.
        assert_eq!(
            s.observe(1.0, t0 + Duration::from_millis(20)),
            (false, false)
        );
        assert_eq!(s.scale, 1.25);
        assert_eq!(
            s.observe(1.25, t0 + Duration::from_millis(60)),
            (false, false)
        );
        assert_eq!(s.suppressed, None);

        // After bounce window, moving back to 1.0 switches cleanly; 3rd monitor breaks latch.
        assert_eq!(s.observe(1.0, t0 + Duration::from_secs(1)), (true, false));
        assert_eq!(
            s.observe(1.25, t0 + Duration::from_millis(1020)),
            (false, false)
        );
        assert_eq!(
            s.observe(1.5, t0 + Duration::from_millis(1100)),
            (true, false)
        );

        // Initial launch without upfront compositor scale adopts first delivery.
        let mut init = ScaleSync::new(1.0, false);
        assert_eq!(init.observe(1.5, t0), (true, true));
        assert_eq!(init.scale, 1.5);

        // Wrong upfront guess (1.0) still adopts a real non-default scale (1.25) immediately.
        let mut wrong_guess = ScaleSync::new(1.0, true);
        assert_eq!(wrong_guess.observe(1.25, t0), (true, false));
        assert_eq!(wrong_guess.scale, 1.25);

        // Upfront 1.25 waits past Wayland's initial dummy 1.0 configure.
        let mut hidpi_init = ScaleSync::new(1.25, true);
        assert_eq!(hidpi_init.observe(1.0, t0), (false, false));
        assert_eq!(hidpi_init.scale, 1.25);
    }

    #[test]
    fn dpi_scaled_dock_maps_physical_pixels_1_to_1_at_100_percent() {
        let (lw, lh) = logical_image_size(500, 375, 1.0, 1.25);
        assert_eq!((lw, lh), (400.0, 300.0));
        let dock = dock_layout(lw, lh, 0.0, false);
        assert_eq!((dock.window_width, dock.window_height), (400.0, 300.0));

        let eff = logical_scale_for_display(1.0, 1.25);
        assert!(((200.0 / eff) - 250.0).abs() < 1e-3);
        assert!(((150.0 / eff) - 187.5).abs() < 1e-3);
    }

    #[test]
    fn dock_coordinates_match_screen_space() {
        let dock = dock_layout(900.0, 600.0, 420.0, true);
        assert_eq!(dock.window_width, 900.0);
        assert_eq!(dock.primary_y, 608.0);
        assert_eq!(dock.secondary_y, 656.0);
        assert_eq!(hud_anchor_width(&dock), 900.0);

        let small = dock_layout(240.0, 180.0, 0.0, true);
        assert!(small.toolbar_overhang);
        assert_eq!(hud_anchor_width(&small), 240.0);

        let tiny = dock_layout(120.0, 120.0, 0.0, true);
        assert!(tiny.toolbar_overhang);
        assert_eq!(hud_anchor_width(&tiny), 204.0);
    }

    #[test]
    fn resolve_tool_defaults_unifies_stroke_widths_and_remembers_text_size() {
        let mut state = EditorToolState::default();
        for (name, stale_width) in [
            ("Rectangle", 7.0),
            ("Ellipse", 3.0),
            ("Arrow", 5.0),
            ("StraightLine", 2.0),
            ("Pencil", 9.0),
        ] {
            state.tool_settings.insert(
                name.into(),
                ToolSettings {
                    stroke_width: Some(stale_width),
                    stroke_color_rgba: Some(PALETTE[4]),
                },
            );
        }
        state.tool_settings.insert(
            "Text".into(),
            ToolSettings {
                stroke_width: Some(40.0),
                stroke_color_rgba: Some(PALETTE[2]),
            },
        );

        let expected = slate_ui::annotations::UNIFIED_STROKE_WIDTH;
        for tool in [
            ToolKind::Rectangle,
            ToolKind::Ellipse,
            ToolKind::Arrow,
            ToolKind::Line,
            ToolKind::Freehand,
        ] {
            let (w, c) = resolve_tool_defaults(tool, &state);
            assert_eq!(w, expected, "{tool:?} must use unified stroke width");
            assert_eq!(c, PALETTE[4]);
        }
        let (text_w, text_c) = resolve_tool_defaults(ToolKind::Text, &state);
        assert_eq!(text_w, 40.0);
        assert_eq!(text_c, PALETTE[2]);
    }

    #[test]
    fn pin_edge_hit_test_and_proportional_resize_zoom() {
        // Inside 200x100 image rect with margin=8.
        assert_eq!(hit_test_pin_resize_edge(100.0, 50.0, 200.0, 100.0), None);
        assert_eq!(hit_test_pin_resize_edge(-10.0, 50.0, 200.0, 100.0), None);
        assert_eq!(
            hit_test_pin_resize_edge(2.0, 2.0, 200.0, 100.0),
            Some(PinResizeEdge::TopLeft)
        );
        assert_eq!(
            hit_test_pin_resize_edge(198.0, 98.0, 200.0, 100.0),
            Some(PinResizeEdge::BottomRight)
        );
        assert_eq!(
            hit_test_pin_resize_edge(198.0, 50.0, 200.0, 100.0),
            Some(PinResizeEdge::Right)
        );
        assert_eq!(
            hit_test_pin_resize_edge(100.0, 98.0, 200.0, 100.0),
            Some(PinResizeEdge::Bottom)
        );

        assert!(
            (compute_edge_resize_zoom(PinResizeEdge::Right, 1.0, 200.0, 100.0, 100.0, 0.0) - 1.5)
                .abs()
                < 1e-5
        );
        assert!(
            (compute_edge_resize_zoom(PinResizeEdge::Left, 1.0, 200.0, 100.0, -50.0, 0.0) - 1.25)
                .abs()
                < 1e-5
        );
        assert!(
            (compute_edge_resize_zoom(PinResizeEdge::BottomRight, 1.0, 200.0, 200.0, 100.0, 40.0)
                - 1.5)
                .abs()
                < 1e-5
        );
        assert!(
            (compute_edge_resize_zoom(PinResizeEdge::Bottom, 1.0, 200.0, 200.0, 0.0, -400.0) - 0.1)
                .abs()
                < 1e-5
        );
    }

    #[test]
    fn zoom_delta_is_symmetric_and_bounded_on_fast_shrink() {
        let up = apply_zoom_delta(1.0, 0.12);
        let back = apply_zoom_delta(up, -0.12);
        assert!((back - 1.0).abs() < 1e-5);
        // Large negative flick must step smoothly rather than collapsing to the floor in one event.
        assert!(apply_zoom_delta(1.0, -2.0) > 0.6);
    }

    #[test]
    fn discover_sibling_images_sorts_and_locates_current() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.png");
        let b = dir.path().join("B.jpg");
        let c = dir.path().join("c.webp");
        let txt = dir.path().join("notes.txt");
        let dot = dir.path().join(".hidden.png");
        for p in [&a, &b, &c, &txt, &dot] {
            std::fs::write(p, b"x").unwrap();
        }
        let (list, idx) = discover_sibling_images(&b);
        assert_eq!(list, vec![a, b, c]);
        assert_eq!(idx, Some(1));
    }

    #[test]
    fn ocr_selection_hits_extracts_and_highlights_across_lines() {
        let lines = vec![
            OcrLine {
                text: "ABCD".to_string(),
                rect: OcrRect {
                    left: 10.0,
                    top: 10.0,
                    right: 50.0,
                    bottom: 30.0,
                },
                char_spans: vec![(10.0, 20.0), (20.0, 30.0), (30.0, 40.0), (40.0, 50.0)],
            },
            OcrLine {
                text: "EFGH".to_string(),
                rect: OcrRect {
                    left: 10.0,
                    top: 40.0,
                    right: 50.0,
                    bottom: 60.0,
                },
                char_spans: vec![(10.0, 20.0), (20.0, 30.0), (30.0, 40.0), (40.0, 50.0)],
            },
        ];

        assert_eq!(
            hit_test_ocr_char(&lines, 25.0, 20.0, 2.0),
            Some(OcrCharRef {
                line_idx: 0,
                char_idx: 1
            })
        );
        assert_eq!(hit_test_ocr_char(&lines, 90.0, 20.0, 2.0), None);

        // Reverse drag from line 1 char 1 back to line 0 char 2.
        let sel = OcrTextSelection {
            anchor: OcrCharRef {
                line_idx: 1,
                char_idx: 1,
            },
            focus: OcrCharRef {
                line_idx: 0,
                char_idx: 2,
            },
        };
        assert_eq!(selected_ocr_text(&lines, &sel), "CD\nEF");
        assert_eq!(
            selected_line_rects(&lines, &sel),
            vec![
                OcrRect {
                    left: 30.0,
                    top: 10.0,
                    right: 50.0,
                    bottom: 30.0
                },
                OcrRect {
                    left: 10.0,
                    top: 40.0,
                    right: 30.0,
                    bottom: 60.0
                },
            ]
        );
        assert_eq!(
            nearest_ocr_char_for_drag(&lines, 100.0, 80.0),
            Some(OcrCharRef {
                line_idx: 1,
                char_idx: 3
            })
        );
    }

    #[test]
    fn ghost_mode_drops_opaque_cards_and_preserves_custom_opacity() {
        assert!((ghost_opacity_on_enter(1.0) - 0.45).abs() < 1e-5);
        assert!((ghost_opacity_on_enter(0.9) - 0.45).abs() < 1e-5);
        assert!((ghost_opacity_on_enter(0.6) - 0.6).abs() < 1e-5);
        assert!((ghost_opacity_on_enter(0.05) - 0.20).abs() < 1e-5);
    }
}
