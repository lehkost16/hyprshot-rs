use anyhow::Result;
use gpui::{
    App, AppContext, Application, Bounds, Context, FocusHandle, Focusable, IntoElement,
    LayerShellAnchor, LayerShellKeyboardInteractivity, LayerShellLayer, LayerShellOptions,
    MouseButton, Render, Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations,
    WindowKind, WindowOptions, div, prelude::*, px, rgb, rgba, size, svg,
};
use slate_ui::assets::EditorAssets;
use slate_ui::ui::theme::{self, StudioTheme};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const PILL_WIDTH: f32 = theme::PILL_RECORD_W;
pub const LONGSHOT_PILL_WIDTH: f32 = theme::PILL_LONGSHOT_W;
pub const PILL_HEIGHT: f32 = theme::PILL_HEIGHT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillKind {
    Record,
    Longshot,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
struct LiveTelemetry {
    #[serde(default)]
    stitched_px: usize,
    #[serde(default)]
    state: String,
    #[serde(default)]
    axis: String,
}

impl LiveTelemetry {
    fn is_warning(&self) -> bool {
        matches!(self.state.as_str(), "slow_down" | "lost")
    }
}

fn state_file_recorder_alive(state_file: &std::path::Path) -> Result<bool, &'static str> {
    let raw = std::fs::read_to_string(state_file).map_err(|_| "missing")?;
    let val = serde_json::from_str::<serde_json::Value>(&raw).map_err(|_| "invalid_json")?;
    let Some(pid) = val
        .get("session")
        .and_then(|s| s.get("recorder"))
        .and_then(|r| r.get("pid"))
        .and_then(|p| p.as_u64())
    else {
        return Err("missing_pid");
    };
    #[cfg(target_os = "linux")]
    {
        Ok(std::path::Path::new(&format!("/proc/{pid}")).exists())
    }
    #[cfg(target_os = "macos")]
    {
        let Ok(pid_i32) = i32::try_from(pid) else {
            return Ok(false);
        };
        let rc = unsafe { libc::kill(pid_i32, 0) };
        Ok(rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
    }
    #[cfg(target_os = "windows")]
    {
        let _ = pid;
        Ok(state_file.exists())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = pid;
        Ok(true)
    }
}

pub struct ControlPillOptions {
    pub kind: PillKind,
    pub state_file: PathBuf,
    pub status_file: Option<PathBuf>,
    pub monitor: Option<String>,
    pub target_pos: Option<(i32, i32)>,
    pub on_stop: Arc<dyn Fn() + Send + Sync>,
    pub on_cancel: Arc<dyn Fn() + Send + Sync>,
}

pub fn run_control_pill(options: ControlPillOptions) -> Result<()> {
    let app = Application::new().with_assets(EditorAssets);
    app.run(move |cx| {
        let (margin_x, margin_y) = if cfg!(target_os = "windows") {
            options.target_pos.unwrap_or((24, 24))
        } else {
            options
                .target_pos
                .map(|(x, y)| (x.max(0), y.max(0)))
                .unwrap_or((24, 24))
        };
        let surface_w = match options.kind {
            PillKind::Longshot => LONGSHOT_PILL_WIDTH,
            PillKind::Record => PILL_WIDTH,
        };
        let surface_h = PILL_HEIGHT;
        let display_id = if cfg!(target_os = "windows") {
            let cx_pt = margin_x as f32 + surface_w * 0.5;
            let cy_pt = margin_y as f32 + surface_h * 0.5;
            cx.displays()
                .into_iter()
                .find(|d| {
                    let b = d.bounds();
                    cx_pt >= f32::from(b.origin.x)
                        && cx_pt < f32::from(b.origin.x + b.size.width)
                        && cy_pt >= f32::from(b.origin.y)
                        && cy_pt < f32::from(b.origin.y + b.size.height)
                })
                .map(|d| d.id())
        } else {
            options.monitor.as_deref().and_then(|name| {
                slate_ui::window_ext::resolve_display_id(&cx.displays(), name, None)
            })
        };
        let bounds = Bounds::new(
            gpui::point(px(margin_x as f32), px(margin_y as f32)),
            size(px(surface_w), px(surface_h)),
        );
        let open_res = cx.open_window(
            WindowOptions {
                display_id,
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(surface_w), px(surface_h))),
                app_id: Some(slate_core::paths::APP_ID.into()),
                window_background: WindowBackgroundAppearance::Transparent,
                window_decorations: Some(WindowDecorations::Client),
                kind: WindowKind::PopUp,
                is_resizable: false,
                focus: false,
                layer_shell: Some(LayerShellOptions {
                    namespace: slate_core::paths::LAYER_PILL.into(),
                    layer: LayerShellLayer::Overlay,
                    anchor: LayerShellAnchor::top_left(),
                    margin: (margin_y, 0, 0, margin_x),
                    exclusive_zone: -1,
                    keyboard_interactivity: LayerShellKeyboardInteractivity::None,
                }),
                ..Default::default()
            },
            |window, cx| {
                slate_ui::window_ext::configure_floating_window(window);
                cx.new(|cx| ControlPillView::new(cx, options))
            },
        );
        if let Err(err) = open_res {
            eprintln!("slate control_pill: failed to open window: {err}");
            std::process::exit(1);
        }
    });
    Ok(())
}

