//! Floating voice quick-note capsule (`slate-pill` overlay surface).

use anyhow::Result;
use gpui::{
    App, AppContext, Application, Bounds, Context, FocusHandle, Focusable, IntoElement,
    LayerShellAnchor, LayerShellKeyboardInteractivity, LayerShellLayer, LayerShellOptions,
    MouseButton, Render, Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations,
    WindowKind, WindowOptions, div, prelude::*, px, rgb, size, svg,
};
use slate_ui::assets::EditorAssets;
use slate_ui::ui::theme::{self, StudioTheme};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const VOICE_PILL_WIDTH: f32 = 468.0;
pub const VOICE_PILL_HEIGHT: f32 = 44.0;
const SILENCE_LEVEL_EPS: f32 = 0.025;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceAction {
    SaveToNote,
    CopyOnly,
    PinCard,
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoicePhase {
    Preparing(String),
    Listening,
    Finalizing,
    Error(String),
}

#[derive(Debug, Clone)]
pub struct VoicePillState {
    pub phase: VoicePhase,
    pub lang_label: String,
    pub committed: String,
    pub partial: String,
    pub audio_level: f32,
    pub finished: bool,
    pub final_text: Option<String>,
    pub selected_action: Option<VoiceAction>,
}

impl VoicePillState {
    pub fn new(lang_label: impl Into<String>) -> Self {
        Self {
            phase: VoicePhase::Preparing("正在准备语音引擎…".to_string()),
            lang_label: lang_label.into(),
            committed: String::new(),
            partial: String::new(),
            audio_level: 0.0,
            finished: false,
            final_text: None,
            selected_action: None,
        }
    }
}

pub struct VoicePillOptions {
    pub monitor: Option<String>,
    pub target_pos: Option<(i32, i32)>,
    pub default_action: VoiceAction,
    pub state: Arc<Mutex<VoicePillState>>,
    pub stop_flag: Arc<AtomicBool>,
    pub cancel_flag: Arc<AtomicBool>,
    pub poll_external_stop: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}

/// Tail-truncates text to at most `max_units` display units (CJK=2, ASCII=1)
/// so the single-line floating capsule always shows the latest spoken words.
pub fn tail_display_slice(text: &str, max_units: usize) -> (bool, &str) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return (false, "");
    }
    let mut units = 0usize;
    let mut start_byte = trimmed.len();
    for (idx, ch) in trimmed.char_indices().rev() {
        let w = if ch.is_ascii() { 1 } else { 2 };
        if units + w > max_units {
            return (true, &trimmed[start_byte..]);
        }
        units += w;
        start_byte = idx;
    }
    (false, trimmed)
}

pub fn run_voice_pill(options: VoicePillOptions) -> Result<()> {
    let app = Application::new().with_assets(EditorAssets);
    app.run(move |cx| {
        let (margin_x, margin_y) = options
            .target_pos
            .map(|(x, y)| (x.max(0), y.max(0)))
            .unwrap_or((24, 24));
        let surface_w = VOICE_PILL_WIDTH;
        let surface_h = VOICE_PILL_HEIGHT;

        let display_id = options
            .monitor
            .as_deref()
            .and_then(|name| slate_ui::window_ext::resolve_display_id(&cx.displays(), name, None));
        let bounds = Bounds::new(
            gpui::point(px(margin_x as f32), px(margin_y as f32)),
            size(px(surface_w), px(surface_h)),
        );
        let _ = cx.open_window(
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
                cx.new(|cx| VoicePillView::new(cx, options))
            },
        );
    });
    Ok(())
}

const FINALIZING_TIMEOUT: Duration = Duration::from_secs(15);

struct VoicePillView {
    focus_handle: FocusHandle,
    theme: StudioTheme,
    started_at: Instant,
    finalizing_since: Option<Instant>,
    last_render_key: (u8, u64, usize, usize, i32),
    submitted: bool,
    default_action: VoiceAction,
    state: Arc<Mutex<VoicePillState>>,
    stop_flag: Arc<AtomicBool>,
    cancel_flag: Arc<AtomicBool>,
}

