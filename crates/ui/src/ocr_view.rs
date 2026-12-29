//! Unified OCR & Translation workbench primitives + standalone result window.
//! Shared between standalone `slate ocr --window` and Hub's OCR workspace so both
//! keep identical 4px rhythm, neutral surfaces, release-click controls, and copy.

use crate::assets::SlateAssets;
use crate::clipboard::{
    copy_text_to_clipboard, read_image_from_clipboard, read_text_from_clipboard,
};
use crate::ocr::{self, OcrModelPreset, OcrPreferences, TranslateDirection, TranslateResult};
use crate::ui::primitives::{
    ButtonSize, ButtonVariant, mono_text, segmented_item, segmented_trough, status_dot,
    studio_button, studio_card, studio_icon_button,
};
use crate::ui::text_input::{TextEditor, TextEditorEvent};
use crate::ui::theme::{self, StudioTheme};
use anyhow::Result;
use gpui::{
    AnyElement, App, AppContext, Application, Bounds, ClickEvent, Context, Div, Entity,
    FocusHandle, Focusable, IntoElement, KeyDownEvent, MouseButton, Render, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind, WindowOptions, div,
    prelude::*, px, rgb, size, svg,
};
use std::sync::{Arc, Mutex};

const OCR_WINDOW_WIDTH: f32 = 880.0;
const OCR_WINDOW_HEIGHT: f32 = 640.0;
const OCR_MIN_WIDTH: f32 = 520.0;
const OCR_MIN_HEIGHT: f32 = 460.0;

pub type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Configuration for the shared top OCR source strip (`框选屏幕`, `导入剪贴板`, `本地图片`, model status).
pub struct OcrActionStripProps<'a> {
    pub id_prefix: &'static str,
    pub capture_screen: Option<ClickHandler>,
    pub import_clipboard: Option<ClickHandler>,
    pub pick_file: Option<ClickHandler>,
    pub model_label: &'a str,
    pub model_ready: bool,
    pub on_open_models: Option<ClickHandler>,
}

/// Crisp top action strip replacing heavy 3-card hero grids across standalone OCR and Hub.
pub fn ocr_action_strip(t: &StudioTheme, props: OcrActionStripProps<'_>) -> Div {
    let has_capture = props.capture_screen.is_some();
    let clip_variant = if has_capture {
        ButtonVariant::Secondary
    } else {
        ButtonVariant::Primary
    };
    let status_color = if props.model_ready {
        t.success
    } else {
        t.warning()
    };
    let model_text = if props.model_ready {
        format!("{} · 已就绪", props.model_label)
    } else {
        format!("{} · 未下载", props.model_label)
    };

    let model_el: AnyElement = if let Some(on_open) = props.on_open_models {
        let hover_bg = t.ctl_hover();
        let active_bg = t.ctl_active();
        let hover_fg = t.text_primary;
        let focus_ring = t.focus_ring();
        div()
            .id((props.id_prefix, 90usize))
            .h(t.sp(28.0))
            .px(t.sp(8.0))
            .rounded(px(theme::R_CONTROL))
            .border_1()
            .border_color(gpui::rgba(0x00000000))
            .flex()
            .items_center()
            .gap(px(theme::SPACE_2))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg).text_color(rgb(hover_fg)))
            .active(move |s| s.bg(active_bg))
            .focus(move |s| s.border_color(focus_ring))
            .on_click(move |ev, window, cx| on_open(ev, window, cx))
            .child(status_dot(status_color, 6.0))
            .child(
                div()
                    .whitespace_nowrap()
                    .text_size(t.fs(12.0))
                    .text_color(rgb(t.text_muted))
                    .child(model_text),
            )
            .into_any_element()
    } else {
        div()
            .h(t.sp(28.0))
            .px(t.sp(4.0))
            .flex()
            .items_center()
            .gap(px(theme::SPACE_2))
            .child(status_dot(status_color, 6.0))
            .child(
                div()
                    .whitespace_nowrap()
                    .text_size(t.fs(12.0))
                    .text_color(rgb(t.text_muted))
                    .child(model_text),
            )
            .into_any_element()
    };

    div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(theme::SPACE_3))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(theme::SPACE_2))
                .when_some(props.capture_screen, |row, handler| {
                    row.child(studio_button(
                        (props.id_prefix, 1usize),
                        t,
                        "框选屏幕",
                        Some("ocr.svg"),
                        None,
                        ButtonVariant::Primary,
                        ButtonSize::Md,
                        move |ev, window, cx| handler(ev, window, cx),
                    ))
                })
                .when_some(props.import_clipboard, |row, handler| {
                    row.child(studio_button(
                        (props.id_prefix, 2usize),
                        t,
                        "导入剪贴板",
                        Some("paste.svg"),
                        None,
                        clip_variant,
                        ButtonSize::Md,
                        move |ev, window, cx| handler(ev, window, cx),
                    ))
                })
                .when_some(props.pick_file, |row, handler| {
                    row.child(studio_button(
                        (props.id_prefix, 3usize),
                        t,
                        "本地图片",
                        Some("folder-open.svg"),
                        None,
                        ButtonVariant::Secondary,
                        ButtonSize::Md,
                        move |ev, window, cx| handler(ev, window, cx),
                    ))
                }),
        )
        .child(model_el)
}