struct ControlPillView {
    focus_handle: FocusHandle,
    theme: StudioTheme,
    kind: PillKind,
    started_at: Instant,
    pulse_on: bool,
    submitted: bool,
    telemetry: Option<LiveTelemetry>,
    on_stop: Arc<dyn Fn() + Send + Sync>,
    on_cancel: Arc<dyn Fn() + Send + Sync>,
}

impl Focusable for ControlPillView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ControlPillView {
    fn new(cx: &mut Context<Self>, options: ControlPillOptions) -> Self {
        let state_file = options.state_file;
        let status_file = options.status_file;
        cx.spawn(async move |this, cx| {
            let mut ticks: u32 = 0;
            let mut invalid_state_reads: u32 = 0;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                ticks = ticks.saturating_add(1);
                let sf = state_file.clone();
                let stf = status_file.clone();
                let check_gone = ticks > 8;
                // Keep all filesystem and /proc probes off the GPUI UI thread.
                let (state_probe, next_telemetry) = cx
                    .background_executor()
                    .spawn(async move {
                        let probe = if check_gone {
                            if !sf.exists() {
                                Err("missing")
                            } else {
                                state_file_recorder_alive(&sf)
                            }
                        } else {
                            Ok(true)
                        };
                        let telemetry = stf
                            .as_ref()
                            .and_then(|p| std::fs::read_to_string(p).ok())
                            .and_then(|s| serde_json::from_str::<LiveTelemetry>(&s).ok());
                        (probe, telemetry)
                    })
                    .await;
                let session_gone = match state_probe {
                    Ok(true) => {
                        invalid_state_reads = 0;
                        false
                    }
                    Ok(false) => true,
                    Err("missing") => true,
                    Err(reason) => {
                        invalid_state_reads = invalid_state_reads.saturating_add(1);
                        if invalid_state_reads >= 3 {
                            eprintln!(
                                "slate control_pill: state file {reason} for {invalid_state_reads} consecutive reads; exiting"
                            );
                            true
                        } else {
                            false
                        }
                    }
                };
                let keep_going = this
                    .update(cx, |view, cx| {
                        if session_gone {
                            cx.quit();
                            return false;
                        }
                        if ticks.is_multiple_of(2) {
                            view.pulse_on = !view.pulse_on;
                        }
                        view.telemetry = next_telemetry;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();

        Self {
            focus_handle: cx.focus_handle(),
            theme: StudioTheme::detect_with_ui_scale(),
            kind: options.kind,
            started_at: Instant::now(),
            pulse_on: true,
            submitted: false,
            telemetry: None,
            on_stop: options.on_stop,
            on_cancel: options.on_cancel,
        }
    }

    fn grip_column(dot_color: gpui::Hsla) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(div().size(px(2.0)).rounded_full().bg(dot_color))
            .child(div().size(px(2.0)).rounded_full().bg(dot_color))
            .child(div().size(px(2.0)).rounded_full().bg(dot_color))
    }
}

impl Render for ControlPillView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let elapsed = self.started_at.elapsed().as_secs();
        let mins = elapsed / 60;
        let secs = elapsed % 60;
        let timer_text = format!("{mins:02}:{secs:02}");

        let slow_or_lost = self
            .telemetry
            .as_ref()
            .is_some_and(LiveTelemetry::is_warning);

        let (base_accent, mode_label) = match self.kind {
            PillKind::Record => (t.danger, "录屏"),
            PillKind::Longshot => {
                let lbl = if slow_or_lost {
                    "慢一点"
                } else {
                    match self.telemetry.as_ref().map(|tm| tm.axis.as_str()) {
                        Some("horizontal") => "横向",
                        Some("vertical") => "纵向",
                        _ => "长图",
                    }
                };
                (t.teal, lbl)
            }
        };
        let progress_badge = (self.kind == PillKind::Longshot)
            .then(|| {
                self.telemetry.as_ref().and_then(|tm| {
                    (tm.stitched_px > 0).then(|| {
                        let icon = if tm.axis.as_str() == "horizontal" {
                            "horizontal.svg"
                        } else {
                            "capture-longshot.svg"
                        };
                        (icon, format!("{}px", tm.stitched_px))
                    })
                })
            })
            .flatten();
        let indicator_accent = if slow_or_lost { t.amber } else { base_accent };

        let stop_bg = theme::with_alpha(base_accent, if t.is_dark { 0.18 } else { 0.10 });
        let stop_hover = theme::with_alpha(base_accent, if t.is_dark { 0.28 } else { 0.16 });
        let stop_active = theme::with_alpha(base_accent, if t.is_dark { 0.36 } else { 0.24 });
        let cancel_hover = theme::with_alpha(t.danger, if t.is_dark { 0.18 } else { 0.10 });
        let cancel_active = theme::with_alpha(t.danger, if t.is_dark { 0.28 } else { 0.16 });
        let drag_hover = t.ctl_fill();
        let hairline = t.border_subtle();
        let dot_color = if self.pulse_on {
            rgb(indicator_accent)
        } else {
            rgba((indicator_accent << 8) | 0x6E)
        };
        let border_col = if slow_or_lost {
            theme::with_alpha(t.amber, 0.55)
        } else {
            t.float_border()
        };
        let grip_dot = theme::with_alpha(t.text_muted, 0.55);

        // Omit outer drop shadow on tight transparent Wayland roots; match inner radii
        // concentrically (`R_CARD = 12`, 4px inset -> `R_CONTROL = 8`) since GPUI clips rectangularly.
        div()
            .size_full()
            .rounded(px(theme::R_CARD))
            .bg(rgb(t.bg_surface))
            .border_1()
            .border_color(border_col)
            .p(px(3.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme::SPACE_1))
            // Draggable status strip so repositioning never triggers an accidental stop.
            .child(
                div()
                    .id("pill-drag-area")
                    .flex_1()
                    .min_w_0()
                    .h(px(32.0))
                    .px(px(theme::SPACE_2))
                    .rounded(px(theme::R_CONTROL))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(theme::SPACE_2))
                    .cursor_grab()
                    .hover(move |s| s.bg(drag_hover))
                    .on_mouse_down(MouseButton::Left, |_, window, _| {
                        window.start_window_move();
                    })
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(2.0))
                            .flex_shrink_0()
                            .child(Self::grip_column(grip_dot))
                            .child(Self::grip_column(grip_dot)),
                    )
                    .child(
                        div()
                            .size(px(6.0))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(dot_color),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(t.text_secondary))
                            .whitespace_nowrap()
                            .child(mode_label),
                    )
                    .child(
                        div()
                            .font_family(t.mono_font())
                            .text_size(px(12.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(t.text_primary))
                            .whitespace_nowrap()
                            .child(timer_text),
                    )
                    .when_some(progress_badge, |row, (axis_icon, badge)| {
                        let badge_fg = if slow_or_lost {
                            t.amber
                        } else {
                            t.text_secondary
                        };
                        row.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(2.0))
                                .flex_shrink_0()
                                .child(
                                    svg()
                                        .path(axis_icon)
                                        .size(px(12.0))
                                        .text_color(rgb(badge_fg)),
                                )
                                .child(
                                    div()
                                        .font_family(t.mono_font())
                                        .text_size(px(12.0))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(badge_fg))
                                        .whitespace_nowrap()
                                        .child(badge),
                                ),
                        )
                    }),
            )
            .child(div().w(px(1.0)).h(px(16.0)).bg(hairline).flex_shrink_0())
            // Unified finish + discard actions nested concentrically (`R_CONTROL = 8`).
            .child(
                div()
                    .h(px(32.0))
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(theme::SPACE_1))
                    .child(
                        div()
                            .id("pill-stop-trigger")
                            .h(px(32.0))
                            .w(px(64.0))
                            .px(px(theme::SPACE_2))
                            .rounded(px(theme::R_CONTROL))
                            .bg(stop_bg)
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(theme::SPACE_1))
                            .cursor_pointer()
                            .hover(move |s| s.bg(stop_hover))
                            .active(move |s| s.bg(stop_active))
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                if this.submitted {
                                    return;
                                }
                                this.submitted = true;
                                (this.on_stop)();
                                window.remove_window();
                                cx.quit();
                            }))
                            .child(
                                svg()
                                    .path("stop.svg")
                                    .size(px(12.0))
                                    .text_color(rgb(base_accent)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(t.text_primary))
                                    .whitespace_nowrap()
                                    .child("完成"),
                            ),
                    )
                    .child(
                        div()
                            .id("pill-cancel-trigger")
                            .size(px(32.0))
                            .rounded(px(theme::R_CONTROL))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(cancel_hover))
                            .active(move |s| s.bg(cancel_active))
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                if this.submitted {
                                    return;
                                }
                                this.submitted = true;
                                (this.on_cancel)();
                                window.remove_window();
                                cx.quit();
                            }))
                            .child(
                                svg()
                                    .path("close.svg")
                                    .size(px(16.0))
                                    .text_color(rgb(t.text_secondary)),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telemetry_ignores_pixel_count_and_detects_warnings() {
        let normal: LiveTelemetry =
            serde_json::from_str(r#"{"stitched_px":2400,"frames":48,"state":"stitching"}"#)
                .unwrap();
        assert!(!normal.is_warning());

        let slow: LiveTelemetry =
            serde_json::from_str(r#"{"stitched_px":3100,"frames":60,"state":"slow_down"}"#)
                .unwrap();
        assert!(slow.is_warning());

        let lost: LiveTelemetry = serde_json::from_str(r#"{"state":"lost"}"#).unwrap();
        assert!(lost.is_warning());
    }
}
