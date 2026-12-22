use crate::annotations::{
    Annotation, AnnotationHandle, ArrowStyle, PALETTE, ToolGroupState, ToolKind,
    resolve_tool_defaults, tool_display_label, tool_shows_size_picker, tool_size_spec,
};
use crate::assets::EditorAssets;
use crate::config::{
    CaptureRuntimePrefs, EditorPreferences, EditorToolState, ToolSettings,
    normalize_longshot_after_save_key, normalize_longshot_direction_key,
    normalize_record_after_save_key, normalize_record_format_key,
};
use crate::renderer::{
    BeautifyPreset, beautify_image, fast_copy_rgba_to_pixmap, pixmap_to_render_image,
    pixmap_to_rgba_image, prewarm_fonts, render_annotation, render_annotation_selection,
    render_composed_image, rgba_to_render_image,
};
use crate::ui::annotation_bar::{bar_divider, color_swatch, size_dot_btn, sub_icon_toggle};
use crate::ui::layout::secondary_toolbar_width_for_tool;
use crate::ui::text_input::{TextEditor, TextEditorEvent};
use crate::ui::theme::{self, StudioTheme};
use anyhow::Result;
use gpui::{
    App, AppContext, Application, BorderStyle, Bounds, Context, CursorStyle, Entity, FocusHandle,
    Focusable, Hsla, IntoElement, KeyDownEvent, LayerShellAnchor, LayerShellKeyboardInteractivity,
    LayerShellLayer, LayerShellOptions, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Point, Render, RenderImage, ScrollWheelEvent, Window, WindowBackgroundAppearance, WindowBounds,
    WindowDecorations, WindowKind, WindowOptions, canvas, div, fill, img, linear_color_stop,
    linear_gradient, outline, point, prelude::*, px, rgb, rgba, size, svg,
};
use image::{RgbaImage, imageops};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tiny_skia::Pixmap;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorFormat {
    Hex,
    Rgb,
    Hsl,
}

impl ColorFormat {
    pub fn next(self) -> Self {
        match self {
            Self::Hex => Self::Rgb,
            Self::Rgb => Self::Hsl,
            Self::Hsl => Self::Hex,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Hex => "HEX",
            Self::Rgb => "RGB",
            Self::Hsl => "HSL",
        }
    }
}

pub fn format_color(rgb: [u8; 3], fmt: ColorFormat) -> String {
    match fmt {
        ColorFormat::Hex => format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]),
        ColorFormat::Rgb => format!("rgb({}, {}, {})", rgb[0], rgb[1], rgb[2]),
        ColorFormat::Hsl => {
            let r = rgb[0] as f32 / 255.0;
            let g = rgb[1] as f32 / 255.0;
            let b = rgb[2] as f32 / 255.0;
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            let l = (max + min) * 0.5;
            let d = max - min;
            let (h, s) = if d <= 1e-6 {
                (0.0, 0.0)
            } else {
                let s = d / (1.0 - (2.0 * l - 1.0).abs());
                let mut h = if (max - r).abs() <= 1e-6 {
                    ((g - b) / d) % 6.0
                } else if (max - g).abs() <= 1e-6 {
                    (b - r) / d + 2.0
                } else {
                    (r - g) / d + 4.0
                };
                h *= 60.0;
                if h < 0.0 {
                    h += 360.0;
                }
                (h, s)
            };
            format!(
                "hsl({}, {}%, {}%)",
                h.round() as i32,
                (s * 100.0).round() as i32,
                (l * 100.0).round() as i32
            )
        }
    }
}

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
    pub background: Arc<RgbaImage>,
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

struct SharedCaptureSession {
    outcome: Option<CaptureOutcome>,
    final_tool_state: EditorToolState,
    final_prefs: CaptureRuntimePrefs,
    active_hover_monitor: Option<usize>,
    locked_monitor: Option<usize>,
    windows: Vec<gpui::AnyWindowHandle>,
    finished: bool,
}

impl SharedCaptureSession {
    fn new(
        initial_tool_state: EditorToolState,
        initial_prefs: CaptureRuntimePrefs,
        initial_monitor_index: usize,
    ) -> Self {
        Self {
            outcome: None,
            final_tool_state: initial_tool_state,
            final_prefs: initial_prefs,
            active_hover_monitor: Some(initial_monitor_index),
            locked_monitor: None,
            windows: Vec::new(),
            finished: false,
        }
    }