/// Shared direction selector + Translate trigger row bridging Source and Translation panes.
#[allow(clippy::too_many_arguments)]
pub fn ocr_translate_bar(
    id_prefix: &'static str,
    t: &StudioTheme,
    direction: TranslateDirection,
    translating: bool,
    translator_available: bool,
    source_meta: Option<String>,
    mut on_select_dir: impl FnMut(TranslateDirection) -> ClickHandler,
    on_translate: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(theme::SPACE_3))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(theme::SPACE_3))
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
                            let handler = on_select_dir(dir);
                            segmented_item(
                                (id_prefix, i),
                                t,
                                dir.label(),
                                direction == dir,
                                move |ev, window, cx| handler(ev, window, cx),
                            )
                        }),
                    ),
                )
                .when_some(source_meta, |row, label| {
                    row.child(
                        div()
                            .text_size(t.fs(12.0))
                            .text_color(rgb(t.text_muted))
                            .child(label),
                    )
                }),
        )
        .when(translator_available, |row| {
            row.child(studio_button(
                (id_prefix, 99usize),
                t,
                if translating {
                    "翻译中…"
                } else {
                    "翻译"
                },
                Some("translate.svg"),
                None,
                ButtonVariant::Primary,
                ButtonSize::Md,
                on_translate,
            ))
        })
}

/// Responsive dual-pane container (`16px` gutter, expands vertically to fill available height).
pub fn ocr_dual_pane(stack_columns: bool, left: impl IntoElement, right: impl IntoElement) -> Div {
    div()
        .w_full()
        .flex_1()
        .min_h_0()
        .flex()
        .when(stack_columns, |d| d.flex_col())
        .when(!stack_columns, |d| d.flex_row())
        .gap(px(theme::SPACE_4))
        .child(left)
        .child(right)
}

/// Calm neutral editable OCR source pane (`12px` card, `16px` padding, `8px` input well).
#[allow(clippy::too_many_arguments)]
pub fn ocr_source_pane(
    t: &StudioTheme,
    scroll_id: &'static str,
    source_editor: Entity<TextEditor>,
    editor_focused: bool,
    line_count: usize,
    has_text: bool,
    placeholder: &'static str,
    header_actions: Vec<AnyElement>,
) -> Div {
    let ed_click = source_editor.clone();
    studio_card(t)
        .flex_1()
        .min_h(t.sp(380.0))
        .p(px(theme::SPACE_4))
        .gap(px(theme::SPACE_3))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(theme::SPACE_2))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(theme::SPACE_2))
                        .child(
                            svg()
                                .path("ocr.svg")
                                .size(t.sp(16.0))
                                .text_color(rgb(t.text_secondary)),
                        )
                        .child(
                            div()
                                .text_size(t.fs(13.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(rgb(t.text_primary))
                                .child("原文"),
                        )
                        .when(line_count > 0, |row| {
                            row.child(
                                mono_text(t)
                                    .text_size(t.fs(12.0))
                                    .text_color(rgb(t.text_muted))
                                    .child(format!("{line_count} 行")),
                            )
                        }),
                )
                .when(!header_actions.is_empty(), |bar| {
                    bar.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(theme::SPACE_1))
                            .children(header_actions),
                    )
                }),
        )
        .child(
            div()
                .id(scroll_id)
                .relative()
                .w_full()
                .flex_1()
                .min_h(t.sp(316.0))
                .overflow_y_scroll()
                .p(px(theme::SPACE_3))
                .rounded(px(theme::R_CONTROL))
                .bg(t.ctl_fill())
                .border_1()
                .border_color(if editor_focused {
                    t.focus_ring()
                } else {
                    t.border_subtle()
                })
                .cursor_text()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    ed_click.update(cx, |state, cx| {
                        state.focus_handle.focus(window);
                        cx.notify();
                    });
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .when(!has_text, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(theme::SPACE_3))
                            .left(px(theme::SPACE_3))
                            .right(px(theme::SPACE_3))
                            .text_size(t.fs(13.0))
                            .text_color(rgb(t.text_muted))
                            .child(placeholder),
                    )
                })
                .child(div().w_full().min_w_0().child(source_editor)),
        )
}