impl Focusable for VoicePillView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl VoicePillView {
    fn new(cx: &mut Context<Self>, options: VoicePillOptions) -> Self {
        let state = options.state.clone();
        let stop_flag = options.stop_flag.clone();
        let cancel_flag = options.cancel_flag.clone();
        let poll_external_stop = options.poll_external_stop.clone();
        let default_action = options.default_action;

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(75))
                    .await;
                if poll_external_stop.as_ref().is_some_and(|f| f()) {
                    match state.lock() {
                        Ok(mut guard) => {
                            if guard.selected_action.is_none() {
                                guard.selected_action = Some(default_action);
                            }
                            if matches!(guard.phase, VoicePhase::Listening) {
                                guard.phase = VoicePhase::Finalizing;
                            }
                        }
                        Err(err) => {
                            eprintln!("slate voice_pill: state mutex poisoned on stop: {err}");
                        }
                    }
                    stop_flag.store(true, Ordering::SeqCst);
                }
                let snap_info = match state.lock() {
                    Ok(g) => Some((
                        g.finished,
                        match g.phase {
                            VoicePhase::Preparing(_) => 0u8,
                            VoicePhase::Listening => 1,
                            VoicePhase::Finalizing => 2,
                            VoicePhase::Error(_) => 3,
                        },
                        g.committed.len(),
                        g.partial.len(),
                        (g.audio_level * 20.0).round() as i32,
                    )),
                    Err(err) => {
                        eprintln!("slate voice_pill: state mutex poisoned: {err}");
                        None
                    }
                };
                let Some((done, phase_tag, c_len, p_len, level_q)) = snap_info else {
                    let _ = this.update(cx, |_, cx| cx.quit());
                    break;
                };
                let keep_going = this
                    .update(cx, |view, cx| {
                        if phase_tag == 2 {
                            let since = view.finalizing_since.get_or_insert_with(Instant::now);
                            if since.elapsed() >= FINALIZING_TIMEOUT {
                                eprintln!(
                                    "slate voice_pill: finalizing timed out after {:?}; forcing exit",
                                    FINALIZING_TIMEOUT
                                );
                                cancel_flag.store(true, Ordering::SeqCst);
                                stop_flag.store(true, Ordering::SeqCst);
                                cx.quit();
                                return false;
                            }
                        } else {
                            view.finalizing_since = None;
                        }
                        if done {
                            cx.quit();
                            return false;
                        }
                        let elapsed = view.started_at.elapsed().as_secs();
                        let render_key = (phase_tag, elapsed, c_len, p_len, level_q);
                        // Repaint only on real state/audio/clock changes (zero silent jitter loops).
                        if render_key != view.last_render_key {
                            view.last_render_key = render_key;
                            cx.notify();
                        }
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
            started_at: Instant::now(),
            finalizing_since: None,
            last_render_key: (u8::MAX, 0, 0, 0, 0),
            submitted: false,
            default_action: options.default_action,
            state: options.state,
            stop_flag: options.stop_flag,
            cancel_flag: options.cancel_flag,
        }
    }

    fn trigger_action(&mut self, action: VoiceAction, window: &mut Window, cx: &mut Context<Self>) {
        // Always allow force-cancel/close even while finalizing so a stuck ASR call cannot trap the user.
        if self.submitted && action != VoiceAction::Cancel {
            return;
        }
        self.submitted = true;
        if let Ok(mut guard) = self.state.lock() {
            guard.selected_action = Some(action);
            if matches!(guard.phase, VoicePhase::Error(_)) || action == VoiceAction::Cancel {
                guard.finished = true;
            } else {
                guard.phase = VoicePhase::Finalizing;
            }
        }
        if action == VoiceAction::Cancel {
            self.cancel_flag.store(true, Ordering::SeqCst);
            self.stop_flag.store(true, Ordering::SeqCst);
            window.remove_window();
            cx.quit();
        } else {
            self.finalizing_since = Some(Instant::now());
            self.stop_flag.store(true, Ordering::SeqCst);
            cx.notify();
        }
    }
}

