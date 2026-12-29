use anyhow::Result;
use gpui::{
    AnyView, App, AppContext, Application, BorderStyle, Bounds, Context, CursorStyle,
    DispatchPhase, Entity, FocusHandle, Focusable, Hsla, IntoElement, KeyDownEvent,
    LayerShellAnchor, LayerShellKeyboardInteractivity, LayerShellLayer, LayerShellOptions,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Point, Render, RenderImage,
    ScrollWheelEvent, SharedString, Window, WindowBackgroundAppearance, WindowBounds,
    WindowDecorations, WindowKind, WindowOptions, canvas, div, fill, img, linear_color_stop,
    linear_gradient, outline, point, prelude::*, px, rgb, rgba, size, svg,
};
use image::{RgbaImage, imageops};
use slate_ui::annotations::{
    Annotation, AnnotationHandle, ArrowStyle, PALETTE, ToolGroupState, ToolKind,
    resolve_tool_defaults, tool_display_label, tool_shows_size_picker, tool_size_spec,
};
use slate_ui::assets::EditorAssets;
use slate_ui::config::{
    CaptureRuntimePrefs, EditorPreferences, EditorToolState, ToolSettings,
    normalize_longshot_after_save_key, normalize_longshot_direction_key,
    normalize_record_after_save_key, normalize_record_format_key,
};
use slate_ui::renderer::{
    BeautifyConfig, BeautifyPreset, beautify_image, beautify_layout_metrics,
    fast_copy_rgba_to_pixmap, pixmap_to_render_image, pixmap_to_rgba_image, prewarm_fonts,
    render_annotation, render_annotation_hover, render_annotation_selection_with_style,
    render_composed_image, rgba_to_render_image,
};
use slate_ui::ui::annotation_bar::{
    bar_divider, color_swatch, delete_action_pill, primary_tool_btn, segmented_chip_toggle,
    size_dot_btn, sub_icon_toggle, tool_identity_pill, variant_trough,
};
use slate_ui::ui::layout::{secondary_toolbar_width_for_tool, selection_toolbar_width};
use slate_ui::ui::text_input::{TextEditor, TextEditorEvent};
use slate_ui::ui::theme::{self, StudioTheme};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tiny_skia::Pixmap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CKeyAction {
    EnterColorPicker,
    PickFormatted,
    PickRgb,
    PickHex,
}