/// Calm neutral translation output pane (zero accent-colored background flood).
#[allow(clippy::too_many_arguments)]
pub fn ocr_translation_pane(
    t: &StudioTheme,
    scroll_id: &'static str,
    retry_id: &'static str,
    translated: Option<&TranslateResult>,
    translate_error: Option<&str>,
    translating: bool,
    translator_available: bool,
    header_actions: Vec<AnyElement>,
    on_retry: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let translated_lines: Vec<String> = translated
        .map(|res| {
            res.text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let badge_meta = translated.map(TranslateResult::badge_label);

    studio_card(t)
        .flex_1()
        .min_h(t.sp(380.0))
        .p(px(theme::SPACE_4))
        .gap(px(theme::SPACE_3))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(theme::SPACE_2))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(theme::SPACE_2))
                        .child(
                            svg()
                                .path("translate.svg")
                                .size(t.sp(16.0))
                                .text_color(rgb(t.text_secondary)),
                        )
                        .child(
                            div()
                                .text_size(t.fs(13.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(rgb(t.text_primary))
                                .child("译文"),
                        )
                        .when_some(badge_meta, |row, meta| {
                            row.child(
                                mono_text(t)
                                    .text_size(t.fs(12.0))
                                    .text_color(rgb(t.text_muted))
                                    .child(meta),
                            )
                        }),
                )
                .when(!header_actions.is_empty(), |bar| {
                    bar.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(theme::SPACE_1))
                            .children(header_actions),
                    )
                }),
        )
        .child(
            div()
                .id(scroll_id)
                .w_full()
                .flex_1()
                .min_h(t.sp(316.0))
                .overflow_y_scroll()
                .p(px(theme::SPACE_3))
                .rounded(px(theme::R_CONTROL))
                .bg(t.ctl_fill())
                .border_1()
                .border_color(if translate_error.is_some() {
                    rgb(t.danger_border).into()
                } else {
                    t.border_subtle()
                })
                .child(if translating {
                    div()
                        .text_size(t.fs(13.0))
                        .text_color(rgb(t.text_muted))
                        .child("正在翻译…")
                        .into_any_element()
                } else if let Some(err) = translate_error {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(theme::SPACE_3))
                        .child(
                            div()
                                .text_size(t.fs(13.0))
                                .text_color(rgb(t.danger))
                                .child(format!("翻译失败：{err}")),
                        )
                        .child(div().flex().child(studio_button(
                            retry_id,
                            t,
                            "重试",
                            None,
                            None,
                            ButtonVariant::Secondary,
                            ButtonSize::Sm,
                            on_retry,
                        )))
                        .into_any_element()
                } else if translated.is_some() {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(theme::SPACE_1))
                        .children(translated_lines.into_iter().map(|line| {
                            div()
                                .text_size(t.fs(14.0))
                                .text_color(rgb(t.text_primary))
                                .child(line)
                        }))
                        .into_any_element()
                } else if !translator_available {
                    div()
                        .text_size(t.fs(13.0))
                        .text_color(rgb(t.text_muted))
                        .child("未检测到 curl，无法在线翻译")
                        .into_any_element()
                } else {
                    div()
                        .text_size(t.fs(13.0))
                        .text_color(rgb(t.text_muted))
                        .child("译文将显示在此")
                        .into_any_element()
                }),
        )
}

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
                    title: Some("Slate 识字翻译".into()),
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
enum StatusState {
    Ready(String),
    Busy(String),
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
    recognizing: bool,
    translator_available: bool,
    active_model: OcrModelPreset,
    model_ready: bool,
    status: StatusState,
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
        let full_text = lines.join("\n");
        let status = if full_text.is_empty() {
            StatusState::Ready("未识别出文字".to_string())
        } else {
            StatusState::Ready("已复制全文".to_string())
        };
        let active_model = OcrModelPreset::ALL
            .iter()
            .copied()
            .find(|&p| ocr::is_preset_installed(p))
            .unwrap_or_else(|| OcrPreferences::default().primary_preset());
        let model_ready = ocr::is_preset_installed(active_model);

