//! Unified OCR & Translation result window matching Studio Hub's symmetrical
//! Source | Translation workbench (editable source, direction bar, error retry,
//! and pure QR code generation).

use crate::assets::SlateAssets;
use crate::clipboard::copy_text_to_clipboard;
use crate::ocr::{self, TranslateDirection, TranslateResult};
use crate::ui::primitives::{
    PillTone, segmented_pill, segmented_trough, studio_card, studio_pill_button,
};
use crate::ui::text_input::{TextEditor, TextEditorEvent};
use crate::ui::theme::StudioTheme;
use anyhow::Result;
use gpui::{
    App, AppContext, Application, Bounds, Context, Entity, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, Render, Window, WindowBackgroundAppearance,
    WindowBounds, WindowKind, WindowOptions, div, prelude::*, px, rgb, size, svg,
};
use std::sync::{Arc, Mutex};

const OCR_WINDOW_WIDTH: f32 = 880.0;
const OCR_WINDOW_HEIGHT: f32 = 540.0;
const OCR_MIN_WIDTH: f32 = 520.0;
const OCR_MIN_HEIGHT: f32 = 440.0;

fn resolve_ocr_window_size(
    screen_size: Option<(f32, f32)>,
    ui_scale: f32,
) -> ((f32, f32), (f32, f32)) {
    let s = ui_scale.clamp(1.0, 1.3);
    let target_w = (OCR_WINDOW_WIDTH * s).round();
    let target_h = (OCR_WINDOW_HEIGHT * s).round();
    let base_min_w = (OCR_MIN_WIDTH * s).round();
    let base_min_h = (OCR_MIN_HEIGHT * s).round();
    let Some((sw, sh)) =
        screen_size.filter(|&(w, h)| w.is_finite() && h.is_finite() && w > 200.0 && h > 200.0)
    else {
        return ((target_w, target_h), (base_min_w, base_min_h));
    };
    let w = target_w.min((sw * 0.90).floor()).max(OCR_MIN_WIDTH.min(sw));
    let h = target_h
        .min((sh * 0.88).floor())
        .max(OCR_MIN_HEIGHT.min(sh));
    ((w, h), (base_min_w.min(w), base_min_h.min(h)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OcrWindowAction {
    PinQr(String),
    PinNote(String),
}

pub fn run_ocr_result_window(lines: Vec<String>) -> Result<Option<OcrWindowAction>> {
    let selected: Arc<Mutex<Option<OcrWindowAction>>> = Arc::new(Mutex::new(None));
    let selected_ref = selected.clone();

    let ui_scale = StudioTheme::detect_with_ui_scale().ui_scale();
    let app = Application::new().with_assets(SlateAssets);
    app.run(move |cx| {
        let screen_size = cx
            .primary_display()
            .or_else(|| cx.displays().into_iter().next())
            .map(|d| {
                let s = d.bounds().size;
                (f32::from(s.width), f32::from(s.height))
            });
        let ((win_w, win_h), (min_w, min_h)) = resolve_ocr_window_size(screen_size, ui_scale);
        let bounds = Bounds::centered(None, size(px(win_w), px(win_h)), cx);
        let action_slot = selected.clone();
        let _ = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(min_w), px(min_h))),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("Slate OCR".into()),
                    ..Default::default()
                }),
                app_id: Some(slate_core::paths::APP_ID_STUDIO.into()),
                window_background: WindowBackgroundAppearance::Opaque,
                window_decorations: Some(crate::ui::window_frame::normal_window_decorations()),
                kind: WindowKind::Normal,
                is_resizable: true,
                focus: true,
                ..Default::default()
            },
            |_, cx| cx.new(|cx| OcrResultView::new(cx, lines, action_slot)),
        );
        cx.activate(true);
    });

    let action = selected_ref.lock().ok().and_then(|mut slot| slot.take());
    Ok(action)
}

#[derive(Clone, PartialEq, Eq)]
enum StatusBadge {
    Ready(String),
    Translating,
    Error(String),
}