fn resolve_c_key_action(mode: &CaptureMode, shift: bool) -> CKeyAction {
    if *mode == CaptureMode::ColorPicker {
        CKeyAction::PickFormatted
    } else if shift {
        CKeyAction::PickRgb
    } else if *mode == CaptureMode::Full {
        CKeyAction::EnterColorPicker
    } else {
        CKeyAction::PickHex
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureMode {
    Full,
    Record,
    Longshot,
    ColorPicker,
    Ocr,
    ScanQr,
    External(String),
}

pub use slate_core::color_history::{ColorFormat, format_color};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SnapSource {
    Element,
    #[default]
    Window,
}

impl SnapSource {
    fn rank(self) -> u8 {
        match self {
            Self::Element => 0,
            Self::Window => 1,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Element => "元素",
            Self::Window => "窗口",
        }
    }
}

#[derive(Debug, Clone)]
pub struct WindowCandidate {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub title: String,
    pub source: SnapSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlobalRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Debug, Clone)]
pub enum CaptureOutcome {
    Copy {
        image: RgbaImage,
        rect: GlobalRect,
    },
    Save {
        image: RgbaImage,
        rect: GlobalRect,
    },
    Pin {
        image: RgbaImage,
        rect: GlobalRect,
    },
    Record(GlobalRect),
    Longshot(GlobalRect),
    External {
        name: String,
        image: RgbaImage,
        rect: GlobalRect,
    },
    ScanQr {
        image: RgbaImage,
    },
    Ocr {
        image: RgbaImage,
        open_window: Option<bool>,
    },
    PickColor(String),
    PinClipboard,
    OpenGallery,
    OpenSettings,
}

pub type SnapHitFn = Arc<dyn Fn(&str, f32, f32) -> Vec<WindowCandidate> + Send + Sync>;

pub struct CaptureMonitorOverlay {
    pub name: String,
    pub background: Option<Arc<RgbaImage>>,
    pub display_scale: f32,
    pub monitor_x: i32,
    pub monitor_y: i32,
    pub logical_width: f32,
    pub logical_height: f32,
    /// Exact physical Win32 virtual-screen rect `(x, y, w, h)` for zero-rounding 1:1 overlay sizing.
    pub physical_bounds: Option<(i32, i32, i32, i32)>,
    pub window_candidates: Vec<WindowCandidate>,
}

pub struct CaptureOverlayOptions {
    pub mode: CaptureMode,
    pub monitors: Vec<CaptureMonitorOverlay>,
    pub initial_monitor: String,
    pub external_tools: Vec<String>,
    pub qr_available: bool,
    pub ocr_available: bool,
    pub editor_preferences: EditorPreferences,
    pub tool_state: EditorToolState,
    pub prefs: CaptureRuntimePrefs,
    pub snap_hit_provider: Option<SnapHitFn>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlineStage {
    Default,
    Record,
    Longshot,
}

#[derive(Clone)]
struct MonitorSpace {
    background: Option<Arc<RgbaImage>>,
    /// Bounds in shared virtual space (physical px when `use_physical`, else logical px).
    vx: f32,
    vy: f32,
    vw: f32,
    vh: f32,
    logical_x: i32,
    logical_y: i32,
    logical_w: f32,
    logical_h: f32,
    /// Exact GPUI `window.scale_factor()` recorded on render when `use_physical` is true,
    /// or compositor scale when running live transparent selection without a screenshot.
    display_scale: Option<f32>,
}

impl MonitorSpace {
    fn from_overlay(monitor: &CaptureMonitorOverlay, use_physical: bool) -> Self {
        let logical_w = monitor.logical_width.max(1.0);
        let logical_h = monitor.logical_height.max(1.0);
        let (vx, vy, vw, vh) =
            if use_physical && let Some((px, py, pw, ph)) = monitor.physical_bounds {
                (px as f32, py as f32, pw.max(1) as f32, ph.max(1) as f32)
            } else {
                (
                    monitor.monitor_x as f32,
                    monitor.monitor_y as f32,
                    logical_w,
                    logical_h,
                )
            };
        let display_scale = monitor.background.is_none().then(|| {
            if monitor.display_scale.is_finite() && monitor.display_scale > 0.0 {
                monitor.display_scale
            } else {
                1.0
            }
        });
        Self {
            background: monitor.background.clone(),
            vx,
            vy,
            vw,
            vh,
            logical_x: monitor.monitor_x,
            logical_y: monitor.monitor_y,
            logical_w,
            logical_h,
            display_scale,
        }
    }

    fn bounds(&self) -> SelectionRect {
        SelectionRect {
            x: self.vx,
            y: self.vy,
            w: self.vw,
            h: self.vh,
        }
    }

    fn local_to_virtual_scale(&self, use_physical: bool) -> (f32, f32) {
        if use_physical {
            if let Some(s) = self.display_scale {
                (s, s)
            } else {
                (
                    self.vw / self.logical_w.max(1.0),
                    self.vh / self.logical_h.max(1.0),
                )
            }
        } else {
            (1.0, 1.0)
        }
    }

    fn bg_scale_xy(&self) -> (f32, f32) {
        if let Some(bg) = &self.background {
            (
                bg.width() as f32 / self.vw.max(1.0),
                bg.height() as f32 / self.vh.max(1.0),
            )
        } else {
            let s = self.display_scale.unwrap_or(1.0).max(0.25);
            (s, s)
        }
    }

    fn local_to_virtual_point(&self, p: Point<f32>, use_physical: bool) -> Point<f32> {
        let (sx, sy) = self.local_to_virtual_scale(use_physical);
        Point::new(self.vx + p.x * sx, self.vy + p.y * sy)
    }

    fn virtual_to_local_point(&self, p: Point<f32>, use_physical: bool) -> Point<f32> {
        let (sx, sy) = self.local_to_virtual_scale(use_physical);
        Point::new(
            (p.x - self.vx) / sx.max(0.01),
            (p.y - self.vy) / sy.max(0.01),
        )
    }

    fn virtual_to_local_rect(&self, r: SelectionRect, use_physical: bool) -> SelectionRect {
        let (sx, sy) = self.local_to_virtual_scale(use_physical);
        SelectionRect {
            x: (r.x - self.vx) / sx.max(0.01),
            y: (r.y - self.vy) / sy.max(0.01),
            w: r.w / sx.max(0.01),
            h: r.h / sy.max(0.01),
        }
    }

    fn local_to_virtual_rect(&self, r: SelectionRect, use_physical: bool) -> SelectionRect {
        let (sx, sy) = self.local_to_virtual_scale(use_physical);
        SelectionRect {
            x: self.vx + r.x * sx,
            y: self.vy + r.y * sy,
            w: r.w * sx,
            h: r.h * sy,
        }
    }

    fn contains_point(&self, p: Point<f32>) -> bool {
        p.x >= self.vx && p.x < self.vx + self.vw && p.y >= self.vy && p.y < self.vy + self.vh
    }
}

fn union_monitor_bounds(monitors: &[MonitorSpace]) -> SelectionRect {
    let Some(first) = monitors.first() else {
        return SelectionRect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        };
    };
    let mut min_x = first.vx;
    let mut min_y = first.vy;
    let mut max_x = first.vx + first.vw;
    let mut max_y = first.vy + first.vh;
    for m in &monitors[1..] {
        min_x = min_x.min(m.vx);
        min_y = min_y.min(m.vy);
        max_x = max_x.max(m.vx + m.vw);
        max_y = max_y.max(m.vy + m.vh);
    }
    SelectionRect {
        x: min_x,
        y: min_y,
        w: (max_x - min_x).max(1.0),
        h: (max_y - min_y).max(1.0),
    }
}

fn find_monitor_containing_point(monitors: &[MonitorSpace], p: Point<f32>) -> Option<usize> {
    monitors.iter().position(|m| m.contains_point(p))
}

fn find_nearest_monitor_to_point(monitors: &[MonitorSpace], p: Point<f32>) -> Option<usize> {
    find_monitor_containing_point(monitors, p).or_else(|| {
        monitors
            .iter()
            .enumerate()
            .map(|(idx, m)| {
                let cx = p.x.clamp(m.vx, m.vx + m.vw);
                let cy = p.y.clamp(m.vy, m.vy + m.vh);
                let dx = p.x - cx;
                let dy = p.y - cy;
                (dx * dx + dy * dy, idx)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, idx)| idx)
    })
}

fn virtual_selection_pixel_size(
    monitors: &[MonitorSpace],
    use_physical: bool,
    v_sel: SelectionRect,
) -> (u32, u32) {
    let (out_sx, out_sy) = virtual_output_scale(monitors, use_physical, v_sel);
    let x0 = (v_sel.x * out_sx).round();
    let y0 = (v_sel.y * out_sy).round();
    let x1 = (v_sel.right() * out_sx).round().max(x0 + 1.0);
    let y1 = (v_sel.bottom() * out_sy).round().max(y0 + 1.0);
    ((x1 - x0) as u32, (y1 - y0) as u32)
}

fn virtual_output_scale(
    monitors: &[MonitorSpace],
    use_physical: bool,
    v_sel: SelectionRect,
) -> (f32, f32) {
    if use_physical {
        return (1.0, 1.0);
    }
    let mut max_sx = 0.0f32;
    let mut max_sy = 0.0f32;
    for m in monitors {
        if v_sel.intersect(m.bounds()).is_some() {
            let (sx, sy) = m.bg_scale_xy();
            max_sx = max_sx.max(sx);
            max_sy = max_sy.max(sy);
        }
    }
    if max_sx > 0.0 && max_sy > 0.0 {
        (max_sx, max_sy)
    } else {
        (1.0, 1.0)
    }
}

fn virtual_rect_spans_multiple_monitors(monitors: &[MonitorSpace], v_sel: SelectionRect) -> bool {
    monitors
        .iter()
        .filter(|m| v_sel.intersect(m.bounds()).is_some())
        .count()
        > 1
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ActiveDrag {
    mode: DragMode,
    bounds: SelectionRect,
    origin_monitor: usize,
}

struct SharedCaptureSession {
    outcome: Option<CaptureOutcome>,
    final_tool_state: EditorToolState,
    final_prefs: CaptureRuntimePrefs,
    monitors: Vec<MonitorSpace>,
    use_physical: bool,
    virtual_bounds: SelectionRect,
    selection: Option<SelectionRect>,
    owner_monitor: Option<usize>,
    drag: Option<ActiveDrag>,
    drag_monitor: Option<usize>,
    drag_cursor: Option<Point<f32>>,
    owner_annotations: Option<(usize, Vec<Annotation>)>,
    beautify_preset: Option<BeautifyPreset>,
    active_hover_monitor: Option<usize>,
    windows: Vec<gpui::AnyWindowHandle>,
    finished: bool,
}

impl SharedCaptureSession {
    fn new(
        initial_tool_state: EditorToolState,
        initial_prefs: CaptureRuntimePrefs,
        initial_monitor_index: usize,
        monitors: Vec<MonitorSpace>,
        use_physical: bool,
    ) -> Self {
        let virtual_bounds = union_monitor_bounds(&monitors);
        Self {
            outcome: None,
            final_tool_state: initial_tool_state,
            final_prefs: initial_prefs,
            monitors,
            use_physical,
            virtual_bounds,
            selection: None,
            owner_monitor: None,
            drag: None,
            drag_monitor: None,
            drag_cursor: None,
            owner_annotations: None,
            beautify_preset: None,
            active_hover_monitor: Some(initial_monitor_index),
            windows: Vec::new(),
            finished: false,
        }
    }

    fn has_owner_annotations(&self) -> bool {
        self.owner_annotations
            .as_ref()
            .is_some_and(|(_, anns)| !anns.is_empty())
    }

    fn is_other_dragging(&self, monitor_index: usize) -> bool {
        self.drag_monitor.is_some_and(|idx| idx != monitor_index)
    }

    fn is_other_locked(&self, monitor_index: usize) -> bool {
        self.is_other_dragging(monitor_index)
            || (self.selection.is_some()
                && self.owner_monitor.is_some_and(|idx| idx != monitor_index))
    }

    fn claim_hover(&mut self, monitor_index: usize) -> bool {
        if self.is_other_locked(monitor_index) {
            return false;
        }
        if self.active_hover_monitor != Some(monitor_index) {
            self.active_hover_monitor = Some(monitor_index);
            true
        } else {
            false
        }
    }

    fn toolbar_monitor_index_for(&self, v_sel: SelectionRect) -> Option<usize> {
        if self.has_owner_annotations() || self.beautify_preset.is_some() {
            return self.owner_monitor;
        }
        let br = Point::new(
            (v_sel.right() - 0.5).max(v_sel.x),
            (v_sel.bottom() - 0.5).max(v_sel.y),
        );
        find_monitor_containing_point(&self.monitors, br)
            .or_else(|| find_nearest_monitor_to_point(&self.monitors, br))
            .or(self.owner_monitor)
            .or_else(|| (!self.monitors.is_empty()).then_some(0))
    }

    fn badge_monitor_index_for(&self, v_sel: SelectionRect) -> Option<usize> {
        let tl = Point::new(v_sel.x, v_sel.y);
        find_monitor_containing_point(&self.monitors, tl)
            .or_else(|| find_nearest_monitor_to_point(&self.monitors, tl))
            .or(self.owner_monitor)
            .or_else(|| (!self.monitors.is_empty()).then_some(0))
    }

    fn drag_cursor_on_monitor(&self, monitor_index: usize) -> Option<Point<f32>> {
        let p_v = self.drag_cursor?;
        let target = find_nearest_monitor_to_point(&self.monitors, p_v)?;
        (target == monitor_index)
            .then(|| self.monitors[monitor_index].virtual_to_local_point(p_v, self.use_physical))
    }

    fn is_active_screen(
        &self,
        monitor_index: usize,
        has_local_selection: bool,
        pointer_hovered: bool,
        is_initial_and_focused: bool,
    ) -> bool {
        if has_local_selection {
            return true;
        }
        if let Some(locked) = self.drag_monitor.or(self.owner_monitor) {
            return locked == monitor_index;
        }
        if let Some(hovered) = self.active_hover_monitor {
            return hovered == monitor_index;
        }
        pointer_hovered || is_initial_and_focused
    }
}

pub fn run_capture_overlay(
    options: CaptureOverlayOptions,
) -> Result<(Option<CaptureOutcome>, EditorToolState, CaptureRuntimePrefs)> {
    if options.monitors.is_empty() {
        return Ok((None, options.tool_state, options.prefs));
    }

    let fallback_tool_state = options.tool_state.clone();
    let fallback_prefs = options.prefs.clone();
    let initial_idx = options
        .monitors
        .iter()
        .position(|m| m.name == options.initial_monitor)
        .unwrap_or(0);
    let session_slot: Arc<Mutex<Option<Arc<Mutex<SharedCaptureSession>>>>> =
        Arc::new(Mutex::new(None));
    let session_slot_ref = session_slot.clone();

    let app = Application::new().with_assets(EditorAssets);
    app.run(move |cx| {
        let displays = cx.displays();
        let monitor_count = options.monitors.len();
        let mut launch_specs: Vec<(CaptureMonitorOverlay, Option<gpui::DisplayId>, bool)> = options
            .monitors
            .into_iter()
            .enumerate()
            .filter_map(|(idx, mon)| {
                let is_initial = idx == initial_idx;
                let display_id = slate_ui::window_ext::resolve_display_id(
                    &displays,
                    &mon.name,
                    Some((
                        mon.monitor_x as f32,
                        mon.monitor_y as f32,
                        mon.logical_width,
                        mon.logical_height,
                    )),
                );
                // Avoid stacking an unbound fullscreen window over the initial monitor
                // if the backend cannot resolve per-output display handles.
                if monitor_count > 1 && !is_initial && display_id.is_none() {
                    return None;
                }
                Some((mon, display_id, is_initial))
            })
            .collect();

        // Open non-initial monitors first so the initial monitor receives keyboard focus last.
        launch_specs.sort_by_key(|(_, _, is_initial)| *is_initial);

        // Use Win32 physical virtual-screen coordinates when all outputs report them so
        // mixed-DPI monitors tile seamlessly without rounding overlap.
        let use_physical = !launch_specs.is_empty()
            && launch_specs
                .iter()
                .all(|(mon, _, _)| mon.physical_bounds.is_some());
        let monitor_spaces: Vec<MonitorSpace> = launch_specs
            .iter()
            .map(|(mon, _, _)| MonitorSpace::from_overlay(mon, use_physical))
            .collect();
        let launched_initial_idx = launch_specs
            .iter()
            .position(|(_, _, is_initial)| *is_initial)
            .unwrap_or(0);
        let session = Arc::new(Mutex::new(SharedCaptureSession::new(
            options.tool_state.clone(),
            options.prefs.clone(),
            launched_initial_idx,
            monitor_spaces,
            use_physical,
        )));
        if let Ok(mut slot) = session_slot.lock() {
            *slot = Some(session.clone());
        }

        let session_for_close = session.clone();
        cx.on_window_closed(move |cx| {
            let remaining: Vec<gpui::AnyWindowHandle> = {
                let Ok(mut guard) = session_for_close.lock() else {
                    return;
                };
                if guard.finished {
                    return;
                }
                guard.finished = true;
                std::mem::take(&mut guard.windows)
            };
            for handle in remaining {
                let _ = handle.update(cx, |_, win, _| win.remove_window());
            }
            cx.quit();
        })
        .detach();

        for (monitor_index, (monitor, display_id, is_initial)) in
            launch_specs.into_iter().enumerate()
        {
            let w = monitor.logical_width.max(320.0);
            let h = monitor.logical_height.max(240.0);
            let bounds = display_id
                .and_then(|id| displays.iter().find(|d| d.id() == id))
                .map(|d| d.bounds())
                .unwrap_or_else(|| Bounds::new(gpui::point(px(0.0), px(0.0)), size(px(w), px(h))));
            let mode = options.mode.clone();
            let external_tools = options.external_tools.clone();
            let qr_available = options.qr_available;
            let ocr_available = options.ocr_available;
            let editor_preferences = options.editor_preferences.clone();
            let tool_state = options.tool_state.clone();
            let prefs = options.prefs.clone();
            let snap_hit_provider = options.snap_hit_provider.clone();
            let physical_bounds = monitor.physical_bounds;
            let session_for_view = session.clone();

            let (kind, show) = if cfg!(target_os = "windows") {
                // On Windows, keep `WindowBounds::Fullscreen` so GPUI's `WM_NCCALCSIZE` sees
                // `is_fullscreen() == true` and applies zero frame insets (exact 1:1 client rect),
                // while opening hidden (`show: false`, `PopUp`) + cloaked so the fullscreen
                // transition and Frame 1 draw happen off-screen before revealing in one VSync.
                (WindowKind::PopUp, false)
            } else {
                (WindowKind::Normal, true)
            };

            let window_background = if monitor.background.is_some() {
                WindowBackgroundAppearance::Opaque
            } else {
                WindowBackgroundAppearance::Transparent
            };
            if let Ok(handle) = cx.open_window(
                WindowOptions {
                    display_id,
                    window_bounds: Some(WindowBounds::Fullscreen(bounds)),
                    window_min_size: Some(size(px(w), px(h))),
                    app_id: Some(slate_core::paths::APP_ID_CAPTURE.into()),
                    window_background,
                    window_decorations: Some(WindowDecorations::Client),
                    kind,
                    is_resizable: false,
                    focus: is_initial,
                    show,
                    layer_shell: Some(LayerShellOptions {
                        namespace: slate_core::paths::LAYER_CAPTURE.into(),
                        layer: LayerShellLayer::Overlay,
                        anchor: LayerShellAnchor::all(),
                        margin: (0, 0, 0, 0),
                        exclusive_zone: -1,
                        keyboard_interactivity: if is_initial {
                            LayerShellKeyboardInteractivity::Exclusive
                        } else {
                            LayerShellKeyboardInteractivity::OnDemand
                        },
                    }),
                    ..Default::default()
                },
                |window, cx| {
                    slate_ui::window_ext::configure_capture_overlay(window);
                    cx.new(|cx| {
                        CaptureOverlayView::new(
                            cx,
                            monitor_index,
                            is_initial,
                            mode,
                            monitor,
                            external_tools,
                            qr_available,
                            ocr_available,
                            editor_preferences,
                            tool_state,
                            prefs,
                            snap_hit_provider,
                            session_for_view,
                        )
                    })
                },
            ) {
                #[cfg(target_os = "windows")]
                {
                    fn schedule_reveal_after_fullscreen(
                        window: &mut Window,
                        physical_bounds: Option<(i32, i32, i32, i32)>,
                        revealed: Arc<std::sync::atomic::AtomicBool>,
                        remaining_polls: u8,
                    ) {
                        window.on_next_frame(move |window, _| {
                            if revealed.load(std::sync::atomic::Ordering::SeqCst) {
                                return;
                            }
                            if window.is_fullscreen() || remaining_polls == 0 {
                                // Wait one extra frame so the full-size `is_fullscreen` scene is
                                // drawn and presented before uncloaking.
                                let r = revealed.clone();
                                window.on_next_frame(move |window, _| {
                                    if !r.swap(true, std::sync::atomic::Ordering::SeqCst) {
                                        slate_ui::window_ext::reveal_capture_overlay(
                                            window,
                                            physical_bounds,
                                        );
                                    }
                                });
                                window.refresh();
                            } else {
                                schedule_reveal_after_fullscreen(
                                    window,
                                    physical_bounds,
                                    revealed,
                                    remaining_polls - 1,
                                );
                                window.refresh();
                            }
                        });
                        window.refresh();
                    }

                    let revealed = Arc::new(std::sync::atomic::AtomicBool::new(false));
                    let revealed_frame = revealed.clone();
                    let revealed_fallback = revealed.clone();
                    let _ = handle.update(cx, |_, window, cx| {
                        if is_initial {
                            // `activate_window()` consumes `initial_placement` (Fullscreen) and
                            // enters fullscreen + foreground focus while the window stays cloaked.
                            window.activate_window();
                        } else {
                            slate_ui::window_ext::position_capture_overlay_cloaked(
                                window,
                                physical_bounds,
                            );
                            window.toggle_fullscreen();
                        }
                        schedule_reveal_after_fullscreen(
                            window,
                            physical_bounds,
                            revealed_frame,
                            8,
                        );
                        let handle_for_timer = handle;
                        cx.spawn(async move |_this, cx| {
                            cx.background_executor()
                                .timer(Duration::from_millis(200))
                                .await;
                            if !revealed_fallback.swap(true, std::sync::atomic::Ordering::SeqCst) {
                                let _ = handle_for_timer.update(cx, |_, window, _| {
                                    slate_ui::window_ext::reveal_capture_overlay(
                                        window,
                                        physical_bounds,
                                    );
                                });
                            }
                        })
                        .detach();
                    });
                }
                #[cfg(not(target_os = "windows"))]
                let _ = physical_bounds;
                if let Ok(mut guard) = session.lock() {
                    guard.windows.push(handle.into());
                }
            }
        }
        cx.activate(true);
    });

    let (result, updated_state, updated_prefs) = session_slot_ref
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
        .and_then(|session_ref| {
            session_ref.lock().ok().map(|mut guard| {
                (
                    guard.outcome.take(),
                    guard.final_tool_state.clone(),
                    guard.final_prefs.clone(),
                )
            })
        })
        .unwrap_or((None, fallback_tool_state, fallback_prefs));
    Ok((result, updated_state, updated_prefs))
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct SelectionRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl SelectionRect {
    fn from_points_in_bounds(a: Point<f32>, b: Point<f32>, bounds: SelectionRect) -> Self {
        let min_x = bounds.x;
        let min_y = bounds.y;
        let max_x = bounds.right();
        let max_y = bounds.bottom();
        let x0 = a.x.min(b.x).clamp(min_x, max_x);
        let y0 = a.y.min(b.y).clamp(min_y, max_y);
        let x1 = a.x.max(b.x).clamp(min_x, max_x);
        let y1 = a.y.max(b.y).clamp(min_y, max_y);
        Self {
            x: x0,
            y: y0,
            w: (x1 - x0).max(0.0),
            h: (y1 - y0).max(0.0),
        }
    }

    fn right(self) -> f32 {
        self.x + self.w
    }

    fn bottom(self) -> f32 {
        self.y + self.h
    }

    fn clamped_in_bounds(self, bounds: SelectionRect) -> Self {
        let w = self.w.clamp(4.0, bounds.w.max(4.0));
        let h = self.h.clamp(4.0, bounds.h.max(4.0));
        let x = self.x.clamp(bounds.x, (bounds.right() - w).max(bounds.x));
        let y = self.y.clamp(bounds.y, (bounds.bottom() - h).max(bounds.y));
        Self { x, y, w, h }
    }

    fn intersect(self, other: SelectionRect) -> Option<SelectionRect> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        (x1 > x0 && y1 > y0).then_some(Self {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        })
    }

    fn contained_in(self, bounds: SelectionRect) -> bool {
        self.x >= bounds.x - 0.5
            && self.y >= bounds.y - 0.5
            && self.right() <= bounds.right() + 0.5
            && self.bottom() <= bounds.bottom() + 0.5
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum DragMode {
    Creating { origin_x: f32, origin_y: f32 },
    Moving { offset_x: f32, offset_y: f32 },
    ResizeN,
    ResizeS,
    ResizeW,
    ResizeE,
    ResizeNW,
    ResizeNE,
    ResizeSW,
    ResizeSE,
}

fn apply_drag_mode(
    mode: DragMode,
    current: Option<SelectionRect>,
    p_v: Point<f32>,
    bounds: SelectionRect,
) -> Option<SelectionRect> {
    match mode {
        DragMode::Creating { origin_x, origin_y } => Some(SelectionRect::from_points_in_bounds(
            Point::new(origin_x, origin_y),
            p_v,
            bounds,
        )),
        DragMode::Moving { offset_x, offset_y } => current.map(|mut sel| {
            sel.x = p_v.x - offset_x;
            sel.y = p_v.y - offset_y;
            sel.clamped_in_bounds(bounds)
        }),
        resize => current.map(|sel| {
            let mut x0 = sel.x;
            let mut y0 = sel.y;
            let mut x1 = sel.right();
            let mut y1 = sel.bottom();
            let px_c = p_v.x.clamp(bounds.x, bounds.right());
            let py_c = p_v.y.clamp(bounds.y, bounds.bottom());
            match resize {
                DragMode::ResizeN => y0 = py_c,
                DragMode::ResizeS => y1 = py_c,
                DragMode::ResizeW => x0 = px_c,
                DragMode::ResizeE => x1 = px_c,
                DragMode::ResizeNW => {
                    x0 = px_c;
                    y0 = py_c;
                }
                DragMode::ResizeNE => {
                    x1 = px_c;
                    y0 = py_c;
                }
                DragMode::ResizeSW => {
                    x0 = px_c;
                    y1 = py_c;
                }
                DragMode::ResizeSE => {
                    x1 = px_c;
                    y1 = py_c;
                }
                _ => {}
            }
            SelectionRect::from_points_in_bounds(Point::new(x0, y0), Point::new(x1, y1), bounds)
        }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HandleHit {
    NW,
    NE,
    SW,
    SE,
    N,
    S,
    W,
    E,
    Inside,
    Outside,
}

fn hit_test_selection(rect: SelectionRect, p: Point<f32>) -> HandleHit {
    const EDGE: f32 = 9.0;
    let near_l = (p.x - rect.x).abs() <= EDGE;
    let near_r = (p.x - rect.right()).abs() <= EDGE;
    let near_t = (p.y - rect.y).abs() <= EDGE;
    let near_b = (p.y - rect.bottom()).abs() <= EDGE;
    let in_x = p.x >= rect.x - EDGE && p.x <= rect.right() + EDGE;
    let in_y = p.y >= rect.y - EDGE && p.y <= rect.bottom() + EDGE;

    if near_l && near_t {
        return HandleHit::NW;
    }
    if near_r && near_t {
        return HandleHit::NE;
    }
    if near_l && near_b {
        return HandleHit::SW;
    }
    if near_r && near_b {
        return HandleHit::SE;
    }
    if near_t && in_x {
        return HandleHit::N;
    }
    if near_b && in_x {
        return HandleHit::S;
    }
    if near_l && in_y {
        return HandleHit::W;
    }
    if near_r && in_y {
        return HandleHit::E;
    }
    if p.x >= rect.x && p.x <= rect.right() && p.y >= rect.y && p.y <= rect.bottom() {
        HandleHit::Inside
    } else {
        HandleHit::Outside
    }
}

fn crop_rect_in_pixels(
    background: &RgbaImage,
    rect: SelectionRect,
    logical_w: f32,
    logical_h: f32,
) -> (u32, u32, u32, u32) {
    let bg_w = background.width().max(1);
    let bg_h = background.height().max(1);
    let scale_x = bg_w as f32 / logical_w.max(1.0);
    let scale_y = bg_h as f32 / logical_h.max(1.0);

    let px_x = (rect.x * scale_x).round().clamp(0.0, (bg_w - 1) as f32) as u32;
    let px_y = (rect.y * scale_y).round().clamp(0.0, (bg_h - 1) as f32) as u32;
    let px_x1 = ((rect.x + rect.w) * scale_x)
        .round()
        .clamp((px_x + 1) as f32, bg_w as f32) as u32;
    let px_y1 = ((rect.y + rect.h) * scale_y)
        .round()
        .clamp((px_y + 1) as f32, bg_h as f32) as u32;
    (px_x, px_y, px_x1 - px_x, px_y1 - px_y)
}

fn compose_virtual_selection(
    monitors: &[MonitorSpace],
    use_physical: bool,
    v_sel: SelectionRect,
    owner_annotations: Option<(usize, &[Annotation])>,
) -> RgbaImage {
    let (out_sx, out_sy) = virtual_output_scale(monitors, use_physical, v_sel);
    let out_x0 = (v_sel.x * out_sx).round();
    let out_y0 = (v_sel.y * out_sy).round();
    let out_x1 = (v_sel.right() * out_sx).round().max(out_x0 + 1.0);
    let out_y1 = (v_sel.bottom() * out_sy).round().max(out_y0 + 1.0);
    let out_w = (out_x1 - out_x0) as u32;
    let out_h = (out_y1 - out_y0) as u32;

    let mut canvas = RgbaImage::from_pixel(out_w, out_h, image::Rgba([0, 0, 0, 255]));
    for m in monitors {
        let Some(inter) = v_sel.intersect(m.bounds()) else {
            continue;
        };
        let ix0 = (inter.x * out_sx).round();
        let iy0 = (inter.y * out_sy).round();
        let ix1 = (inter.right() * out_sx).round();
        let iy1 = (inter.bottom() * out_sy).round();
        let dst_x = (ix0 - out_x0).max(0.0) as u32;
        let dst_y = (iy0 - out_y0).max(0.0) as u32;
        let dst_w = (ix1 - ix0).max(0.0) as u32;
        let dst_h = (iy1 - iy0).max(0.0) as u32;
        let dst_w = dst_w.min(out_w.saturating_sub(dst_x));
        let dst_h = dst_h.min(out_h.saturating_sub(dst_y));
        if dst_w == 0 || dst_h == 0 {
            continue;
        }
        let Some(bg) = &m.background else {
            continue;
        };
        let (m_sx, m_sy) = m.bg_scale_xy();
        let bg_w = bg.width().max(1);
        let bg_h = bg.height().max(1);
        let src_x = ((inter.x - m.vx) * m_sx)
            .round()
            .clamp(0.0, (bg_w - 1) as f32) as u32;
        let src_y = ((inter.y - m.vy) * m_sy)
            .round()
            .clamp(0.0, (bg_h - 1) as f32) as u32;
        let src_x1 = ((inter.right() - m.vx) * m_sx)
            .round()
            .clamp((src_x + 1) as f32, bg_w as f32) as u32;
        let src_y1 = ((inter.bottom() - m.vy) * m_sy)
            .round()
            .clamp((src_y + 1) as f32, bg_h as f32) as u32;
        let cropped = imageops::crop_imm(bg.as_ref(), src_x, src_y, src_x1 - src_x, src_y1 - src_y)
            .to_image();
        // Copy 1:1 without resampling whenever monitor density matches the output canvas.
        if cropped.width() == dst_w && cropped.height() == dst_h {
            imageops::replace(&mut canvas, &cropped, dst_x as i64, dst_y as i64);
        } else {
            let resized = imageops::resize(&cropped, dst_w, dst_h, imageops::FilterType::Triangle);
            imageops::replace(&mut canvas, &resized, dst_x as i64, dst_y as i64);
        }
    }

    if let Some((owner_idx, annotations)) = owner_annotations
        && !annotations.is_empty()
        && let Some(owner) = monitors.get(owner_idx)
    {
        let (owner_sx, owner_sy) = owner.bg_scale_xy();
        if (owner_sx - out_sx).abs() < 0.01 && (owner_sy - out_sy).abs() < 0.01 {
            let dx = owner.vx * out_sx - out_x0;
            let dy = owner.vy * out_sy - out_y0;
            let translated: Vec<Annotation> = annotations
                .iter()
                .map(|ann| ann.translated(dx, dy))
                .collect();
            let base = Arc::new(canvas);
            return render_composed_image(&base, &translated);
        }
    }
    canvas
}

fn virtual_to_global_rect(
    v_sel: SelectionRect,
    monitors: &[MonitorSpace],
    use_physical: bool,
) -> GlobalRect {
    if !use_physical {
        return to_global_rect(v_sel, 0, 0);
    }
    let center = Point::new(v_sel.x + v_sel.w * 0.5, v_sel.y + v_sel.h * 0.5);
    let Some(idx) = find_nearest_monitor_to_point(monitors, center) else {
        return to_global_rect(v_sel, 0, 0);
    };
    let mon = &monitors[idx];
    let (sx, sy) = mon.local_to_virtual_scale(true);
    GlobalRect {
        x: mon.logical_x + ((v_sel.x - mon.vx) / sx.max(0.01)).round() as i32,
        y: mon.logical_y + ((v_sel.y - mon.vy) / sy.max(0.01)).round() as i32,
        w: (v_sel.w / sx.max(0.01)).round().max(1.0) as i32,
        h: (v_sel.h / sy.max(0.01)).round().max(1.0) as i32,
    }
}

#[cfg(test)]
fn compose_cropped_selection(
    background: &RgbaImage,
    rect: SelectionRect,
    logical_w: f32,
    logical_h: f32,
    annotations: &[Annotation],
) -> RgbaImage {
    let (px_x, px_y, clamped_w, clamped_h) =
        crop_rect_in_pixels(background, rect, logical_w, logical_h);
    let cropped = imageops::crop_imm(background, px_x, px_y, clamped_w, clamped_h).to_image();
    if annotations.is_empty() {
        return cropped;
    }
    let translated: Vec<Annotation> = annotations
        .iter()
        .map(|ann| ann.translated(-(px_x as f32), -(px_y as f32)))
        .collect();
    let base = Arc::new(cropped);
    render_composed_image(&base, &translated)
}

fn to_global_rect(rect: SelectionRect, monitor_x: i32, monitor_y: i32) -> GlobalRect {
    GlobalRect {
        x: monitor_x + rect.x.round() as i32,
        y: monitor_y + rect.y.round() as i32,
        w: rect.w.round().max(1.0) as i32,
        h: rect.h.round().max(1.0) as i32,
    }
}

struct CaptureOverlayView {
    focus_handle: FocusHandle,
    monitor_index: usize,
    monitor_name: String,
    is_initial_monitor: bool,
    session: Arc<Mutex<SharedCaptureSession>>,
    mode: CaptureMode,
    background: Option<Arc<RgbaImage>>,
    render_bg: Option<Arc<RenderImage>>,
    fallback_scale: f32,
    logical_w: f32,
    logical_h: f32,
    window_candidates: Vec<WindowCandidate>,
    snap_hit_provider: Option<SnapHitFn>,
    snap_elements: Vec<WindowCandidate>,
    snap_elements_win: Option<usize>,
    snap_inflight: bool,
    snap_pending: Option<(f32, f32, u64)>,
    snap_seq: u64,
    snap_last_query: Option<(f32, f32)>,
    snap_depth: usize,
    snap_anchor: Option<(f32, f32)>,
    external_tools: Vec<String>,
    qr_available: bool,
    ocr_available: bool,
    color_format: ColorFormat,

    cursor: Point<f32>,
    has_cursor: bool,
    last_hover_hit: Option<HandleHit>,

    // Inline Snipaste-style annotation engine (coordinates live in background image pixels)
    theme: StudioTheme,
    tool_state: EditorToolState,
    prefs: CaptureRuntimePrefs,
    inline_stage: InlineStage,
    annotations: Vec<Annotation>,
    undo_stack: Vec<Vec<Annotation>>,
    redo_stack: Vec<Vec<Annotation>>,
    current_drawing: Option<Annotation>,
    active_tool: Option<ToolKind>,
    tool_groups: ToolGroupState,
    selected_annotation: Option<usize>,
    dragging_handle: Option<AnnotationHandle>,
    dragging_annotation: Option<Point<f32>>,
    hover_annotation_index: Option<usize>,
    hover_handle: Option<AnnotationHandle>,
    drag_annotation_snapshot_taken: bool,
    last_nudge_at: Option<(usize, Instant)>,
    editing_text_index: Option<usize>,
    beautify_preset: Option<BeautifyPreset>,
    current_color: [u8; 4],
    stroke_width: f32,
    marker_straight_mode: bool,
    auto_deactivate_tool_after_draw: bool,

    text_editor: Entity<TextEditor>,
    is_text_typing: bool,
    text_origin_px: Point<f32>,

    // Selection-local compositing cache for fast live preview without re-uploading full screen
    cached_crop_rect: Option<(u32, u32, u32, u32)>,
    cached_crop_base: Option<Arc<RgbaImage>>,
    committed_sel_pixmap: Option<Pixmap>,
    selection_preview: Option<Arc<RenderImage>>,
    committed_dirty: bool,
    preview_dirty: bool,
}

impl Focusable for CaptureOverlayView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl CaptureOverlayView {
    #[allow(clippy::too_many_arguments)]
    fn new(
        cx: &mut Context<Self>,
        monitor_index: usize,
        is_initial_monitor: bool,
        mode: CaptureMode,
        monitor: CaptureMonitorOverlay,
        external_tools: Vec<String>,
        qr_available: bool,
        ocr_available: bool,
        editor_preferences: EditorPreferences,
        tool_state: EditorToolState,
        prefs: CaptureRuntimePrefs,
        snap_hit_provider: Option<SnapHitFn>,
        session: Arc<Mutex<SharedCaptureSession>>,
    ) -> Self {
        let render_bg = monitor.background.as_deref().map(rgba_to_render_image);
        let fallback_scale = if monitor.display_scale.is_finite() && monitor.display_scale > 0.0 {
            monitor.display_scale
        } else {
            1.0
        };

        let default_tool = ToolKind::from_config_value(&editor_preferences.active_tool)
            .unwrap_or(ToolKind::Rectangle);
        let tool_groups = ToolGroupState::from_default_tool(default_tool);
        let (initial_width, initial_color) = resolve_tool_defaults(default_tool, &tool_state);
        let marker_straight_mode = editor_preferences.marker_pen_straight_mode;
        let auto_deactivate_tool_after_draw = editor_preferences.auto_deactivate_tool_after_draw;

        let theme = StudioTheme::detect_with_ui_scale();
        let text_editor = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.apply_theme(&theme);
            ed
        });
        cx.subscribe(
            &text_editor,
            |this: &mut CaptureOverlayView, _, event: &TextEditorEvent, cx| match event {
                TextEditorEvent::Commit => this.commit_text(cx),
                TextEditorEvent::Cancel => this.cancel_text(cx),
                TextEditorEvent::Changed => {}
            },
        )
        .detach();

        Self {
            focus_handle: cx.focus_handle(),
            monitor_index,
            monitor_name: monitor.name,
            is_initial_monitor,
            session,
            mode,
            background: monitor.background,
            render_bg,
            fallback_scale,
            logical_w: monitor.logical_width.max(1.0),
            logical_h: monitor.logical_height.max(1.0),
            window_candidates: monitor.window_candidates,
            snap_hit_provider,
            snap_elements: Vec::new(),
            snap_elements_win: None,
            snap_inflight: false,
            snap_pending: None,
            snap_seq: 0,
            snap_last_query: None,
            snap_depth: 0,
            snap_anchor: None,
            external_tools,
            qr_available,
            ocr_available,
            color_format: ColorFormat::Hex,
            cursor: Point::new(monitor.logical_width * 0.5, monitor.logical_height * 0.5),
            has_cursor: false,
            last_hover_hit: None,

            theme,
            tool_state,
            prefs,
            inline_stage: InlineStage::Default,
            annotations: Vec::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            current_drawing: None,
            active_tool: None,
            tool_groups,
            selected_annotation: None,
            dragging_handle: None,
            dragging_annotation: None,
            hover_annotation_index: None,
            hover_handle: None,
            drag_annotation_snapshot_taken: false,
            last_nudge_at: None,
            editing_text_index: None,
            beautify_preset: None,
            current_color: initial_color,
            stroke_width: initial_width,
            marker_straight_mode,
            auto_deactivate_tool_after_draw,

            text_editor,
            is_text_typing: false,
            text_origin_px: Point::new(0.0, 0.0),

            cached_crop_rect: None,
            cached_crop_base: None,
            committed_sel_pixmap: None,
            selection_preview: None,
            committed_dirty: false,
            preview_dirty: false,
        }
    }

    fn scale_xy(&self) -> (f32, f32) {
        if let Some(bg) = &self.background {
            (
                bg.width() as f32 / self.logical_w.max(1.0),
                bg.height() as f32 / self.logical_h.max(1.0),
            )
        } else {
            (self.fallback_scale, self.fallback_scale)
        }
    }

    fn logical_to_bg_px(&self, p: Point<f32>) -> Point<f32> {
        let (sx, sy) = self.scale_xy();
        Point::new(p.x * sx, p.y * sy)
    }

    fn bg_px_to_logical(&self, p: Point<f32>) -> Point<f32> {
        let (sx, sy) = self.scale_xy();
        Point::new(p.x / sx.max(0.01), p.y / sy.max(0.01))
    }

    fn effective_stage(&self) -> InlineStage {
        match self.mode {
            CaptureMode::Record => InlineStage::Record,
            CaptureMode::Longshot => InlineStage::Longshot,
            CaptureMode::Full => self.inline_stage,
            _ => InlineStage::Default,
        }
    }

    fn enter_inline_stage(&mut self, stage: InlineStage, cx: &mut Context<Self>) {
        if self.is_text_typing {
            self.commit_text(cx);
        }
        if stage != InlineStage::Default {
            self.set_active_tool(None, cx);
            self.set_beautify_preset(None);
            self.preview_dirty = true;
        }
        self.inline_stage = stage;
    }

    fn update_display_scale(&self, scale_factor: f32) {
        if let Ok(mut s) = self.session.lock()
            && s.use_physical
            && let Some(mon) = s.monitors.get_mut(self.monitor_index)
            && mon.display_scale != Some(scale_factor)
        {
            mon.display_scale = Some(scale_factor);
        }
    }

    fn has_virtual_selection(&self) -> bool {
        self.session
            .lock()
            .ok()
            .is_some_and(|s| s.selection.is_some())
    }

    fn virtual_selection(&self) -> Option<SelectionRect> {
        self.session.lock().ok().and_then(|s| s.selection)
    }

    fn local_selection_pair(&self) -> Option<(SelectionRect, SelectionRect)> {
        let s = self.session.lock().ok()?;
        let v_sel = s.selection?;
        let mon = s.monitors.get(self.monitor_index)?;
        let raw = mon.virtual_to_local_rect(v_sel, s.use_physical);
        let mon_local = SelectionRect {
            x: 0.0,
            y: 0.0,
            w: self.logical_w,
            h: self.logical_h,
        };
        let clipped = raw.intersect(mon_local)?;
        Some((raw, clipped))
    }

    fn local_selection_raw(&self) -> Option<SelectionRect> {
        let s = self.session.lock().ok()?;
        let v_sel = s.selection?;
        let mon = s.monitors.get(self.monitor_index)?;
        Some(mon.virtual_to_local_rect(v_sel, s.use_physical))
    }

    fn monitor_virtual_rect(&self) -> SelectionRect {
        self.session
            .lock()
            .ok()
            .and_then(|s| s.monitors.get(self.monitor_index).map(MonitorSpace::bounds))
            .unwrap_or(SelectionRect {
                x: 0.0,
                y: 0.0,
                w: self.logical_w,
                h: self.logical_h,
            })
    }

    fn drag_bounds(&self) -> SelectionRect {
        if self.effective_stage() == InlineStage::Default {
            self.session
                .lock()
                .ok()
                .map(|s| s.virtual_bounds)
                .unwrap_or_else(|| self.monitor_virtual_rect())
        } else {
            self.monitor_virtual_rect()
        }
    }

    fn local_to_virtual_point(&self, p: Point<f32>) -> Point<f32> {
        self.session
            .lock()
            .ok()
            .and_then(|s| {
                s.monitors
                    .get(self.monitor_index)
                    .map(|m| m.local_to_virtual_point(p, s.use_physical))
            })
            .unwrap_or(p)
    }

    fn local_to_virtual_rect(&self, r: SelectionRect) -> SelectionRect {
        self.session
            .lock()
            .ok()
            .and_then(|s| {
                s.monitors
                    .get(self.monitor_index)
                    .map(|m| m.local_to_virtual_rect(r, s.use_physical))
            })
            .unwrap_or(r)
    }

    fn local_to_virtual_scale(&self) -> (f32, f32) {
        self.session
            .lock()
            .ok()
            .and_then(|s| {
                s.monitors
                    .get(self.monitor_index)
                    .map(|m| m.local_to_virtual_scale(s.use_physical))
            })
            .unwrap_or((1.0, 1.0))
    }

    fn sync_session_annotations(&self) {
        if let Ok(mut s) = self.session.lock() {
            if self.annotations.is_empty() {
                if s.owner_annotations
                    .as_ref()
                    .is_some_and(|(idx, _)| *idx == self.monitor_index)
                {
                    s.owner_annotations = None;
                }
            } else if s.owner_monitor == Some(self.monitor_index) || !s.has_owner_annotations() {
                s.owner_monitor = Some(self.monitor_index);
                s.active_hover_monitor = Some(self.monitor_index);
                s.owner_annotations = Some((self.monitor_index, self.annotations.clone()));
            }
        }
    }

    fn set_beautify_preset(&mut self, preset: Option<BeautifyPreset>) {
        self.beautify_preset = preset;
        if let Ok(mut s) = self.session.lock() {
            s.beautify_preset = preset;
            if preset.is_some() {
                s.owner_monitor = Some(self.monitor_index);
                s.active_hover_monitor = Some(self.monitor_index);
            }
        }
    }

    fn has_any_annotations_in_session(&self) -> bool {
        !self.annotations.is_empty()
            || self
                .session
                .lock()
                .ok()
                .is_some_and(|s| s.has_owner_annotations())
    }

    fn is_owner_monitor(&self) -> bool {
        self.session
            .lock()
            .ok()
            .is_some_and(|s| s.owner_monitor == Some(self.monitor_index))
    }

    fn start_drag(&self, mode: DragMode, p_v: Point<f32>, reset_selection: bool) {
        let bounds = self.drag_bounds();
        if let Ok(mut s) = self.session.lock() {
            s.drag = Some(ActiveDrag {
                mode,
                bounds,
                origin_monitor: self.monitor_index,
            });
            s.drag_monitor = Some(self.monitor_index);
            s.drag_cursor = Some(p_v);
            if reset_selection {
                s.selection = Some(SelectionRect {
                    x: p_v.x,
                    y: p_v.y,
                    w: 0.0,
                    h: 0.0,
                });
                s.owner_monitor = Some(self.monitor_index);
                s.active_hover_monitor = Some(self.monitor_index);
                s.owner_annotations = None;
                s.beautify_preset = None;
            } else if s.selection.is_none() {
                s.owner_monitor = Some(self.monitor_index);
                s.active_hover_monitor = Some(self.monitor_index);
            }
        }
    }

    fn apply_drag_point(&self, active: ActiveDrag, p_v: Point<f32>, cx: &mut Context<Self>) {
        let need_refresh = {
            let Ok(mut s) = self.session.lock() else {
                return;
            };
            let prev = s.selection;
            let prev_drag_monitor = s.drag_monitor;
            let cur_bounds = s.monitors.get(self.monitor_index).map(MonitorSpace::bounds);
            let prev_cursor_outside = s.drag_cursor.zip(cur_bounds).is_some_and(|(p, b)| {
                p.x < b.x || p.x >= b.right() || p.y < b.y || p.y >= b.bottom()
            });
            let cursor_outside = cur_bounds.is_some_and(|b| {
                p_v.x < b.x || p_v.x >= b.right() || p_v.y < b.y || p_v.y >= b.bottom()
            });
            // Follow pointer handoff when Wayland emits wl_pointer.leave/enter across outputs.
            s.drag_monitor = Some(self.monitor_index);
            s.drag_cursor = Some(p_v);
            let within_deadzone = matches!(
                active.mode,
                DragMode::Creating { origin_x, origin_y }
                if {
                    let (sx, sy) = s.monitors.get(active.origin_monitor)
                        .map(|m| m.local_to_virtual_scale(s.use_physical))
                        .unwrap_or((1.0, 1.0));
                    ((p_v.x - origin_x) / sx).abs() <= 3.0 && ((p_v.y - origin_y) / sy).abs() <= 3.0
                }
            );
            let next = if within_deadzone {
                prev
            } else {
                let next = apply_drag_mode(active.mode, prev, p_v, active.bounds);
                s.selection = next;
                next
            };
            let spans = |sel: Option<SelectionRect>| {
                sel.zip(cur_bounds).is_some_and(|(r, b)| !r.contained_in(b))
            };
            s.monitors.len() > 1
                && (prev_drag_monitor != Some(self.monitor_index)
                    || spans(prev)
                    || spans(next)
                    || prev_cursor_outside
                    || cursor_outside)
        };
        if need_refresh {
            cx.refresh_windows();
        }
    }

    fn handle_active_drag_move(
        &mut self,
        ev: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let p = Point::new(f32::from(ev.position.x), f32::from(ev.position.y));
        if let Some(handle) = self.dragging_handle
            && let Some(idx) = self.selected_annotation
            && idx < self.annotations.len()
        {
            self.cursor = p;
            self.has_cursor = true;
            let bg_p = self.logical_to_bg_px(p);
            if !self.drag_annotation_snapshot_taken {
                self.push_undo_snapshot();
                self.drag_annotation_snapshot_taken = true;
            }
            self.annotations[idx].drag_handle(handle, bg_p, ev.modifiers.shift);
            self.sync_session_annotations();
            self.preview_dirty = true;
            cx.notify();
            return true;
        }
        if let Some(last_bg) = self.dragging_annotation
            && let Some(idx) = self.selected_annotation
            && idx < self.annotations.len()
        {
            self.cursor = p;
            self.has_cursor = true;
            let bg_p = self.logical_to_bg_px(p);
            let dx = bg_p.x - last_bg.x;
            let dy = bg_p.y - last_bg.y;
            if dx.abs() > 0.1 || dy.abs() > 0.1 {
                if !self.drag_annotation_snapshot_taken {
                    self.push_undo_snapshot();
                    self.drag_annotation_snapshot_taken = true;
                }
                self.annotations[idx].translate_in_place(dx, dy);
                self.dragging_annotation = Some(bg_p);
                self.sync_session_annotations();
                self.preview_dirty = true;
                cx.notify();
            }
            return true;
        }
        if self.current_drawing.is_some() {
            self.cursor = p;
            self.has_cursor = true;
            let bg_p = self.logical_to_bg_px(p);
            if let Some(drawing) = &mut self.current_drawing {
                drawing.update_drawing_constrained(bg_p, ev.modifiers.shift);
            }
            self.preview_dirty = true;
            cx.notify();
            return true;
        }
        let active_drag = self.session.lock().ok().and_then(|s| s.drag);
        if let Some(active) = active_drag {
            self.cursor = p;
            self.has_cursor = true;
            let p_v = self.local_to_virtual_point(p);
            self.apply_drag_point(active, p_v, cx);
            cx.notify();
            return true;
        }
        false
    }

    fn handle_active_drag_up(
        &mut self,
        ev: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if ev.button != MouseButton::Left {
            return false;
        }
        if self.dragging_handle.is_some() || self.dragging_annotation.is_some() {
            self.dragging_handle = None;
            self.dragging_annotation = None;
            self.drag_annotation_snapshot_taken = false;
            self.sync_session_annotations();
            self.committed_dirty = true;
            self.preview_dirty = true;
            cx.notify();
            return true;
        }
        if let Some(mut drawing) = self.current_drawing.take() {
            drawing.finalize_drawing();
            self.push_undo_snapshot();
            self.annotations.push(drawing);
            self.sync_session_annotations();
            self.committed_dirty = true;
            self.preview_dirty = true;
            if self.auto_deactivate_tool_after_draw
                && !matches!(self.active_tool, Some(ToolKind::Badge | ToolKind::Eraser))
            {
                self.set_active_tool(None, cx);
            }
            cx.notify();
            return true;
        }
        let active_drag = self.session.lock().ok().and_then(|mut s| s.drag.take());
        let Some(active) = active_drag else {
            return false;
        };
        let p = Point::new(f32::from(ev.position.x), f32::from(ev.position.y));
        self.cursor = p;
        let p_v = self.local_to_virtual_point(p);
        let (sx, sy) = self
            .session
            .lock()
            .ok()
            .and_then(|s| {
                s.monitors
                    .get(active.origin_monitor)
                    .map(|m| m.local_to_virtual_scale(s.use_physical))
            })
            .unwrap_or((1.0, 1.0));

        let snapped_v = if let DragMode::Creating { origin_x, origin_y } = active.mode
            && ((p_v.x - origin_x) / sx).abs() <= 4.0
            && ((p_v.y - origin_y) / sy).abs() <= 4.0
        {
            if let Some(win) = self.hovered_window() {
                Some(self.local_to_virtual_rect(SelectionRect {
                    x: win.x,
                    y: win.y,
                    w: win.w,
                    h: win.h,
                }))
            } else {
                self.session.lock().ok().and_then(|s| {
                    s.monitors
                        .get(active.origin_monitor)
                        .map(MonitorSpace::bounds)
                })
            }
        } else {
            None
        };

        let multi_monitor = if let Ok(mut s) = self.session.lock() {
            // Apply release coordinates directly so fast drags never stop at the prior MouseMove.
            let next_sel =
                snapped_v.or_else(|| apply_drag_mode(active.mode, s.selection, p_v, active.bounds));
            s.selection = next_sel;
            s.drag_monitor = None;
            s.drag_cursor = None;
            if let Some(v_sel) = next_sel {
                if !s.has_owner_annotations() && s.beautify_preset.is_none() {
                    let owner = s.toolbar_monitor_index_for(v_sel);
                    s.owner_monitor = owner;
                    s.active_hover_monitor = owner;
                }
            } else {
                s.owner_monitor = None;
            }
            s.monitors.len() > 1
        } else {
            false
        };
        cx.notify();
        if multi_monitor {
            cx.refresh_windows();
        }
        true
    }

    fn mode_accent(&self) -> u32 {
        match self.effective_stage() {
            InlineStage::Record => self.theme.danger,
            InlineStage::Longshot => self.theme.teal,
            InlineStage::Default => self.theme.accent,
        }
    }

    fn save_active_tool_settings(&mut self) {
        if let Some(tool) = self.active_tool {
            self.tool_state.tool_settings.insert(
                tool.name().to_string(),
                ToolSettings {
                    stroke_width: Some(self.stroke_width),
                    stroke_color_rgba: Some(self.current_color),
                },
            );
        }
        if let Ok(mut lock) = self.session.lock() {
            lock.final_tool_state = self.tool_state.clone();
        }
    }

    fn is_other_monitor_dragging(&self) -> bool {
        self.session
            .lock()
            .ok()
            .is_some_and(|s| s.is_other_dragging(self.monitor_index))
    }

    fn is_other_monitor_locked(&self) -> bool {
        self.session
            .lock()
            .ok()
            .is_some_and(|s| s.is_other_locked(self.monitor_index))
    }

    fn claim_hover_monitor(&self) -> bool {
        self.session
            .lock()
            .ok()
            .is_some_and(|mut s| s.claim_hover(self.monitor_index))
    }

    fn is_active_screen(&self, window: &Window) -> bool {
        let Ok(s) = self.session.lock() else {
            return true;
        };
        s.is_active_screen(
            self.monitor_index,
            s.selection.is_some(),
            window.is_window_hovered(),
            self.is_initial_monitor && window.is_window_active(),
        )
    }

    fn set_active_tool(&mut self, new_tool: Option<ToolKind>, cx: &mut Context<Self>) {
        if self.is_text_typing && new_tool != Some(ToolKind::Text) {
            self.commit_text(cx);
        }
        self.save_active_tool_settings();
        self.active_tool = new_tool;
        if new_tool.is_some() {
            self.hover_annotation_index = None;
            self.hover_handle = None;
            self.selected_annotation = None;
            self.dragging_handle = None;
            self.dragging_annotation = None;
            self.drag_annotation_snapshot_taken = false;
            self.last_nudge_at = None;
            self.preview_dirty = true;
        }
        if self.beautify_preset.is_some() {
            self.preview_dirty = true;
        }
        if let Some(tool) = new_tool {
            if matches!(tool, ToolKind::Text | ToolKind::Badge) {
                prewarm_fonts();
            }
            self.tool_groups.record_tool(tool);
            let (width, color) = resolve_tool_defaults(tool, &self.tool_state);
            self.stroke_width = width;
            self.current_color = color;
        }
    }

    fn toggle_tool(&mut self, tool: ToolKind, cx: &mut Context<Self>) {
        let next = if self.active_tool == Some(tool) {
            None
        } else {
            Some(tool)
        };
        self.set_active_tool(next, cx);
    }

    fn toggle_shape_group(&mut self, cx: &mut Context<Self>) {
        let next = self.tool_groups.toggle_shape(self.active_tool);
        self.set_active_tool(next, cx);
    }

    fn toggle_connector_group(&mut self, cx: &mut Context<Self>) {
        let next = self.tool_groups.toggle_connector(self.active_tool);
        self.set_active_tool(next, cx);
    }

    fn toggle_pen_group(&mut self, cx: &mut Context<Self>) {
        let next = self.tool_groups.toggle_pen(self.active_tool);
        self.set_active_tool(next, cx);
    }

    fn switch_tool_variant(&mut self, tool: ToolKind) {
        self.save_active_tool_settings();
        self.tool_groups.record_tool(tool);
        self.active_tool = Some(tool);
        // Reload tool's calibrated width so switching variants (e.g. Spotlight -> Rectangle) never leaks sizes.
        self.stroke_width = resolve_tool_defaults(tool, &self.tool_state).0;
        self.save_active_tool_settings();
    }

    fn adjust_active_tool_size(&mut self, delta_steps: i32, cx: &mut Context<Self>) -> bool {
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
            self.text_editor.update(cx, |ed, _| ed.font_size = next);
        }
        true
    }

    fn push_undo_snapshot(&mut self) {
        if self.undo_stack.len() >= 64 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(self.annotations.clone());
        self.redo_stack.clear();
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        if self.is_text_typing {
            self.cancel_text(cx);
        }
        if let Some(prev) = self.undo_stack.pop() {
            let cur = std::mem::replace(&mut self.annotations, prev);
            self.redo_stack.push(cur);
            self.selected_annotation = None;
            self.hover_annotation_index = None;
            self.hover_handle = None;
            self.dragging_handle = None;
            self.dragging_annotation = None;
            self.last_nudge_at = None;
            self.editing_text_index = None;
            self.sync_session_annotations();
            self.committed_dirty = true;
            self.preview_dirty = true;
        }
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        if self.is_text_typing {
            self.cancel_text(cx);
        }
        if let Some(next) = self.redo_stack.pop() {
            let cur = std::mem::replace(&mut self.annotations, next);
            self.undo_stack.push(cur);
            self.selected_annotation = None;
            self.hover_annotation_index = None;
            self.hover_handle = None;
            self.dragging_handle = None;
            self.dragging_annotation = None;
            self.last_nudge_at = None;
            self.editing_text_index = None;
            self.sync_session_annotations();
            self.committed_dirty = true;
            self.preview_dirty = true;
        }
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
        self.sync_session_annotations();
        self.committed_dirty = true;
        self.preview_dirty = true;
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
        self.sync_session_annotations();
        self.committed_dirty = true;
        self.preview_dirty = true;
        true
    }

    fn delete_selected_annotation(&mut self) -> bool {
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
        self.sync_session_annotations();
        self.committed_dirty = true;
        self.preview_dirty = true;
        true
    }

    fn commit_text(&mut self, cx: &mut Context<Self>) {
        if !self.is_text_typing {
            return;
        }
        let text = self.text_editor.read(cx).content.trim().to_string();
        let (_, sy) = self.scale_xy();
        let logical_font = if self.stroke_width >= 12.0 {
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
                        pos: self.text_origin_px,
                        text,
                        color,
                        font_size: logical_font * sy,
                    };
                    self.selected_annotation = Some(edit_idx);
                }
                self.sync_session_annotations();
                self.committed_dirty = true;
                self.preview_dirty = true;
            }
        } else if !text.is_empty() {
            self.push_undo_snapshot();
            self.annotations.push(Annotation::Text {
                pos: self.text_origin_px,
                text,
                color,
                font_size: logical_font * sy,
            });
            self.sync_session_annotations();
            self.committed_dirty = true;
            self.preview_dirty = true;
        }
        self.is_text_typing = false;
        self.text_editor.update(cx, |ed, _| ed.reset(""));
        cx.notify();
    }

    fn cancel_text(&mut self, cx: &mut Context<Self>) {
        self.is_text_typing = false;
        if self.editing_text_index.take().is_some() {
            self.committed_dirty = true;
            self.preview_dirty = true;
        }
        self.text_editor.update(cx, |ed, _| ed.reset(""));
        cx.notify();
    }

    fn clear_selection_and_annotations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_text_typing {
            self.cancel_text(cx);
        }
        self.last_hover_hit = None;
        self.active_tool = None;
        self.inline_stage = InlineStage::Default;
        self.selected_annotation = None;
        self.hover_annotation_index = None;
        self.hover_handle = None;
        self.dragging_handle = None;
        self.dragging_annotation = None;
        self.drag_annotation_snapshot_taken = false;
        self.last_nudge_at = None;
        self.editing_text_index = None;
        self.current_drawing = None;
        self.annotations.clear();
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.beautify_preset = None;
        if let Some(old) = self.selection_preview.take() {
            let _ = window.drop_image(old);
        }
        self.cached_crop_rect = None;
        self.cached_crop_base = None;
        self.committed_sel_pixmap = None;
        self.committed_dirty = false;
        self.preview_dirty = false;
        if let Ok(mut s) = self.session.lock() {
            s.selection = None;
            s.owner_monitor = None;
            s.drag = None;
            s.drag_monitor = None;
            s.drag_cursor = None;
            s.owner_annotations = None;
            s.beautify_preset = None;
        }
        cx.refresh_windows();
    }

    fn beautify_preview_rect(&self, r: SelectionRect) -> Option<SelectionRect> {
        let preset = self.beautify_preset?;
        let (scale_x, scale_y) = self.scale_xy();
        let sx = scale_x.max(0.01);
        let sy = scale_y.max(0.01);
        let sw = (r.w * sx).round().max(1.0) as u32;
        let sh = (r.h * sy).round().max(1.0) as u32;
        let (out_w, out_h, card_x, card_y, _) =
            beautify_layout_metrics(sw, sh, BeautifyConfig::from_preset(preset));
        let raw_w = out_w as f32 / sx;
        let raw_h = out_h as f32 / sy;
        let raw_x = r.x - card_x as f32 / sx;
        let raw_y = r.y - card_y as f32 / sy;
        // Fit the full padded frame inside the monitor so top and bottom mat edges stay visible.
        let max_w = (self.logical_w - 24.0).max(1.0);
        let max_h = (self.logical_h - 24.0).max(1.0);
        let fit = (max_w / raw_w).min(max_h / raw_h).min(1.0);
        let w = raw_w * fit;
        let h = raw_h * fit;
        let x = if fit < 1.0 {
            (self.logical_w - w) * 0.5
        } else {
            raw_x.max(12.0).min((self.logical_w - w - 12.0).max(12.0))
        };
        let y = if fit < 1.0 {
            (self.logical_h - h) * 0.5
        } else {
            raw_y.max(12.0).min((self.logical_h - h - 12.0).max(12.0))
        };
        Some(SelectionRect { x, y, w, h })
    }

    fn sync_selection_preview(&mut self, window: &mut Window) {
        let local_sel = self.local_selection_pair();
        let is_single_monitor = self.virtual_selection().is_some_and(|v_sel| {
            self.session
                .lock()
                .ok()
                .is_some_and(|s| !virtual_rect_spans_multiple_monitors(&s.monitors, v_sel))
        });
        let show_beautify_preview =
            is_single_monitor && self.beautify_preset.is_some() && self.active_tool.is_none();
        if self.annotations.is_empty() && self.current_drawing.is_none() && !show_beautify_preview {
            if let Some(old) = self.selection_preview.take() {
                let _ = window.drop_image(old);
            }
            // Drop stale committed pixels so the next draft or beautify preview rebuilds from base.
            self.committed_sel_pixmap = None;
            self.committed_dirty = false;
            self.preview_dirty = false;
            return;
        }
        let Some((_, sel)) = local_sel else {
            if let Some(old) = self.selection_preview.take() {
                let _ = window.drop_image(old);
            }
            self.committed_sel_pixmap = None;
            self.committed_dirty = false;
            self.preview_dirty = false;
            return;
        };
        let Some(background) = self.background.as_ref() else {
            self.committed_dirty = false;
            self.preview_dirty = false;
            return;
        };
        let rect = crop_rect_in_pixels(background, sel, self.logical_w, self.logical_h);
        if self.cached_crop_rect != Some(rect) {
            let cropped =
                imageops::crop_imm(background.as_ref(), rect.0, rect.1, rect.2, rect.3).to_image();
            self.cached_crop_rect = Some(rect);
            self.cached_crop_base = Some(Arc::new(cropped));
            self.committed_dirty = true;
        }
        let Some(base) = self.cached_crop_base.as_ref() else {
            return;
        };
        let dx = -(rect.0 as f32);
        let dy = -(rect.1 as f32);
        let dragging_idx = (self.dragging_annotation.is_some() || self.dragging_handle.is_some())
            .then_some(self.selected_annotation)
            .flatten();
        if self.committed_dirty || self.committed_sel_pixmap.is_none() {
            let needs_alloc = self
                .committed_sel_pixmap
                .as_ref()
                .is_none_or(|p| p.width() != rect.2 || p.height() != rect.3);
            if needs_alloc {
                self.committed_sel_pixmap = Pixmap::new(rect.2, rect.3);
            }
            if let Some(pixmap) = self.committed_sel_pixmap.as_mut() {
                fast_copy_rgba_to_pixmap(base, pixmap);
                for (idx, ann) in self.annotations.iter().enumerate() {
                    if self.editing_text_index == Some(idx) || dragging_idx == Some(idx) {
                        continue;
                    }
                    let shifted = ann.translated(dx, dy);
                    render_annotation(pixmap, base, &shifted);
                }
                self.committed_dirty = false;
                self.preview_dirty = true;
            }
        }
        if (self.preview_dirty || self.selection_preview.is_none())
            && let Some(committed) = &self.committed_sel_pixmap
        {
            let active_drag = dragging_idx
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
            let next = if show_beautify_preview
                && !has_overlay
                && let Some(preset) = self.beautify_preset
            {
                let composed = pixmap_to_rgba_image(committed);
                let beautified = beautify_image(&composed, preset);
                rgba_to_render_image(&beautified)
            } else {
                let mut pixmap = committed.clone();
                if let Some(ann) = active_drag {
                    let shifted = ann.translated(dx, dy);
                    render_annotation(&mut pixmap, base, &shifted);
                }
                if let Some(cur) = &self.current_drawing {
                    let shifted = cur.translated(dx, dy);
                    render_annotation(&mut pixmap, base, &shifted);
                }
                if let Some(ann) = active_hover {
                    let (sx, _) = self.scale_xy();
                    let shifted_ann = ann.translated(dx, dy);
                    render_annotation_hover(&mut pixmap, &shifted_ann, sx, self.theme.accent);
                }
                if let Some(ann) = active_sel {
                    let (sx, _) = self.scale_xy();
                    let shifted_ann = ann.translated(dx, dy);
                    render_annotation_selection_with_style(
                        &mut pixmap,
                        &shifted_ann,
                        sx,
                        self.theme.accent,
                        self.dragging_handle.or(self.hover_handle),
                    );
                }
                if show_beautify_preview && let Some(preset) = self.beautify_preset {
                    let composed = pixmap_to_rgba_image(&pixmap);
                    let beautified = beautify_image(&composed, preset);
                    rgba_to_render_image(&beautified)
                } else {
                    pixmap_to_render_image(pixmap)
                }
            };
            if let Some(old) = self.selection_preview.replace(next) {
                let _ = window.drop_image(old);
            }
            self.preview_dirty = false;
        }
    }

    fn finish(
        &mut self,
        result: Option<CaptureOutcome>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.save_active_tool_settings();
        let current = window.window_handle();
        let other_windows: Vec<gpui::AnyWindowHandle> = {
            let Ok(mut guard) = self.session.lock() else {
                window.remove_window();
                cx.quit();
                return;
            };
            if guard.finished {
                return;
            }
            guard.finished = true;
            guard.outcome = result;
            guard.final_prefs = self.prefs.clone();
            guard.windows.drain(..).filter(|h| *h != current).collect()
        };
        for handle in other_windows {
            let _ = handle.update(cx, |_, other_win, _| other_win.remove_window());
        }
        window.remove_window();
        cx.quit();
    }

    fn enclosing_window_index(&self, x: f32, y: f32) -> Option<usize> {
        self.window_candidates.iter().position(|w| {
            w.source == SnapSource::Window
                && x >= w.x
                && x <= w.x + w.w
                && y >= w.y
                && y <= w.y + w.h
        })
    }

    fn snap_stack_at(&self, x: f32, y: f32) -> Vec<WindowCandidate> {
        let win_idx = self.enclosing_window_index(x, y);
        let mut pool = Vec::new();
        if let Some(idx) = win_idx {
            let win = self.window_candidates[idx].clone();
            let dyn_elems = if self.snap_elements_win == Some(idx) {
                self.snap_elements.as_slice()
            } else {
                &[]
            };
            // Scope elements to the frontmost z-ordered window so obscured windows never bleed through.
            for cand in self.window_candidates.iter().chain(dyn_elems.iter()) {
                if cand.source == SnapSource::Element
                    && cand.x + cand.w > win.x
                    && cand.x < win.x + win.w
                    && cand.y + cand.h > win.y
                    && cand.y < win.y + win.h
                {
                    pool.push(cand.clone());
                }
            }
            pool.push(win);
        } else {
            for cand in self
                .window_candidates
                .iter()
                .chain(self.snap_elements.iter())
            {
                if cand.source == SnapSource::Element {
                    pool.push(cand.clone());
                }
            }
        }
        build_snap_stack(&pool, x, y)
    }

    fn maybe_query_snap_elements(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self.snap_hit_provider.clone() else {
            return;
        };
        if self.has_virtual_selection()
            || self.session.lock().ok().is_some_and(|s| s.drag.is_some())
            || self.mode == CaptureMode::ColorPicker
        {
            return;
        }
        let (x, y) = (self.cursor.x, self.cursor.y);
        let cur_win = self.enclosing_window_index(x, y);
        if cur_win.is_none() {
            self.snap_elements.clear();
            self.snap_elements_win = None;
            self.snap_last_query = None;
            self.snap_seq = self.snap_seq.wrapping_add(1);
            self.snap_pending = None;
            return;
        }
        let win_changed = cur_win != self.snap_elements_win;
        if win_changed {
            self.snap_elements.clear();
            self.snap_elements_win = cur_win;
            self.snap_last_query = None;
        }
        if !win_changed
            && let Some((lx, ly)) = self.snap_last_query
            && (x - lx).abs() < 6.0
            && (y - ly).abs() < 6.0
        {
            return;
        }
        self.snap_last_query = Some((x, y));
        self.snap_seq = self.snap_seq.wrapping_add(1);
        let seq = self.snap_seq;
        if self.snap_inflight {
            // Latest-wins coalescing skips intermediate cursor samples during fast sweeps.
            self.snap_pending = Some((x, y, seq));
            return;
        }
        self.launch_snap_query(provider, x, y, seq, cur_win, cx);
    }

    fn launch_snap_query(
        &mut self,
        provider: SnapHitFn,
        x: f32,
        y: f32,
        seq: u64,
        win_idx: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        self.snap_inflight = true;
        let mon_name = self.monitor_name.clone();
        cx.spawn(async move |this, cx| {
            let provider_for_task = provider.clone();
            let elements = cx
                .background_executor()
                .spawn(async move { provider_for_task(&mon_name, x, y) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.snap_inflight = false;
                if view.has_virtual_selection() || view.mode == CaptureMode::ColorPicker {
                    view.snap_pending = None;
                    return;
                }
                if seq == view.snap_seq {
                    view.snap_elements = elements;
                    view.snap_elements_win = win_idx;
                    if view.snap_anchor.is_none() {
                        view.snap_depth = 0;
                    }
                    cx.notify();
                } else if let Some((px, py, pseq)) = view.snap_pending.take() {
                    let pwin = view.enclosing_window_index(px, py);
                    view.launch_snap_query(provider, px, py, pseq, pwin, cx);
                }
            });
        })
        .detach();
    }

    fn hovered_window(&mut self) -> Option<WindowCandidate> {
        if self.has_virtual_selection() || !self.has_cursor {
            return None;
        }
        let (cx, cy) = (self.cursor.x, self.cursor.y);
        if let Some((ax, ay)) = self.snap_anchor
            && ((cx - ax).abs() > 6.0 || (cy - ay).abs() > 6.0)
        {
            self.snap_depth = 0;
            self.snap_anchor = None;
        }
        let stack = self.snap_stack_at(cx, cy);
        if stack.is_empty() {
            self.snap_depth = 0;
            return None;
        }
        let idx = self.snap_depth.min(stack.len() - 1);
        self.snap_depth = idx;
        Some(stack[idx].clone())
    }

    fn step_snap_depth(&mut self, delta: isize) -> bool {
        if self.has_virtual_selection() || !self.has_cursor || self.mode == CaptureMode::ColorPicker
        {
            return false;
        }
        let stack = self.snap_stack_at(self.cursor.x, self.cursor.y);
        if stack.len() <= 1 {
            return false;
        }
        let cur = self.snap_depth.min(stack.len() - 1) as isize;
        let next = (cur + delta).clamp(0, (stack.len() - 1) as isize) as usize;
        if next == self.snap_depth {
            return false;
        }
        self.snap_depth = next;
        self.snap_anchor = Some((self.cursor.x, self.cursor.y));
        true
    }

    fn cursor_pixel_coords_for(&self, cursor: Point<f32>) -> (u32, u32) {
        let Some(bg) = &self.background else {
            return (0, 0);
        };
        let (scale_x, scale_y) = self.scale_xy();
        let px_x = (cursor.x * scale_x)
            .round()
            .clamp(0.0, bg.width().saturating_sub(1) as f32) as u32;
        let px_y = (cursor.y * scale_y)
            .round()
            .clamp(0.0, bg.height().saturating_sub(1) as f32) as u32;
        (px_x, px_y)
    }

    fn cursor_pixel_coords(&self) -> (u32, u32) {
        self.cursor_pixel_coords_for(self.cursor)
    }

    fn cursor_formatted_color(&self, fmt: ColorFormat) -> String {
        let Some(bg) = &self.background else {
            return format_color([0, 0, 0], fmt);
        };
        let (px_x, px_y) = self.cursor_pixel_coords();
        let p = bg.get_pixel(px_x, px_y).0;
        format_color([p[0], p[1], p[2]], fmt)
    }

    fn cursor_hex_color(&self) -> String {
        self.cursor_formatted_color(ColorFormat::Hex)
    }

    fn cursor_rgb_color(&self) -> String {
        self.cursor_formatted_color(ColorFormat::Rgb)
    }

    fn complete_selection_with(
        &mut self,
        allow_beautify: bool,
        builder: impl FnOnce(RgbaImage, GlobalRect) -> CaptureOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_text_typing {
            self.commit_text(cx);
        }
        let Some((v_sel, monitors, use_physical, owner_annotations, session_beautify)) =
            self.session.lock().ok().and_then(|s| {
                let v_sel = s.selection?;
                Some((
                    v_sel,
                    s.monitors.clone(),
                    s.use_physical,
                    s.owner_annotations.clone(),
                    s.beautify_preset,
                ))
            })
        else {
            return;
        };
        if v_sel.w < 2.0 || v_sel.h < 2.0 {
            return;
        }
        let mut composed = compose_virtual_selection(
            &monitors,
            use_physical,
            v_sel,
            owner_annotations
                .as_ref()
                .map(|(idx, anns)| (*idx, anns.as_slice())),
        );
        if allow_beautify && let Some(preset) = self.beautify_preset.or(session_beautify) {
            composed = beautify_image(&composed, preset);
        }
        let global = virtual_to_global_rect(v_sel, &monitors, use_physical);
        self.finish(Some(builder(composed, global)), window, cx);
    }

    fn current_global_rect(&self) -> Option<GlobalRect> {
        let s = self.session.lock().ok()?;
        let v_sel = s.selection?;
        if v_sel.w < 2.0 || v_sel.h < 2.0 {
            return None;
        }
        Some(virtual_to_global_rect(v_sel, &s.monitors, s.use_physical))
    }

    fn confirm_primary_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_virtual_selection() {
            return;
        }
        match self.effective_stage() {
            InlineStage::Record => {
                if let Some(global) = self.current_global_rect() {
                    self.finish(Some(CaptureOutcome::Record(global)), window, cx);
                }
                return;
            }
            InlineStage::Longshot => {
                if let Some(global) = self.current_global_rect() {
                    self.finish(Some(CaptureOutcome::Longshot(global)), window, cx);
                }
                return;
            }
            InlineStage::Default => {}
        }
        let mode = self.mode.clone();
        match mode {
            CaptureMode::Full => {
                self.complete_selection_with(
                    true,
                    |image, rect| CaptureOutcome::Copy { image, rect },
                    window,
                    cx,
                );
            }
            CaptureMode::Record => {
                if let Some(global) = self.current_global_rect() {
                    self.finish(Some(CaptureOutcome::Record(global)), window, cx);
                }
            }
            CaptureMode::Longshot => {
                if let Some(global) = self.current_global_rect() {
                    self.finish(Some(CaptureOutcome::Longshot(global)), window, cx);
                }
            }
            CaptureMode::Ocr => {
                self.complete_selection_with(
                    false,
                    |image, _| CaptureOutcome::Ocr {
                        image,
                        open_window: None,
                    },
                    window,
                    cx,
                );
            }
            CaptureMode::ScanQr => {
                self.complete_selection_with(
                    false,
                    |image, _| CaptureOutcome::ScanQr { image },
                    window,
                    cx,
                );
            }
            CaptureMode::ColorPicker => {
                let color = self.cursor_formatted_color(self.color_format);
                self.finish(Some(CaptureOutcome::PickColor(color)), window, cx);
            }
            CaptureMode::External(name) => {
                self.complete_selection_with(
                    false,
                    move |image, rect| CaptureOutcome::External { name, image, rect },
                    window,
                    cx,
                );
            }
        }
    }

    fn render_magnifier(&self, cursor: Point<f32>) -> gpui::AnyElement {
        const GRID: i32 = 9;
        const HALF: i32 = GRID / 2;
        const CELL: f32 = 18.0;
        let loupe_w = GRID as f32 * CELL + 16.0;
        let loupe_h = GRID as f32 * CELL + 62.0;

        let mut left = cursor.x + 22.0;
        let mut top = cursor.y + 22.0;
        if left + loupe_w > self.logical_w - 10.0 {
            left = (cursor.x - loupe_w - 18.0).max(10.0);
        }
        if top + loupe_h > self.logical_h - 10.0 {
            top = (cursor.y - loupe_h - 18.0).max(10.0);
        }

        let Some(bg) = &self.background else {
            return div().into_any_element();
        };
        let (cx_px, cy_px) = self.cursor_pixel_coords_for(cursor);
        let center_rgba = bg.get_pixel(cx_px, cy_px).0;
        let active_fmt = if self.mode == CaptureMode::ColorPicker {
            self.color_format
        } else {
            ColorFormat::Hex
        };
        let color_display =
            format_color([center_rgba[0], center_rgba[1], center_rgba[2]], active_fmt);
        let hint_line = if self.mode == CaptureMode::ColorPicker {
            format!("{} · 单击取色 · Tab/滚轮 切格式", active_fmt.label())
        } else {
            "C 取色模式 · Shift+C 复制 RGB".to_string()
        };
        let center_u32 = ((center_rgba[0] as u32) << 16)
            | ((center_rgba[1] as u32) << 8)
            | (center_rgba[2] as u32);
        let bg_w = bg.width() as i32;
        let bg_h = bg.height() as i32;

        let mut grid_colors = [0u32; (GRID * GRID) as usize];
        for dy in -HALF..=HALF {
            let py = (cy_px as i32 + dy).clamp(0, bg_h - 1) as u32;
            let row_idx = ((dy + HALF) * GRID) as usize;
            for dx in -HALF..=HALF {
                let px_coord = (cx_px as i32 + dx).clamp(0, bg_w - 1) as u32;
                let c = bg.get_pixel(px_coord, py).0;
                grid_colors[row_idx + (dx + HALF) as usize] =
                    ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | (c[2] as u32);
            }
        }
        let t = &self.theme;
        let grid_px = GRID as f32 * CELL;
        let magnifier_grid = canvas(
            |_, _, _| {},
            move |bounds, (), window, _| {
                for dy in 0..GRID {
                    let y = bounds.origin.y + px(dy as f32 * CELL);
                    let row_off = (dy * GRID) as usize;
                    for dx in 0..GRID {
                        let x = bounds.origin.x + px(dx as f32 * CELL);
                        let color = grid_colors[row_off + dx as usize];
                        window.paint_quad(fill(
                            Bounds::new(point(x, y), size(px(CELL), px(CELL))),
                            rgb(color),
                        ));
                    }
                }
                let center_x = bounds.origin.x + px(HALF as f32 * CELL);
                let center_y = bounds.origin.y + px(HALF as f32 * CELL);
                window.paint_quad(outline(
                    Bounds::new(point(center_x, center_y), size(px(CELL), px(CELL))),
                    rgb(0x111114),
                    BorderStyle::Solid,
                ));
                window.paint_quad(outline(
                    Bounds::new(
                        point(center_x + px(1.0), center_y + px(1.0)),
                        size(px(CELL - 2.0), px(CELL - 2.0)),
                    ),
                    rgb(0xffffff),
                    BorderStyle::Solid,
                ));
            },
        )
        .w(px(grid_px))
        .h(px(grid_px));

        div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(loupe_w))
            .p(px(theme::SPACE_2))
            .rounded(px(theme::R_CARD))
            .bg(t.float_surface())
            .border_1()
            .border_color(t.float_border())
            .shadow(t.float_shadows())
            .flex()
            .flex_col()
            .gap(px(theme::SPACE_2))
            .child(
                div()
                    .rounded(px(theme::R_CONTROL))
                    .overflow_hidden()
                    .border_1()
                    .border_color(t.border_strong())
                    .child(magnifier_grid),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::SPACE_1))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(theme::SPACE_2))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(theme::SPACE_2))
                                    .child(
                                        div()
                                            .size(px(12.0))
                                            .rounded(px(theme::R_BADGE))
                                            .bg(rgb(center_u32))
                                            .border_1()
                                            .border_color(t.border_strong()),
                                    )
                                    .child(
                                        div()
                                            .font_family(t.mono_font())
                                            .text_size(px(12.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(rgb(t.text_primary))
                                            .child(color_display),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family(t.mono_font())
                                    .text_size(px(11.0))
                                    .text_color(rgb(t.text_muted))
                                    .child(format!("{cx_px}, {cy_px}")),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(t.text_secondary))
                            .child(hint_line),
                    ),
            )
            .into_any_element()
    }

    fn render_unified_toolbar(
        &self,
        sel: SelectionRect,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        const PRIMARY_H: f32 = 44.0;
        const SEC_H: f32 = 40.0;
        const BAR_GAP: f32 = 4.0;

        let stage = self.effective_stage();
        let active_tool = self.active_tool;
        let has_tool_attrs =
            stage == InlineStage::Default && secondary_toolbar_width_for_tool(active_tool) > 0.0;
        let show_select_bar = stage == InlineStage::Default
            && active_tool.is_none()
            && self.selected_annotation.is_some();
        let show_beautify_bar = stage == InlineStage::Default
            && !has_tool_attrs
            && !show_select_bar
            && self.beautify_preset.is_some();
        let show_secondary = self.mode == CaptureMode::Full
            && stage == InlineStage::Default
            && (has_tool_attrs || show_select_bar || show_beautify_bar);

        let ext_tools: Vec<String> = self
            .external_tools
            .iter()
            .filter(|name| !(self.ocr_available && name.eq_ignore_ascii_case("ocr")))
            .take(2)
            .cloned()
            .collect();
        let extra_actions =
            ext_tools.len() + usize::from(self.qr_available) + usize::from(self.ocr_available);
        let primary_w = match stage {
            InlineStage::Record => {
                let audio_w = if self.prefs.is_gif() { 0.0 } else { 36.0 };
                308.0 + audio_w
            }
            InlineStage::Longshot => 140.0,
            InlineStage::Default => match &self.mode {
                CaptureMode::Full => 696.0 + extra_actions as f32 * 40.0,
                CaptureMode::Ocr | CaptureMode::ScanQr | CaptureMode::External(_) => 100.0,
                CaptureMode::Record | CaptureMode::Longshot | CaptureMode::ColorPicker => 0.0,
            },
        };
        let sec_w = if has_tool_attrs {
            secondary_toolbar_width_for_tool(active_tool)
        } else if show_select_bar {
            let sel_ann = self
                .selected_annotation
                .and_then(|idx| self.annotations.get(idx));
            let has_color = sel_ann.is_some_and(|a| {
                matches!(
                    a,
                    Annotation::Rectangle { .. }
                        | Annotation::Ellipse { .. }
                        | Annotation::Line { .. }
                        | Annotation::Arrow { .. }
                        | Annotation::Freehand { .. }
                        | Annotation::Highlight { .. }
                        | Annotation::Text { .. }
                        | Annotation::Badge { .. }
                )
            });
            let is_arrow = sel_ann.is_some_and(|a| matches!(a, Annotation::Arrow { .. }));
            selection_toolbar_width(has_color, is_arrow)
        } else if show_beautify_bar {
            196.0
        } else {
            0.0
        };
        let total_h = if show_secondary {
            PRIMARY_H + BAR_GAP + SEC_H
        } else {
            PRIMARY_H
        };
        // Anchor below/above the expanded beautify frame so the toolbar never covers the bottom mat.
        let anchor_sel = if stage == InlineStage::Default
            && self.active_tool.is_none()
            && self.beautify_preset.is_some()
        {
            self.beautify_preview_rect(sel).unwrap_or(sel)
        } else {
            sel
        };

        let place_below = anchor_sel.bottom() + total_h + 12.0 <= self.logical_h;
        let place_above = !place_below && anchor_sel.y >= total_h + 12.0;

        let (primary_top, sec_top) = if place_below {
            let p_top = anchor_sel.bottom() + 8.0;
            (p_top, p_top + PRIMARY_H + BAR_GAP)
        } else if place_above {
            let p_top = anchor_sel.y - PRIMARY_H - 8.0;
            (p_top, p_top - BAR_GAP - SEC_H)
        } else {
            let p_top = (anchor_sel.bottom() - total_h - 12.0).max(12.0);
            (p_top, p_top + PRIMARY_H + BAR_GAP)
        };

        let clamp_left = |w: f32| -> f32 {
            let anchor = if !place_below && !place_above {
                anchor_sel.x + (anchor_sel.w - w) * 0.5
            } else {
                anchor_sel.right() - w
            };
            anchor.max(12.0).min((self.logical_w - w - 12.0).max(12.0))
        };

        let primary_left = clamp_left(primary_w);
        let primary_bar = self.build_primary_bar(primary_left, primary_top, PRIMARY_H, cx);

        let mut wrapper = div().child(primary_bar);
        if show_secondary {
            let sec_left = clamp_left(sec_w);
            if has_tool_attrs {
                wrapper = wrapper.child(self.build_secondary_bar(sec_left, sec_top, SEC_H, cx));
            } else if show_select_bar {
                wrapper =
                    wrapper.child(self.build_selection_action_bar(sec_left, sec_top, SEC_H, cx));
            } else if show_beautify_bar {
                wrapper = wrapper.child(self.build_beautify_bar(sec_left, sec_top, SEC_H, cx));
            }
        }
        wrapper
    }

    fn build_primary_bar(
        &self,
        left: f32,
        top: f32,
        bar_h: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let active_tool = self.active_tool;
        let stage = self.effective_stage();

        let container = div()
            .occlude()
            .absolute()
            .left(px(left))
            .top(px(top))
            .h(px(bar_h))
            .px(px(theme::SPACE_2))
            .rounded(px(theme::R_CARD))
            .bg(t.float_surface())
            .border_1()
            .border_color(t.float_border())
            .shadow(t.float_shadows())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme::SPACE_1))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        if stage == InlineStage::Record {
            let rec_fmt = normalize_record_format_key(&self.prefs.record_format);
            let is_gif = self.prefs.is_gif();
            let show_cursor = !self.prefs.record_hide_cursor;
            let audio = self.prefs.record_audio;
            let show_keys = self.prefs.record_show_keys;
            let rec_after = normalize_record_after_save_key(&self.prefs.record_after_save);
            let after_tip = match rec_after {
                "copy" => "完成后复制文件",
                "open" => "完成后外部打开",
                _ => "完成后保存到舞台",
            };
            let start_tip = format!("开始录屏 · {after_tip} (Enter)");
            return container
                .children(
                    [
                        ("mp4", "MP4", "录制 MP4 视频"),
                        ("gif", "GIF", "录制 GIF 动图"),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(idx, (val, label, tip))| {
                        overlay_opt_pill(
                            ("rec-fmt", idx),
                            t,
                            label,
                            rec_fmt == val,
                            tip,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.prefs.set_record_format(val);
                                cx.notify();
                            }),
                        )
                    }),
                )
                .child(bar_sep(t))
                .child(overlay_icon_pill(
                    "rec-cursor",
                    t,
                    if show_cursor {
                        "cursor-pointer.svg"
                    } else {
                        "cursor-off.svg"
                    },
                    show_cursor,
                    if show_cursor {
                        "鼠标指针：显示"
                    } else {
                        "鼠标指针：隐藏"
                    },
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.prefs.record_hide_cursor = !this.prefs.record_hide_cursor;
                        cx.notify();
                    }),
                ))
                .when(!is_gif, |bar| {
                    bar.child(overlay_icon_pill(
                        "rec-audio",
                        t,
                        if audio {
                            "volume-on.svg"
                        } else {
                            "volume-off.svg"
                        },
                        audio,
                        if audio {
                            "系统音频：开启"
                        } else {
                            "系统音频：静音"
                        },
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.prefs.record_audio = !this.prefs.record_audio;
                            cx.notify();
                        }),
                    ))
                })
                .child(overlay_icon_pill(
                    "rec-keys",
                    t,
                    "keyboard.svg",
                    show_keys,
                    if show_keys {
                        "按键与点击轨迹：开启"
                    } else {
                        "按键与点击轨迹：关闭"
                    },
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.prefs.record_show_keys = !this.prefs.record_show_keys;
                        cx.notify();
                    }),
                ))
                .child(bar_sep(t))
                .child(icon_action_btn(
                    "rec-cancel",
                    t,
                    "close.svg",
                    ActionIconTone::Cancel,
                    "取消 (Esc)",
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.finish(None, window, cx);
                    }),
                ))
                .child(icon_action_btn(
                    "rec-start",
                    t,
                    "capture-record.svg",
                    ActionIconTone::Danger,
                    start_tip,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.confirm_primary_action(window, cx);
                    }),
                ))
                .into_any_element();
        }

        if stage == InlineStage::Longshot {
            let ls_after = normalize_longshot_after_save_key(&self.prefs.longshot_after_save);
            let ls_dir = normalize_longshot_direction_key(&self.prefs.longshot_direction);
            let (dir_icon, dir_tip, next_dir) = match ls_dir {
                "vertical" => ("arrow-down.svg", "滚动方向：纵向（点击切换）", "horizontal"),
                "horizontal" => ("horizontal.svg", "滚动方向：横向（点击切换）", "auto"),
                _ => ("maximize.svg", "滚动方向：自动（点击切换）", "vertical"),
            };
            let after_tip = match ls_after {
                "copy" => "完成后复制图片",
                "edit" => "完成后打开标注",
                "open" => "完成后外部打开",
                _ => "完成后保存到舞台",
            };
            let start_tip = format!("开始长图 · {after_tip} (Enter)");
            return container
                .child(overlay_icon_pill(
                    "ls-dir-cycle",
                    t,
                    dir_icon,
                    ls_dir != "auto",
                    dir_tip,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.prefs.longshot_direction = next_dir.to_string();
                        cx.notify();
                    }),
                ))
                .child(bar_sep(t))
                .child(icon_action_btn(
                    "ls-cancel",
                    t,
                    "close.svg",
                    ActionIconTone::Cancel,
                    "取消 (Esc)",
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.finish(None, window, cx);
                    }),
                ))
                .child(icon_action_btn(
                    "ls-start",
                    t,
                    "capture-longshot.svg",
                    ActionIconTone::TealSolid,
                    start_tip,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.confirm_primary_action(window, cx);
                    }),
                ))
                .into_any_element();
        }

        match &self.mode {
            CaptureMode::Record | CaptureMode::Longshot => container.into_any_element(),
            CaptureMode::Ocr => container
                .child(icon_action_btn(
                    "mode-ocr-cancel",
                    t,
                    "close.svg",
                    ActionIconTone::Cancel,
                    "取消 (Esc)",
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.finish(None, window, cx);
                    }),
                ))
                .child(icon_action_btn(
                    "mode-ocr-confirm",
                    t,
                    "ocr.svg",
                    ActionIconTone::Primary,
                    "识别选中区域文字 (Enter)",
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.confirm_primary_action(window, cx);
                    }),
                ))
                .into_any_element(),
            CaptureMode::ScanQr => container
                .child(icon_action_btn(
                    "mode-qr-cancel",
                    t,
                    "close.svg",
                    ActionIconTone::Cancel,
                    "取消 (Esc)",
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.finish(None, window, cx);
                    }),
                ))
                .child(icon_action_btn(
                    "mode-qr-confirm",
                    t,
                    "qr-code.svg",
                    ActionIconTone::Primary,
                    "识别选中区域二维码 (Enter)",
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.confirm_primary_action(window, cx);
                    }),
                ))
                .into_any_element(),
            CaptureMode::ColorPicker => container.into_any_element(),
            CaptureMode::External(tool_name) => {
                let tip = match tool_name.to_ascii_lowercase().as_str() {
                    "ocr" => "开始识字 (Enter)".to_string(),
                    "translate" => "开始截图翻译 (Enter)".to_string(),
                    _ => format!("运行 {tool_name} (Enter)"),
                };
                let ext_icon = if tool_name.eq_ignore_ascii_case("ocr") {
                    "ocr.svg"
                } else {
                    "terminal.svg"
                };
                container
                    .child(icon_action_btn(
                        "mode-ext-cancel",
                        t,
                        "close.svg",
                        ActionIconTone::Cancel,
                        "取消 (Esc)",
                        cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.finish(None, window, cx);
                        }),
                    ))
                    .child(icon_action_btn(
                        "mode-ext-confirm",
                        t,
                        ext_icon,
                        ActionIconTone::Primary,
                        tip,
                        cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.confirm_primary_action(window, cx);
                        }),
                    ))
                    .into_any_element()
            }
            CaptureMode::Full => {
                let ext_tools: Vec<String> = self
                    .external_tools
                    .iter()
                    .filter(|name| !(self.ocr_available && name.eq_ignore_ascii_case("ocr")))
                    .take(2)
                    .cloned()
                    .collect();
                let shape_icon = self.tool_groups.shape_icon();
                let connector_icon = self.tool_groups.connector_icon();
                let shape_active = ToolGroupState::is_shape_active(active_tool);
                let connector_active = ToolGroupState::is_connector_active(active_tool);
                let pen_icon = self.tool_groups.pen_icon();
                let pen_active = ToolGroupState::is_pen_active(active_tool);
                let trailing_tools: [(ToolKind, &'static str, &'static str); 4] = [
                    (ToolKind::Mosaic, "pixelart-trace.svg", "马赛克 (5)"),
                    (ToolKind::Text, "draw-text.svg", "文字标注 (6)"),
                    (ToolKind::Badge, "draw-number.svg", "序号标记 (7)"),
                    (ToolKind::Eraser, "eraser.svg", "橡皮擦 (X)"),
                ];

                container
                    .child(tool_icon_btn(
                        "cap-tool-shape",
                        t,
                        shape_icon,
                        shape_active,
                        false,
                        "形状标注：矩形 / 椭圆 / 聚光灯 (1)",
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_shape_group(cx);
                            cx.notify();
                        }),
                    ))
                    .child(tool_icon_btn(
                        "cap-tool-connector",
                        t,
                        connector_icon,
                        connector_active,
                        false,
                        "连接线：箭头 / 直线 (2)",
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_connector_group(cx);
                            cx.notify();
                        }),
                    ))
                    .child(tool_icon_btn(
                        "cap-tool-pen",
                        t,
                        pen_icon,
                        pen_active,
                        false,
                        "画笔 / 荧光笔 (3 / 4)",
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_pen_group(cx);
                            cx.notify();
                        }),
                    ))
                    .children(trailing_tools.into_iter().enumerate().map(
                        |(idx, (tool, icon, tip))| {
                            tool_icon_btn(
                                ("cap-tool", idx),
                                t,
                                icon,
                                active_tool == Some(tool),
                                false,
                                tip,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_tool(tool, cx);
                                    cx.notify();
                                }),
                            )
                        },
                    ))
                    .child(bar_sep(t))
                    // Undo / Redo
                    .child(tool_icon_btn(
                        "cap-undo",
                        t,
                        "edit-undo.svg",
                        false,
                        self.undo_stack.is_empty(),
                        "撤销 (Ctrl+Z)",
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.undo(cx);
                            cx.notify();
                        }),
                    ))
                    .child(tool_icon_btn(
                        "cap-redo",
                        t,
                        "edit-redo.svg",
                        false,
                        self.redo_stack.is_empty(),
                        "重做 (Ctrl+Y)",
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.redo(cx);
                            cx.notify();
                        }),
                    ))
                    .child(bar_sep(t))
                    // Calm neutral secondary actions: Pin, Beautify, Record, Longshot, QR, OCR, External tools
                    .child(icon_action_btn(
                        "cap-pin",
                        t,
                        "sticky.svg",
                        ActionIconTone::Neutral,
                        "贴为浮卡 (P)",
                        cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.complete_selection_with(
                                true,
                                |image, rect| CaptureOutcome::Pin { image, rect },
                                window,
                                cx,
                            );
                        }),
                    ))
                    .child(tool_icon_btn(
                        "cap-beautify",
                        t,
                        "frame.svg",
                        self.beautify_preset.is_some(),
                        false,
                        "画框美化",
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            let next = if this.beautify_preset.is_some() {
                                None
                            } else {
                                this.set_active_tool(None, cx);
                                Some(BeautifyPreset::Porcelain)
                            };
                            this.set_beautify_preset(next);
                            this.preview_dirty = true;
                            cx.notify();
                        }),
                    ))
                    .child(icon_action_btn(
                        "cap-record",
                        t,
                        "capture-record.svg",
                        ActionIconTone::Rose,
                        "切换区域录屏 (R)",
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.enter_inline_stage(InlineStage::Record, cx);
                            cx.notify();
                        }),
                    ))
                    .child(icon_action_btn(
                        "cap-longshot",
                        t,
                        "capture-longshot.svg",
                        ActionIconTone::Teal,
                        "切换滚动长图 (L)",
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.enter_inline_stage(InlineStage::Longshot, cx);
                            cx.notify();
                        }),
                    ))
                    .when(self.qr_available, |bar| {
                        bar.child(icon_action_btn(
                            "cap-qr",
                            t,
                            "qr-code.svg",
                            ActionIconTone::Neutral,
                            "扫码识别 (Q)",
                            cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.complete_selection_with(
                                    false,
                                    |image, _| CaptureOutcome::ScanQr { image },
                                    window,
                                    cx,
                                );
                            }),
                        ))
                    })
                    .when(self.ocr_available, |bar| {
                        bar.child(icon_action_btn(
                            "cap-ocr",
                            t,
                            "ocr.svg",
                            ActionIconTone::Neutral,
                            "识字翻译 (O · Shift+O 开窗)",
                            cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.complete_selection_with(
                                    false,
                                    |image, _| CaptureOutcome::Ocr {
                                        image,
                                        open_window: None,
                                    },
                                    window,
                                    cx,
                                );
                            }),
                        ))
                    })
                    .children(ext_tools.into_iter().map(|tool_name| {
                        let icon = if tool_name.eq_ignore_ascii_case("ocr") {
                            "ocr.svg"
                        } else {
                            "terminal.svg"
                        };
                        let tip = format!("外部工具：{tool_name}");
                        let id = SharedString::from(format!("cap-ext-{tool_name}"));
                        let name_for_cb = tool_name.clone();
                        icon_action_btn(
                            id,
                            t,
                            icon,
                            ActionIconTone::Neutral,
                            tip,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                let n = name_for_cb.clone();
                                this.complete_selection_with(
                                    false,
                                    move |image, rect| CaptureOutcome::External {
                                        name: n,
                                        image,
                                        rect,
                                    },
                                    window,
                                    cx,
                                );
                            }),
                        )
                    }))
                    .child(bar_sep(t))
                    // Finish: Cancel, Save, Single Primary Copy CTA (`t.accent`)
                    .child(icon_action_btn(
                        "cap-cancel",
                        t,
                        "close.svg",
                        ActionIconTone::Cancel,
                        "取消 (Esc)",
                        cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.finish(None, window, cx);
                        }),
                    ))
                    .child(icon_action_btn(
                        "cap-save",
                        t,
                        "document-save.svg",
                        ActionIconTone::Neutral,
                        "保存到舞台 (Ctrl+S)",
                        cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.complete_selection_with(
                                true,
                                |image, rect| CaptureOutcome::Save { image, rect },
                                window,
                                cx,
                            );
                        }),
                    ))
                    .child(icon_action_btn(
                        "cap-copy",
                        t,
                        "dialog-ok.svg",
                        ActionIconTone::Primary,
                        "复制并完成 (Enter / Ctrl+C)",
                        cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.complete_selection_with(
                                true,
                                |image, rect| CaptureOutcome::Copy { image, rect },
                                window,
                                cx,
                            );
                        }),
                    ))
                    .into_any_element()
            }
        }
    }

    fn build_secondary_bar(
        &self,
        left: f32,
        top: f32,
        sec_h: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let active_tool = self.active_tool;
        let cur_color = self.current_color;
        let stroke_width = self.stroke_width;
        let tool_badge = match active_tool {
            Some(ToolKind::Arrow) => (self.tool_groups.arrow_style.label(), "2"),
            Some(tool) => tool_display_label(tool),
            None => ("", ""),
        };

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

        div()
            .occlude()
            .absolute()
            .left(px(left))
            .top(px(top))
            .h(px(sec_h))
            .px(px(theme::SPACE_2))
            .rounded(px(theme::R_TROUGH))
            .bg(t.float_surface())
            .border_1()
            .border_color(t.float_border())
            .shadow(t.float_shadows())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme::SPACE_2))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Crisp active tool label & keycap shortcut
            .child(tool_identity_pill(t, tool_badge.0, tool_badge.1))
            .child(bar_sep(t))
            // Merged shape selector: Rectangle / Ellipse / Spotlight icons
            .when(show_shape_switch, |p| {
                p.child(
                    variant_trough(t)
                        .child(with_tip(
                            "cap-sub-rect",
                            t,
                            "矩形",
                            sub_icon_toggle(
                                t,
                                "draw-rectangle.svg",
                                active_tool == Some(ToolKind::Rectangle),
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.switch_tool_variant(ToolKind::Rectangle);
                                    cx.notify();
                                }),
                            ),
                        ))
                        .child(with_tip(
                            "cap-sub-ellipse",
                            t,
                            "椭圆",
                            sub_icon_toggle(
                                t,
                                "draw-ellipse.svg",
                                active_tool == Some(ToolKind::Ellipse),
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.switch_tool_variant(ToolKind::Ellipse);
                                    cx.notify();
                                }),
                            ),
                        ))
                        .child(with_tip(
                            "cap-sub-spotlight",
                            t,
                            "聚光灯",
                            sub_icon_toggle(
                                t,
                                "spotlight.svg",
                                active_tool == Some(ToolKind::Spotlight),
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.switch_tool_variant(ToolKind::Spotlight);
                                    cx.notify();
                                }),
                            ),
                        )),
                )
            })
            // Merged connector selector: Standard / Curved Arrow + Line
            .when(show_connector_switch, |p| {
                let arrow_style = self.tool_groups.arrow_style;
                p.child(
                    variant_trough(t)
                        .child(with_tip(
                            "cap-sub-arrow",
                            t,
                            "直线箭头",
                            sub_icon_toggle(
                                t,
                                "draw-arrow.svg",
                                active_tool == Some(ToolKind::Arrow)
                                    && arrow_style != ArrowStyle::Curved,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.tool_groups.arrow_style = ArrowStyle::Standard;
                                    this.switch_tool_variant(ToolKind::Arrow);
                                    cx.notify();
                                }),
                            ),
                        ))
                        .child(with_tip(
                            "cap-sub-curved",
                            t,
                            "弯曲箭头",
                            sub_icon_toggle(
                                t,
                                "arrow-curved.svg",
                                active_tool == Some(ToolKind::Arrow)
                                    && arrow_style == ArrowStyle::Curved,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.tool_groups.arrow_style = ArrowStyle::Curved;
                                    this.switch_tool_variant(ToolKind::Arrow);
                                    cx.notify();
                                }),
                            ),
                        ))
                        .child(with_tip(
                            "cap-sub-line",
                            t,
                            "直线",
                            sub_icon_toggle(
                                t,
                                "draw-line.svg",
                                active_tool == Some(ToolKind::Line),
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.switch_tool_variant(ToolKind::Line);
                                    cx.notify();
                                }),
                            ),
                        )),
                )
            })
            .when(show_pen_switch, |p| {
                p.child(
                    variant_trough(t)
                        .child(with_tip(
                            "cap-sub-freehand",
                            t,
                            "画笔 (3)",
                            sub_icon_toggle(
                                t,
                                "draw-freehand.svg",
                                active_tool == Some(ToolKind::Freehand),
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.switch_tool_variant(ToolKind::Freehand);
                                    cx.notify();
                                }),
                            ),
                        ))
                        .child(with_tip(
                            "cap-sub-highlight",
                            t,
                            "荧光笔 (4)",
                            sub_icon_toggle(
                                t,
                                "draw-highlight.svg",
                                active_tool == Some(ToolKind::Highlight),
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.switch_tool_variant(ToolKind::Highlight);
                                    cx.notify();
                                }),
                            ),
                        )),
                )
            })
            .when(
                (show_shape_switch || show_connector_switch || show_pen_switch)
                    && (size_spec.is_some() || show_palette),
                |p| p.child(bar_sep(t)),
            )
            // Text-only 3-step visual font size dots (S / M / L)
            .when_some(size_spec, |p, spec| {
                let dot_sizes = [
                    (6.0f32, "小号 ([ / ])"),
                    (10.0, "中号 ([ / ])"),
                    (14.0, "大号 ([ / ])"),
                ];
                let nearest_idx = spec.nearest_preset_index(stroke_width);
                p.child(variant_trough(t).children(
                    spec.presets.into_iter().zip(dot_sizes).enumerate().map(
                        |(idx, (w_val, (dot_px, tip)))| {
                            with_tip(
                                ("cap-size", idx),
                                t,
                                tip,
                                size_dot_btn(
                                    t,
                                    dot_px,
                                    nearest_idx == idx,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.stroke_width = w_val;
                                        this.save_active_tool_settings();
                                        if this.is_text_typing {
                                            this.text_editor
                                                .update(cx, |ed, _| ed.font_size = w_val);
                                        }
                                        cx.notify();
                                    }),
                                ),
                            )
                        },
                    ),
                ))
            })
            .when(size_spec.is_some() && show_palette, |p| p.child(bar_sep(t)))
            // Curated 6-color concentric high-contrast swatches
            .when(show_palette, |p| {
                p.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(theme::SPACE_1))
                        .children(PALETTE.iter().map(|&c| {
                            color_swatch(
                                t,
                                c,
                                c == cur_color,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.current_color = c;
                                    this.save_active_tool_settings();
                                    if this.is_text_typing {
                                        this.text_editor.update(cx, |ed, _| ed.color = c);
                                    }
                                    cx.notify();
                                }),
                            )
                        })),
                )
            })
    }

    fn build_selection_action_bar(
        &self,
        left: f32,
        top: f32,
        sec_h: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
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

        div()
            .occlude()
            .absolute()
            .left(px(left))
            .top(px(top))
            .h(px(sec_h))
            .px(px(theme::SPACE_2))
            .rounded(px(theme::R_TROUGH))
            .bg(t.float_surface())
            .border_1()
            .border_color(t.float_border())
            .shadow(t.float_shadows())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme::SPACE_2))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when_some(selected_color, |row, sel_c| {
                row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(theme::SPACE_1))
                        .children(PALETTE.iter().map(|&c| {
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
                        })),
                )
                .child(bar_sep(t))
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
                .child(bar_sep(t))
            })
            .child(delete_action_pill(
                t,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.delete_selected_annotation();
                    cx.notify();
                }),
            ))
    }

    fn build_beautify_bar(
        &self,
        left: f32,
        top: f32,
        sec_h: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let active_preset = self.beautify_preset.unwrap_or(BeautifyPreset::Porcelain);
        div()
            .occlude()
            .absolute()
            .left(px(left))
            .top(px(top))
            .h(px(sec_h))
            .px(px(theme::SPACE_2))
            .rounded(px(theme::R_TROUGH))
            .bg(t.float_surface())
            .border_1()
            .border_color(t.float_border())
            .shadow(t.float_shadows())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme::SPACE_2))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("cap-beautify-icon")
                    .size(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(overlay_tooltip(t, "画框美化"))
                    .child(
                        svg()
                            .path("frame.svg")
                            .size(px(16.0))
                            .text_color(rgb(t.text_secondary)),
                    ),
            )
            .child(bar_sep(t))
            .children(
                BeautifyPreset::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(idx, preset)| {
                        let selected = preset == active_preset;
                        let (c0, c1) = preset.gradient_preview_rgb();
                        let grad = linear_gradient(
                            135.0,
                            linear_color_stop(Hsla::from(rgb(c0)), 0.0),
                            linear_color_stop(Hsla::from(rgb(c1)), 1.0),
                        );
                        let hover_bg = t.ctl_hover();
                        div()
                            .id(("cap-beautify-preset", idx))
                            .size(px(28.0))
                            .p(px(2.0))
                            .rounded(px(theme::R_CONTROL))
                            .bg(if selected {
                                t.segmented_pill_bg()
                            } else {
                                rgba(0x00000000).into()
                            })
                            .border_1()
                            .border_color(if selected {
                                rgb(t.accent).into()
                            } else {
                                t.border_subtle()
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .tooltip(overlay_tooltip(t, preset.label()))
                            .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.set_beautify_preset(Some(preset));
                                    this.preview_dirty = true;
                                    cx.notify();
                                }),
                            )
                            .child(
                                div()
                                    .size_full()
                                    .rounded(theme::inner_radius(theme::R_CONTROL, 2.0))
                                    .bg(grad)
                                    .border_1()
                                    .border_color(t.border_subtle()),
                            )
                    }),
            )
    }
}