    fn is_other_locked(&self, monitor_index: usize) -> bool {
        self.locked_monitor.is_some_and(|idx| idx != monitor_index)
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

    fn set_locked(&mut self, monitor_index: usize, locked: bool) -> bool {
        let next = if locked {
            Some(monitor_index)
        } else if self.locked_monitor == Some(monitor_index) {
            None
        } else {
            self.locked_monitor
        };
        if self.locked_monitor != next {
            self.locked_monitor = next;
            if locked {
                self.active_hover_monitor = Some(monitor_index);
            }
            true
        } else {
            false
        }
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
        if let Some(locked) = self.locked_monitor {
            return locked == monitor_index;
        }
        if let Some(hovered) = self.active_hover_monitor {
            return hovered == monitor_index;
        }
        pointer_hovered || is_initial_and_focused
    }
}

fn match_display_by_bounds(
    bounds_list: &[(f32, f32, f32, f32)],
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) -> Option<usize> {
    bounds_list
        .iter()
        .enumerate()
        .filter_map(|(idx, &(dx, dy, dw, dh))| {
            let err_x = (dx - x).abs();
            let err_y = (dy - y).abs();
            let err_w = (dw - w).abs();
            let err_h = (dh - h).abs();
            (err_x <= 4.0 && err_y <= 4.0 && err_w <= 4.0 && err_h <= 4.0)
                .then_some((err_x + err_y + err_w + err_h, idx))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, idx)| idx)
}

pub(crate) fn resolve_display_id(
    displays: &[std::rc::Rc<dyn gpui::PlatformDisplay>],
    name: &str,
    mon_rect: Option<(f32, f32, f32, f32)>,
) -> Option<gpui::DisplayId> {
    if let Some(d) = displays.iter().find(|d| d.name().as_deref() == Some(name)) {
        return Some(d.id());
    }
    // macOS `MacDisplay` leaves `name()` as `None` and stores `CGDirectDisplayID` in `id()`.
    #[cfg(target_os = "macos")]
    if let Some(raw_id) = name
        .strip_prefix("display-")
        .and_then(|s| s.parse::<u32>().ok())
    {
        return displays
            .iter()
            .find(|d| u32::from(d.id()) == raw_id)
            .map(|d| d.id());
    }
    // Windows `WindowsDisplay` leaves `name()` as `None`; match by logical display bounds instead.
    let (x, y, w, h) = mon_rect?;
    let bounds_list: Vec<(f32, f32, f32, f32)> = displays
        .iter()
        .map(|d| {
            let b = d.bounds();
            (
                f32::from(b.origin.x),
                f32::from(b.origin.y),
                f32::from(b.size.width),
                f32::from(b.size.height),
            )
        })
        .collect();
    match_display_by_bounds(&bounds_list, x, y, w, h).map(|idx| displays[idx].id())
}

pub fn run_capture_overlay(
    options: CaptureOverlayOptions,
) -> Result<(Option<CaptureOutcome>, EditorToolState, CaptureRuntimePrefs)> {
    if options.monitors.is_empty() {
        return Ok((None, options.tool_state, options.prefs));
    }

    let initial_idx = options
        .monitors
        .iter()
        .position(|m| m.name == options.initial_monitor)
        .unwrap_or(0);
    let session = Arc::new(Mutex::new(SharedCaptureSession::new(
        options.tool_state.clone(),
        options.prefs.clone(),
        initial_idx,
    )));
    let session_ref = session.clone();

    let app = Application::new().with_assets(EditorAssets);
    app.run(move |cx| {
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

        let displays = cx.displays();
        let monitor_count = options.monitors.len();
        let mut launch_specs: Vec<(usize, CaptureMonitorOverlay, Option<gpui::DisplayId>, bool)> =
            options
                .monitors
                .into_iter()
                .enumerate()
                .filter_map(|(idx, mon)| {
                    let is_initial = idx == initial_idx;
                    let display_id = resolve_display_id(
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
                    Some((idx, mon, display_id, is_initial))
                })
                .collect();

        // Open non-initial monitors first so the initial monitor receives keyboard focus last.
        launch_specs.sort_by_key(|(_, _, _, is_initial)| *is_initial);

        for (monitor_index, monitor, display_id, is_initial) in launch_specs {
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

            if let Ok(handle) = cx.open_window(
                WindowOptions {
                    display_id,
                    window_bounds: Some(WindowBounds::Fullscreen(bounds)),
                    window_min_size: Some(size(px(w), px(h))),
                    app_id: Some("hyshot-capture".into()),
                    window_background: WindowBackgroundAppearance::Opaque,
                    window_decorations: Some(WindowDecorations::Client),
                    kind,
                    is_resizable: false,
                    focus: is_initial,
                    show,
                    layer_shell: Some(LayerShellOptions {
                        namespace: "hyshot-capture".into(),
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
                    crate::window_ext::configure_capture_overlay(window);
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
                                        crate::window_ext::reveal_capture_overlay(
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
                            crate::window_ext::position_capture_overlay_cloaked(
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
                                    crate::window_ext::reveal_capture_overlay(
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

    let (result, updated_state, updated_prefs) = session_ref
        .lock()
        .map(|mut guard| {
            (
                guard.outcome.take(),
                guard.final_tool_state.clone(),
                guard.final_prefs.clone(),
            )
        })
        .unwrap_or_default();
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
    fn from_points(a: Point<f32>, b: Point<f32>, max_w: f32, max_h: f32) -> Self {
        let x0 = a.x.min(b.x).clamp(0.0, max_w);
        let y0 = a.y.min(b.y).clamp(0.0, max_h);
        let x1 = a.x.max(b.x).clamp(0.0, max_w);
        let y1 = a.y.max(b.y).clamp(0.0, max_h);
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

    fn clamped(self, max_w: f32, max_h: f32) -> Self {
        let w = self.w.clamp(4.0, max_w.max(4.0));
        let h = self.h.clamp(4.0, max_h.max(4.0));
        let x = self.x.clamp(0.0, (max_w - w).max(0.0));
        let y = self.y.clamp(0.0, (max_h - h).max(0.0));
        Self { x, y, w, h }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragMode {
    Creating { origin_x: i32, origin_y: i32 },
    Moving { offset_x: i32, offset_y: i32 },
    ResizeN,
    ResizeS,
    ResizeW,
    ResizeE,
    ResizeNW,
    ResizeNE,
    ResizeSW,
    ResizeSE,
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
    background: Arc<RgbaImage>,
    render_bg: Arc<RenderImage>,
    monitor_x: i32,
    monitor_y: i32,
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
    selection: Option<SelectionRect>,
    drag: Option<DragMode>,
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
    hover_annotation: bool,
    hover_handle: bool,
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
        let render_bg = rgba_to_render_image(&monitor.background);

        let default_tool = ToolKind::from_config_value(&editor_preferences.active_tool)
            .unwrap_or(ToolKind::Rectangle);
        let tool_groups = ToolGroupState::from_default_tool(default_tool);
        let (initial_width, initial_color) = resolve_tool_defaults(default_tool, &tool_state);
        let marker_straight_mode = editor_preferences.marker_pen_straight_mode;
        let auto_deactivate_tool_after_draw = editor_preferences.auto_deactivate_tool_after_draw;

        let text_editor = cx.new(TextEditor::new);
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
            monitor_x: monitor.monitor_x,
            monitor_y: monitor.monitor_y,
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
            selection: None,
            drag: None,
            last_hover_hit: None,

            theme: StudioTheme::detect(),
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
            hover_annotation: false,
            hover_handle: false,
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
        (
            self.background.width() as f32 / self.logical_w.max(1.0),
            self.background.height() as f32 / self.logical_h.max(1.0),
        )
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
            self.beautify_preset = None;
            self.preview_dirty = true;
        }
        self.inline_stage = stage;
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

    fn set_locked_monitor(&self, locked: bool, cx: &mut Context<Self>) {
        let changed = self
            .session
            .lock()
            .ok()
            .is_some_and(|mut s| s.set_locked(self.monitor_index, locked));
        if changed {
            cx.refresh_windows();
        }
    }

    fn is_active_screen(&self, window: &Window) -> bool {
        let Ok(s) = self.session.lock() else {
            return true;
        };
        s.is_active_screen(
            self.monitor_index,
            self.selection.is_some(),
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
            self.hover_annotation = false;
            self.hover_handle = false;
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
            self.dragging_handle = None;
            self.dragging_annotation = None;
            self.last_nudge_at = None;
            self.editing_text_index = None;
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
            self.dragging_handle = None;
            self.dragging_annotation = None;
            self.last_nudge_at = None;
            self.editing_text_index = None;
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
        self.dragging_handle = None;
        self.dragging_annotation = None;
        self.last_nudge_at = None;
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
        self.selection = None;
        self.drag = None;
        self.last_hover_hit = None;
        self.active_tool = None;
        self.inline_stage = InlineStage::Default;
        self.selected_annotation = None;
        self.dragging_handle = None;
        self.dragging_annotation = None;
        self.drag_annotation_snapshot_taken = false;
        self.last_nudge_at = None;
        self.editing_text_index = None;
        self.current_drawing = None;
        self.annotations.clear();
        self.undo_stack.clear();
        self.redo_stack.clear();
        if let Some(old) = self.selection_preview.take() {
            let _ = window.drop_image(old);
        }
        self.cached_crop_rect = None;
        self.cached_crop_base = None;
        self.committed_sel_pixmap = None;
        self.committed_dirty = false;
        self.preview_dirty = false;
        self.set_locked_monitor(false, cx);
    }

    fn sync_selection_preview(&mut self, window: &mut Window) {
        let show_beautify_preview = self.beautify_preset.is_some() && self.active_tool.is_none();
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
        let Some(sel) = self.selection else {
            if let Some(old) = self.selection_preview.take() {
                let _ = window.drop_image(old);
            }
            self.committed_sel_pixmap = None;
            self.committed_dirty = false;
            self.preview_dirty = false;
            return;
        };
        let rect = crop_rect_in_pixels(&self.background, sel, self.logical_w, self.logical_h);
        if self.cached_crop_rect != Some(rect) {
            let cropped =
                imageops::crop_imm(self.background.as_ref(), rect.0, rect.1, rect.2, rect.3)
                    .to_image();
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
            let active_sel = self
                .selected_annotation
                .filter(|&idx| self.editing_text_index != Some(idx))
                .and_then(|idx| self.annotations.get(idx));
            let has_overlay =
                active_drag.is_some() || self.current_drawing.is_some() || active_sel.is_some();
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
                if let Some(ann) = active_sel {
                    let (sx, _) = self.scale_xy();
                    let shifted_ann = ann.translated(dx, dy);
                    render_annotation_selection(&mut pixmap, &shifted_ann, sx);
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
        if self.selection.is_some() || self.drag.is_some() || self.mode == CaptureMode::ColorPicker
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
                if view.selection.is_some() || view.mode == CaptureMode::ColorPicker {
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
        if self.selection.is_some() || !self.has_cursor {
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
        if self.selection.is_some() || !self.has_cursor || self.mode == CaptureMode::ColorPicker {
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

    fn cursor_pixel_coords(&self) -> (u32, u32) {
        let (scale_x, scale_y) = self.scale_xy();
        let px_x = (self.cursor.x * scale_x)
            .round()
            .clamp(0.0, self.background.width().saturating_sub(1) as f32) as u32;
        let px_y = (self.cursor.y * scale_y)
            .round()
            .clamp(0.0, self.background.height().saturating_sub(1) as f32)
            as u32;
        (px_x, px_y)
    }

    fn cursor_formatted_color(&self, fmt: ColorFormat) -> String {
        let (px_x, px_y) = self.cursor_pixel_coords();
        let p = self.background.get_pixel(px_x, px_y).0;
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
        let Some(sel) = self.selection else {
            return;
        };
        if sel.w < 2.0 || sel.h < 2.0 {
            return;
        }
        let mut composed = compose_cropped_selection(
            &self.background,
            sel,
            self.logical_w,
            self.logical_h,
            &self.annotations,
        );
        if allow_beautify && let Some(preset) = self.beautify_preset {
            composed = beautify_image(&composed, preset);
        }
        let global = to_global_rect(sel, self.monitor_x, self.monitor_y);
        self.finish(Some(builder(composed, global)), window, cx);
    }

    fn confirm_primary_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sel) = self.selection else {
            return;
        };
        if sel.w < 2.0 || sel.h < 2.0 {
            return;
        }
        match self.effective_stage() {
            InlineStage::Record => {
                let global = to_global_rect(sel, self.monitor_x, self.monitor_y);
                self.finish(Some(CaptureOutcome::Record(global)), window, cx);
                return;
            }
            InlineStage::Longshot => {
                let global = to_global_rect(sel, self.monitor_x, self.monitor_y);
                self.finish(Some(CaptureOutcome::Longshot(global)), window, cx);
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
                let global = to_global_rect(sel, self.monitor_x, self.monitor_y);
                self.finish(Some(CaptureOutcome::Record(global)), window, cx);
            }
            CaptureMode::Longshot => {
                let global = to_global_rect(sel, self.monitor_x, self.monitor_y);
                self.finish(Some(CaptureOutcome::Longshot(global)), window, cx);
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

    fn render_magnifier(&self) -> impl IntoElement {
        const GRID: i32 = 9;
        const HALF: i32 = GRID / 2;
        const CELL: f32 = 18.0;
        let loupe_w = GRID as f32 * CELL + 16.0;
        let loupe_h = GRID as f32 * CELL + 62.0;

        let mut left = self.cursor.x + 22.0;
        let mut top = self.cursor.y + 22.0;
        if left + loupe_w > self.logical_w - 10.0 {
            left = (self.cursor.x - loupe_w - 18.0).max(10.0);
        }
        if top + loupe_h > self.logical_h - 10.0 {
            top = (self.cursor.y - loupe_h - 18.0).max(10.0);
        }

        let (cx_px, cy_px) = self.cursor_pixel_coords();
        let center_rgba = self.background.get_pixel(cx_px, cy_px).0;
        let active_fmt = if self.mode == CaptureMode::ColorPicker {
            self.color_format
        } else {
            ColorFormat::Hex
        };
        let color_display =
            format_color([center_rgba[0], center_rgba[1], center_rgba[2]], active_fmt);
        let hint_line = if self.mode == CaptureMode::ColorPicker {
            format!("{} · 单击取色 · 滚轮/Tab 切换", active_fmt.label())
        } else {
            "C HEX · Shift+C RGB".to_string()
        };
        let center_u32 = ((center_rgba[0] as u32) << 16)
            | ((center_rgba[1] as u32) << 8)
            | (center_rgba[2] as u32);
        let bg_w = self.background.width() as i32;
        let bg_h = self.background.height() as i32;

        let mut grid_colors = [0u32; (GRID * GRID) as usize];
        for dy in -HALF..=HALF {
            let py = (cy_px as i32 + dy).clamp(0, bg_h - 1) as u32;
            let row_idx = ((dy + HALF) * GRID) as usize;
            for dx in -HALF..=HALF {
                let px_coord = (cx_px as i32 + dx).clamp(0, bg_w - 1) as u32;
                let c = self.background.get_pixel(px_coord, py).0;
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
            .p(px(8.0))
            .rounded(px(12.0))
            .bg(t.float_surface())
            .border_1()
            .border_color(t.float_border())
            .shadow(t.float_shadows())
            .flex()
            .flex_col()
            .gap(px(7.0))
            .child(
                div()
                    .rounded(px(6.0))
                    .overflow_hidden()
                    .border_1()
                    .border_color(t.hairline_strong())
                    .child(magnifier_grid),
            )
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
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .size(px(12.0))
                                            .rounded(px(3.5))
                                            .bg(rgb(center_u32))
                                            .border_1()
                                            .border_color(t.hairline_strong()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(rgb(t.text_primary))
                                            .child(color_display),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(rgb(t.text_secondary))
                                    .child(format!("{cx_px}, {cy_px}")),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(rgb(t.text_secondary))
                            .child(hint_line),
                    ),
            )
    }

    fn render_unified_toolbar(
        &self,
        sel: SelectionRect,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        const PRIMARY_H: f32 = 46.0;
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
        let back_extra = if self.mode == CaptureMode::Full {
            42.0
        } else {
            0.0
        };
        let primary_w = match stage {
            InlineStage::Record => {
                let audio_w = if self.prefs.is_gif() { 0.0 } else { 34.0 };
                486.0 + audio_w + back_extra
            }
            InlineStage::Longshot => 436.0 + back_extra,
            InlineStage::Default => match &self.mode {
                CaptureMode::Full => 636.0 + extra_actions as f32 * 38.0,
                CaptureMode::Ocr | CaptureMode::ScanQr | CaptureMode::External(_) => 196.0,
                CaptureMode::Record | CaptureMode::Longshot | CaptureMode::ColorPicker => 0.0,
            },
        };
        let sec_w = if has_tool_attrs {
            secondary_toolbar_width_for_tool(active_tool)
        } else if show_select_bar {
            420.0
        } else if show_beautify_bar {
            340.0
        } else {
            0.0
        };
        let total_h = if show_secondary {
            PRIMARY_H + BAR_GAP + SEC_H
        } else {
            PRIMARY_H
        };

        let place_below = sel.bottom() + total_h + 10.0 <= self.logical_h;
        let place_above = !place_below && sel.y >= total_h + 10.0;

        let (primary_top, sec_top) = if place_below {
            let p_top = sel.bottom() + 6.0;
            (p_top, p_top + PRIMARY_H + BAR_GAP)
        } else if place_above {
            let p_top = sel.y - PRIMARY_H - 6.0;
            (p_top, p_top - BAR_GAP - SEC_H)
        } else {
            let p_top = (sel.bottom() - total_h - 10.0).max(10.0);
            (p_top, p_top + PRIMARY_H + BAR_GAP)
        };

        let clamp_left = |w: f32| -> f32 {
            let anchor = if !place_below && !place_above {
                sel.x + (sel.w - w) * 0.5
            } else {
                sel.right() - w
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
        let can_return_full = self.mode == CaptureMode::Full;

        let container = div()
            .occlude()
            .absolute()
            .left(px(left))
            .top(px(top))
            .h(px(bar_h))
            .px(px(6.0))
            .rounded(px(12.0))
            .bg(t.float_surface())
            .border_1()
            .border_color(t.float_border())
            .shadow(t.float_shadows())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(3.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        if stage == InlineStage::Record {
            let rec_fmt = normalize_record_format_key(&self.prefs.record_format);
            let is_gif = self.prefs.is_gif();
            let show_cursor = !self.prefs.record_hide_cursor;
            let audio = self.prefs.record_audio;
            let show_keys = self.prefs.record_show_keys;
            let rec_after = normalize_record_after_save_key(&self.prefs.record_after_save);
            return container
                .when(can_return_full, |bar| {
                    bar.child(overlay_icon_pill(
                        t,
                        "arrow-back.svg",
                        false,
                        t.accent,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.enter_inline_stage(InlineStage::Default, cx);
                            cx.notify();
                        }),
                    ))
                    .child(bar_sep(t))
                })
                .children(
                    [("mp4", "MP4"), ("gif", "GIF")]
                        .into_iter()
                        .map(|(val, label)| {
                            overlay_opt_pill(
                                t,
                                label,
                                rec_fmt == val,
                                t.danger,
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
                    t,
                    if show_cursor {
                        "cursor-pointer.svg"
                    } else {
                        "cursor-off.svg"
                    },
                    show_cursor,
                    t.danger,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.prefs.record_hide_cursor = !this.prefs.record_hide_cursor;
                        cx.notify();
                    }),
                ))
                .when(!is_gif, |bar| {
                    bar.child(overlay_icon_pill(
                        t,
                        if audio {
                            "volume-on.svg"
                        } else {
                            "volume-off.svg"
                        },
                        audio,
                        t.danger,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.prefs.record_audio = !this.prefs.record_audio;
                            cx.notify();
                        }),
                    ))
                })
                .child(overlay_icon_pill(
                    t,
                    "keyboard.svg",
                    show_keys,
                    t.danger,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.prefs.record_show_keys = !this.prefs.record_show_keys;
                        cx.notify();
                    }),
                ))
                .child(bar_sep(t))
                .children(
                    [
                        ("save", "document-save.svg"),
                        ("copy", "edit-copy.svg"),
                        ("open", "open-external.svg"),
                    ]
                    .into_iter()
                    .map(|(val, icon)| {
                        overlay_icon_pill(
                            t,
                            icon,
                            rec_after == val,
                            t.danger,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.prefs.record_after_save = val.to_string();
                                cx.notify();
                            }),
                        )
                    }),
                )
                .child(bar_sep(t))
                .child(icon_action_btn(
                    t,
                    "close.svg",
                    t.text_primary,
                    ActionIconTone::Neutral,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.finish(None, window, cx);
                    }),
                ))
                .child(cta_action_btn(
                    t,
                    "capture-record.svg",
                    "开始录屏",
                    ActionIconTone::Rose,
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
            return container
                .when(can_return_full, |bar| {
                    bar.child(overlay_icon_pill(
                        t,
                        "arrow-back.svg",
                        false,
                        t.accent,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.enter_inline_stage(InlineStage::Default, cx);
                            cx.notify();
                        }),
                    ))
                    .child(bar_sep(t))
                })
                .children(
                    [
                        ("auto", "自动"),
                        ("vertical", "纵向"),
                        ("horizontal", "横向"),
                    ]
                    .into_iter()
                    .map(|(val, label)| {
                        overlay_opt_pill(
                            t,
                            label,
                            ls_dir == val,
                            t.teal,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.prefs.longshot_direction = val.to_string();
                                cx.notify();
                            }),
                        )
                    }),
                )
                .child(bar_sep(t))
                .children(
                    [
                        ("save", "document-save.svg"),
                        ("copy", "edit-copy.svg"),
                        ("edit", "capture-annotate.svg"),
                        ("open", "open-external.svg"),
                    ]
                    .into_iter()
                    .map(|(val, icon)| {
                        overlay_icon_pill(
                            t,
                            icon,
                            ls_after == val,
                            t.teal,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.prefs.longshot_after_save = val.to_string();
                                cx.notify();
                            }),
                        )
                    }),
                )
                .child(bar_sep(t))
                .child(icon_action_btn(
                    t,
                    "close.svg",
                    t.text_primary,
                    ActionIconTone::Neutral,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.finish(None, window, cx);
                    }),
                ))
                .child(cta_action_btn(
                    t,
                    "capture-longshot.svg",
                    "开始长图",
                    ActionIconTone::Teal,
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
                .child(action_chip(
                    t,
                    "取消",
                    "close.svg",
                    ActionTone::Muted,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.finish(None, window, cx);
                    }),
                ))
                .child(action_chip(
                    t,
                    "开始文字识别",
                    "ocr.svg",
                    ActionTone::Primary,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.confirm_primary_action(window, cx);
                    }),
                ))
                .into_any_element(),
            CaptureMode::ScanQr => container
                .child(action_chip(
                    t,
                    "取消",
                    "close.svg",
                    ActionTone::Muted,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.finish(None, window, cx);
                    }),
                ))
                .child(action_chip(
                    t,
                    "开始扫码识别",
                    "qr-code.svg",
                    ActionTone::Primary,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.confirm_primary_action(window, cx);
                    }),
                ))
                .into_any_element(),
            CaptureMode::ColorPicker => container.into_any_element(),
            CaptureMode::External(tool_name) => {
                let label = match tool_name.to_ascii_lowercase().as_str() {
                    "ocr" => "开始 OCR 识别".to_string(),
                    "translate" => "开始截图翻译".to_string(),
                    _ => format!("运行 {tool_name}"),
                };
                container
                    .child(action_chip(
                        t,
                        "取消",
                        "close.svg",
                        ActionTone::Muted,
                        cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.finish(None, window, cx);
                        }),
                    ))
                    .child(action_chip_owned(
                        t,
                        label,
                        "sparkles.svg",
                        ActionTone::Primary,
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
                let trailing_tools: [(ToolKind, &'static str); 3] = [
                    (ToolKind::Mosaic, "pixelart-trace.svg"),
                    (ToolKind::Text, "draw-text.svg"),
                    (ToolKind::Badge, "draw-number.svg"),
                ];

                container
                    .child(tool_icon_btn(
                        t,
                        shape_icon,
                        shape_active,
                        false,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_shape_group(cx);
                            cx.notify();
                        }),
                    ))
                    .child(tool_icon_btn(
                        t,
                        connector_icon,
                        connector_active,
                        false,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_connector_group(cx);
                            cx.notify();
                        }),
                    ))
                    .child(tool_icon_btn(
                        t,
                        pen_icon,
                        pen_active,
                        false,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_pen_group(cx);
                            cx.notify();
                        }),
                    ))
                    .children(trailing_tools.into_iter().map(|(tool, icon)| {
                        tool_icon_btn(
                            t,
                            icon,
                            active_tool == Some(tool),
                            false,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_tool(tool, cx);
                                cx.notify();
                            }),
                        )
                    }))
                    .child(bar_sep(t))
                    // Undo / Redo
                    .child(tool_icon_btn(
                        t,
                        "edit-undo.svg",
                        false,
                        self.undo_stack.is_empty(),
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.undo(cx);
                            cx.notify();
                        }),
                    ))
                    .child(tool_icon_btn(
                        t,
                        "edit-redo.svg",
                        false,
                        self.redo_stack.is_empty(),
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.redo(cx);
                            cx.notify();
                        }),
                    ))
                    .child(bar_sep(t))
                    // Action icons: Pin, Beautify, Record, Longshot, QR, External tools
                    .child(icon_action_btn(
                        t,
                        "sticky.svg",
                        t.text_primary,
                        ActionIconTone::Neutral,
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
                        t,
                        "sparkles.svg",
                        self.beautify_preset.is_some(),
                        false,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.beautify_preset = if this.beautify_preset.is_some() {
                                None
                            } else {
                                this.set_active_tool(None, cx);
                                Some(BeautifyPreset::Porcelain)
                            };
                            this.preview_dirty = true;
                            cx.notify();
                        }),
                    ))
                    .child(icon_action_btn(
                        t,
                        "capture-record.svg",
                        t.danger,
                        ActionIconTone::Neutral,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.enter_inline_stage(InlineStage::Record, cx);
                            cx.notify();
                        }),
                    ))
                    .child(icon_action_btn(
                        t,
                        "capture-longshot.svg",
                        t.teal,
                        ActionIconTone::Neutral,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.enter_inline_stage(InlineStage::Longshot, cx);
                            cx.notify();
                        }),
                    ))
                    .when(self.qr_available, |bar| {
                        bar.child(icon_action_btn(
                            t,
                            "qr-code.svg",
                            t.text_primary,
                            ActionIconTone::Neutral,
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
                            t,
                            "ocr.svg",
                            t.text_primary,
                            ActionIconTone::Neutral,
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
                            "sparkles.svg"
                        };
                        let name_for_cb = tool_name.clone();
                        icon_action_btn(
                            t,
                            icon,
                            t.text_primary,
                            ActionIconTone::Neutral,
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
                    // Finish: Cancel, Save, Confirm/Copy (single Cap accent focal button)
                    .child(icon_action_btn(
                        t,
                        "close.svg",
                        t.text_primary,
                        ActionIconTone::Neutral,
                        cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.finish(None, window, cx);
                        }),
                    ))
                    .child(icon_action_btn(
                        t,
                        "document-save.svg",
                        t.success,
                        ActionIconTone::Neutral,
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
                    .child(cta_action_btn(
                        t,
                        "dialog-ok.svg",
                        "复制",
                        ActionIconTone::Primary,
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
            .px(px(10.0))
            .rounded(px(10.0))
            .bg(t.float_surface())
            .border_1()
            .border_color(t.float_border())
            .shadow(t.float_shadows())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Crisp active tool label & shortcut badge
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(t.text_primary))
                            .child(tool_badge.0),
                    )
                    .child(
                        div()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(t.ctl_fill())
                            .text_size(px(10.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(t.accent))
                            .child(tool_badge.1),
                    ),
            )
            .child(bar_sep(t))
            // Merged shape selector: Rectangle / Ellipse / Spotlight icons
            .when(show_shape_switch, |p| {
                p.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(sub_icon_toggle(
                            t,
                            "draw-rectangle.svg",
                            active_tool == Some(ToolKind::Rectangle),
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.switch_tool_variant(ToolKind::Rectangle);
                                cx.notify();
                            }),
                        ))
                        .child(sub_icon_toggle(
                            t,
                            "draw-ellipse.svg",
                            active_tool == Some(ToolKind::Ellipse),
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.switch_tool_variant(ToolKind::Ellipse);
                                cx.notify();
                            }),
                        ))
                        .child(sub_icon_toggle(
                            t,
                            "spotlight.svg",
                            active_tool == Some(ToolKind::Spotlight),
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.switch_tool_variant(ToolKind::Spotlight);
                                cx.notify();
                            }),
                        )),
                )
            })
            // Merged connector selector: Standard / Curved Arrow + Line
            .when(show_connector_switch, |p| {
                let arrow_style = self.tool_groups.arrow_style;
                p.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(sub_icon_toggle(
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
                        ))
                        .child(sub_icon_toggle(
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
                        ))
                        .child(sub_icon_toggle(
                            t,
                            "draw-line.svg",
                            active_tool == Some(ToolKind::Line),
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.switch_tool_variant(ToolKind::Line);
                                cx.notify();
                            }),
                        )),
                )
            })
            .when(show_pen_switch, |p| {
                p.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(sub_icon_toggle(
                            t,
                            "draw-freehand.svg",
                            active_tool == Some(ToolKind::Freehand),
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.switch_tool_variant(ToolKind::Freehand);
                                cx.notify();
                            }),
                        ))
                        .child(sub_icon_toggle(
                            t,
                            "draw-highlight.svg",
                            active_tool == Some(ToolKind::Highlight),
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.switch_tool_variant(ToolKind::Highlight);
                                cx.notify();
                            }),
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
                let dot_sizes = [6.0f32, 9.5, 13.5];
                let nearest_idx = spec.nearest_preset_index(stroke_width);
                p.child(div().flex().items_center().gap(px(4.0)).children(
                    spec.presets.into_iter().zip(dot_sizes).enumerate().map(
                        |(idx, (w_val, dot_px))| {
                            size_dot_btn(
                                t,
                                dot_px,
                                nearest_idx == idx,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.stroke_width = w_val;
                                    this.save_active_tool_settings();
                                    if this.is_text_typing {
                                        this.text_editor.update(cx, |ed, _| ed.font_size = w_val);
                                    }
                                    cx.notify();
                                }),
                            )
                        },
                    ),
                ))
            })
            .when(size_spec.is_some() && show_palette, |p| p.child(bar_sep(t)))
            // Curated 6-color high-contrast swatches
            .when(show_palette, |p| {
                p.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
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
        let hover_fill = t.ctl_hover();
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
            .px(px(10.0))
            .rounded(px(10.0))
            .bg(t.float_surface())
            .border_1()
            .border_color(t.float_border())
            .shadow(t.float_shadows())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(7.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when_some(selected_color, |row, sel_c| {
                row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .children(PALETTE.iter().map(|&c| {
                            let is_active = c == sel_c;
                            div()
                                .size(px(19.0))
                                .rounded_full()
                                .bg(theme::rgba_u8(c))
                                .border(if is_active { px(2.0) } else { px(1.0) })
                                .border_color(if is_active {
                                    rgb(t.text_primary).into()
                                } else {
                                    t.hairline_strong()
                                })
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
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
                    div().flex().items_center().gap(px(3.0)).children(
                        [(ArrowStyle::Standard, "直箭"), (ArrowStyle::Curved, "弯箭")]
                            .into_iter()
                            .map(|(st, lbl)| {
                                let active = cur_style == st;
                                div()
                                    .h(px(25.0))
                                    .px(px(7.0))
                                    .rounded(px(6.0))
                                    .bg(if active {
                                        theme::with_alpha(t.accent, 0.14)
                                    } else {
                                        t.ctl_fill()
                                    })
                                    .border_1()
                                    .border_color(if active {
                                        theme::with_alpha(t.accent, 0.45)
                                    } else {
                                        t.hairline()
                                    })
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(if active {
                                        t.accent
                                    } else {
                                        t.text_secondary
                                    }))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            if this.restyle_selected_arrow(st) {
                                                cx.notify();
                                            }
                                        }),
                                    )
                                    .child(lbl)
                            }),
                    ),
                )
                .child(bar_sep(t))
            })
            .when(
                selected_color.is_none() && selected_arrow.is_none(),
                |row| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(rgb(t.text_secondary))
                            .child("拖拽角点缩放 · 方向键微调"),
                    )
                    .child(bar_sep(t))
                },
            )
            .child(
                div()
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(7.0))
                    .bg(t.ctl_fill())
                    .hover(move |s| s.bg(hover_fill))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.delete_selected_annotation();
                            cx.notify();
                        }),
                    )
                    .child(
                        svg()
                            .path("trash.svg")
                            .size(px(15.0))
                            .text_color(rgb(t.danger)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(t.danger))
                            .child("删除"),
                    ),
            )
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
            .px(px(10.0))
            .rounded(px(10.0))
            .bg(t.float_surface())
            .border_1()
            .border_color(t.float_border())
            .shadow(t.float_shadows())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(rgb(t.text_primary))
                    .child("美化卡片"),
            )
            .child(bar_sep(t))
            .children(BeautifyPreset::ALL.into_iter().map(|preset| {
                let selected = preset == active_preset;
                let (c0, c1) = preset.gradient_preview_rgb();
                let grad = linear_gradient(
                    135.0,
                    linear_color_stop(Hsla::from(rgb(c0)), 0.0),
                    linear_color_stop(Hsla::from(rgb(c1)), 1.0),
                );
                div()
                    .h(px(26.0))
                    .px(px(7.0))
                    .rounded(px(7.0))
                    .bg(if selected {
                        theme::with_alpha(t.accent, 0.14)
                    } else {
                        t.ctl_fill()
                    })
                    .border_1()
                    .border_color(if selected {
                        theme::with_alpha(t.accent, 0.45)
                    } else {
                        t.hairline()
                    })
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.beautify_preset = Some(preset);
                            this.preview_dirty = true;
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .w(px(14.0))
                            .h(px(14.0))
                            .rounded(px(4.5))
                            .bg(grad)
                            .border_1()
                            .border_color(t.hairline_strong()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(if selected {
                                rgb(t.accent)
                            } else {
                                rgb(t.text_secondary)
                            })
                            .child(preset.label()),
                    )
            }))
    }
}