struct OcrResultView {
    focus_handle: FocusHandle,
    theme: StudioTheme,
    source_input: Entity<TextEditor>,
    blur_editor_pending: bool,
    direction: TranslateDirection,
    translated: Option<TranslateResult>,
    translate_error: Option<String>,
    translating: bool,
    translator_available: bool,
    status: StatusBadge,
    selected_action: Arc<Mutex<Option<OcrWindowAction>>>,
}

impl Focusable for OcrResultView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl OcrResultView {
    fn new(
        cx: &mut Context<Self>,
        lines: Vec<String>,
        selected_action: Arc<Mutex<Option<OcrWindowAction>>>,
    ) -> Self {
        let theme = StudioTheme::detect_with_ui_scale();
        let ui_scale = theme.ui_scale();
        let text_rgba = hex_rgb_to_rgba_u8(theme.text_primary);
        let full_text = lines.join("\n");
        let status = if full_text.is_empty() {
            StatusBadge::Ready("未识别出文字".to_string())
        } else {
            StatusBadge::Ready("已复制全文".to_string())
        };

        let initial_text = full_text;
        let source_input = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.auto_focus = false;
            ed.fill_container = true;
            ed.min_height = (132.0 * ui_scale).round();
            ed.font_size = 14.5 * ui_scale;
            ed.color = text_rgba;
            ed.reset(&initial_text);
            ed
        });
        cx.subscribe(
            &source_input,
            |this: &mut OcrResultView, _, ev: &TextEditorEvent, cx| match ev {
                TextEditorEvent::Changed => {
                    if this.source_input.read(cx).content.trim().is_empty() {
                        this.translated = None;
                        this.translate_error = None;
                    }
                    cx.notify();
                }
                TextEditorEvent::Commit => this.trigger_translate(cx),
                TextEditorEvent::Cancel => {
                    this.blur_editor_pending = true;
                    cx.notify();
                }
            },
        )
        .detach();

        Self {
            focus_handle: cx.focus_handle(),
            theme,
            source_input,
            blur_editor_pending: false,
            direction: TranslateDirection::Auto,
            translated: None,
            translate_error: None,
            translating: false,
            translator_available: ocr::is_translator_available(),
            status,
            selected_action,
        }
    }

    fn copy_text(&mut self, text: &str, label: &str, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        match copy_text_to_clipboard(text) {
            Ok(()) => self.status = StatusBadge::Ready(label.to_string()),
            Err(err) => self.status = StatusBadge::Error(format!("复制失败: {err}")),
        }
        cx.notify();
    }

    fn clear_source(&mut self, cx: &mut Context<Self>) {
        self.translated = None;
        self.translate_error = None;
        self.status = StatusBadge::Ready("已清空".to_string());
        self.source_input.update(cx, |ed, cx| {
            ed.reset("");
            cx.notify();
        });
        cx.notify();
    }

    fn trigger_translate(&mut self, cx: &mut Context<Self>) {
        if self.translating || !self.translator_available {
            return;
        }
        let source = self.source_input.read(cx).content.trim().to_string();
        if source.is_empty() {
            self.status = StatusBadge::Error("原文为空".to_string());
            cx.notify();
            return;
        }
        let direction = self.direction;
        self.translating = true;
        self.translate_error = None;
        self.status = StatusBadge::Translating;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { ocr::translate_text_with_direction(&source, direction) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.translating = false;
                match result {
                    Ok(res) if !res.text.is_empty() => {
                        view.translated = Some(res);
                        view.translate_error = None;
                        view.status = StatusBadge::Ready("翻译完成".to_string());
                    }
                    Ok(_) => {
                        view.translate_error = Some("译文为空".to_string());
                        view.status = StatusBadge::Error("译文为空".to_string());
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        view.translate_error = Some(msg.clone());
                        view.status = StatusBadge::Error(msg);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn swap_translation_to_source(&mut self, cx: &mut Context<Self>) {
        let Some(res) = self.translated.clone() else {
            return;
        };
        if self.direction != TranslateDirection::Auto {
            self.direction = match res.target_lang {
                "zh" => TranslateDirection::ToEn,
                _ => TranslateDirection::ToZh,
            };
        }
        self.translated = None;
        self.translate_error = None;
        self.status = StatusBadge::Ready("已回填到原文".to_string());
        self.source_input.update(cx, |ed, cx| {
            ed.reset(&res.text);
            cx.notify();
        });
        cx.notify();
    }

    fn finish_with(
        &mut self,
        action: Option<OcrWindowAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Ok(mut slot) = self.selected_action.lock() {
            *slot = action;
        }
        window.remove_window();
        cx.quit();
    }
}

impl Render for OcrResultView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(self.theme.rem_size_px()));
        let editor_focused = self.source_input.read(cx).focus_handle.is_focused(window);
        if self.blur_editor_pending {
            self.blur_editor_pending = false;
            self.focus_handle.focus(window);
        } else if !editor_focused && !self.focus_handle.is_focused(window) {
            self.focus_handle.focus(window);
        }

        let t = &self.theme;
        let source_text = self.source_input.read(cx).content.clone();
        let has_text = !source_text.trim().is_empty();
        let source_lines: Vec<String> = source_text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect();
        let translated = self.translated.clone();
        let translate_error = self.translate_error.clone();
        let translating = self.translating;
        let current_dir = self.direction;
        let translator_available = self.translator_available;
        let translated_lines: Vec<String> = translated
            .as_ref()
            .map(|res| {
                res.text
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        let (badge_text, badge_bg, badge_fg) = match &self.status {
            StatusBadge::Ready(msg) => (msg.clone(), t.success_bg, t.success),
            StatusBadge::Translating => ("翻译中…".to_string(), t.accent_bg, t.accent),
            StatusBadge::Error(err) => (truncate_preview(err, 28), t.danger_bg, t.danger),
        };
        let stack_columns = f32::from(window.viewport_size().width) < 700.0 * t.ui_scale();
        let source_copy = source_text.clone();
        let pin_note_val = source_text.clone();
        let pin_qr_val = source_text;
        let source_editor = self.source_input.clone();

        div()
            .relative()
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(rgb(t.bg_canvas))
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if this
                    .source_input
                    .read(cx)
                    .focus_handle
                    .is_focused(window)
                {
                    return;
                }
                let key = ev.keystroke.key.as_str();
                let ctrl = ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform;
                if key == "escape" || key == "Escape" {
                    this.finish_with(None, window, cx);
                } else if ctrl && matches!(key, "c" | "C") {
                    let full = this.source_input.read(cx).content.clone();
                    this.copy_text(&full, "已复制原文", cx);
                } else if matches!(key, "enter" | "Return") {
                    this.trigger_translate(cx);
                }
            }))
            // Quiet flat titlebar aligned with Studio Hub
            .child(
                div()
                    .h(t.sp(48.0))
                    .w_full()
                    .px(px(20.0))
                    .bg(rgb(t.bg_sidebar))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .cursor_grab()
                    .on_mouse_down(MouseButton::Left, |ev, window, _| {
                        if ev.click_count >= 2 {
                            window.zoom_window();
                        } else {
                            window.start_window_move();
                        }
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                svg()
                                    .path("ocr.svg")
                                    .size(t.sp(19.0))
                                    .text_color(rgb(t.accent)),
                            )
                            .child(
                                div()
                                    .text_size(t.fs(15.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(t.text_primary))
                                    .child(if source_lines.is_empty() {
                                        "识字翻译".to_string()
                                    } else {
                                        format!("识字翻译 · {} 行", source_lines.len())
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            // Keep titlebar buttons from triggering `start_window_move` on mouse-down.
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .child(
                                div()
                                    .px(t.sp(10.0))
                                    .py(t.sp(3.5))
                                    .rounded(px(999.0))
                                    .bg(rgb(badge_bg))
                                    .whitespace_nowrap()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(badge_fg))
                                    .child(badge_text),
                            )
                            .child(titlebar_icon_btn(
                                t,
                                "maximize.svg",
                                t.text_secondary,
                                |_, window, cx| {
                                    cx.stop_propagation();
                                    window.zoom_window();
                                },
                            ))
                            .child(titlebar_icon_btn(
                                t,
                                "close.svg",
                                t.text_primary,
                                cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.finish_with(None, window, cx);
                                }),
                            )),
                    ),
            )
            // Main Body: Unified Control Bar + Symmetrical Source | Translation Workbench
            .child(
                div()
                    .id("ocr-workbench-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(20.0))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    // Unified Translation Control Bar
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                segmented_trough(t).children(
                                    [
                                        TranslateDirection::Auto,
                                        TranslateDirection::ToZh,
                                        TranslateDirection::ToEn,
                                    ]
                                    .into_iter()
                                    .enumerate()
                                    .map(|(i, dir)| {
                                        segmented_pill(
                                            ("ocr-popup-dir", i),
                                            t,
                                            dir.label(),
                                            current_dir == dir,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.direction = dir;
                                                if !this
                                                    .source_input
                                                    .read(cx)
                                                    .content
                                                    .trim()
                                                    .is_empty()
                                                {
                                                    this.trigger_translate(cx);
                                                } else {
                                                    cx.notify();
                                                }
                                            }),
                                        )
                                    }),
                                ),
                            )
                            .when(translator_available, |row| {
                                row.child(
                                    studio_pill_button(
                                        "ocr-popup-translate",
                                        t,
                                        if translating {
                                            "翻译中…"
                                        } else {
                                            "立即翻译"
                                        },
                                        Some("translate.svg"),
                                        PillTone::Primary,
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.trigger_translate(cx);
                                        }),
                                    )
                                    .h(t.sp(32.0))
                                    .px(t.sp(14.0)),
                                )
                            }),
                    )
                    // Paired Input (Source) | Output (Translation) Cards
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .when(stack_columns, |d| d.flex_col())
                            .when(!stack_columns, |d| d.flex_row())
                            .gap(px(16.0))
                            // Left Card: Source
                            .child(
                                studio_card(t)
                                    .p(px(18.0))
                                    .gap(px(12.0))
                                    .when(!stack_columns, |d| d.flex_1().min_w_0())
                                    .when(stack_columns, |d| d.w_full())
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .child(
                                                        svg()
                                                            .path("ocr.svg")
                                                            .size(t.sp(16.0))
                                                            .text_color(rgb(t.text_secondary)),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                                            .text_color(rgb(t.text_primary))
                                                            .child(if source_lines.len() > 1 {
                                                                format!(
                                                                    "原文 · {} 行",
                                                                    source_lines.len()
                                                                )
                                                            } else {
                                                                "原文".to_string()
                                                            }),
                                                    ),
                                            )
                                            .when(has_text, |bar| {
                                                bar.child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(6.0))
                                                        .child(compact_pill_btn(
                                                            t,
                                                            "复制原文",
                                                            false,
                                                            cx.listener(move |this, _, _, cx| {
                                                                cx.stop_propagation();
                                                                this.copy_text(
                                                                    &source_copy,
                                                                    "已复制原文",
                                                                    cx,
                                                                );
                                                            }),
                                                        ))
                                                        .child(compact_pill_btn(
                                                            t,
                                                            "清空",
                                                            false,
                                                            cx.listener(|this, _, _, cx| {
                                                                cx.stop_propagation();
                                                                this.clear_source(cx);
                                                            }),
                                                        )),
                                                )
                                            }),
                                    )
                                    .child({
                                        let ed_click = source_editor.clone();
                                        div()
                                            .id("ocr-popup-source-scroll")
                                            .relative()
                                            .w_full()
                                            .min_h(t.sp(156.0))
                                            .max_h(t.sp(280.0))
                                            .overflow_y_scroll()
                                            .px(px(12.0))
                                            .py(px(10.0))
                                            .rounded(px(8.0))
                                            .bg(t.ctl_fill())
                                            .border_1()
                                            .border_color(if editor_focused {
                                                rgb(t.accent).into()
                                            } else {
                                                t.hairline()
                                            })
                                            .cursor_text()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                move |_, window, cx| {
                                                    ed_click.update(cx, |state, cx| {
                                                        state.focus_handle.focus(window);
                                                        cx.notify();
                                                    });
                                                    window.prevent_default();
                                                    cx.stop_propagation();
                                                },
                                            )
                                            .when(!has_text, |d| {
                                                d.child(
                                                    div()
                                                        .absolute()
                                                        .top(px(10.0))
                                                        .left(px(12.0))
                                                        .right(px(12.0))
                                                        .text_sm()
                                                        .text_color(rgb(t.text_muted))
                                                        .child("选区内未识别到文字，也可手动输入后按 Enter 翻译"),
                                                )
                                            })
                                            .child(div().w_full().min_w_0().child(source_editor))
                                    }),
                            )
                            // Right Card: Symmetrical Translation Output
                            .child(
                                studio_card(t)
                                    .p(px(18.0))
                                    .gap(px(12.0))
                                    .when(!stack_columns, |d| d.flex_1().min_w_0())
                                    .when(stack_columns, |d| d.w_full())
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .child(
                                                        svg()
                                                            .path("translate.svg")
                                                            .size(t.sp(16.0))
                                                            .text_color(rgb(
                                                                if translated.is_some() {
                                                                    t.accent
                                                                } else {
                                                                    t.text_secondary
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                                            .text_color(rgb(
                                                                if translated.is_some() {
                                                                    t.accent
                                                                } else {
                                                                    t.text_primary
                                                                },
                                                            ))
                                                            .child(
                                                                translated
                                                                    .as_ref()
                                                                    .map(TranslateResult::badge_label)
                                                                    .unwrap_or_else(|| {
                                                                        "译文".to_string()
                                                                    }),
                                                            ),
                                                    ),
                                            )
                                            .when_some(translated.clone(), |bar, res| {
                                                let copy_val = res.text.clone();
                                                bar.child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(6.0))
                                                        .child(compact_pill_btn(
                                                            t,
                                                            "回填原文",
                                                            false,
                                                            cx.listener(|this, _, _, cx| {
                                                                cx.stop_propagation();
                                                                this.swap_translation_to_source(cx);
                                                            }),
                                                        ))
                                                        .child(compact_pill_btn(
                                                            t,
                                                            "复制译文",
                                                            true,
                                                            cx.listener(move |this, _, _, cx| {
                                                                cx.stop_propagation();
                                                                this.copy_text(
                                                                    &copy_val,
                                                                    "已复制译文",
                                                                    cx,
                                                                );
                                                            }),
                                                        )),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .id("ocr-popup-translated-scroll")
                                            .w_full()
                                            .min_h(t.sp(156.0))
                                            .max_h(t.sp(280.0))
                                            .overflow_y_scroll()
                                            .px(px(12.0))
                                            .py(px(10.0))
                                            .rounded(px(8.0))
                                            .bg(if translated.is_some() {
                                                rgb(t.accent_bg).into()
                                            } else {
                                                t.ctl_fill()
                                            })
                                            .border_1()
                                            .border_color(if translate_error.is_some() {
                                                rgb(t.danger_border).into()
                                            } else if translated.is_some() {
                                                rgb(t.accent_border).into()
                                            } else {
                                                t.hairline()
                                            })
                                            .child(if translating {
                                                div()
                                                    .text_sm()
                                                    .text_color(rgb(t.accent))
                                                    .child("正在翻译…")
                                                    .into_any_element()
                                            } else if let Some(err) = translate_error {
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(10.0))
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .text_color(rgb(t.danger))
                                                            .child(format!("翻译失败：{err}")),
                                                    )
                                                    .child(div().flex().child(compact_pill_btn(
                                                        t,
                                                        "重试",
                                                        false,
                                                        cx.listener(|this, _, _, cx| {
                                                            cx.stop_propagation();
                                                            this.trigger_translate(cx);
                                                        }),
                                                    )))
                                                    .into_any_element()
                                            } else if translated.is_some() {
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(4.0))
                                                    .children(translated_lines.iter().map(|line| {
                                                        div()
                                                            .text_size(t.fs(14.5))
                                                            .text_color(rgb(t.text_primary))
                                                            .child(line.clone())
                                                    }))
                                                    .into_any_element()
                                            } else if !translator_available {
                                                div()
                                                    .text_sm()
                                                    .text_color(rgb(t.text_muted))
                                                    .child("未检测到 curl，无法发起在线翻译")
                                                    .into_any_element()
                                            } else {
                                                div()
                                                    .text_sm()
                                                    .text_color(rgb(t.text_muted))
                                                    .child(
                                                        "点击「立即翻译」、按 Enter 或切换目标语言即可在此显示译文",
                                                    )
                                                    .into_any_element()
                                            }),
                                    ),
                            ),
                    ),
            )
            // Quiet Footer Actions
            .child(
                div()
                    .w_full()
                    .px(px(20.0))
                    .py(px(11.0))
                    .bg(rgb(t.bg_sidebar))
                    .border_t_1()
                    .border_color(t.hairline())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .when(has_text, |row| {
                                row.child(
                                    studio_pill_button(
                                        "ocr-pin-note",
                                        t,
                                        "钉为便贴",
                                        Some("sticky.svg"),
                                        PillTone::Primary,
                                        cx.listener(move |this, _, window, cx| {
                                            this.finish_with(
                                                Some(OcrWindowAction::PinNote(
                                                    pin_note_val.clone(),
                                                )),
                                                window,
                                                cx,
                                            );
                                        }),
                                    )
                                    .h(t.sp(32.0)),
                                )
                                .child(
                                    studio_pill_button(
                                        "ocr-pin-qr",
                                        t,
                                        "生成二维码",
                                        Some("qr-code.svg"),
                                        PillTone::Secondary,
                                        cx.listener(move |this, _, window, cx| {
                                            this.finish_with(
                                                Some(OcrWindowAction::PinQr(pin_qr_val.clone())),
                                                window,
                                                cx,
                                            );
                                        }),
                                    )
                                    .h(t.sp(32.0)),
                                )
                            }),
                    )
                    .child(
                        studio_pill_button(
                            "ocr-close",
                            t,
                            "关闭",
                            None,
                            PillTone::Secondary,
                            cx.listener(|this, _, window, cx| {
                                this.finish_with(None, window, cx);
                            }),
                        )
                        .h(t.sp(32.0)),
                    ),
            )
            .child(crate::ui::window_frame::resize_handles())
    }
}