impl Render for CaptureOverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(self.theme.rem_size_px()));
        let sf = window.scale_factor();
        if sf.is_finite() && sf > 0.0 {
            self.update_display_scale(sf);
        }

        // Drop stale local annotation/beautify state if another monitor cleared or replaced selection.
        let reset_local_owner_state = self.session.lock().ok().is_some_and(|s| {
            s.selection.is_none()
                || (s.owner_monitor != Some(self.monitor_index)
                    && s.owner_annotations
                        .as_ref()
                        .is_none_or(|(idx, _)| *idx != self.monitor_index))
        });
        if reset_local_owner_state
            && (!self.annotations.is_empty()
                || self.beautify_preset.is_some()
                || self.active_tool.is_some()
                || self.selected_annotation.is_some()
                || self.selection_preview.is_some())
        {
            self.annotations.clear();
            self.undo_stack.clear();
            self.redo_stack.clear();
            self.selected_annotation = None;
            self.hover_annotation_index = None;
            self.hover_handle = None;
            self.active_tool = None;
            self.beautify_preset = None;
            self.dragging_handle = None;
            self.dragging_annotation = None;
            self.current_drawing = None;
            self.editing_text_index = None;
            self.cached_crop_rect = None;
            self.cached_crop_base = None;
            self.committed_sel_pixmap = None;
            self.committed_dirty = false;
            self.preview_dirty = false;
            if let Some(old) = self.selection_preview.take() {
                let _ = window.drop_image(old);
            }
        }

        if !self.is_text_typing && !self.focus_handle.is_focused(window) {
            self.focus_handle.focus(window);
        }

        let pointer_inside = window.is_window_hovered();
        if pointer_inside && !self.is_other_monitor_locked() {
            let had_cursor = self.has_cursor;
            if !had_cursor {
                let mp = window.mouse_position();
                self.cursor = Point::new(f32::from(mp.x), f32::from(mp.y));
                self.has_cursor = true;
            }
            if self.claim_hover_monitor() {
                window.defer(cx, |win, cx| {
                    win.activate_window();
                    cx.refresh_windows();
                });
            }
            if !had_cursor && !self.has_virtual_selection() && self.mode != CaptureMode::ColorPicker
            {
                self.maybe_query_snap_elements(cx);
            }
        } else if !pointer_inside && !self.session.lock().ok().is_some_and(|s| s.drag.is_some()) {
            self.has_cursor = false;
            if self.hover_annotation_index.take().is_some() || self.hover_handle.take().is_some() {
                self.preview_dirty = true;
            }
        }

        self.sync_selection_preview(window);

        let is_active_screen = self.is_active_screen(window);
        let (
            v_sel,
            local_sel_pair,
            is_dragging_any,
            show_toolbar_on_this,
            show_badge_on_this,
            drag_cursor_local,
            locked_phys_size,
        ) = match self.session.lock() {
            Ok(s) => {
                let v_sel = s.selection;
                let pair = v_sel.and_then(|v| {
                    let mon = s.monitors.get(self.monitor_index)?;
                    let raw = mon.virtual_to_local_rect(v, s.use_physical);
                    let mon_local = SelectionRect {
                        x: 0.0,
                        y: 0.0,
                        w: self.logical_w,
                        h: self.logical_h,
                    };
                    let clip = raw.intersect(mon_local)?;
                    Some((raw, clip))
                });
                let dragging_any = s.drag.is_some() || s.drag_monitor.is_some();
                let show_toolbar = v_sel
                    .filter(|_| !dragging_any)
                    .is_some_and(|v| s.toolbar_monitor_index_for(v) == Some(self.monitor_index));
                let show_badge =
                    v_sel.is_none_or(|v| s.badge_monitor_index_for(v) == Some(self.monitor_index));
                let drag_cursor_local = s.drag_cursor_on_monitor(self.monitor_index);
                let phys_size =
                    v_sel.map(|v| virtual_selection_pixel_size(&s.monitors, s.use_physical, v));
                (
                    v_sel,
                    pair,
                    dragging_any,
                    show_toolbar,
                    show_badge,
                    drag_cursor_local,
                    phys_size,
                )
            }
            Err(_) => (None, None, false, false, true, None, None),
        };
        let is_locked_selection = v_sel.is_some();
        let is_dragging = is_dragging_any;
        let hovered_win = if !is_locked_selection
            && is_active_screen
            && pointer_inside
            && self.mode != CaptureMode::ColorPicker
        {
            self.hovered_window()
        } else {
            None
        };
        let active_rect_pair = local_sel_pair.or_else(|| {
            hovered_win.as_ref().map(|w| {
                let r = SelectionRect {
                    x: w.x,
                    y: w.y,
                    w: w.w,
                    h: w.h,
                };
                (r, r)
            })
        });
        let local_sel_raw = v_sel.and_then(|_| self.local_selection_raw());
        let is_drawing = self.current_drawing.is_some();
        let is_text_typing = self.is_text_typing;
        let magnifier_cursor = if self.background.is_none() {
            None
        } else if is_dragging_any {
            drag_cursor_local
        } else if is_active_screen && self.has_cursor && pointer_inside && !is_locked_selection {
            Some(self.cursor)
        } else {
            None
        };
        let stage = self.effective_stage();
        let accent = self.mode_accent();

        let guidance = match stage {
            InlineStage::Record => "框选录屏 · Enter 开始",
            InlineStage::Longshot => "框选长图 · 支持纵/横向",
            InlineStage::Default => match &self.mode {
                CaptureMode::Full => "框选 · Tab/滚轮切层级",
                CaptureMode::Record => "框选录屏 · Enter 开始",
                CaptureMode::Longshot => "框选长图 · 支持纵/横向",
                CaptureMode::ColorPicker => "取色 · Tab 切格式",
                CaptureMode::Ocr => "框选识字",
                CaptureMode::ScanQr => "框选扫码",
                CaptureMode::External(_) => "框选区域",
            },
        };

        let cursor_style = if let Some(sel) = local_sel_raw {
            if is_dragging || is_drawing {
                CursorStyle::Crosshair
            } else if self.dragging_annotation.is_some() {
                CursorStyle::ClosedHand
            } else {
                match hit_test_selection(sel, self.cursor) {
                    HandleHit::NW | HandleHit::SE => CursorStyle::ResizeUpLeftDownRight,
                    HandleHit::NE | HandleHit::SW => CursorStyle::ResizeUpRightDownLeft,
                    HandleHit::N | HandleHit::S => CursorStyle::ResizeUpDown,
                    HandleHit::W | HandleHit::E => CursorStyle::ResizeLeftRight,
                    HandleHit::Inside => {
                        if self.mode == CaptureMode::Full
                            && self.inline_stage == InlineStage::Default
                            && self.active_tool != Some(ToolKind::Eraser)
                            && self.hover_handle.is_some()
                        {
                            CursorStyle::Crosshair
                        } else if self.mode == CaptureMode::Full
                            && self.inline_stage == InlineStage::Default
                            && self.active_tool != Some(ToolKind::Eraser)
                            && self.hover_annotation_index.is_some()
                        {
                            CursorStyle::PointingHand
                        } else {
                            match self.active_tool {
                                Some(ToolKind::Text) => CursorStyle::IBeam,
                                Some(_) => CursorStyle::Crosshair,
                                None => CursorStyle::OpenHand,
                            }
                        }
                    }
                    HandleHit::Outside => CursorStyle::Crosshair,
                }
            }
        } else {
            CursorStyle::Crosshair
        };

        let t = &self.theme;
        let dim_color = if self.background.is_none() {
            rgba(0x080A1036)
        } else {
            rgba(0x080A108E)
        };
        let veil_color = if self.background.is_none() {
            rgba(0x080A1036)
        } else {
            rgba(0x080A1068)
        };
        let (scale_x, scale_y) = self.scale_xy();
        let preview_img = self.selection_preview.clone();
        let annotation_count = self.annotations.len();
        let active_tool = self.active_tool;

        let entity_for_drag = cx.entity().clone();
        // Register window-level Capture listeners unconditionally so drags and fast releases
        // that leave this monitor's hitbox (e.g. cross-screen Win32 SetCapture) never drop.
        let drag_listener_layer = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let entity_move = entity_for_drag.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let handled = entity_move
                        .update(cx, |this, cx| this.handle_active_drag_move(ev, window, cx));
                    if handled {
                        cx.stop_propagation();
                    }
                });
                let entity_up = entity_for_drag.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let handled =
                        entity_up.update(cx, |this, cx| this.handle_active_drag_up(ev, window, cx));
                    if handled {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .size_0();

        div()
            .when(!is_text_typing, |d| d.track_focus(&self.focus_handle))
            .relative()
            .size_full()
            .overflow_hidden()
            .cursor(cursor_style)
            .child(drag_listener_layer)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| {
                    if this.is_other_monitor_dragging() {
                        return;
                    }
                    if this.is_text_typing {
                        this.cancel_text(cx);
                        return;
                    }
                    if this.current_drawing.is_some() {
                        this.current_drawing = None;
                        this.preview_dirty = true;
                        cx.notify();
                        return;
                    }
                    if this.mode == CaptureMode::Full && this.inline_stage != InlineStage::Default {
                        this.enter_inline_stage(InlineStage::Default, cx);
                        cx.notify();
                        return;
                    }
                    if this.active_tool.is_some() {
                        this.set_active_tool(None, cx);
                        cx.notify();
                        return;
                    }
                    if this.has_virtual_selection() {
                        this.clear_selection_and_annotations(window, cx);
                        cx.notify();
                    } else {
                        this.finish(None, window, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    if this.is_other_monitor_dragging() {
                        return;
                    }
                    let p = Point::new(f32::from(ev.position.x), f32::from(ev.position.y));
                    let p_v = this.local_to_virtual_point(p);
                    this.cursor = p;
                    this.has_cursor = true;
                    if this.claim_hover_monitor() {
                        window.activate_window();
                        cx.refresh_windows();
                    }
                    if this.mode == CaptureMode::ColorPicker {
                        let color = this.cursor_formatted_color(this.color_format);
                        this.finish(Some(CaptureOutcome::PickColor(color)), window, cx);
                        return;
                    }

                    if let Some(v_sel) = this.virtual_selection() {
                        let sel = this.local_selection_raw().unwrap_or(SelectionRect {
                            x: -10000.0,
                            y: -10000.0,
                            w: 0.0,
                            h: 0.0,
                        });
                        let hit = hit_test_selection(sel, p);
                        let is_owner = this.is_owner_monitor();

                        // Direct hover/click/drag on annotations even while a drawing tool is active (except Eraser).
                        if is_owner
                            && this.mode == CaptureMode::Full
                            && this.inline_stage == InlineStage::Default
                            && this.active_tool != Some(ToolKind::Eraser)
                            && hit == HandleHit::Inside
                        {
                            let bg_p = this.logical_to_bg_px(p);
                            let (sx, _) = this.scale_xy();
                            let hit_margin = 10.0 * sx;
                            if let Some(sel_idx) = this.selected_annotation
                                && let Some(ann) = this.annotations.get(sel_idx)
                                && let Some(handle) = ann.hit_handle(bg_p, (10.0 * sx).max(10.0))
                            {
                                if this.is_text_typing {
                                    this.commit_text(cx);
                                }
                                this.dragging_handle = Some(handle);
                                this.dragging_annotation = None;
                                this.drag_annotation_snapshot_taken = false;
                                this.last_nudge_at = None;
                                this.committed_dirty = true;
                                this.preview_dirty = true;
                                cx.notify();
                                return;
                            }
                            if let Some(idx) = Annotation::hit_index_for_mode(
                                &this.annotations,
                                bg_p,
                                hit_margin,
                                this.active_tool.is_some(),
                            ) {
                                let idx = if this.is_text_typing {
                                    this.commit_text(cx);
                                    let Some(refreshed) = Annotation::hit_index_for_mode(
                                        &this.annotations,
                                        bg_p,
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
                                    let (_, sy) = this.scale_xy();
                                    let logical_sz = (font_size / sy.max(0.1)).max(12.0);
                                    this.selected_annotation = Some(idx);
                                    this.dragging_handle = None;
                                    this.dragging_annotation = None;
                                    this.editing_text_index = Some(idx);
                                    this.is_text_typing = true;
                                    this.text_origin_px = pos;
                                    this.current_color = color;
                                    this.stroke_width = logical_sz;
                                    this.committed_dirty = true;
                                    this.preview_dirty = true;
                                    this.text_editor.update(cx, |ed, _| {
                                        ed.reset(&text);
                                        ed.color = color;
                                        ed.font_size = logical_sz;
                                        ed.placeholder = "输入文字…".to_string();
                                    });
                                    this.text_editor.read(cx).focus_handle.focus(window);
                                    window.prevent_default();
                                    window.invalidate_character_coordinates();
                                } else {
                                    this.selected_annotation = Some(idx);
                                    this.dragging_handle = None;
                                    this.dragging_annotation = Some(bg_p);
                                    this.drag_annotation_snapshot_taken = false;
                                    this.last_nudge_at = None;
                                    this.committed_dirty = true;
                                    this.preview_dirty = true;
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
                                this.preview_dirty = true;
                            }
                        }

                        // Inline annotation mode inside selection
                        if is_owner
                            && this.mode == CaptureMode::Full
                            && this.inline_stage == InlineStage::Default
                            && let Some(tool) = this.active_tool
                            && hit == HandleHit::Inside
                        {
                            let bg_p = this.logical_to_bg_px(p);
                            let (sx, _) = this.scale_xy();
                            if this.is_text_typing && tool != ToolKind::Text {
                                this.commit_text(cx);
                            }
                            match tool {
                                ToolKind::Badge => {
                                    this.push_undo_snapshot();
                                    let number = Annotation::next_badge_number(&this.annotations);
                                    this.annotations.push(Annotation::Badge {
                                        pos: bg_p,
                                        number,
                                        color: this.current_color,
                                        radius: this.stroke_width.clamp(10.0, 36.0) * sx,
                                    });
                                    this.sync_session_annotations();
                                    this.committed_dirty = true;
                                    this.preview_dirty = true;
                                }
                                ToolKind::Text => {
                                    if this.is_text_typing {
                                        this.commit_text(cx);
                                    }
                                    this.editing_text_index = None;
                                    this.is_text_typing = true;
                                    this.text_origin_px = bg_p;
                                    let font_sz = if this.stroke_width >= 12.0 {
                                        this.stroke_width
                                    } else {
                                        28.0
                                    };
                                    let col = this.current_color;
                                    this.text_editor.update(cx, |ed, _| {
                                        ed.reset("");
                                        ed.color = col;
                                        ed.font_size = font_sz;
                                        ed.placeholder = "输入文字…".to_string();
                                    });
                                    this.text_editor.read(cx).focus_handle.focus(window);
                                    window.prevent_default();
                                    window.invalidate_character_coordinates();
                                }
                                other => {
                                    this.current_drawing = Annotation::start_drawing_styled(
                                        other,
                                        bg_p,
                                        this.current_color,
                                        this.stroke_width,
                                        this.marker_straight_mode,
                                        this.tool_groups.arrow_style,
                                        sx,
                                    );
                                    this.preview_dirty = true;
                                }
                            }
                            cx.notify();
                            return;
                        }

                        if this.is_text_typing {
                            this.commit_text(cx);
                        }

                        match hit {
                            HandleHit::NW => this.start_drag(DragMode::ResizeNW, p_v, false),
                            HandleHit::NE => this.start_drag(DragMode::ResizeNE, p_v, false),
                            HandleHit::SW => this.start_drag(DragMode::ResizeSW, p_v, false),
                            HandleHit::SE => this.start_drag(DragMode::ResizeSE, p_v, false),
                            HandleHit::N => this.start_drag(DragMode::ResizeN, p_v, false),
                            HandleHit::S => this.start_drag(DragMode::ResizeS, p_v, false),
                            HandleHit::W => this.start_drag(DragMode::ResizeW, p_v, false),
                            HandleHit::E => this.start_drag(DragMode::ResizeE, p_v, false),
                            HandleHit::Inside => {
                                // Snipaste-style double-click inside selection copies & finishes immediately.
                                if this.mode == CaptureMode::Full
                                    && this.inline_stage == InlineStage::Default
                                    && this.active_tool.is_none()
                                    && ev.click_count >= 2
                                {
                                    this.complete_selection_with(
                                        true,
                                        |image, rect| CaptureOutcome::Copy { image, rect },
                                        window,
                                        cx,
                                    );
                                    return;
                                }
                                this.start_drag(
                                    DragMode::Moving {
                                        offset_x: p_v.x - v_sel.x,
                                        offset_y: p_v.y - v_sel.y,
                                    },
                                    p_v,
                                    false,
                                );
                            }
                            HandleHit::Outside => {
                                // Protect existing annotations from accidental outside clicks.
                                if this.active_tool.is_some()
                                    || this.has_any_annotations_in_session()
                                {
                                    return;
                                }
                                this.beautify_preset = None;
                                this.start_drag(
                                    DragMode::Creating {
                                        origin_x: p_v.x,
                                        origin_y: p_v.y,
                                    },
                                    p_v,
                                    true,
                                );
                                cx.refresh_windows();
                            }
                        }
                    } else {
                        this.start_drag(
                            DragMode::Creating {
                                origin_x: p_v.x,
                                origin_y: p_v.y,
                            },
                            p_v,
                            false,
                        );
                        cx.refresh_windows();
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                if this.is_other_monitor_locked() {
                    return;
                }
                let p = Point::new(f32::from(ev.position.x), f32::from(ev.position.y));
                this.cursor = p;
                this.has_cursor = true;
                if this.claim_hover_monitor() {
                    window.activate_window();
                    cx.refresh_windows();
                }

                if let Some(sel) = this.local_selection_raw() {
                    let hit = hit_test_selection(sel, p);
                    let (next_hover_handle, next_hover_ann) = if this.is_owner_monitor()
                        && this.mode == CaptureMode::Full
                        && this.inline_stage == InlineStage::Default
                        && this.active_tool != Some(ToolKind::Eraser)
                        && hit == HandleHit::Inside
                    {
                        let bg_p = this.logical_to_bg_px(p);
                        let (sx, _) = this.scale_xy();
                        let h = this
                            .selected_annotation
                            .and_then(|idx| this.annotations.get(idx))
                            .and_then(|ann| ann.hit_handle(bg_p, (10.0 * sx).max(10.0)));
                        let a = if h.is_none() {
                            Annotation::hit_index_for_mode(
                                &this.annotations,
                                bg_p,
                                10.0 * sx,
                                this.active_tool.is_some(),
                            )
                        } else {
                            None
                        };
                        (h, a)
                    } else {
                        (None, None)
                    };
                    let canvas_hover_changed = this.hover_handle != next_hover_handle
                        || this.hover_annotation_index != next_hover_ann;
                    if this.last_hover_hit != Some(hit) || canvas_hover_changed {
                        this.last_hover_hit = Some(hit);
                        this.hover_handle = next_hover_handle;
                        this.hover_annotation_index = next_hover_ann;
                        if canvas_hover_changed {
                            this.preview_dirty = true;
                        }
                        cx.notify();
                    }
                } else {
                    this.maybe_query_snap_elements(cx);
                    cx.notify();
                }
            }))
            .on_scroll_wheel(cx.listener(|this, ev: &ScrollWheelEvent, _, cx| {
                if this.is_other_monitor_locked() {
                    return;
                }
                let has_sel = this.has_virtual_selection();
                if this.mode == CaptureMode::ColorPicker && !has_sel {
                    this.color_format = this.color_format.next();
                    cx.notify();
                    return;
                }
                if !has_sel {
                    let dy: f32 = match ev.delta {
                        gpui::ScrollDelta::Lines(l) => l.y,
                        gpui::ScrollDelta::Pixels(p) => p.y.into(),
                    };
                    let delta = if dy > 0.0 {
                        1
                    } else if dy < 0.0 {
                        -1
                    } else {
                        0
                    };
                    if delta != 0 && this.step_snap_depth(delta) {
                        cx.notify();
                    }
                    return;
                }
                let dy: f32 = match ev.delta {
                    gpui::ScrollDelta::Lines(l) => l.y,
                    gpui::ScrollDelta::Pixels(p) => p.y.into(),
                };
                let dir = if dy > 0.0 {
                    1
                } else if dy < 0.0 {
                    -1
                } else {
                    0
                };
                if this.adjust_active_tool_size(dir, cx) {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let key = ev.keystroke.key.as_str();
                if this.is_other_monitor_dragging() {
                    if matches!(key, "escape" | "Escape") {
                        this.finish(None, window, cx);
                    }
                    return;
                }
                let has_sel = this.has_virtual_selection();
                let is_owner = this.is_owner_monitor();
                if !has_sel && this.is_other_monitor_locked() {
                    if matches!(key, "escape" | "Escape") {
                        this.finish(None, window, cx);
                    }
                    return;
                }
                let ctrl = ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform;
                let step = if ev.keystroke.modifiers.shift {
                    10.0
                } else {
                    1.0
                };

                if this.is_text_typing {
                    match key {
                        "enter" | "Return" => this.commit_text(cx),
                        "escape" | "Escape" => this.cancel_text(cx),
                        _ => {}
                    }
                    return;
                }

                if ctrl {
                    match key {
                        "z" | "Z" if is_owner => {
                            if ev.keystroke.modifiers.shift {
                                this.redo(cx);
                            } else {
                                this.undo(cx);
                            }
                            cx.notify();
                            return;
                        }
                        "y" | "Y" if is_owner => {
                            this.redo(cx);
                            cx.notify();
                            return;
                        }
                        "c" | "C" if this.mode == CaptureMode::Full => {
                            this.complete_selection_with(
                                true,
                                |image, rect| CaptureOutcome::Copy { image, rect },
                                window,
                                cx,
                            );
                            return;
                        }
                        "s" | "S" if this.mode == CaptureMode::Full => {
                            this.complete_selection_with(
                                true,
                                |image, rect| CaptureOutcome::Save { image, rect },
                                window,
                                cx,
                            );
                            return;
                        }
                        "a" | "A" => {
                            let mon_v = this.monitor_virtual_rect();
                            if let Ok(mut s) = this.session.lock() {
                                s.selection = Some(mon_v);
                                s.owner_monitor = Some(this.monitor_index);
                                s.active_hover_monitor = Some(this.monitor_index);
                                s.drag_monitor = None;
                                s.drag_cursor = None;
                                if !is_owner {
                                    s.owner_annotations = None;
                                    s.beautify_preset = None;
                                }
                            }
                            cx.notify();
                            cx.refresh_windows();
                            return;
                        }
                        _ => {}
                    }
                }

                match key {
                    "escape" | "Escape" => {
                        if this.current_drawing.is_some() {
                            this.current_drawing = None;
                            this.preview_dirty = true;
                            cx.notify();
                        } else if this.selected_annotation.is_some() {
                            this.selected_annotation = None;
                            this.hover_annotation_index = None;
                            this.hover_handle = None;
                            this.dragging_handle = None;
                            this.dragging_annotation = None;
                            this.last_nudge_at = None;
                            this.preview_dirty = true;
                            cx.notify();
                        } else if this.mode == CaptureMode::Full
                            && this.inline_stage != InlineStage::Default
                        {
                            this.enter_inline_stage(InlineStage::Default, cx);
                            cx.notify();
                        } else if this.active_tool.is_some() {
                            this.set_active_tool(None, cx);
                            cx.notify();
                        } else if has_sel {
                            this.clear_selection_and_annotations(window, cx);
                            cx.notify();
                        } else {
                            this.finish(None, window, cx);
                        }
                    }
                    "delete" | "Delete" | "backspace" | "Backspace"
                        if this.selected_annotation.is_some() =>
                    {
                        if this.delete_selected_annotation() {
                            cx.notify();
                        }
                    }
                    "enter" | "Return" => {
                        this.confirm_primary_action(window, cx);
                    }
                    "c" | "C" if !has_sel => {
                        match resolve_c_key_action(&this.mode, ev.keystroke.modifiers.shift) {
                            CKeyAction::EnterColorPicker => {
                                this.clear_selection_and_annotations(window, cx);
                                this.mode = CaptureMode::ColorPicker;
                                cx.notify();
                            }
                            CKeyAction::PickFormatted => {
                                let color = this.cursor_formatted_color(this.color_format);
                                this.finish(Some(CaptureOutcome::PickColor(color)), window, cx);
                            }
                            CKeyAction::PickRgb => {
                                let color = this.cursor_rgb_color();
                                this.finish(Some(CaptureOutcome::PickColor(color)), window, cx);
                            }
                            CKeyAction::PickHex => {
                                let color = this.cursor_hex_color();
                                this.finish(Some(CaptureOutcome::PickColor(color)), window, cx);
                            }
                        }
                    }
                    "tab" | "Tab" | " " | "space" if this.mode == CaptureMode::ColorPicker => {
                        this.color_format = this.color_format.next();
                        cx.notify();
                    }
                    "tab" | "Tab" | "ISO_Left_Tab"
                        if !has_sel && this.mode != CaptureMode::ColorPicker =>
                    {
                        let delta = if ev.keystroke.modifiers.shift || key == "ISO_Left_Tab" {
                            -1
                        } else {
                            1
                        };
                        if this.step_snap_depth(delta) {
                            cx.notify();
                        }
                    }
                    "[" if has_sel && is_owner => {
                        if this.adjust_active_tool_size(-1, cx) {
                            cx.notify();
                        }
                    }
                    "]" if has_sel && is_owner => {
                        if this.adjust_active_tool_size(1, cx) {
                            cx.notify();
                        }
                    }
                    "1" if has_sel && is_owner && this.mode == CaptureMode::Full => {
                        this.toggle_shape_group(cx);
                        cx.notify();
                    }
                    "2" if has_sel && is_owner && this.mode == CaptureMode::Full => {
                        this.toggle_connector_group(cx);
                        cx.notify();
                    }
                    "3" if has_sel && is_owner && this.mode == CaptureMode::Full => {
                        this.toggle_pen_group(cx);
                        cx.notify();
                    }
                    "4" if has_sel && is_owner && this.mode == CaptureMode::Full => {
                        this.toggle_tool(ToolKind::Highlight, cx);
                        cx.notify();
                    }
                    "5" if has_sel && is_owner && this.mode == CaptureMode::Full => {
                        this.toggle_tool(ToolKind::Mosaic, cx);
                        cx.notify();
                    }
                    "6" if has_sel && is_owner && this.mode == CaptureMode::Full => {
                        this.toggle_tool(ToolKind::Text, cx);
                        cx.notify();
                    }
                    "7" if has_sel && is_owner && this.mode == CaptureMode::Full => {
                        this.toggle_tool(ToolKind::Badge, cx);
                        cx.notify();
                    }
                    "x" | "X" if has_sel && is_owner && this.mode == CaptureMode::Full => {
                        this.toggle_tool(ToolKind::Eraser, cx);
                        cx.notify();
                    }
                    "v" | "V" if has_sel && is_owner && this.mode == CaptureMode::Full => {
                        this.set_active_tool(None, cx);
                        cx.notify();
                    }
                    "o" | "O"
                        if this.mode == CaptureMode::Full
                            && has_sel
                            && this.ocr_available
                            && this.active_tool.is_none()
                            && !ctrl
                            && !ev.keystroke.modifiers.alt =>
                    {
                        let open_window = ev.keystroke.modifiers.shift.then_some(true);
                        this.complete_selection_with(
                            false,
                            move |image, _| CaptureOutcome::Ocr { image, open_window },
                            window,
                            cx,
                        );
                    }
                    "q" | "Q"
                        if this.mode == CaptureMode::Full
                            && has_sel
                            && this.qr_available
                            && this.active_tool.is_none() =>
                    {
                        this.complete_selection_with(
                            false,
                            |image, _| CaptureOutcome::ScanQr { image },
                            window,
                            cx,
                        );
                    }
                    "t" | "T" | "p" | "P" if this.mode == CaptureMode::Full => {
                        if has_sel {
                            this.complete_selection_with(
                                true,
                                |image, rect| CaptureOutcome::Pin { image, rect },
                                window,
                                cx,
                            );
                        } else if key == "p" || key == "P" {
                            this.finish(Some(CaptureOutcome::PinClipboard), window, cx);
                        }
                    }
                    "r" | "R" if this.mode == CaptureMode::Full && this.active_tool.is_none() => {
                        if this.inline_stage == InlineStage::Record {
                            if has_sel {
                                this.confirm_primary_action(window, cx);
                            } else {
                                this.enter_inline_stage(InlineStage::Default, cx);
                                cx.notify();
                            }
                        } else {
                            this.enter_inline_stage(InlineStage::Record, cx);
                            cx.notify();
                        }
                    }
                    "l" | "L" if this.mode == CaptureMode::Full && this.active_tool.is_none() => {
                        if this.inline_stage == InlineStage::Longshot {
                            if has_sel {
                                this.confirm_primary_action(window, cx);
                            } else {
                                this.enter_inline_stage(InlineStage::Default, cx);
                                cx.notify();
                            }
                        } else {
                            this.enter_inline_stage(InlineStage::Longshot, cx);
                            cx.notify();
                        }
                    }
                    "g" | "G" if this.mode == CaptureMode::Full && !has_sel => {
                        this.finish(Some(CaptureOutcome::OpenGallery), window, cx);
                    }
                    "," if this.mode == CaptureMode::Full && !has_sel => {
                        this.finish(Some(CaptureOutcome::OpenSettings), window, cx);
                    }
                    "f" | "F" => {
                        let mon_v = this.monitor_virtual_rect();
                        if let Ok(mut s) = this.session.lock() {
                            s.selection = Some(mon_v);
                            s.owner_monitor = Some(this.monitor_index);
                            s.active_hover_monitor = Some(this.monitor_index);
                            s.drag_monitor = None;
                            s.drag_cursor = None;
                            if !is_owner {
                                s.owner_annotations = None;
                                s.beautify_preset = None;
                            }
                        }
                        cx.notify();
                        cx.refresh_windows();
                    }
                    "left" | "ArrowLeft" | "right" | "ArrowRight" | "up" | "ArrowUp" | "down"
                    | "ArrowDown" => {
                        let (dx_l, dy_l) = match key {
                            "left" | "ArrowLeft" => (-step, 0.0),
                            "right" | "ArrowRight" => (step, 0.0),
                            "up" | "ArrowUp" => (0.0, -step),
                            _ => (0.0, step),
                        };
                        if let Some(idx) = this.selected_annotation
                            && idx < this.annotations.len()
                        {
                            let (sx, sy) = this.scale_xy();
                            let now = Instant::now();
                            let should_snapshot =
                                this.last_nudge_at.is_none_or(|(last_idx, at)| {
                                    last_idx != idx
                                        || now.duration_since(at) > Duration::from_millis(600)
                                });
                            if should_snapshot {
                                this.push_undo_snapshot();
                            }
                            this.last_nudge_at = Some((idx, now));
                            this.annotations[idx].translate_in_place(dx_l * sx, dy_l * sy);
                            this.sync_session_annotations();
                            this.committed_dirty = true;
                            this.preview_dirty = true;
                            cx.notify();
                        } else if has_sel {
                            let (sx, sy) = this.local_to_virtual_scale();
                            let bounds = this.drag_bounds();
                            let need_refresh = if let Ok(mut s) = this.session.lock()
                                && let Some(mut v_sel) = s.selection
                            {
                                v_sel.x += dx_l * sx;
                                v_sel.y += dy_l * sy;
                                s.selection = Some(v_sel.clamped_in_bounds(bounds));
                                s.monitors.len() > 1
                            } else {
                                false
                            };
                            cx.notify();
                            if need_refresh {
                                cx.refresh_windows();
                            }
                        }
                    }
                    _ => {}
                }
            }))
            .when_some(self.render_bg.clone(), |root, bg| {
                root.child(img(bg).absolute().inset_0().size_full())
            })
            .when_some(active_rect_pair, |root, (r_raw, r)| {
                let top_h = r.y.max(0.0);
                let bot_y = r.bottom().min(self.logical_h);
                let bot_h = (self.logical_h - bot_y).max(0.0);
                let left_w = r.x.max(0.0);
                let right_x = r.right().min(self.logical_w);
                let right_w = (self.logical_w - right_x).max(0.0);
                let mid_h = (bot_y - top_h).max(0.0);

                let (phys_w, phys_h) =
                    if is_locked_selection && let Some((pw, ph)) = locked_phys_size {
                        (pw.max(1), ph.max(1))
                    } else {
                        (
                            (r.w * scale_x).round().max(1.0) as u32,
                            (r.h * scale_y).round().max(1.0) as u32,
                        )
                    };
                let badge_y = if r.y >= 40.0 { r.y - 36.0 } else { r.y + 10.0 };
                let badge_x = r.x.clamp(10.0, (self.logical_w - 260.0).max(10.0));
                let badge_text = if !is_locked_selection {
                    if let Some(win) = &hovered_win {
                        let kind = win.source.label();
                        if win.source == SnapSource::Window {
                            if !win.title.is_empty() {
                                format!("{phys_w} × {phys_h} · {}", win.title)
                            } else {
                                format!("{phys_w} × {phys_h} · {kind}")
                            }
                        } else if !win.title.is_empty() {
                            format!("{phys_w} × {phys_h} · {} · {kind}", win.title)
                        } else {
                            format!("{phys_w} × {phys_h} · {kind}")
                        }
                    } else {
                        format!("{phys_w} × {phys_h}")
                    }
                } else if stage == InlineStage::Record {
                    let fmt_lbl = match normalize_record_format_key(&self.prefs.record_format) {
                        "gif" => "GIF",
                        _ => "MP4",
                    };
                    format!("{phys_w} × {phys_h} · {fmt_lbl}")
                } else if stage == InlineStage::Longshot {
                    format!("{phys_w} × {phys_h} · 长截图")
                } else if let Some(tool) = active_tool {
                    let (name, _) = tool_display_label(tool);
                    if annotation_count > 0 {
                        format!("{phys_w} × {phys_h} · {name} · {annotation_count}")
                    } else {
                        format!("{phys_w} × {phys_h} · {name}")
                    }
                } else if annotation_count > 0 {
                    format!("{phys_w} × {phys_h} · {annotation_count}")
                } else {
                    format!("{phys_w} × {phys_h}")
                };

                let is_beautify_active = is_locked_selection
                    && stage == InlineStage::Default
                    && self.active_tool.is_none()
                    && self.beautify_preset.is_some();
                let beautify_rect = if is_beautify_active {
                    self.beautify_preview_rect(r)
                } else {
                    None
                };

                root
                    // Live inline-annotated selection surface (clipped cleanly to selection bounds when unframed)
                    .when_some(
                        if is_locked_selection
                            && stage == InlineStage::Default
                            && beautify_rect.is_none()
                        {
                            preview_img.clone()
                        } else {
                            None
                        },
                        |p, img_handle| {
                            p.child(
                                div()
                                    .absolute()
                                    .left(px(r.x))
                                    .top(px(r.y))
                                    .w(px(r.w))
                                    .h(px(r.h))
                                    .overflow_hidden()
                                    .child(img(img_handle).size_full()),
                            )
                        },
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(0.0))
                            .top(px(0.0))
                            .w(px(self.logical_w))
                            .h(px(top_h))
                            .bg(dim_color),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(0.0))
                            .top(px(bot_y))
                            .w(px(self.logical_w))
                            .h(px(bot_h))
                            .bg(dim_color),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(0.0))
                            .top(px(top_h))
                            .w(px(left_w))
                            .h(px(mid_h))
                            .bg(dim_color),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(right_x))
                            .top(px(top_h))
                            .w(px(right_w))
                            .h(px(mid_h))
                            .bg(dim_color),
                    )
                    // Draw beautified frame above the dim scrim at its exact expanded output rect (WYSIWYG).
                    .when_some(beautify_rect.zip(preview_img), |p, (br, img_handle)| {
                        p.child(
                            div()
                                .absolute()
                                .left(px(br.x))
                                .top(px(br.y))
                                .w(px(br.w))
                                .h(px(br.h))
                                .border_1()
                                .border_color(t.border_subtle())
                                .child(
                                    img(img_handle)
                                        .size_full()
                                        .object_fit(gpui::ObjectFit::Contain),
                                ),
                        )
                    })
                    // Unclipped raw bounds let the root overflow clip seams smoothly across monitors.
                    .when(beautify_rect.is_none(), |p| {
                        p.child(
                            div()
                                .absolute()
                                .left(px(r_raw.x - 1.0))
                                .top(px(r_raw.y - 1.0))
                                .w(px(r_raw.w + 2.0))
                                .h(px(r_raw.h + 2.0))
                                .border_1()
                                .border_color(rgba(0xffffffe0)),
                        )
                        .child(
                            div()
                                .absolute()
                                .left(px(r_raw.x))
                                .top(px(r_raw.y))
                                .w(px(r_raw.w))
                                .h(px(r_raw.h))
                                .border(px(2.0))
                                .border_color(if is_locked_selection {
                                    rgb(accent)
                                } else {
                                    rgba((accent << 8) | 0xdd)
                                }),
                        )
                    })
                    .when(
                        matches!(stage, InlineStage::Record | InlineStage::Longshot)
                            && r_raw.w >= 28.0
                            && r_raw.h >= 28.0,
                        |p| {
                            let arm = 18.0f32.min(r_raw.w * 0.3).min(r_raw.h * 0.3);
                            let thick = 3.0f32;
                            let off = 2.0f32;
                            let col = rgb(accent);
                            p.child(
                                div()
                                    .absolute()
                                    .left(px(r_raw.x - off))
                                    .top(px(r_raw.y - off))
                                    .w(px(arm))
                                    .h(px(arm))
                                    .border_t(px(thick))
                                    .border_l(px(thick))
                                    .border_color(col)
                                    .rounded_tl(px(theme::R_BADGE)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left(px(r_raw.right() + off - arm))
                                    .top(px(r_raw.y - off))
                                    .w(px(arm))
                                    .h(px(arm))
                                    .border_t(px(thick))
                                    .border_r(px(thick))
                                    .border_color(col)
                                    .rounded_tr(px(theme::R_BADGE)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left(px(r_raw.x - off))
                                    .top(px(r_raw.bottom() + off - arm))
                                    .w(px(arm))
                                    .h(px(arm))
                                    .border_b(px(thick))
                                    .border_l(px(thick))
                                    .border_color(col)
                                    .rounded_bl(px(theme::R_BADGE)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left(px(r_raw.right() + off - arm))
                                    .top(px(r_raw.bottom() + off - arm))
                                    .w(px(arm))
                                    .h(px(arm))
                                    .border_b(px(thick))
                                    .border_r(px(thick))
                                    .border_color(col)
                                    .rounded_br(px(theme::R_BADGE)),
                            )
                        },
                    )
                    .when(show_badge_on_this, |p| {
                        p.child(
                            div()
                                .absolute()
                                .left(px(badge_x))
                                .top(px(badge_y))
                                .px(px(theme::SPACE_2))
                                .py(px(theme::SPACE_1))
                                .rounded(px(theme::R_CONTROL))
                                .bg(t.float_surface())
                                .border_1()
                                .border_color(t.float_border())
                                .shadow(t.float_shadows())
                                .flex()
                                .items_center()
                                .gap(px(theme::SPACE_2))
                                .child(div().size(px(6.0)).rounded_full().bg(rgb(accent)))
                                .child(
                                    div()
                                        .font_family(t.mono_font())
                                        .text_size(px(12.0))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(t.text_primary))
                                        .child(badge_text),
                                ),
                        )
                    })
                    .when(
                        is_locked_selection
                            && beautify_rect.is_none()
                            && r_raw.w >= 16.0
                            && r_raw.h >= 16.0,
                        |p| {
                            let pts = [
                                (r_raw.x, r_raw.y),
                                (r_raw.x + r_raw.w * 0.5, r_raw.y),
                                (r_raw.right(), r_raw.y),
                                (r_raw.right(), r_raw.y + r_raw.h * 0.5),
                                (r_raw.right(), r_raw.bottom()),
                                (r_raw.x + r_raw.w * 0.5, r_raw.bottom()),
                                (r_raw.x, r_raw.bottom()),
                                (r_raw.x, r_raw.y + r_raw.h * 0.5),
                            ];
                            p.children(pts.into_iter().map(|(hx, hy)| {
                                div()
                                    .absolute()
                                    .left(px(hx - 6.0))
                                    .top(px(hy - 6.0))
                                    .size(px(12.0))
                                    .rounded_full()
                                    .bg(rgb(0xffffff))
                                    .border(px(2.0))
                                    .border_color(rgb(accent))
                                    .shadow_sm()
                            }))
                        },
                    )
            })
            .when(
                active_rect_pair.is_none() && self.mode != CaptureMode::ColorPicker,
                |root| root.child(div().absolute().inset_0().bg(veil_color)),
            )
            // Inline live text editor directly on the frozen screen (WYSIWYG pixel-locked glass frame)
            .when(is_text_typing, |root| {
                let logical_pos = self.bg_px_to_logical(self.text_origin_px);
                let text_col = self.text_editor.read(cx).color;
                let luma = 0.299 * text_col[0] as f32
                    + 0.587 * text_col[1] as f32
                    + 0.114 * text_col[2] as f32;
                let inline_bg = if luma > 165.0 {
                    rgba(0x0F172A5C)
                } else {
                    rgba(0xFFFFFF44)
                };
                // Offset by border (1px) + padding (4px / 2px) so text stays pixel-locked on Enter.
                root.child(
                    div()
                        .occlude()
                        .absolute()
                        .left(px(logical_pos.x - 5.0))
                        .top(px(logical_pos.y - 3.0))
                        .px(px(4.0))
                        .py(px(2.0))
                        .rounded(px(6.0))
                        .bg(inline_bg)
                        .border_1()
                        .border_color(theme::with_alpha(t.accent, 0.85))
                        .shadow(t.raised_pill_shadows())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(self.text_editor.clone()),
                )
            })
            .when(!is_locked_selection && is_active_screen, |root| {
                let is_full = self.mode == CaptureMode::Full;
                root.child(
                    div()
                        .absolute()
                        .top(px(40.0))
                        .left_0()
                        .w(px(self.logical_w))
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .occlude()
                                .h(px(40.0))
                                .px(px(theme::SPACE_2))
                                .rounded(px(theme::R_CARD))
                                .bg(t.float_surface())
                                .border_1()
                                .border_color(t.float_border())
                                .shadow(t.float_shadows())
                                .flex()
                                .items_center()
                                .gap(px(theme::SPACE_1))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    div().px(px(theme::SPACE_1)).flex().items_center().child(
                                        svg()
                                            .path("slate-mark.svg")
                                            .size(px(16.0))
                                            .text_color(rgb(t.accent)),
                                    ),
                                )
                                .when(!is_full, |bar| {
                                    bar.child(
                                        div()
                                            .pr(px(theme::SPACE_1))
                                            .text_size(px(12.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(rgb(t.text_primary))
                                            .child(guidance),
                                    )
                                })
                                .when(is_full, |bar| {
                                    bar.child(top_hud_mode_btn(
                                        "hud-mode-capture",
                                        t,
                                        None,
                                        "capture-area.svg",
                                        stage == InlineStage::Default,
                                        t.accent,
                                        "智能截图与标注",
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.enter_inline_stage(InlineStage::Default, cx);
                                            cx.notify();
                                        }),
                                    ))
                                    .child(top_hud_mode_btn(
                                        "hud-mode-record",
                                        t,
                                        Some("R"),
                                        "capture-record.svg",
                                        stage == InlineStage::Record,
                                        t.danger,
                                        "区域录屏 (R)",
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            let next = if this.inline_stage == InlineStage::Record {
                                                InlineStage::Default
                                            } else {
                                                InlineStage::Record
                                            };
                                            this.enter_inline_stage(next, cx);
                                            cx.notify();
                                        }),
                                    ))
                                    .child(top_hud_mode_btn(
                                        "hud-mode-longshot",
                                        t,
                                        Some("L"),
                                        "capture-longshot.svg",
                                        stage == InlineStage::Longshot,
                                        t.teal,
                                        "滚动长图 (L)",
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            let next = if this.inline_stage == InlineStage::Longshot
                                            {
                                                InlineStage::Default
                                            } else {
                                                InlineStage::Longshot
                                            };
                                            this.enter_inline_stage(next, cx);
                                            cx.notify();
                                        }),
                                    ))
                                    .child(bar_sep(t))
                                    .child(top_hud_btn(
                                        "hud-color",
                                        t,
                                        "C",
                                        "color-picker.svg",
                                        "屏幕取色 (C)",
                                        cx.listener(|this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.clear_selection_and_annotations(window, cx);
                                            this.mode = CaptureMode::ColorPicker;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(top_hud_btn(
                                        "hud-pin",
                                        t,
                                        "P",
                                        "sticky.svg",
                                        "贴剪贴板浮卡 (P)",
                                        cx.listener(|this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.finish(
                                                Some(CaptureOutcome::PinClipboard),
                                                window,
                                                cx,
                                            );
                                        }),
                                    ))
                                    .child(top_hud_btn(
                                        "hud-stage",
                                        t,
                                        "G",
                                        "history.svg",
                                        "打开 Slate 舞台 (G)",
                                        cx.listener(|this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.finish(
                                                Some(CaptureOutcome::OpenGallery),
                                                window,
                                                cx,
                                            );
                                        }),
                                    ))
                                    .child(top_hud_btn(
                                        "hud-settings",
                                        t,
                                        ",",
                                        "settings.svg",
                                        "偏好设置 (,)",
                                        cx.listener(|this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.finish(
                                                Some(CaptureOutcome::OpenSettings),
                                                window,
                                                cx,
                                            );
                                        }),
                                    ))
                                }),
                        ),
                )
            })
            .when_some(magnifier_cursor, |root, cursor| {
                root.child(self.render_magnifier(cursor))
            })
            .when(show_toolbar_on_this, |root| {
                if let Some((_, sel_clip)) = local_sel_pair {
                    root.child(self.render_unified_toolbar(sel_clip, cx))
                } else {
                    root
                }
            })
    }
}