impl Render for CaptureOverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.is_text_typing && !self.focus_handle.is_focused(window) {
            self.focus_handle.focus(window);
        }

        let pointer_inside = window.is_window_hovered();
        if pointer_inside && !self.is_other_monitor_locked() {
            if !self.has_cursor {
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
        } else if !pointer_inside && self.drag.is_none() {
            self.has_cursor = false;
        }

        self.sync_selection_preview(window);

        let is_active_screen = self.is_active_screen(window);
        let hovered_win =
            if is_active_screen && pointer_inside && self.mode != CaptureMode::ColorPicker {
                self.hovered_window()
            } else {
                None
            };
        let active_rect = self.selection.or_else(|| {
            hovered_win.as_ref().map(|w| SelectionRect {
                x: w.x,
                y: w.y,
                w: w.w,
                h: w.h,
            })
        });
        let is_locked_selection = self.selection.is_some();
        let is_dragging = self.drag.is_some();
        let is_drawing = self.current_drawing.is_some();
        let is_text_typing = self.is_text_typing;
        let show_magnifier = is_active_screen
            && self.has_cursor
            && (pointer_inside || is_dragging)
            && (!is_locked_selection || is_dragging);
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

        let cursor_style = if let Some(sel) = self.selection {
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
                            && self.hover_handle
                        {
                            CursorStyle::Crosshair
                        } else if self.mode == CaptureMode::Full
                            && self.inline_stage == InlineStage::Default
                            && self.active_tool != Some(ToolKind::Eraser)
                            && self.hover_annotation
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
        let dim_color = rgba(0x080a108e);
        let (scale_x, scale_y) = self.scale_xy();
        let preview_img = self.selection_preview.clone();
        let annotation_count = self.annotations.len();
        let active_tool = self.active_tool;

        div()
            .when(!is_text_typing, |d| d.track_focus(&self.focus_handle))
            .relative()
            .size_full()
            .overflow_hidden()
            .cursor(cursor_style)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| {
                    if this.is_other_monitor_locked() {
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
                    if this.selection.is_some() {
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
                    if this.mode == CaptureMode::ColorPicker {
                        let color = this.cursor_formatted_color(this.color_format);
                        this.finish(Some(CaptureOutcome::PickColor(color)), window, cx);
                        return;
                    }

                    if let Some(sel) = this.selection {
                        let hit = hit_test_selection(sel, p);

                        // Direct hover/click/drag on annotations even while a drawing tool is active (except Eraser).
                        if this.mode == CaptureMode::Full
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
                                this.dragging_handle = None;
                                this.dragging_annotation = None;
                                this.last_nudge_at = None;
                                this.preview_dirty = true;
                            }
                        }

                        // Inline annotation mode inside selection
                        if this.mode == CaptureMode::Full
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
                            HandleHit::NW => this.drag = Some(DragMode::ResizeNW),
                            HandleHit::NE => this.drag = Some(DragMode::ResizeNE),
                            HandleHit::SW => this.drag = Some(DragMode::ResizeSW),
                            HandleHit::SE => this.drag = Some(DragMode::ResizeSE),
                            HandleHit::N => this.drag = Some(DragMode::ResizeN),
                            HandleHit::S => this.drag = Some(DragMode::ResizeS),
                            HandleHit::W => this.drag = Some(DragMode::ResizeW),
                            HandleHit::E => this.drag = Some(DragMode::ResizeE),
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
                                this.drag = Some(DragMode::Moving {
                                    offset_x: (p.x - sel.x).round() as i32,
                                    offset_y: (p.y - sel.y).round() as i32,
                                });
                            }
                            HandleHit::Outside => {
                                // Protect existing annotations from accidental outside clicks.
                                if this.active_tool.is_some() || !this.annotations.is_empty() {
                                    return;
                                }
                                this.selection = Some(SelectionRect {
                                    x: p.x,
                                    y: p.y,
                                    w: 0.0,
                                    h: 0.0,
                                });
                                this.drag = Some(DragMode::Creating {
                                    origin_x: p.x.round() as i32,
                                    origin_y: p.y.round() as i32,
                                });
                            }
                        }
                    } else {
                        this.drag = Some(DragMode::Creating {
                            origin_x: p.x.round() as i32,
                            origin_y: p.y.round() as i32,
                        });
                        this.set_locked_monitor(true, cx);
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

                if let Some(handle) = this.dragging_handle
                    && let Some(idx) = this.selected_annotation
                    && idx < this.annotations.len()
                {
                    let bg_p = this.logical_to_bg_px(p);
                    if !this.drag_annotation_snapshot_taken {
                        this.push_undo_snapshot();
                        this.drag_annotation_snapshot_taken = true;
                    }
                    this.annotations[idx].drag_handle(handle, bg_p, ev.modifiers.shift);
                    this.preview_dirty = true;
                    cx.notify();
                    return;
                }

                if let Some(last_bg) = this.dragging_annotation
                    && let Some(idx) = this.selected_annotation
                    && idx < this.annotations.len()
                {
                    let bg_p = this.logical_to_bg_px(p);
                    let dx = bg_p.x - last_bg.x;
                    let dy = bg_p.y - last_bg.y;
                    if dx.abs() > 0.1 || dy.abs() > 0.1 {
                        if !this.drag_annotation_snapshot_taken {
                            this.push_undo_snapshot();
                            this.drag_annotation_snapshot_taken = true;
                        }
                        this.annotations[idx].translate_in_place(dx, dy);
                        this.dragging_annotation = Some(bg_p);
                        this.preview_dirty = true;
                        cx.notify();
                    }
                    return;
                }

                if this.current_drawing.is_some() {
                    let bg_p = this.logical_to_bg_px(p);
                    if let Some(drawing) = &mut this.current_drawing {
                        drawing.update_drawing_constrained(bg_p, ev.modifiers.shift);
                    }
                    this.preview_dirty = true;
                    cx.notify();
                    return;
                }

                if let Some(mode) = this.drag {
                    match mode {
                        DragMode::Creating { origin_x, origin_y } => {
                            let origin = Point::new(origin_x as f32, origin_y as f32);
                            if (p.x - origin.x).abs() > 3.0 || (p.y - origin.y).abs() > 3.0 {
                                this.selection = Some(SelectionRect::from_points(
                                    origin,
                                    p,
                                    this.logical_w,
                                    this.logical_h,
                                ));
                            }
                        }
                        DragMode::Moving { offset_x, offset_y } => {
                            if let Some(mut sel) = this.selection {
                                sel.x = p.x - offset_x as f32;
                                sel.y = p.y - offset_y as f32;
                                this.selection = Some(sel.clamped(this.logical_w, this.logical_h));
                            }
                        }
                        resize => {
                            if let Some(sel) = this.selection {
                                let mut x0 = sel.x;
                                let mut y0 = sel.y;
                                let mut x1 = sel.right();
                                let mut y1 = sel.bottom();
                                let px_c = p.x.clamp(0.0, this.logical_w);
                                let py_c = p.y.clamp(0.0, this.logical_h);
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
                                this.selection = Some(SelectionRect::from_points(
                                    Point::new(x0, y0),
                                    Point::new(x1, y1),
                                    this.logical_w,
                                    this.logical_h,
                                ));
                            }
                        }
                    }
                    cx.notify();
                } else if let Some(sel) = this.selection {
                    let hit = hit_test_selection(sel, p);
                    let (next_hover_handle, next_hover_ann) = if this.mode == CaptureMode::Full
                        && this.inline_stage == InlineStage::Default
                        && this.active_tool != Some(ToolKind::Eraser)
                        && hit == HandleHit::Inside
                    {
                        let bg_p = this.logical_to_bg_px(p);
                        let (sx, _) = this.scale_xy();
                        let h = this
                            .selected_annotation
                            .and_then(|idx| this.annotations.get(idx))
                            .is_some_and(|ann| {
                                ann.hit_handle(bg_p, (10.0 * sx).max(10.0)).is_some()
                            });
                        let a = !h
                            && Annotation::hit_index_for_mode(
                                &this.annotations,
                                bg_p,
                                10.0 * sx,
                                this.active_tool.is_some(),
                            )
                            .is_some();
                        (h, a)
                    } else {
                        (false, false)
                    };
                    if this.last_hover_hit != Some(hit)
                        || this.hover_handle != next_hover_handle
                        || this.hover_annotation != next_hover_ann
                    {
                        this.last_hover_hit = Some(hit);
                        this.hover_handle = next_hover_handle;
                        this.hover_annotation = next_hover_ann;
                        cx.notify();
                    }
                } else {
                    this.maybe_query_snap_elements(cx);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseUpEvent, _, cx| {
                    if this.is_other_monitor_locked() {
                        return;
                    }
                    if this.dragging_handle.is_some() || this.dragging_annotation.is_some() {
                        this.dragging_handle = None;
                        this.dragging_annotation = None;
                        this.drag_annotation_snapshot_taken = false;
                        this.committed_dirty = true;
                        this.preview_dirty = true;
                        cx.notify();
                        return;
                    }
                    if let Some(mut drawing) = this.current_drawing.take() {
                        drawing.finalize_drawing();
                        this.push_undo_snapshot();
                        this.annotations.push(drawing);
                        this.committed_dirty = true;
                        this.preview_dirty = true;
                        if this.auto_deactivate_tool_after_draw
                            && !matches!(this.active_tool, Some(ToolKind::Badge | ToolKind::Eraser))
                        {
                            this.set_active_tool(None, cx);
                        }
                        cx.notify();
                        return;
                    }

                    let p = Point::new(f32::from(ev.position.x), f32::from(ev.position.y));
                    this.cursor = p;
                    if let Some(DragMode::Creating { origin_x, origin_y }) = this.drag {
                        let moved = (p.x - origin_x as f32).abs() > 4.0
                            || (p.y - origin_y as f32).abs() > 4.0;
                        if !moved {
                            if let Some(win) = this.hovered_window() {
                                this.selection = Some(SelectionRect {
                                    x: win.x,
                                    y: win.y,
                                    w: win.w,
                                    h: win.h,
                                });
                            } else {
                                this.selection = Some(SelectionRect {
                                    x: 0.0,
                                    y: 0.0,
                                    w: this.logical_w,
                                    h: this.logical_h,
                                });
                            }
                        }
                    }
                    this.drag = None;
                    this.set_locked_monitor(this.selection.is_some(), cx);
                    cx.notify();
                }),
            )
            .on_scroll_wheel(cx.listener(|this, ev: &ScrollWheelEvent, _, cx| {
                if this.is_other_monitor_locked() {
                    return;
                }
                if this.mode == CaptureMode::ColorPicker && this.selection.is_none() {
                    this.color_format = this.color_format.next();
                    cx.notify();
                    return;
                }
                if this.selection.is_none() {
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
                if this.is_other_monitor_locked() {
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
                        "z" | "Z" => {
                            if ev.keystroke.modifiers.shift {
                                this.redo(cx);
                            } else {
                                this.undo(cx);
                            }
                            cx.notify();
                            return;
                        }
                        "y" | "Y" => {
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
                            this.selection = Some(SelectionRect {
                                x: 0.0,
                                y: 0.0,
                                w: this.logical_w,
                                h: this.logical_h,
                            });
                            this.set_locked_monitor(true, cx);
                            cx.notify();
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
                        } else if this.selection.is_some() {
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
                    "c" | "C" if this.selection.is_none() => {
                        let color = if this.mode == CaptureMode::ColorPicker {
                            this.cursor_formatted_color(this.color_format)
                        } else if ev.keystroke.modifiers.shift {
                            this.cursor_rgb_color()
                        } else {
                            this.cursor_hex_color()
                        };
                        this.finish(Some(CaptureOutcome::PickColor(color)), window, cx);
                    }
                    "tab" | "Tab" | " " | "space" if this.mode == CaptureMode::ColorPicker => {
                        this.color_format = this.color_format.next();
                        cx.notify();
                    }
                    "tab" | "Tab" | "ISO_Left_Tab"
                        if this.selection.is_none() && this.mode != CaptureMode::ColorPicker =>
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
                    "[" if this.selection.is_some() => {
                        if this.adjust_active_tool_size(-1, cx) {
                            cx.notify();
                        }
                    }
                    "]" if this.selection.is_some() => {
                        if this.adjust_active_tool_size(1, cx) {
                            cx.notify();
                        }
                    }
                    "1" if this.selection.is_some() && this.mode == CaptureMode::Full => {
                        this.toggle_shape_group(cx);
                        cx.notify();
                    }
                    "2" if this.selection.is_some() && this.mode == CaptureMode::Full => {
                        this.toggle_connector_group(cx);
                        cx.notify();
                    }
                    "3" if this.selection.is_some() && this.mode == CaptureMode::Full => {
                        this.toggle_pen_group(cx);
                        cx.notify();
                    }
                    "4" if this.selection.is_some() && this.mode == CaptureMode::Full => {
                        this.toggle_tool(ToolKind::Highlight, cx);
                        cx.notify();
                    }
                    "5" if this.selection.is_some() && this.mode == CaptureMode::Full => {
                        this.toggle_tool(ToolKind::Mosaic, cx);
                        cx.notify();
                    }
                    "6" if this.selection.is_some() && this.mode == CaptureMode::Full => {
                        this.toggle_tool(ToolKind::Text, cx);
                        cx.notify();
                    }
                    "7" if this.selection.is_some() && this.mode == CaptureMode::Full => {
                        this.toggle_tool(ToolKind::Badge, cx);
                        cx.notify();
                    }
                    "x" | "X" if this.selection.is_some() && this.mode == CaptureMode::Full => {
                        this.toggle_tool(ToolKind::Eraser, cx);
                        cx.notify();
                    }
                    "v" | "V" if this.selection.is_some() && this.mode == CaptureMode::Full => {
                        this.set_active_tool(None, cx);
                        cx.notify();
                    }
                    "o" | "O"
                        if this.mode == CaptureMode::Full
                            && this.selection.is_some()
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
                            && this.selection.is_some()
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
                        if this.selection.is_some() {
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
                            if this.selection.is_some() {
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
                            if this.selection.is_some() {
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
                    "c" | "C" if this.mode == CaptureMode::Full && this.selection.is_none() => {
                        this.clear_selection_and_annotations(window, cx);
                        this.mode = CaptureMode::ColorPicker;
                        cx.notify();
                    }
                    "g" | "G" if this.mode == CaptureMode::Full && this.selection.is_none() => {
                        this.finish(Some(CaptureOutcome::OpenGallery), window, cx);
                    }
                    "," if this.mode == CaptureMode::Full && this.selection.is_none() => {
                        this.finish(Some(CaptureOutcome::OpenSettings), window, cx);
                    }
                    "f" | "F" => {
                        this.selection = Some(SelectionRect {
                            x: 0.0,
                            y: 0.0,
                            w: this.logical_w,
                            h: this.logical_h,
                        });
                        this.set_locked_monitor(true, cx);
                        cx.notify();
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
                            this.committed_dirty = true;
                            this.preview_dirty = true;
                            cx.notify();
                        } else if let Some(mut s) = this.selection {
                            s.x += dx_l;
                            s.y += dy_l;
                            this.selection = Some(s.clamped(this.logical_w, this.logical_h));
                            cx.notify();
                        }
                    }
                    _ => {}
                }
            }))
            .child(img(self.render_bg.clone()).absolute().inset_0().size_full())
            .when_some(active_rect, |root, r| {
                let top_h = r.y.max(0.0);
                let bot_y = r.bottom().min(self.logical_h);
                let bot_h = (self.logical_h - bot_y).max(0.0);
                let left_w = r.x.max(0.0);
                let right_x = r.right().min(self.logical_w);
                let right_w = (self.logical_w - right_x).max(0.0);
                let mid_h = (bot_y - top_h).max(0.0);

                let phys_w = (r.w * scale_x).round().max(1.0) as u32;
                let phys_h = (r.h * scale_y).round().max(1.0) as u32;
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

                root
                    // Live inline-annotated selection surface (clipped cleanly to selection bounds)
                    .when_some(
                        if is_locked_selection && stage == InlineStage::Default {
                            preview_img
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
                    // Outer white halo + inner accent border stay crisp over dark, white, and blue regions.
                    .child(
                        div()
                            .absolute()
                            .left(px((r.x - 1.0).max(0.0)))
                            .top(px((r.y - 1.0).max(0.0)))
                            .w(px(r.w + 2.0))
                            .h(px(r.h + 2.0))
                            .border_1()
                            .border_color(rgba(0xffffffe0)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(r.x))
                            .top(px(r.y))
                            .w(px(r.w))
                            .h(px(r.h))
                            .border(px(2.0))
                            .border_color(if is_locked_selection {
                                rgb(accent)
                            } else {
                                rgba((accent << 8) | 0xdd)
                            }),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(badge_x))
                            .top(px(badge_y))
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(8.0))
                            .bg(t.float_surface())
                            .border_1()
                            .border_color(t.float_border())
                            .shadow(t.float_shadows())
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(div().size(px(7.0)).rounded_full().bg(rgb(accent)))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(t.text_primary))
                                    .child(badge_text),
                            ),
                    )
                    .when(is_locked_selection && r.w >= 16.0 && r.h >= 16.0, |p| {
                        let pts = [
                            (r.x, r.y),
                            (r.x + r.w * 0.5, r.y),
                            (r.right(), r.y),
                            (r.right(), r.y + r.h * 0.5),
                            (r.right(), r.bottom()),
                            (r.x + r.w * 0.5, r.bottom()),
                            (r.x, r.bottom()),
                            (r.x, r.y + r.h * 0.5),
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
                    })
            })
            .when(
                active_rect.is_none() && self.mode != CaptureMode::ColorPicker,
                |root| root.child(div().absolute().inset_0().bg(rgba(0x080a1068))),
            )
            // Inline live text editor directly on the frozen screen (WYSIWYG transparent overlay)
            .when(is_text_typing, |root| {
                let logical_pos = self.bg_px_to_logical(self.text_origin_px);
                // Offset by border (1px) + padding (4px / 2px) so text stays pixel-locked on Enter.
                root.child(
                    div()
                        .occlude()
                        .absolute()
                        .left(px(logical_pos.x - 5.0))
                        .top(px(logical_pos.y - 3.0))
                        .px(px(4.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(rgba(0x00000000))
                        .border_1()
                        .border_color(theme::with_alpha(t.accent, 0.78))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(self.text_editor.clone()),
                )
            })
            .when(!is_locked_selection && is_active_screen, |root| {
                let is_full = self.mode == CaptureMode::Full;
                root.child(
                    div()
                        .absolute()
                        .top(px(46.0))
                        .left_0()
                        .w(px(self.logical_w))
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .occlude()
                                .h(px(40.0))
                                .px(px(10.0))
                                .rounded(px(12.0))
                                .bg(t.float_surface())
                                .border_1()
                                .border_color(t.float_border())
                                .shadow(t.float_shadows())
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    svg()
                                        .path("hyshot-mark.svg")
                                        .size(px(19.0))
                                        .text_color(rgb(accent)),
                                )
                                .when(!is_full, |bar| {
                                    bar.child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(rgb(t.text_primary))
                                            .child(guidance),
                                    )
                                })
                                .when(is_full, |bar| {
                                    bar.child(top_hud_mode_btn(
                                        t,
                                        "截图",
                                        None,
                                        "capture-area.svg",
                                        stage == InlineStage::Default,
                                        t.accent,
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.enter_inline_stage(InlineStage::Default, cx);
                                            cx.notify();
                                        }),
                                    ))
                                    .child(top_hud_mode_btn(
                                        t,
                                        "录屏",
                                        Some("R"),
                                        "capture-record.svg",
                                        stage == InlineStage::Record,
                                        t.danger,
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
                                        t,
                                        "长图",
                                        Some("L"),
                                        "capture-longshot.svg",
                                        stage == InlineStage::Longshot,
                                        t.teal,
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
                                        t,
                                        "C",
                                        "color-picker.svg",
                                        cx.listener(|this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.clear_selection_and_annotations(window, cx);
                                            this.mode = CaptureMode::ColorPicker;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(top_hud_btn(
                                        t,
                                        "P",
                                        "sticky.svg",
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
                                        t,
                                        "G",
                                        "history.svg",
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
                                        t,
                                        ",",
                                        "settings.svg",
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
            .when(show_magnifier, |root| root.child(self.render_magnifier()))
            .when(is_locked_selection && !is_dragging, |root| {
                if let Some(sel) = self.selection {
                    root.child(self.render_unified_toolbar(sel, cx))
                } else {
                    root
                }
            })
    }
}

#[derive(Clone, Copy)]
enum ActionTone {
    Muted,
    Primary,
}

#[derive(Clone, Copy)]
enum ActionIconTone {
    Neutral,
    Primary,
    Rose,
    Teal,
}

fn bar_sep(t: &StudioTheme) -> impl IntoElement {
    bar_divider(t, 20.0)
}

fn overlay_icon_pill(
    t: &StudioTheme,
    icon: &'static str,
    active: bool,
    accent: u32,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    div()
        .size(px(30.0))
        .rounded(px(7.0))
        .bg(if active {
            theme::with_alpha(accent, if t.is_dark { 0.24 } else { 0.14 })
        } else {
            rgba(0x00000000).into()
        })
        .border_1()
        .border_color(if active {
            theme::with_alpha(accent, 0.48)
        } else {
            rgba(0x00000000).into()
        })
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .on_mouse_down(MouseButton::Left, handler)
        .child(svg().path(icon).size(px(18.0)).text_color(if active {
            rgb(accent)
        } else {
            rgb(t.text_primary)
        }))
}

fn overlay_opt_pill(
    t: &StudioTheme,
    label: &'static str,
    active: bool,
    accent: u32,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    div()
        .h(px(26.0))
        .px(px(7.0))
        .rounded(px(7.0))
        .bg(if active {
            theme::with_alpha(accent, if t.is_dark { 0.24 } else { 0.14 })
        } else {
            t.ctl_fill()
        })
        .border_1()
        .border_color(if active {
            theme::with_alpha(accent, 0.48)
        } else {
            t.hairline()
        })
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .on_mouse_down(MouseButton::Left, handler)
        .child(
            div()
                .text_xs()
                .font_weight(if active {
                    gpui::FontWeight::SEMIBOLD
                } else {
                    gpui::FontWeight::MEDIUM
                })
                .text_color(if active {
                    rgb(accent)
                } else {
                    rgb(t.text_secondary)
                })
                .child(label),
        )
}

fn tool_icon_btn(
    t: &StudioTheme,
    icon: &'static str,
    is_active: bool,
    is_disabled: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let icon_c: gpui::Hsla = if is_disabled {
        theme::with_alpha(t.text_muted, 0.45)
    } else if is_active {
        rgb(t.accent).into()
    } else {
        rgb(t.text_primary).into()
    };
    let hover_bg = t.ctl_hover();

    div()
        .size(px(36.0))
        .rounded(px(8.0))
        .bg(if !is_disabled && is_active {
            theme::with_alpha(t.accent, 0.14)
        } else {
            rgba(0x00000000).into()
        })
        .border_1()
        .border_color(if !is_disabled && is_active {
            theme::with_alpha(t.accent, 0.42)
        } else {
            rgba(0x00000000).into()
        })
        .flex()
        .items_center()
        .justify_center()
        .when(!is_disabled, |d| {
            d.cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_mouse_down(MouseButton::Left, handler)
        })
        .child(svg().path(icon).size(px(22.0)).text_color(icon_c))
}

fn icon_action_btn(
    t: &StudioTheme,
    icon: &'static str,
    icon_color: u32,
    tone: ActionIconTone,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let base = div()
        .size(px(36.0))
        .rounded(px(8.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer();
    let styled = match tone {
        ActionIconTone::Primary => {
            let hover_bg = t.primary_pill_hover_bg();
            base.bg(t.primary_pill_bg())
                .shadow(t.accent_cta_shadows())
                .hover(move |s| s.bg(hover_bg))
        }
        ActionIconTone::Rose => base.bg(rgb(t.danger)).hover(|s| s.bg(rgb(0xBE123C))),
        ActionIconTone::Teal => base.bg(rgb(t.teal)).hover(|s| s.bg(rgb(0x0F766E))),
        ActionIconTone::Neutral => {
            let hover_bg = t.ctl_hover();
            base.hover(move |s| s.bg(hover_bg))
        }
    };
    styled
        .on_mouse_down(MouseButton::Left, handler)
        .child(svg().path(icon).size(px(22.0)).text_color(rgb(icon_color)))
}

fn cta_action_btn(
    t: &StudioTheme,
    icon: &'static str,
    label: &'static str,
    tone: ActionIconTone,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let base = div()
        .h(px(34.0))
        .px(px(11.0))
        .rounded(px(8.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .cursor_pointer();
    let styled = match tone {
        ActionIconTone::Primary => {
            let hover_bg = t.primary_pill_hover_bg();
            base.bg(t.primary_pill_bg())
                .shadow(t.accent_cta_shadows())
                .hover(move |s| s.bg(hover_bg))
        }
        ActionIconTone::Rose => {
            let bg = rgb(t.danger);
            let hover_bg = theme::with_alpha(t.danger, 0.88);
            base.bg(bg).hover(move |s| s.bg(hover_bg))
        }
        ActionIconTone::Teal => {
            let bg = rgb(t.teal);
            let hover_bg = theme::with_alpha(t.teal, 0.88);
            base.bg(bg).hover(move |s| s.bg(hover_bg))
        }
        ActionIconTone::Neutral => {
            let hover_bg = t.ctl_hover();
            base.bg(t.ctl_fill()).hover(move |s| s.bg(hover_bg))
        }
    };
    styled
        .on_mouse_down(MouseButton::Left, handler)
        .child(svg().path(icon).size(px(16.0)).text_color(rgb(0xffffff)))
        .child(
            div()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(0xffffff))
                .whitespace_nowrap()
                .child(label),
        )
}

fn top_hud_mode_btn(
    t: &StudioTheme,
    label: &'static str,
    shortcut: Option<&'static str>,
    icon: &'static str,
    active: bool,
    accent: u32,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let active_bg = theme::with_alpha(accent, if t.is_dark { 0.22 } else { 0.12 });
    let active_border = theme::with_alpha(accent, 0.45);
    div()
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(7.0))
        .bg(if active {
            active_bg
        } else {
            rgba(0x00000000).into()
        })
        .border_1()
        .border_color(if active {
            active_border
        } else {
            rgba(0x00000000).into()
        })
        .flex()
        .items_center()
        .gap(px(5.0))
        .cursor_pointer()
        .hover(move |s| s.bg(if active { active_bg } else { hover_bg }))
        .on_mouse_down(MouseButton::Left, handler)
        .child(svg().path(icon).size(px(15.0)).text_color(rgb(if active {
            accent
        } else {
            t.text_primary
        })))
        .child(
            div()
                .text_xs()
                .font_weight(if active {
                    gpui::FontWeight::SEMIBOLD
                } else {
                    gpui::FontWeight::MEDIUM
                })
                .text_color(rgb(if active { accent } else { t.text_primary }))
                .whitespace_nowrap()
                .child(label),
        )
        .when_some(shortcut, |d, sc| {
            d.child(
                div()
                    .px(px(4.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(t.ctl_fill())
                    .text_size(px(10.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(if active { accent } else { t.text_secondary }))
                    .child(sc),
            )
        })
}

fn top_hud_btn(
    t: &StudioTheme,
    shortcut: &'static str,
    icon: &'static str,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    div()
        .h(px(28.0))
        .px(px(7.0))
        .rounded(px(7.0))
        .flex()
        .items_center()
        .gap(px(5.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .on_mouse_down(MouseButton::Left, handler)
        .child(
            svg()
                .path(icon)
                .size(px(18.0))
                .text_color(rgb(t.text_primary)),
        )
        .child(
            div()
                .px(px(5.0))
                .py(px(1.0))
                .rounded(px(4.0))
                .bg(t.ctl_fill())
                .text_size(px(10.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(t.text_secondary))
                .child(shortcut),
        )
}

fn action_chip(
    t: &StudioTheme,
    label: &'static str,
    icon: &'static str,
    tone: ActionTone,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    action_chip_owned(t, label.to_string(), icon, tone, handler)
}

fn action_chip_owned(
    t: &StudioTheme,
    label: String,
    icon: &'static str,
    tone: ActionTone,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let base = div()
        .h(px(34.0))
        .px(px(12.0))
        .rounded(px(8.0))
        .flex()
        .items_center()
        .gap(px(5.0))
        .cursor_pointer();
    let (styled, text_c) = match tone {
        ActionTone::Primary => {
            let hover_bg = t.primary_pill_hover_bg();
            (
                base.bg(t.primary_pill_bg())
                    .shadow(t.accent_cta_shadows())
                    .hover(move |s| s.bg(hover_bg)),
                0xffffff,
            )
        }
        ActionTone::Muted => {
            let hover_bg = t.ctl_hover();
            (
                base.bg(t.ctl_fill())
                    .border_1()
                    .border_color(t.hairline())
                    .hover(move |s| s.bg(hover_bg)),
                t.text_primary,
            )
        }
    };
    styled
        .on_mouse_down(MouseButton::Left, handler)
        .child(svg().path(icon).size(px(15.0)).text_color(rgb(text_c)))
        .child(div().text_sm().text_color(rgb(text_c)).child(label))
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
        let mut session = SharedCaptureSession::new(
            EditorToolState::default(),
            CaptureRuntimePrefs::default(),
            0,
        );
        assert!(session.is_active_screen(0, false, false, true));
        assert!(!session.is_active_screen(1, false, false, false));

        // Entering monitor 1 activates monitor 1 and deactivates monitor 0.
        assert!(session.claim_hover(1));
        assert!(!session.is_active_screen(0, false, false, false));
        assert!(session.is_active_screen(1, false, true, false));

        // Locking a selection on monitor 1 blocks monitor 0 from stealing hover.
        assert!(session.set_locked(1, true));
        assert!(session.is_other_locked(0));
        assert!(!session.claim_hover(0));
        assert!(!session.is_active_screen(0, false, true, false));
        assert!(session.is_active_screen(1, true, false, false));

        // Clearing selection unlocks free cross-monitor hover again.
        assert!(session.set_locked(1, false));
        assert!(!session.is_other_locked(0));
        assert!(session.claim_hover(0));
        assert!(session.is_active_screen(0, false, true, false));
        assert!(!session.is_active_screen(1, false, false, false));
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