fn hex_rgb_to_rgba_u8(hex: u32) -> [u8; 4] {
    [
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
        255,
    ]
}

fn truncate_preview(line: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in line.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn titlebar_icon_btn(
    t: &StudioTheme,
    icon: &'static str,
    color_hex: u32,
    handler: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let active_bg = t.ctl_active();
    div()
        .id(gpui::SharedString::from(format!("ocr-titlebar-{icon}")))
        .size(t.sp(28.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .on_click(handler)
        .child(svg().path(icon).size(t.sp(16.0)).text_color(rgb(color_hex)))
}

fn compact_pill_btn(
    t: &StudioTheme,
    label: &'static str,
    primary: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> gpui::Div {
    let base = div()
        .h(t.sp(30.0))
        .px(t.sp(12.0))
        .rounded(px(8.0))
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .text_size(t.fs(12.5))
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor_pointer();
    let styled = if primary {
        let hover_bg = t.primary_pill_hover_bg();
        base.bg(t.primary_pill_bg())
            .shadow(t.accent_cta_shadows())
            .text_color(rgb(t.accent_fg))
            .hover(move |s| s.bg(hover_bg))
    } else {
        let hover_bg = t.ctl_hover();
        base.bg(t.ctl_fill())
            .border_1()
            .border_color(t.hairline())
            .text_color(rgb(t.text_primary))
            .hover(move |s| s.bg(hover_bg))
    };
    styled
        .on_mouse_down(MouseButton::Left, handler)
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_ocr_window_size_scales_and_clamps_small_displays() {
        assert_eq!(
            resolve_ocr_window_size(Some((2048.0, 1280.0)), 1.24),
            ((1091.0, 670.0), (645.0, 546.0))
        );
        assert_eq!(
            resolve_ocr_window_size(Some((1024.0, 600.0)), 1.24),
            ((921.0, 528.0), (645.0, 528.0))
        );
        assert_eq!(
            resolve_ocr_window_size(None, 1.0),
            ((880.0, 540.0), (520.0, 440.0))
        );
    }
}