struct OverlayTooltip {
    text: SharedString,
    bg: u32,
    fg: u32,
    border: Hsla,
    shadows: Vec<gpui::BoxShadow>,
}

impl Render for OverlayTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(theme::SPACE_2))
            .py(px(theme::SPACE_1))
            .rounded(px(theme::R_CONTROL))
            .bg(rgb(self.bg))
            .border_1()
            .border_color(self.border)
            .shadow(self.shadows.clone())
            .text_size(px(11.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(rgb(self.fg))
            .whitespace_nowrap()
            .child(self.text.clone())
    }
}

fn overlay_tooltip(
    t: &StudioTheme,
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    let bg = if t.is_dark {
        t.bg_surface
    } else {
        theme::DARK_BG_SURFACE
    };
    let fg = theme::contrast_fg(bg);
    let border = theme::with_alpha(fg, 0.14);
    let shadows = t.raised_pill_shadows();
    move |_window, cx| {
        let text = text.clone();
        let shadows = shadows.clone();
        cx.new(move |_| OverlayTooltip {
            text,
            bg,
            fg,
            border,
            shadows,
        })
        .into()
    }
}

fn with_tip(
    id: impl Into<gpui::ElementId>,
    t: &StudioTheme,
    tip: impl Into<SharedString>,
    child: impl IntoElement,
) -> impl IntoElement {
    div().id(id).tooltip(overlay_tooltip(t, tip)).child(child)
}