        let initial_text = full_text;
        let theme_for_ed = theme.clone();
        let source_input = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.auto_focus = false;
            ed.fill_container = true;
            ed.min_height = (280.0 * ui_scale).round();
            ed.font_size = 14.0 * ui_scale;
            ed.apply_theme(&theme_for_ed);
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
            recognizing: false,
            translator_available: ocr::is_translator_available(),
            active_model,
            model_ready,
            status,
            selected_action,
        }
    }

    fn copy_text(&mut self, text: &str, label: &str, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        match copy_text_to_clipboard(text) {
            Ok(()) => self.status = StatusState::Ready(label.to_string()),
            Err(err) => self.status = StatusState::Error(format!("复制失败: {err}")),
        }
        cx.notify();
    }

    fn clear_source(&mut self, cx: &mut Context<Self>) {
        self.translated = None;
        self.translate_error = None;
        self.status = StatusState::Ready("已清空".to_string());
        self.source_input.update(cx, |ed, cx| {
            ed.reset("");
            cx.notify();
        });
        cx.notify();
    }

    fn import_from_clipboard(&mut self, cx: &mut Context<Self>) {
        if self.recognizing {
            return;
        }
        if let Some(bytes) = read_image_from_clipboard() {
            self.recognizing = true;
            self.translated = None;
            self.translate_error = None;
            self.status = StatusState::Busy("提字中…".to_string());
            cx.notify();
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        let rgba = image::load_from_memory(&bytes)?.to_rgba8();
                        ocr::recognize_image(&rgba)
                    })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.recognizing = false;
                    match result {
                        Ok(lines) if lines.is_empty() => {
                            view.status = StatusState::Ready("剪贴板图片未检测到文字".to_string());
                        }
                        Ok(lines) => {
                            let joined = lines.join("\n");
                            let _ = copy_text_to_clipboard(&joined);
                            view.source_input.update(cx, |ed, cx| {
                                ed.reset(&joined);
                                cx.notify();
                            });
                            view.status = StatusState::Ready("已提字并复制".to_string());
                        }
                        Err(err) => {
                            view.status = StatusState::Error(format!("提字失败: {err}"));
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        if let Some(text) = read_text_from_clipboard() {
            let trimmed = text.trim().to_string();
            if !trimmed.is_empty() {
                self.translated = None;
                self.translate_error = None;
                self.source_input.update(cx, |ed, cx| {
                    ed.reset(&trimmed);
                    cx.notify();
                });
                self.status = StatusState::Ready("已载入剪贴板文本".to_string());
                cx.notify();
                return;
            }
        }
        self.status = StatusState::Error("剪贴板中没有图片或文本".to_string());
        cx.notify();
    }

    fn trigger_translate(&mut self, cx: &mut Context<Self>) {
        if self.translating || !self.translator_available {
            return;
        }
        let source = self.source_input.read(cx).content.trim().to_string();
        if source.is_empty() {
            self.status = StatusState::Error("原文为空".to_string());
            cx.notify();
            return;
        }
        let direction = self.direction;
        self.translating = true;
        self.translate_error = None;
        self.status = StatusState::Busy("翻译中…".to_string());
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
                        view.status = StatusState::Ready("翻译完成".to_string());
                    }
                    Ok(_) => {
                        view.translate_error = Some("译文为空".to_string());
                        view.status = StatusState::Error("译文为空".to_string());
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        view.translate_error = Some(msg.clone());
                        view.status = StatusState::Error(msg);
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
        self.status = StatusState::Ready("已回填到原文".to_string());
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
        let line_count = source_text.lines().filter(|l| !l.trim().is_empty()).count();
        let translated = self.translated.clone();
        let translate_error = self.translate_error.clone();
        let translating = self.translating;
        let current_dir = self.direction;
        let translator_available = self.translator_available;

        let (status_text, status_color) = match &self.status {
            StatusState::Ready(msg) => (msg.clone(), t.success),
            StatusState::Busy(msg) => (msg.clone(), t.accent),
            StatusState::Error(err) => (truncate_preview(err, 28), t.danger),
        };
        let stack_columns = f32::from(window.viewport_size().width) < 700.0 * t.ui_scale();
        let source_copy = source_text.clone();
        let pin_note_val = source_text.clone();
        let pin_qr_val = source_text;
        let source_editor = self.source_input.clone();

        let source_actions: Vec<AnyElement> = if has_text {
            vec![
                studio_button(
                    "ocr-copy-source",
                    t,
                    "复制",
                    None,
                    None,
                    ButtonVariant::Ghost,
                    ButtonSize::Sm,
                    cx.listener(move |this, _, _, cx| {
                        this.copy_text(&source_copy, "已复制原文", cx);
                    }),
                )
                .into_any_element(),
                studio_button(
                    "ocr-clear-source",
                    t,
                    "清空",
                    None,
                    None,
                    ButtonVariant::Ghost,
                    ButtonSize::Sm,
                    cx.listener(|this, _, _, cx| {
                        this.clear_source(cx);
                    }),
                )
                .into_any_element(),
            ]
        } else {
            Vec::new()
        };

        let trans_actions: Vec<AnyElement> = if let Some(res) = translated.as_ref() {
            let copy_val = res.text.clone();
            vec![
                studio_button(
                    "ocr-swap-source",
                    t,
                    "回填原文",
                    None,
                    None,
                    ButtonVariant::Ghost,
                    ButtonSize::Sm,
                    cx.listener(|this, _, _, cx| {
                        this.swap_translation_to_source(cx);
                    }),
                )
                .into_any_element(),
                studio_button(
                    "ocr-copy-trans",
                    t,
                    "复制译文",
                    None,
                    None,
                    ButtonVariant::Secondary,
                    ButtonSize::Sm,
                    cx.listener(move |this, _, _, cx| {
                        this.copy_text(&copy_val, "已复制译文", cx);
                    }),
                )
                .into_any_element(),
            ]
        } else {
            Vec::new()
        };

        let left_pane = ocr_source_pane(
            t,
            "ocr-popup-source-scroll",
            source_editor,
            editor_focused,
            line_count,
            has_text,
            "输入或粘贴原文",
            source_actions,
        )
        .when(!stack_columns, |d| d.flex_1().min_w_0())
        .when(stack_columns, |d| d.w_full());

        let right_pane = ocr_translation_pane(
            t,
            "ocr-popup-translated-scroll",
            "ocr-popup-retry",
            translated.as_ref(),
            translate_error.as_deref(),
            translating,
            translator_available,
            trans_actions,
            cx.listener(|this, _, _, cx| {
                this.trigger_translate(cx);
            }),
        )
        .when(!stack_columns, |d| d.flex_1().min_w_0())
        .when(stack_columns, |d| d.w_full());

        let action_strip = ocr_action_strip(
            t,
            OcrActionStripProps {
                id_prefix: "ocr-popup-strip",
                capture_screen: None,
                import_clipboard: Some(Box::new(cx.listener(|this, _, _, cx| {
                    this.import_from_clipboard(cx);
                }))),
                pick_file: None,
                model_label: self.active_model.label(),
                model_ready: self.model_ready,
                on_open_models: None,
            },
        );

        let translate_bar = ocr_translate_bar(
            "ocr-popup-dir",
            t,
            current_dir,
            translating,
            translator_available,
            None,
            |dir| {
                Box::new(cx.listener(move |this, _, _, cx| {
                    this.direction = dir;
                    if !this.source_input.read(cx).content.trim().is_empty() {
                        this.trigger_translate(cx);
                    } else {
                        cx.notify();
                    }
                }))
            },
            cx.listener(|this, _, _, cx| {
                this.trigger_translate(cx);
            }),
        );

        div()
            .relative()
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(rgb(t.bg_canvas))
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if this.source_input.read(cx).focus_handle.is_focused(window) {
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
            // Quiet flat 48px titlebar aligned with Hub
            .child(
                div()
                    .h(t.sp(48.0))
                    .w_full()
                    .px(px(theme::SPACE_6))
                    .bg(rgb(t.bg_sidebar))
                    .border_b_1()
                    .border_color(t.border_subtle())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(theme::SPACE_3))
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
                            .gap(px(theme::SPACE_2))
                            .child(
                                svg()
                                    .path("ocr.svg")
                                    .size(t.sp(16.0))
                                    .text_color(rgb(t.text_secondary)),
                            )
                            .child(
                                div()
                                    .text_size(t.fs(14.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(t.text_primary))
                                    .child("识字翻译"),
                            )
                            .when(line_count > 0, |row| {
                                row.child(
                                    mono_text(t)
                                        .text_size(t.fs(12.0))
                                        .text_color(rgb(t.text_muted))
                                        .child(format!("{line_count} 行")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(theme::SPACE_2))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(theme::SPACE_2))
                                    .px(px(theme::SPACE_2))
                                    .child(status_dot(status_color, 6.0))
                                    .child(
                                        div()
                                            .whitespace_nowrap()
                                            .text_size(t.fs(12.0))
                                            .text_color(rgb(t.text_secondary))
                                            .child(status_text),
                                    ),
                            )
                            .child(studio_icon_button(
                                "ocr-titlebar-maximize",
                                t,
                                "maximize.svg",
                                ButtonVariant::Ghost,
                                ButtonSize::Sm,
                                |_, window, cx| {
                                    cx.stop_propagation();
                                    window.zoom_window();
                                },
                            ))
                            .child(studio_icon_button(
                                "ocr-titlebar-close",
                                t,
                                "close.svg",
                                ButtonVariant::Ghost,
                                ButtonSize::Sm,
                                cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.finish_with(None, window, cx);
                                }),
                            )),
                    ),
            )
            // Main Body: Source Strip + Direction Bar + Full-Height Neutral Dual-Pane Workbench
            .child(
                div()
                    .id("ocr-workbench-scroll")
                    .flex_1()
                    .min_h_0()
                    .when(stack_columns, |d| d.overflow_y_scroll())
                    .p(px(theme::SPACE_6))
                    .flex()
                    .flex_col()
                    .gap(px(theme::SPACE_4))
                    .child(action_strip)
                    .child(translate_bar)
                    .child(ocr_dual_pane(stack_columns, left_pane, right_pane)),
            )
            // Quiet Footer Actions
            .child(
                div()
                    .w_full()
                    .px(px(theme::SPACE_6))
                    .py(px(theme::SPACE_3))
                    .bg(rgb(t.bg_sidebar))
                    .border_t_1()
                    .border_color(t.border_subtle())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(theme::SPACE_2))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(theme::SPACE_2))
                            .when(has_text, |row| {
                                row.child(studio_button(
                                    "ocr-pin-note",
                                    t,
                                    "存入便贴",
                                    Some("sticky.svg"),
                                    None,
                                    ButtonVariant::Primary,
                                    ButtonSize::Md,
                                    cx.listener(move |this, _, window, cx| {
                                        this.finish_with(
                                            Some(OcrWindowAction::PinNote(pin_note_val.clone())),
                                            window,
                                            cx,
                                        );
                                    }),
                                ))
                                .child(studio_button(
                                    "ocr-pin-qr",
                                    t,
                                    "生成二维码",
                                    Some("qr-code.svg"),
                                    None,
                                    ButtonVariant::Secondary,
                                    ButtonSize::Md,
                                    cx.listener(move |this, _, window, cx| {
                                        this.finish_with(
                                            Some(OcrWindowAction::PinQr(pin_qr_val.clone())),
                                            window,
                                            cx,
                                        );
                                    }),
                                ))
                            }),
                    )
                    .child(studio_button(
                        "ocr-close",
                        t,
                        "关闭",
                        None,
                        None,
                        ButtonVariant::Secondary,
                        ButtonSize::Md,
                        cx.listener(|this, _, window, cx| {
                            this.finish_with(None, window, cx);
                        }),
                    )),
            )
            .when(
                matches!(
                    crate::ui::window_frame::normal_window_decorations(),
                    WindowDecorations::Client
                ),
                |d| d.child(crate::ui::window_frame::resize_handles()),
            )
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_ocr_window_size_scales_and_clamps_small_displays() {
        assert_eq!(
            resolve_ocr_window_size(Some((2048.0, 1280.0)), 1.24),
            ((1091.0, 794.0), (645.0, 570.0))
        );
        assert_eq!(
            resolve_ocr_window_size(Some((1024.0, 600.0)), 1.24),
            ((921.0, 528.0), (645.0, 528.0))
        );
        assert_eq!(
            resolve_ocr_window_size(None, 1.0),
            ((880.0, 640.0), (520.0, 460.0))
        );
    }
}