fn voice_bar_heights(audio_level: f32) -> (f32, f32, f32) {
    let level = audio_level.clamp(0.0, 1.0);
    if level <= SILENCE_LEVEL_EPS {
        // Calm steady baseline when silent — no synthetic sine-wave wobble.
        (4.0, 6.0, 4.0)
    } else {
        let energy = ((level - SILENCE_LEVEL_EPS) / (1.0 - SILENCE_LEVEL_EPS)).clamp(0.0, 1.0);
        (
            4.0 + (energy * 9.0).min(10.0),
            6.0 + (energy * 12.0).min(12.0),
            4.0 + (energy * 8.0).min(9.0),
        )
    }
}

impl Render for VoicePillView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let snap = self
            .state
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| VoicePillState::new("中文"));

        let is_listening = matches!(snap.phase, VoicePhase::Listening);
        let is_finalizing = matches!(snap.phase, VoicePhase::Finalizing);
        let is_error = matches!(snap.phase, VoicePhase::Error(_));

        let accent = match snap.phase {
            VoicePhase::Preparing(_) => t.amber,
            VoicePhase::Listening => t.danger,
            VoicePhase::Finalizing => t.accent,
            VoicePhase::Error(_) => t.danger,
        };

        let primary_label = match self.default_action {
            VoiceAction::CopyOnly => "复制",
            VoiceAction::PinCard => "贴出",
            _ => "存入",
        };
        let primary_icon = match self.default_action {
            VoiceAction::CopyOnly => "edit-copy.svg",
            VoiceAction::PinCard => "sticky.svg",
            _ => "dialog-ok.svg",
        };

        let badge_bg = theme::with_alpha(accent, if t.is_dark { 0.18 } else { 0.10 });
        let save_bg = t.primary_pill_bg();
        let save_hover = t.primary_pill_hover_bg();
        let save_active = t.primary_pill_active_bg();
        let save_fg = t.accent_fg_safe();
        let icon_hover = t.ctl_hover();
        let cancel_hover = theme::with_alpha(t.danger, if t.is_dark { 0.18 } else { 0.10 });
        let cancel_active = theme::with_alpha(t.danger, if t.is_dark { 0.28 } else { 0.16 });
        let drag_hover = t.ctl_fill();
        let hairline = t.border_subtle();
        let border_col = if is_error {
            theme::with_alpha(t.danger, 0.55)
        } else {
            t.float_border()
        };

        let elapsed = self.started_at.elapsed().as_secs();
        let timer_text = format!("{:02}:{:02}", elapsed / 60, elapsed % 60);
        let (bar_l, bar_m, bar_r) = voice_bar_heights(snap.audio_level);

        let combined = {
            let c = snap.committed.trim();
            let p = snap.partial.trim();
            let raw = if c.is_empty() {
                p.to_string()
            } else if p.is_empty() {
                c.to_string()
            } else {
                format!("{c}{p}")
            };
            raw.replace('\n', " ")
        };
        let (clipped, display_tail) = tail_display_slice(&combined, 34);
        let display_line = if clipped {
            format!("…{display_tail}")
        } else {
            display_tail.to_string()
        };

        // Omit outer drop shadow on tight transparent Wayland roots; nest `12px -> 8px` radii.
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
            // Draggable status + live transcript strip
            .child(
                div()
                    .id("voice-pill-drag")
                    .flex_1()
                    .min_w_0()
                    .h(px(36.0))
                    .pl(px(theme::SPACE_1))
                    .pr(px(theme::SPACE_2))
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
                            .size(px(28.0))
                            .rounded(px(theme::R_CONTROL))
                            .flex_shrink_0()
                            .bg(badge_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(if is_listening {
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .w(px(2.0))
                                            .h(px(bar_l))
                                            .rounded_full()
                                            .bg(rgb(accent)),
                                    )
                                    .child(
                                        div()
                                            .w(px(2.0))
                                            .h(px(bar_m))
                                            .rounded_full()
                                            .bg(rgb(accent)),
                                    )
                                    .child(
                                        div()
                                            .w(px(2.0))
                                            .h(px(bar_r))
                                            .rounded_full()
                                            .bg(rgb(accent)),
                                    )
                                    .into_any_element()
                            } else {
                                svg()
                                    .path(if is_error { "close.svg" } else { "mic.svg" })
                                    .size(px(16.0))
                                    .text_color(rgb(accent))
                                    .into_any_element()
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(theme::SPACE_2))
                            .child(match &snap.phase {
                                VoicePhase::Preparing(msg) => div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.0))
                                    .text_color(rgb(t.text_secondary))
                                    .whitespace_nowrap()
                                    .child(msg.clone())
                                    .into_any_element(),
                                VoicePhase::Error(err) => div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.0))
                                    .text_color(rgb(t.danger))
                                    .whitespace_nowrap()
                                    .child(err.clone())
                                    .into_any_element(),
                                VoicePhase::Finalizing => div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.0))
                                    .text_color(rgb(t.text_secondary))
                                    .whitespace_nowrap()
                                    .child(if display_line.is_empty() {
                                        "正在整理语音…".to_string()
                                    } else {
                                        display_line.clone()
                                    })
                                    .into_any_element(),
                                VoicePhase::Listening => {
                                    if display_line.is_empty() {
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(theme::SPACE_2))
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(rgb(t.text_secondary))
                                                    .whitespace_nowrap()
                                                    .child(format!(
                                                        "正在聆听 · {}",
                                                        snap.lang_label
                                                    )),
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
                                            .into_any_element()
                                    } else {
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(13.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(rgb(if snap.committed.is_empty() {
                                                t.text_secondary
                                            } else {
                                                t.text_primary
                                            }))
                                            .whitespace_nowrap()
                                            .child(display_line)
                                            .into_any_element()
                                    }
                                }
                            }),
                    ),
            )
            .child(div().w(px(1.0)).h(px(16.0)).bg(hairline).flex_shrink_0())
            // Right concentric action cluster (`32px` height, `8px` radius)
            .child(
                div()
                    .h(px(32.0))
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(theme::SPACE_1))
                    .when(is_listening && !is_finalizing, |row| {
                        row.child(
                            div()
                                .id("voice-pill-save")
                                .h(px(32.0))
                                .px(px(theme::SPACE_3))
                                .rounded(px(theme::R_CONTROL))
                                .bg(save_bg)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(theme::SPACE_1))
                                .cursor_pointer()
                                .hover(move |s| s.bg(save_hover))
                                .active(move |s| s.bg(save_active))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.trigger_action(this.default_action, window, cx);
                                }))
                                .child(
                                    svg()
                                        .path(primary_icon)
                                        .size(px(16.0))
                                        .text_color(rgb(save_fg)),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(save_fg))
                                        .whitespace_nowrap()
                                        .child(primary_label),
                                ),
                        )
                        .when(
                            self.default_action != VoiceAction::CopyOnly,
                            |r| {
                                r.child(
                                    div()
                                        .id("voice-pill-copy")
                                        .size(px(32.0))
                                        .rounded(px(theme::R_CONTROL))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(icon_hover))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.trigger_action(VoiceAction::CopyOnly, window, cx);
                                        }))
                                        .child(
                                            svg()
                                                .path("edit-copy.svg")
                                                .size(px(16.0))
                                                .text_color(rgb(t.text_secondary)),
                                        ),
                                )
                            },
                        )
                    })
                    .child(
                        div()
                            .id("voice-pill-cancel")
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
                                this.trigger_action(VoiceAction::Cancel, window, cx);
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
    fn tail_display_slice_keeps_latest_spoken_chars() {
        assert_eq!(tail_display_slice("你好世界", 10), (false, "你好世界"));
        let (clipped, slice) = tail_display_slice("今天下午三点开产品评审会议记得带上原型图", 12);
        assert!(clipped);
        assert_eq!(slice, "记得带上原型图".chars().skip(1).collect::<String>());
    }

    #[test]
    fn voice_bars_stay_calm_and_steady_when_silent() {
        assert_eq!(voice_bar_heights(0.0), (4.0, 6.0, 4.0));
        assert_eq!(voice_bar_heights(0.01), (4.0, 6.0, 4.0));
        let (l, m, r) = voice_bar_heights(0.6);
        assert!(l > 4.0 && m > 6.0 && r > 4.0);
    }
}