#[derive(Clone, Copy)]
enum ActionIconTone {
    Neutral,
    Cancel,
    Primary,
    Danger,
    Rose,
    Teal,
    TealSolid,
}

fn bar_sep(t: &StudioTheme) -> impl IntoElement {
    bar_divider(t, 20.0)
}

fn overlay_icon_pill(
    id: impl Into<gpui::ElementId>,
    t: &StudioTheme,
    icon: &'static str,
    active: bool,
    tip: &'static str,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let press_bg = t.ctl_active();
    div()
        .id(id)
        .size(px(32.0))
        .rounded(px(theme::R_CONTROL))
        .bg(if active {
            t.segmented_pill_bg()
        } else {
            rgba(0x00000000).into()
        })
        .border_1()
        .border_color(if active {
            t.border_strong()
        } else {
            rgba(0x00000000).into()
        })
        .when(active, |d| d.shadow(t.raised_pill_shadows()))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
        .active(move |s| s.bg(press_bg))
        .tooltip(overlay_tooltip(t, tip))
        .on_mouse_down(MouseButton::Left, handler)
        .child(svg().path(icon).size(px(16.0)).text_color(rgb(if active {
            t.accent
        } else {
            t.text_secondary
        })))
}

fn overlay_opt_pill(
    id: impl Into<gpui::ElementId>,
    t: &StudioTheme,
    label: &'static str,
    active: bool,
    tip: &'static str,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let press_bg = t.ctl_active();
    div()
        .id(id)
        .h(px(28.0))
        .px(px(theme::SPACE_2))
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
        .when(active, |d| d.shadow(t.raised_pill_shadows()))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
        .active(move |s| s.bg(press_bg))
        .tooltip(overlay_tooltip(t, tip))
        .on_mouse_down(MouseButton::Left, handler)
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(if active {
                    gpui::FontWeight::MEDIUM
                } else {
                    gpui::FontWeight::NORMAL
                })
                .text_color(rgb(if active {
                    t.text_primary
                } else {
                    t.text_secondary
                }))
                .child(label),
        )
}

fn tool_icon_btn(
    id: impl Into<gpui::ElementId>,
    t: &StudioTheme,
    icon: &'static str,
    is_active: bool,
    is_disabled: bool,
    tip: &'static str,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    with_tip(
        id,
        t,
        tip,
        primary_tool_btn(t, icon, is_active, is_disabled, handler),
    )
}

fn icon_action_btn(
    id: impl Into<gpui::ElementId>,
    t: &StudioTheme,
    icon: &'static str,
    tone: ActionIconTone,
    tip: impl Into<SharedString>,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let base = div()
        .id(id)
        .size(px(36.0))
        .rounded(px(theme::R_CONTROL))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .tooltip(overlay_tooltip(t, tip));
    let (styled, icon_color) = match tone {
        ActionIconTone::Primary => {
            let fg = t.accent_fg_safe();
            let hover_bg = t.primary_pill_hover_bg();
            let press_bg = t.primary_pill_active_bg();
            (
                base.bg(t.primary_pill_bg())
                    .shadow(t.accent_cta_shadows())
                    .hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(press_bg)),
                fg,
            )
        }
        ActionIconTone::Danger => {
            let fg = theme::contrast_fg(t.danger);
            let hover_target = if t.is_dark { 0xFFFFFF } else { 0x000000 };
            let hover_bg = rgb(theme::mix_rgb(t.danger, hover_target, 0.10));
            let press_bg = rgb(theme::mix_rgb(t.danger, 0x000000, 0.18));
            (
                base.bg(rgb(t.danger))
                    .hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(press_bg)),
                fg,
            )
        }
        ActionIconTone::Cancel => {
            let hover_bg = theme::with_alpha(t.danger, if t.is_dark { 0.18 } else { 0.10 });
            let press_bg = theme::with_alpha(t.danger, if t.is_dark { 0.28 } else { 0.16 });
            (
                base.hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(press_bg)),
                t.text_secondary,
            )
        }
        ActionIconTone::Rose => {
            let hover_bg = theme::with_alpha(t.danger, if t.is_dark { 0.20 } else { 0.10 });
            let press_bg = theme::with_alpha(t.danger, if t.is_dark { 0.28 } else { 0.16 });
            (
                base.hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(press_bg)),
                t.danger,
            )
        }
        ActionIconTone::Teal => {
            let hover_bg = theme::with_alpha(t.teal, if t.is_dark { 0.20 } else { 0.12 });
            let press_bg = theme::with_alpha(t.teal, if t.is_dark { 0.28 } else { 0.18 });
            (
                base.hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(press_bg)),
                t.teal,
            )
        }
        ActionIconTone::TealSolid => {
            let fg = theme::contrast_fg(t.teal);
            let hover_target = if t.is_dark { 0xFFFFFF } else { 0x000000 };
            let hover_bg = rgb(theme::mix_rgb(t.teal, hover_target, 0.10));
            let press_bg = rgb(theme::mix_rgb(t.teal, 0x000000, 0.18));
            (
                base.bg(rgb(t.teal))
                    .hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(press_bg)),
                fg,
            )
        }
        ActionIconTone::Neutral => {
            let hover_bg = t.ctl_hover();
            let press_bg = t.ctl_active();
            (
                base.hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(press_bg)),
                t.text_primary,
            )
        }
    };
    styled
        .on_mouse_down(MouseButton::Left, handler)
        .child(svg().path(icon).size(px(20.0)).text_color(rgb(icon_color)))
}

#[allow(clippy::too_many_arguments)]
fn top_hud_mode_btn(
    id: impl Into<gpui::ElementId>,
    t: &StudioTheme,
    shortcut: Option<&'static str>,
    icon: &'static str,
    active: bool,
    accent: u32,
    tip: &'static str,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let press_bg = t.ctl_active();
    div()
        .id(id)
        .h(px(28.0))
        .px(px(theme::SPACE_2))
        .rounded(px(theme::R_CONTROL))
        .bg(if active {
            t.segmented_pill_bg()
        } else {
            rgba(0x00000000).into()
        })
        .border_1()
        .border_color(if active {
            t.border_strong()
        } else {
            rgba(0x00000000).into()
        })
        .when(active, |d| d.shadow(t.raised_pill_shadows()))
        .flex()
        .items_center()
        .gap(px(theme::SPACE_1))
        .cursor_pointer()
        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
        .active(move |s| s.bg(press_bg))
        .tooltip(overlay_tooltip(t, tip))
        .on_mouse_down(MouseButton::Left, handler)
        .child(svg().path(icon).size(px(16.0)).text_color(rgb(if active {
            accent
        } else {
            t.text_secondary
        })))
        .when_some(shortcut, |d, sc| {
            d.child(
                div()
                    .h(px(18.0))
                    .min_w(px(18.0))
                    .px(px(theme::SPACE_1))
                    .rounded(px(theme::R_BADGE))
                    .bg(t.ctl_fill())
                    .border_1()
                    .border_color(t.border_subtle())
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_family(t.mono_font())
                    .text_size(px(10.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(rgb(if active { accent } else { t.text_muted }))
                    .child(sc),
            )
        })
}

fn top_hud_btn(
    id: impl Into<gpui::ElementId>,
    t: &StudioTheme,
    shortcut: &'static str,
    icon: &'static str,
    tip: &'static str,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let press_bg = t.ctl_active();
    div()
        .id(id)
        .h(px(28.0))
        .px(px(theme::SPACE_2))
        .rounded(px(theme::R_CONTROL))
        .flex()
        .items_center()
        .gap(px(theme::SPACE_1))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(press_bg))
        .tooltip(overlay_tooltip(t, tip))
        .on_mouse_down(MouseButton::Left, handler)
        .child(
            svg()
                .path(icon)
                .size(px(16.0))
                .text_color(rgb(t.text_secondary)),
        )
        .child(
            div()
                .h(px(18.0))
                .min_w(px(18.0))
                .px(px(theme::SPACE_1))
                .rounded(px(theme::R_BADGE))
                .bg(t.ctl_fill())
                .border_1()
                .border_color(t.border_subtle())
                .flex()
                .items_center()
                .justify_center()
                .font_family(t.mono_font())
                .text_size(px(10.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(t.text_muted))
                .child(shortcut),
        )
}

fn build_snap_stack(candidates: &[WindowCandidate], x: f32, y: f32) -> Vec<WindowCandidate> {
    let mut hits: Vec<WindowCandidate> = candidates
        .iter()
        .filter(|w| {
            x >= w.x && x <= w.x + w.w && y >= w.y && y <= w.y + w.h && w.w > 0.0 && w.h > 0.0
        })
        .cloned()
        .collect();
    // Smallest rect first; on near-equal areas prefer OS element > window.
    hits.sort_by(|a, b| {
        let area_a = a.w * a.h;
        let area_b = b.w * b.h;
        area_a
            .partial_cmp(&area_b)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.source.rank().cmp(&b.source.rank()))
    });
    let mut stack: Vec<WindowCandidate> = Vec::with_capacity(hits.len());
    for cand in hits {
        if let Some(existing) = stack.iter_mut().find(|k| {
            (k.x - cand.x).abs() <= 4.0
                && (k.y - cand.y).abs() <= 4.0
                && (k.w - cand.w).abs() <= 4.0
                && (k.h - cand.h).abs() <= 4.0
        }) {
            if cand.source.rank() < existing.source.rank() {
                *existing = cand;
            }
            continue;
        }
        stack.push(cand);
    }
    stack
}

#[cfg(test)]
mod tests {
    use super::*;
    use slate_ui::window_ext::match_display_by_bounds;

    #[test]
    fn crop_and_global_rect_handle_fractional_dpi_and_negative_monitor_origin() {
        let bg = RgbaImage::from_fn(2560, 1600, |x, y| {
            image::Rgba([(x % 256) as u8, (y % 256) as u8, 99, 255])
        });
        let sel = SelectionRect {
            x: 100.0,
            y: 80.0,
            w: 400.0,
            h: 200.0,
        };
        let cropped = compose_cropped_selection(&bg, sel, 2048.0, 1280.0, &[]);
        assert_eq!(cropped.width(), 500);
        assert_eq!(cropped.height(), 250);

        let global = to_global_rect(sel, -256, -1440);
        assert_eq!(
            global,
            GlobalRect {
                x: -156,
                y: -1360,
                w: 400,
                h: 200
            }
        );
    }

    #[test]
    fn inline_annotations_stay_pixel_locked_when_selection_moves_or_resizes() {
        let bg = RgbaImage::from_pixel(400, 300, image::Rgba([20, 20, 20, 255]));
        let ann = Annotation::Rectangle {
            start: Point::new(150.0, 120.0),
            end: Point::new(210.0, 180.0),
            color: [255, 0, 0, 255],
            width: 4.0,
        };
        let sel_a = SelectionRect {
            x: 100.0,
            y: 100.0,
            w: 200.0,
            h: 150.0,
        };
        let out_a = compose_cropped_selection(&bg, sel_a, 400.0, 300.0, std::slice::from_ref(&ann));
        // Top-edge midpoint (180, 120) lands at (80, 20) in sel_a.
        assert_eq!(out_a.get_pixel(80, 20).0[0], 255);

        // Expand selection leftward by 40px and upward by 20px: annotation shifts in crop
        // to (120, 40), staying locked to desktop pixel (180, 120).
        let sel_b = SelectionRect {
            x: 60.0,
            y: 80.0,
            w: 240.0,
            h: 170.0,
        };
        let out_b = compose_cropped_selection(&bg, sel_b, 400.0, 300.0, &[ann]);
        assert_eq!(out_b.get_pixel(120, 40).0[0], 255);
        assert_eq!(out_b.get_pixel(80, 20).0[0], 20);
    }

    #[test]
    fn hit_test_detects_corners_edges_and_interior() {
        let r = SelectionRect {
            x: 100.0,
            y: 100.0,
            w: 200.0,
            h: 150.0,
        };
        assert_eq!(
            hit_test_selection(r, Point::new(100.0, 100.0)),
            HandleHit::NW
        );
        assert_eq!(
            hit_test_selection(r, Point::new(300.0, 250.0)),
            HandleHit::SE
        );
        assert_eq!(
            hit_test_selection(r, Point::new(200.0, 100.0)),
            HandleHit::N
        );
        assert_eq!(
            hit_test_selection(r, Point::new(200.0, 175.0)),
            HandleHit::Inside
        );
        assert_eq!(
            hit_test_selection(r, Point::new(20.0, 20.0)),
            HandleHit::Outside
        );
    }

    #[test]
    fn shared_session_transfers_hover_until_one_monitor_locks_selection() {
        let mk_mon = |vx: f32, vw: f32, vh: f32| MonitorSpace {
            background: Some(Arc::new(RgbaImage::from_pixel(
                vw as u32,
                vh as u32,
                image::Rgba([0, 0, 0, 255]),
            ))),
            vx,
            vy: 0.0,
            vw,
            vh,
            logical_x: vx as i32,
            logical_y: 0,
            logical_w: vw,
            logical_h: vh,
            display_scale: None,
        };
        let mut session = SharedCaptureSession::new(
            EditorToolState::default(),
            CaptureRuntimePrefs::default(),
            0,
            vec![mk_mon(-1920.0, 1920.0, 1080.0), mk_mon(0.0, 1920.0, 1080.0)],
            true,
        );
        assert!(session.is_active_screen(0, false, false, true));
        assert!(!session.is_active_screen(1, false, false, false));

        // Entering monitor 1 activates monitor 1 and deactivates monitor 0.
        assert!(session.claim_hover(1));
        assert!(!session.is_active_screen(0, false, false, false));
        assert!(session.is_active_screen(1, false, true, false));

        // Locking a selection on monitor 1 blocks monitor 0 from stealing hover.
        session.selection = Some(SelectionRect {
            x: 100.0,
            y: 100.0,
            w: 400.0,
            h: 300.0,
        });
        session.owner_monitor = Some(1);
        assert!(session.is_other_locked(0));
        assert!(!session.claim_hover(0));
        assert!(!session.is_active_screen(0, false, true, false));
        assert!(session.is_active_screen(1, true, false, false));

        // Clearing selection unlocks free cross-monitor hover again.
        session.selection = None;
        session.owner_monitor = None;
        assert!(!session.is_other_locked(0));
        assert!(session.claim_hover(0));
        assert!(session.is_active_screen(0, false, true, false));
        assert!(!session.is_active_screen(1, false, false, false));
    }

    #[test]
    fn cross_monitor_stitching_preserves_full_region_both_directions_and_fast_release() {
        // Dual 1920x1080 layout matching the Windows bug report: secondary left, primary right.
        let left_bg = RgbaImage::from_fn(1920, 1080, |x, y| {
            image::Rgba([10, (x % 200) as u8, (y % 200) as u8, 255])
        });
        let right_bg = RgbaImage::from_fn(1920, 1080, |x, y| {
            image::Rgba([210, (x % 200) as u8, (y % 200) as u8, 255])
        });
        let monitors = vec![
            MonitorSpace {
                background: Some(Arc::new(left_bg.clone())),
                vx: -1920.0,
                vy: 0.0,
                vw: 1920.0,
                vh: 1080.0,
                logical_x: -1920,
                logical_y: 0,
                logical_w: 1920.0,
                logical_h: 1080.0,
                display_scale: Some(1.0),
            },
            MonitorSpace {
                background: Some(Arc::new(right_bg.clone())),
                vx: 0.0,
                vy: 0.0,
                vw: 1920.0,
                vh: 1080.0,
                logical_x: 0,
                logical_y: 0,
                logical_w: 1920.0,
                logical_h: 1080.0,
                display_scale: Some(1.0),
            },
        ];
        let v_bounds = union_monitor_bounds(&monitors);
        assert_eq!(
            v_bounds,
            SelectionRect {
                x: -1920.0,
                y: 0.0,
                w: 3840.0,
                h: 1080.0,
            }
        );

        // Left -> Right drag spanning 440px on each monitor (880x520 total),
        // even when MouseMove lagged at 836x494 and MouseUp carries final coords.
        let lr_mode = DragMode::Creating {
            origin_x: -440.0,
            origin_y: 280.0,
        };
        let lagged = apply_drag_mode(lr_mode, None, Point::new(396.0, 774.0), v_bounds);
        assert_eq!(
            virtual_selection_pixel_size(&monitors, true, lagged.unwrap()),
            (836, 494)
        );
        let final_lr =
            apply_drag_mode(lr_mode, lagged, Point::new(440.0, 800.0), v_bounds).unwrap();
        let img_lr = compose_virtual_selection(&monitors, true, final_lr, None);
        assert_eq!((img_lr.width(), img_lr.height()), (880, 520));
        assert_eq!(img_lr.get_pixel(0, 0), left_bg.get_pixel(1480, 280));
        assert_eq!(img_lr.get_pixel(439, 519), left_bg.get_pixel(1919, 799));
        assert_eq!(img_lr.get_pixel(440, 0), right_bg.get_pixel(0, 280));
        assert_eq!(img_lr.get_pixel(879, 519), right_bg.get_pixel(439, 799));

        // Right -> Left drag produces the exact same stitched 880x520 image.
        let rl_mode = DragMode::Creating {
            origin_x: 440.0,
            origin_y: 280.0,
        };
        let final_rl = apply_drag_mode(rl_mode, None, Point::new(-440.0, 800.0), v_bounds).unwrap();
        let img_rl = compose_virtual_selection(&monitors, true, final_rl, None);
        assert_eq!(img_rl, img_lr);

        // Badge anchors on left monitor (top-left), toolbar anchors on right monitor (bottom-right).
        let session = SharedCaptureSession::new(
            EditorToolState::default(),
            CaptureRuntimePrefs::default(),
            0,
            monitors,
            true,
        );
        assert_eq!(session.badge_monitor_index_for(final_lr), Some(0));
        assert_eq!(session.toolbar_monitor_index_for(final_lr), Some(1));
    }

    #[test]
    fn mixed_dpi_physical_and_logical_cross_monitor_stitching_preserves_pixels() {
        // Windows physical mode: 1.0x left monitor (-1920..0) + 1.5x right monitor (0..2560).
        let left_win = RgbaImage::from_pixel(1920, 1080, image::Rgba([20, 40, 60, 255]));
        let right_win = RgbaImage::from_pixel(2560, 1440, image::Rgba([200, 100, 50, 255]));
        let win_monitors = vec![
            MonitorSpace {
                background: Some(Arc::new(left_win)),
                vx: -1920.0,
                vy: 0.0,
                vw: 1920.0,
                vh: 1080.0,
                logical_x: -1920,
                logical_y: 0,
                logical_w: 1920.0,
                logical_h: 1080.0,
                display_scale: Some(1.0),
            },
            MonitorSpace {
                background: Some(Arc::new(right_win)),
                vx: 0.0,
                vy: 0.0,
                vw: 2560.0,
                vh: 1440.0,
                logical_x: 0,
                logical_y: 0,
                logical_w: 1707.0,
                logical_h: 960.0,
                display_scale: Some(1.5),
            },
        ];
        // Cursor dragged from right (1.5x) onto left (1.0x): Win32 delivers physical -400..500.
        let v_sel = SelectionRect {
            x: -400.0,
            y: 100.0,
            w: 900.0,
            h: 500.0,
        };
        let ann = Annotation::Rectangle {
            start: Point::new(100.0, 200.0),
            end: Point::new(200.0, 300.0),
            color: [255, 0, 0, 255],
            width: 4.0,
        };
        let stitched_win = compose_virtual_selection(&win_monitors, true, v_sel, Some((1, &[ann])));
        assert_eq!((stitched_win.width(), stitched_win.height()), (900, 500));
        assert_eq!(stitched_win.get_pixel(0, 0).0, [20, 40, 60, 255]);
        assert_eq!(stitched_win.get_pixel(899, 499).0, [200, 100, 50, 255]);
        // Annotation at right-monitor pixel (150, 200) lands at stitched (550, 100).
        assert_eq!(stitched_win.get_pixel(550, 100).0[0], 255);

        // Logical mode (Wayland/macOS): 2.0x left (0..1280) + 1.0x right (1280..3200).
        let log_monitors = vec![
            MonitorSpace {
                background: Some(Arc::new(RgbaImage::from_pixel(
                    2560,
                    1600,
                    image::Rgba([30, 60, 90, 255]),
                ))),
                vx: 0.0,
                vy: 0.0,
                vw: 1280.0,
                vh: 800.0,
                logical_x: 0,
                logical_y: 0,
                logical_w: 1280.0,
                logical_h: 800.0,
                display_scale: None,
            },
            MonitorSpace {
                background: Some(Arc::new(RgbaImage::from_pixel(
                    1920,
                    1080,
                    image::Rgba([180, 90, 40, 255]),
                ))),
                vx: 1280.0,
                vy: 0.0,
                vw: 1920.0,
                vh: 1080.0,
                logical_x: 1280,
                logical_y: 0,
                logical_w: 1920.0,
                logical_h: 1080.0,
                display_scale: None,
            },
        ];
        let log_sel = SelectionRect {
            x: 1080.0,
            y: 100.0,
            w: 400.0,
            h: 300.0,
        };
        let stitched_log = compose_virtual_selection(&log_monitors, false, log_sel, None);
        assert_eq!((stitched_log.width(), stitched_log.height()), (800, 600));
        assert_eq!(stitched_log.get_pixel(0, 0).0, [30, 60, 90, 255]);
        assert_eq!(stitched_log.get_pixel(799, 599).0, [180, 90, 40, 255]);
    }

    #[test]
    fn shared_active_drag_survives_wayland_leave_enter_handoff_across_mixed_dpi() {
        // Matches dual-monitor Wayland layout: DP-2 (-2560, 0, 1.0x) left, eDP-1 (0, 0, 1.25x) right.
        let monitors = vec![
            MonitorSpace {
                background: Some(Arc::new(RgbaImage::from_pixel(
                    2560,
                    1600,
                    image::Rgba([25, 100, 200, 255]),
                ))),
                vx: 0.0,
                vy: 0.0,
                vw: 2048.0,
                vh: 1280.0,
                logical_x: 0,
                logical_y: 0,
                logical_w: 2048.0,
                logical_h: 1280.0,
                display_scale: None,
            },
            MonitorSpace {
                background: Some(Arc::new(RgbaImage::from_pixel(
                    2560,
                    1440,
                    image::Rgba([220, 80, 40, 255]),
                ))),
                vx: -2560.0,
                vy: 0.0,
                vw: 2560.0,
                vh: 1440.0,
                logical_x: -2560,
                logical_y: 0,
                logical_w: 2560.0,
                logical_h: 1440.0,
                display_scale: None,
            },
        ];
        let mut session = SharedCaptureSession::new(
            EditorToolState::default(),
            CaptureRuntimePrefs::default(),
            1,
            monitors,
            false,
        );
        // Drag starts on DP-2 at local (2360, 200) -> virtual (-200, 200).
        let origin_v = session.monitors[1].local_to_virtual_point(Point::new(2360.0, 200.0), false);
        assert_eq!(origin_v, Point::new(-200.0, 200.0));
        session.drag = Some(ActiveDrag {
            mode: DragMode::Creating {
                origin_x: origin_v.x,
                origin_y: origin_v.y,
            },
            bounds: session.virtual_bounds,
            origin_monitor: 1,
        });
        session.drag_monitor = Some(1);

        // Compositor sends Leave(DP-2) -> Enter(eDP-1); eDP-1 receives release at local (200, 600).
        let active = session.drag.take().unwrap();
        let end_v = session.monitors[0].local_to_virtual_point(Point::new(200.0, 600.0), false);
        assert_eq!(end_v, Point::new(200.0, 600.0));
        let final_sel =
            apply_drag_mode(active.mode, session.selection, end_v, active.bounds).unwrap();
        assert_eq!(
            final_sel,
            SelectionRect {
                x: -200.0,
                y: 200.0,
                w: 400.0,
                h: 400.0,
            }
        );
        let stitched = compose_virtual_selection(&session.monitors, false, final_sel, None);
        // Output scales to the denser intersected output (1.25x): 500x500.
        assert_eq!((stitched.width(), stitched.height()), (500, 500));
        assert_eq!(stitched.get_pixel(0, 0).0, [220, 80, 40, 255]);
        assert_eq!(stitched.get_pixel(499, 499).0, [25, 100, 200, 255]);
    }

    #[test]
    fn color_format_converts_hex_rgb_and_hsl() {
        assert_eq!(format_color([255, 0, 0], ColorFormat::Hex), "#FF0000");
        assert_eq!(
            format_color([255, 0, 0], ColorFormat::Rgb),
            "rgb(255, 0, 0)"
        );
        assert_eq!(
            format_color([255, 0, 0], ColorFormat::Hsl),
            "hsl(0, 100%, 50%)"
        );
        assert_eq!(
            format_color([128, 128, 128], ColorFormat::Hsl),
            "hsl(0, 0%, 50%)"
        );
    }

    #[test]
    fn snap_stack_orders_smallest_first_and_prefers_element_over_window() {
        let cands = vec![
            WindowCandidate {
                x: 0.0,
                y: 0.0,
                w: 1000.0,
                h: 600.0,
                title: "browser".into(),
                source: SnapSource::Window,
            },
            WindowCandidate {
                x: 100.0,
                y: 100.0,
                w: 300.0,
                h: 200.0,
                title: "browser".into(),
                source: SnapSource::Window,
            },
            WindowCandidate {
                x: 102.0,
                y: 101.0,
                w: 298.0,
                h: 199.0,
                title: "browser".into(),
                source: SnapSource::Element,
            },
            WindowCandidate {
                x: 150.0,
                y: 150.0,
                w: 100.0,
                h: 40.0,
                title: String::new(),
                source: SnapSource::Element,
            },
            WindowCandidate {
                x: 800.0,
                y: 500.0,
                w: 100.0,
                h: 50.0,
                title: String::new(),
                source: SnapSource::Element,
            },
        ];
        let stack = build_snap_stack(&cands, 180.0, 170.0);
        assert_eq!(stack.len(), 3);
        assert_eq!((stack[0].w, stack[0].source), (100.0, SnapSource::Element));
        assert_eq!(stack[1].source, SnapSource::Element);
        assert_eq!((stack[2].w, stack[2].source), (1000.0, SnapSource::Window));
    }

    #[test]
    fn c_key_in_full_mode_enters_color_picker_instead_of_exiting() {
        assert_eq!(
            resolve_c_key_action(&CaptureMode::Full, false),
            CKeyAction::EnterColorPicker
        );
        assert_eq!(
            resolve_c_key_action(&CaptureMode::Full, true),
            CKeyAction::PickRgb
        );
        assert_eq!(
            resolve_c_key_action(&CaptureMode::ColorPicker, false),
            CKeyAction::PickFormatted
        );
        assert_eq!(
            resolve_c_key_action(&CaptureMode::Ocr, false),
            CKeyAction::PickHex
        );
    }

    #[test]
    fn match_display_by_bounds_resolves_extended_and_mixed_dpi_monitors() {
        let displays = vec![
            (0.0, 0.0, 1280.0, 800.0),
            (1280.0, 0.0, 1920.0, 1080.0),
            (-1440.0, 0.0, 1440.0, 900.0),
        ];
        assert_eq!(
            match_display_by_bounds(&displays, 1281.0, 0.0, 1920.0, 1080.0),
            Some(1)
        );
        assert_eq!(
            match_display_by_bounds(&displays, -1440.0, 0.0, 1440.0, 900.0),
            Some(2)
        );
        assert_eq!(
            match_display_by_bounds(&displays, 5000.0, 0.0, 1920.0, 1080.0),
            None
        );
    }
}
