//! Floating interactive Text & Table Sticky Note window (`StickyNoteView`).
//!
//! Designed in Hyshot's Song-porcelain & Xuan-paper aesthetic:
//! - Tabular text (Excel/WPS TSV, Markdown tables, CSV) renders as a calm, scannable grid
//!   where clicking any cell copies it immediately, clicking row numbers copies the row (TSV),
//!   clicking column letters (`A`, `B`, ...) copies the column, and double-clicking edits a cell.
//! - Plain text offers both distraction-free editing/substring selection (`编辑`) and
//!   Raycast-style 1-click line cards (`逐行`), plus live `Ctrl+F` filtering, 5 paper tints,
//!   font scaling, opacity control, click-through lock, and 1-click rasterization to image Pin.

use crate::assets::EditorAssets;
use crate::clipboard::{copy_text_to_clipboard, read_text_from_clipboard};
use crate::sticky_table::{ColumnAlign, ParsedTable, visual_width_units};
use crate::ui::text_input::{TextEditor, TextEditorEvent};
use crate::ui::theme::{self, StudioTheme};
use anyhow::Result;
use gpui::{
    App, AppContext, Application, Bounds, Context, Entity, FocusHandle, Focusable, Hsla,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, Render, ScrollDelta, ScrollWheelEvent,
    SharedString, Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind,
    WindowOptions, div, hsla, point, prelude::*, px, rgb, rgba, size, svg,
};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MIN_WINDOW_W: f32 = 380.0;
const MIN_WINDOW_H: f32 = 220.0;
const DEFAULT_FONT_SIZE: f32 = 13.5;
const MIN_FONT_SIZE: f32 = 11.0;
const MAX_FONT_SIZE: f32 = 22.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StickyNoteAction {
    /// Convert the sticky note into a rasterized image Pin window for visual annotation.
    PinAsImage(String),
}

#[derive(Debug, Clone)]
pub struct StickyNoteOptions {
    pub initial_text: String,
    pub force_table: bool,
    pub screen_size: Option<(f32, f32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoteMode {
    Table,
    Lines,
    Edit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoteTint {
    Paper,
    Amber,
    Sage,
    Sky,
    Rose,
}

impl NoteTint {
    const ALL: [Self; 5] = [Self::Paper, Self::Amber, Self::Sage, Self::Sky, Self::Rose];

    fn swatch_hex(self, is_dark: bool) -> u32 {
        match (self, is_dark) {
            (Self::Paper, false) => 0xECEAE3,
            (Self::Paper, true) => 0x50535A,
            (Self::Amber, false) => 0xF4CF67,
            (Self::Amber, true) => 0xC99E38,
            (Self::Sage, false) => 0x86C9A1,
            (Self::Sage, true) => 0x4E946C,
            (Self::Sky, false) => 0x88BBF4,
            (Self::Sky, true) => 0x4D80BC,
            (Self::Rose, false) => 0xEFA1AE,
            (Self::Rose, true) => 0xB86274,
        }
    }

    fn palette(self, t: &StudioTheme) -> TintPalette {
        match (self, t.is_dark) {
            (Self::Paper, false) => TintPalette {
                canvas_bg: 0xFAF9F5,
                card_bg: 0xFFFFFF,
                header_bg: 0xF4F2EC,
                stripe_bg: 0xFAF9F6,
                table_head_bg: 0xF3F1EB,
                gutter_bg: 0xF6F4EE,
                accent_strip: None,
                border: hsla(0.0, 0.0, 0.0, 0.11),
                soft_col_divider: hsla(0.0, 0.0, 0.0, 0.045),
            },
            (Self::Paper, true) => TintPalette {
                canvas_bg: t.bg_canvas,
                card_bg: t.bg_surface,
                header_bg: t.bg_sidebar,
                stripe_bg: theme::mix_rgb(t.bg_surface, 0xFFFFFF, 0.025),
                table_head_bg: theme::mix_rgb(t.bg_sidebar, 0xFFFFFF, 0.055),
                gutter_bg: t.bg_sidebar,
                accent_strip: None,
                border: hsla(0.0, 0.0, 1.0, 0.13),
                soft_col_divider: hsla(0.0, 0.0, 1.0, 0.05),
            },
            (Self::Amber, false) => TintPalette {
                canvas_bg: 0xFFFBF0,
                card_bg: 0xFFFDF7,
                header_bg: 0xFAF1D2,
                stripe_bg: 0xFCF7E6,
                table_head_bg: 0xF7EBC4,
                gutter_bg: 0xF9F0D4,
                accent_strip: Some(0xE0AE2D),
                border: theme::with_alpha(0xB88B1F, 0.28),
                soft_col_divider: theme::with_alpha(0xB88B1F, 0.08),
            },
            (Self::Amber, true) => TintPalette {
                canvas_bg: 0x252118,
                card_bg: 0x2B261C,
                header_bg: 0x312B1E,
                stripe_bg: 0x2F2A1F,
                table_head_bg: 0x373022,
                gutter_bg: 0x302A1E,
                accent_strip: Some(0xD4A843),
                border: theme::with_alpha(0xE5C07B, 0.22),
                soft_col_divider: theme::with_alpha(0xE5C07B, 0.07),
            },
            (Self::Sage, false) => TintPalette {
                canvas_bg: 0xF3FAF6,
                card_bg: 0xFAFEFB,
                header_bg: 0xE2F2E8,
                stripe_bg: 0xEEF7F1,
                table_head_bg: 0xD9ECE0,
                gutter_bg: 0xE6F3EB,
                accent_strip: Some(0x3B9B6E),
                border: theme::with_alpha(0x2A8C64, 0.24),
                soft_col_divider: theme::with_alpha(0x2A8C64, 0.07),
            },
            (Self::Sage, true) => TintPalette {
                canvas_bg: 0x19231E,
                card_bg: 0x1E2A24,
                header_bg: 0x23312A,
                stripe_bg: 0x212E27,
                table_head_bg: 0x27382F,
                gutter_bg: 0x223029,
                accent_strip: Some(0x52A87C),
                border: theme::with_alpha(0x8CCBA4, 0.20),
                soft_col_divider: theme::with_alpha(0x8CCBA4, 0.06),
            },
            (Self::Sky, false) => TintPalette {
                canvas_bg: 0xF3F8FE,
                card_bg: 0xFAFDFE,
                header_bg: 0xE3EEFB,
                stripe_bg: 0xEEF5FD,
                table_head_bg: 0xDAE8FA,
                gutter_bg: 0xE7F0FC,
                accent_strip: Some(0x387BD1),
                border: theme::with_alpha(0x1D63B8, 0.22),
                soft_col_divider: theme::with_alpha(0x1D63B8, 0.07),
            },
            (Self::Sky, true) => TintPalette {
                canvas_bg: 0x19202B,
                card_bg: 0x1E2634,
                header_bg: 0x232D3D,
                stripe_bg: 0x212A39,
                table_head_bg: 0x273347,
                gutter_bg: 0x222C3C,
                accent_strip: Some(0x5792DE),
                border: theme::with_alpha(0x8CBDF5, 0.20),
                soft_col_divider: theme::with_alpha(0x8CBDF5, 0.06),
            },
            (Self::Rose, false) => TintPalette {
                canvas_bg: 0xFDF5F7,
                card_bg: 0xFFFBFC,
                header_bg: 0xF8E5EA,
                stripe_bg: 0xFBF0F3,
                table_head_bg: 0xF4DCE2,
                gutter_bg: 0xF7E8EC,
                accent_strip: Some(0xCE5F78),
                border: theme::with_alpha(0xC94A67, 0.22),
                soft_col_divider: theme::with_alpha(0xC94A67, 0.07),
            },
            (Self::Rose, true) => TintPalette {
                canvas_bg: 0x261B1F,
                card_bg: 0x2D2025,
                header_bg: 0x35252B,
                stripe_bg: 0x312329,
                table_head_bg: 0x3B2930,
                gutter_bg: 0x33242A,
                accent_strip: Some(0xC86B81),
                border: theme::with_alpha(0xEFA1AE, 0.20),
                soft_col_divider: theme::with_alpha(0xEFA1AE, 0.06),
            },
        }
    }
}

#[derive(Clone, Copy)]
struct TintPalette {
    canvas_bg: u32,
    card_bg: u32,
    header_bg: u32,
    stripe_bg: u32,
    table_head_bg: u32,
    gutter_bg: u32,
    accent_strip: Option<u32>,
    border: Hsla,
    soft_col_divider: Hsla,
}

#[derive(Clone, PartialEq, Eq)]
enum CopiedFlash {
    Cell(usize, usize),
    Row(usize),
    Col(usize),
    Line(usize),
    All,
}

#[derive(Clone)]
struct ToastFeedback {
    message: String,
    is_error: bool,
}

fn resolve_initial_window_size(
    text: &str,
    table: Option<&ParsedTable>,
    screen_size: Option<(f32, f32)>,
    ui_scale: f32,
) -> ((f32, f32), (f32, f32)) {
    let s = ui_scale.clamp(1.0, 1.3);
    let min_w = (MIN_WINDOW_W * s).round();
    let min_h = (MIN_WINDOW_H * s).round();

    let (base_w, base_h) = if let Some(tbl) = table {
        let col_widths = tbl.estimate_column_widths(DEFAULT_FONT_SIZE * s);
        let grid_w: f32 = col_widths.iter().sum::<f32>() + 48.0 + 36.0;
        let grid_h: f32 = (tbl.row_count().min(14) as f32) * 35.0 * s + 132.0 * s;
        (
            grid_w.clamp(480.0 * s, 860.0 * s),
            grid_h.clamp(260.0 * s, 580.0 * s),
        )
    } else if text.trim().is_empty() {
        (460.0 * s, 300.0 * s)
    } else {
        let lines: Vec<&str> = text.lines().collect();
        let max_units = lines
            .iter()
            .map(|l| visual_width_units(l))
            .fold(22.0f32, f32::max);
        let w = (max_units * 8.6 * s + 96.0 * s).clamp(440.0 * s, 700.0 * s);
        let h =
            (lines.len().clamp(3, 18) as f32 * 25.0 * s + 132.0 * s).clamp(250.0 * s, 540.0 * s);
        (w, h)
    };

    let Some((sw, sh)) =
        screen_size.filter(|&(w, h)| w.is_finite() && h.is_finite() && w > 200.0 && h > 200.0)
    else {
        return ((base_w.round(), base_h.round()), (min_w, min_h));
    };
    let w = base_w.min((sw * 0.86).floor()).max(min_w.min(sw)).round();
    let h = base_h.min((sh * 0.82).floor()).max(min_h.min(sh)).round();
    ((w, h), (min_w.min(w), min_h.min(h)))
}

pub fn run_sticky_note_window(options: StickyNoteOptions) -> Result<Option<StickyNoteAction>> {
    let selected: Arc<Mutex<Option<StickyNoteAction>>> = Arc::new(Mutex::new(None));
    let selected_ref = selected.clone();

    let detected = if options.force_table {
        Some(ParsedTable::parse_forced(&options.initial_text))
    } else {
        ParsedTable::detect(&options.initial_text)
    };
    let ui_scale = StudioTheme::detect_with_ui_scale().ui_scale();
    let initial_text = options.initial_text;
    let force_table = options.force_table;
    let opt_screen = options.screen_size;

    let app = Application::new().with_assets(EditorAssets);
    app.run(move |cx| {
        let screen_size = opt_screen
            .filter(|&(w, h)| w.is_finite() && h.is_finite() && w > 200.0 && h > 200.0)
            .or_else(|| {
                cx.primary_display()
                    .or_else(|| cx.displays().into_iter().next())
                    .map(|d| {
                        let s = d.bounds().size;
                        (f32::from(s.width), f32::from(s.height))
                    })
            });
        let ((win_w, win_h), (min_w, min_h)) =
            resolve_initial_window_size(&initial_text, detected.as_ref(), screen_size, ui_scale);
        let bounds = Bounds::centered(None, size(px(win_w), px(win_h)), cx);
        let action_slot = selected.clone();

        let _ = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(min_w), px(min_h))),
                app_id: Some("hyshot".into()),
                window_background: WindowBackgroundAppearance::Transparent,
                window_decorations: Some(WindowDecorations::Client),
                kind: WindowKind::PopUp,
                is_resizable: true,
                focus: true,
                ..Default::default()
            },
            |window, cx| {
                crate::window_ext::configure_floating_window(window);
                #[cfg(target_os = "windows")]
                window.activate_window();
                cx.new(|cx| StickyNoteView::new(cx, initial_text, force_table, action_slot))
            },
        );
        cx.activate(true);
    });

    let action = selected_ref.lock().ok().and_then(|mut slot| slot.take());
    Ok(action)
}

struct StickyNoteView {
    focus_handle: FocusHandle,
    theme: StudioTheme,
    tint: NoteTint,
    mode: NoteMode,
    font_size: f32,
    pin_opacity: f32,
    click_through_locked: bool,

    source_editor: Entity<TextEditor>,
    search_input: Entity<TextEditor>,
    cell_editor: Entity<TextEditor>,
    search_open: bool,
    focus_search_pending: bool,
    focus_cell_pending: bool,
    focus_source_pending: bool,
    blur_editor_pending: bool,

    last_content_len: usize,
    detected_table: Option<ParsedTable>,
    forced_table: Option<ParsedTable>,
    header_override: Option<bool>,
    editing_cell: Option<(usize, usize)>,

    copied_flash: Option<CopiedFlash>,
    flash_gen: u64,
    toast: Option<ToastFeedback>,
    toast_gen: u64,
    selected_action: Arc<Mutex<Option<StickyNoteAction>>>,
}

impl Focusable for StickyNoteView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl StickyNoteView {
    fn new(
        cx: &mut Context<Self>,
        initial_text: String,
        force_table: bool,
        selected_action: Arc<Mutex<Option<StickyNoteAction>>>,
    ) -> Self {
        let theme = StudioTheme::detect_with_ui_scale();
        let ui_scale = theme.ui_scale();
        let font_size = (DEFAULT_FONT_SIZE * ui_scale).round();
        let text_rgba = hex_rgb_to_rgba_u8(theme.text_primary);
        let muted_rgba = hex_rgb_to_rgba_u8(theme.text_muted);

        let detected_table = ParsedTable::detect(&initial_text);
        let forced_table = if force_table && detected_table.is_none() {
            Some(ParsedTable::parse_forced(&initial_text))
        } else {
            None
        };
        let is_empty = initial_text.trim().is_empty();
        let initial_mode = if force_table || detected_table.is_some() {
            NoteMode::Table
        } else {
            NoteMode::Edit
        };
        let last_content_len = initial_text.len();

        let init_for_editor = initial_text;
        let source_editor = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.auto_focus = false;
            ed.fill_container = false;
            ed.min_height = (132.0 * ui_scale).round();
            ed.font_size = font_size;
            ed.color = text_rgba;
            ed.placeholder_color = muted_rgba;
            ed.enter_inserts_newline = true;
            ed.tab_inserts_tab = true;
            ed.reset(&init_for_editor);
            ed
        });

        let search_input = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.auto_focus = false;
            ed.fill_container = true;
            ed.single_line = true;
            ed.min_height = (20.0 * ui_scale).round();
            ed.font_size = (12.5 * ui_scale).round();
            ed.color = text_rgba;
            ed.placeholder_color = muted_rgba;
            ed.placeholder = "筛选内容，按 Esc 收起…".to_string();
            ed
        });

        let cell_editor = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.auto_focus = false;
            ed.fill_container = true;
            ed.single_line = false;
            ed.min_height = (18.0 * ui_scale).round();
            ed.font_size = font_size;
            ed.color = text_rgba;
            ed
        });

        cx.subscribe(
            &source_editor,
            |this: &mut StickyNoteView, _, ev: &TextEditorEvent, cx| match ev {
                TextEditorEvent::Changed => {
                    let prev_len = this.last_content_len;
                    let content = this.source_editor.read(cx).content.clone();
                    this.last_content_len = content.len();
                    this.refresh_parsed_table(&content);

                    if prev_len == 0
                        && content.len() > 4
                        && this.mode == NoteMode::Edit
                        && let Some(tbl) = this.detected_table.as_ref()
                    {
                        let r = tbl.row_count();
                        let c = tbl.col_count();
                        this.mode = NoteMode::Table;
                        this.blur_editor_pending = true;
                        this.show_toast(
                            format!("已识别表格 ({r}×{c})，单击单元格即复制"),
                            false,
                            cx,
                        );
                        return;
                    }
                    cx.notify();
                }
                TextEditorEvent::Commit => {
                    let content = this.source_editor.read(cx).content.clone();
                    this.refresh_parsed_table(&content);
                    if this.detected_table.is_some() {
                        this.mode = NoteMode::Table;
                    } else if !content.trim().is_empty() {
                        this.mode = NoteMode::Lines;
                    }
                    this.blur_editor_pending = true;
                    cx.notify();
                }
                TextEditorEvent::Cancel => {
                    this.blur_editor_pending = true;
                    cx.notify();
                }
            },
        )
        .detach();

        cx.subscribe(
            &search_input,
            |this: &mut StickyNoteView, _, ev: &TextEditorEvent, cx| match ev {
                TextEditorEvent::Changed => cx.notify(),
                TextEditorEvent::Commit => {
                    this.blur_editor_pending = true;
                    cx.notify();
                }
                TextEditorEvent::Cancel => {
                    this.close_search(cx);
                }
            },
        )
        .detach();

        cx.subscribe(
            &cell_editor,
            |this: &mut StickyNoteView, _, ev: &TextEditorEvent, cx| match ev {
                TextEditorEvent::Changed => {}
                TextEditorEvent::Commit => {
                    this.commit_cell_edit(cx);
                }
                TextEditorEvent::Cancel => {
                    this.editing_cell = None;
                    this.blur_editor_pending = true;
                    cx.notify();
                }
            },
        )
        .detach();

        Self {
            focus_handle: cx.focus_handle(),
            theme,
            tint: NoteTint::Paper,
            mode: initial_mode,
            font_size,
            pin_opacity: 1.0,
            click_through_locked: false,
            source_editor,
            search_input,
            cell_editor,
            search_open: false,
            focus_search_pending: false,
            focus_cell_pending: false,
            focus_source_pending: is_empty,
            blur_editor_pending: false,
            last_content_len,
            detected_table,
            forced_table,
            header_override: None,
            editing_cell: None,
            copied_flash: None,
            flash_gen: 0,
            toast: None,
            toast_gen: 0,
            selected_action,
        }
    }

    fn refresh_parsed_table(&mut self, content: &str) {
        let mut detected = ParsedTable::detect(content);
        if let (Some(tbl), Some(has_hdr)) = (detected.as_mut(), self.header_override) {
            tbl.has_header = has_hdr;
        }
        self.detected_table = detected;
        if self.mode == NoteMode::Table && self.detected_table.is_none() {
            let mut forced = ParsedTable::parse_forced(content);
            if let Some(has_hdr) = self.header_override {
                forced.has_header = has_hdr;
            }
            self.forced_table = Some(forced);
        } else if self.detected_table.is_some() {
            self.forced_table = None;
        }
    }

    fn active_table(&self) -> Option<&ParsedTable> {
        self.detected_table.as_ref().or(self.forced_table.as_ref())
    }

    fn set_mode(&mut self, mode: NoteMode, cx: &mut Context<Self>) {
        if self.editing_cell.is_some() {
            self.commit_cell_edit(cx);
        }
        let content = self.source_editor.read(cx).content.clone();
        self.mode = mode;
        match mode {
            NoteMode::Table => {
                self.refresh_parsed_table(&content);
                if self.detected_table.is_none() {
                    let mut forced = ParsedTable::parse_forced(&content);
                    if let Some(has_hdr) = self.header_override {
                        forced.has_header = has_hdr;
                    }
                    self.forced_table = Some(forced);
                }
                self.blur_editor_pending = true;
            }
            NoteMode::Lines => {
                self.blur_editor_pending = true;
            }
            NoteMode::Edit => {
                self.search_open = false;
                self.focus_source_pending = true;
            }
        }
        cx.notify();
    }

    fn cycle_mode(&mut self, cx: &mut Context<Self>) {
        let next = match self.mode {
            NoteMode::Table => NoteMode::Lines,
            NoteMode::Lines => NoteMode::Edit,
            NoteMode::Edit => {
                if self.detected_table.is_some() {
                    NoteMode::Table
                } else {
                    NoteMode::Lines
                }
            }
        };
        self.set_mode(next, cx);
    }

    fn start_cell_edit(&mut self, row: usize, col: usize, cx: &mut Context<Self>) {
        let Some(val) = self.active_table().map(|t| t.cell(row, col).to_string()) else {
            return;
        };
        let font_size = self.font_size;
        self.cell_editor.update(cx, |ed, cx| {
            ed.font_size = font_size;
            ed.reset(&val);
            cx.notify();
        });
        self.editing_cell = Some((row, col));
        self.focus_cell_pending = true;
        cx.notify();
    }

    fn commit_cell_edit(&mut self, cx: &mut Context<Self>) {
        let Some((row, col)) = self.editing_cell.take() else {
            return;
        };
        let new_val = self.cell_editor.read(cx).content.clone();
        let updated_source = if let Some(tbl) = self.detected_table.as_mut() {
            tbl.set_cell(row, col, new_val);
            Some(tbl.to_source_text())
        } else if let Some(tbl) = self.forced_table.as_mut() {
            tbl.set_cell(row, col, new_val);
            Some(tbl.to_source_text())
        } else {
            None
        };
        if let Some(source) = updated_source {
            self.last_content_len = source.len();
            self.source_editor.update(cx, |ed, cx| {
                ed.reset(&source);
                cx.notify();
            });
            self.show_toast("单元格已更新", false, cx);
        }
        self.blur_editor_pending = true;
        cx.notify();
    }

    fn toggle_header_row(&mut self, cx: &mut Context<Self>) {
        let current = self.active_table().is_some_and(|t| t.has_header);
        let next = !current;
        self.header_override = Some(next);
        if let Some(tbl) = self.detected_table.as_mut() {
            tbl.has_header = next;
        }
        if let Some(tbl) = self.forced_table.as_mut() {
            tbl.has_header = next;
        }
        self.show_toast(
            if next {
                "首行已设为表头"
            } else {
                "已取消表头高亮"
            },
            false,
            cx,
        );
    }

    fn paste_from_clipboard(&mut self, cx: &mut Context<Self>) {
        let clip = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .or_else(read_text_from_clipboard);
        let Some(text) = clip.filter(|s| !s.trim().is_empty()) else {
            self.show_toast("剪贴板中没有文本", true, cx);
            return;
        };
        self.editing_cell = None;
        self.header_override = None;
        self.last_content_len = text.len();
        self.source_editor.update(cx, |ed, cx| {
            ed.reset(&text);
            cx.notify();
        });
        self.refresh_parsed_table(&text);
        if let Some(tbl) = self.detected_table.as_ref() {
            let r = tbl.row_count();
            let c = tbl.col_count();
            self.mode = NoteMode::Table;
            self.blur_editor_pending = true;
            self.show_toast(format!("已粘贴表格 ({r}×{c})"), false, cx);
        } else {
            if self.mode == NoteMode::Table {
                self.mode = NoteMode::Edit;
            }
            self.show_toast("已粘贴剪贴板文本", false, cx);
        }
    }

    fn clear_content(&mut self, cx: &mut Context<Self>) {
        self.editing_cell = None;
        self.header_override = None;
        self.detected_table = None;
        self.forced_table = None;
        self.last_content_len = 0;
        self.source_editor.update(cx, |ed, cx| {
            ed.reset("");
            cx.notify();
        });
        self.mode = NoteMode::Edit;
        self.focus_source_pending = true;
        self.show_toast("已清空便贴", false, cx);
    }

    fn copy_with_feedback(
        &mut self,
        text: &str,
        label: String,
        flash: Option<CopiedFlash>,
        cx: &mut Context<Self>,
    ) {
        if text.is_empty() {
            self.show_toast("该项内容为空", true, cx);
            return;
        }
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.to_string()));
        if let Err(err) = copy_text_to_clipboard(text) {
            self.show_toast(format!("复制失败: {err}"), true, cx);
            return;
        }
        if let Some(f) = flash {
            self.trigger_flash(f, cx);
        }
        self.show_toast(label, false, cx);
    }

    fn copy_all(&mut self, cx: &mut Context<Self>) {
        if self.mode == NoteMode::Table
            && let Some(tbl) = self.active_table()
        {
            let tsv = tbl.to_tsv();
            self.copy_with_feedback(
                &tsv,
                "已复制表格（TSV，可直接粘贴到 Excel / 飞书）".to_string(),
                Some(CopiedFlash::All),
                cx,
            );
            return;
        }
        let text = self.source_editor.read(cx).content.clone();
        self.copy_with_feedback(&text, "已复制全文".to_string(), Some(CopiedFlash::All), cx);
    }

    fn copy_markdown(&mut self, cx: &mut Context<Self>) {
        let Some(tbl) = self.active_table() else {
            self.copy_all(cx);
            return;
        };
        let md = tbl.to_markdown();
        self.copy_with_feedback(
            &md,
            "已复制 Markdown 表格".to_string(),
            Some(CopiedFlash::All),
            cx,
        );
    }

    fn trigger_flash(&mut self, flash: CopiedFlash, cx: &mut Context<Self>) {
        self.flash_gen = self.flash_gen.wrapping_add(1);
        let token = self.flash_gen;
        self.copied_flash = Some(flash);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1200))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.flash_gen == token {
                    view.copied_flash = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn show_toast(&mut self, message: impl Into<String>, is_error: bool, cx: &mut Context<Self>) {
        self.toast_gen = self.toast_gen.wrapping_add(1);
        let token = self.toast_gen;
        self.toast = Some(ToastFeedback {
            message: message.into(),
            is_error,
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1900))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.toast_gen == token {
                    view.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn open_search(&mut self, cx: &mut Context<Self>) {
        if self.mode == NoteMode::Edit {
            let content = self.source_editor.read(cx).content.clone();
            if self.detected_table.is_some() {
                self.mode = NoteMode::Table;
            } else if !content.trim().is_empty() {
                self.mode = NoteMode::Lines;
            } else {
                return;
            }
        }
        self.search_open = true;
        self.focus_search_pending = true;
        cx.notify();
    }

    fn close_search(&mut self, cx: &mut Context<Self>) {
        self.search_open = false;
        self.search_input.update(cx, |ed, cx| {
            ed.reset("");
            cx.notify();
        });
        self.blur_editor_pending = true;
        cx.notify();
    }

    fn adjust_font_size(&mut self, delta: f32, cx: &mut Context<Self>) {
        let next = (self.font_size + delta).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        if (next - self.font_size).abs() < 0.1 {
            return;
        }
        self.font_size = next;
        self.source_editor.update(cx, |ed, cx| {
            ed.font_size = next;
            cx.notify();
        });
        self.cell_editor.update(cx, |ed, cx| {
            ed.font_size = next;
            cx.notify();
        });
        self.show_toast(format!("字号 {}px", next.round() as i32), false, cx);
    }

    fn cycle_opacity(&mut self, cx: &mut Context<Self>) {
        self.pin_opacity = if self.pin_opacity > 0.92 {
            0.86
        } else if self.pin_opacity > 0.78 {
            0.72
        } else {
            1.0
        };
        self.show_toast(
            format!("不透明度 {}%", (self.pin_opacity * 100.0).round() as i32),
            false,
            cx,
        );
    }

    fn toggle_click_through(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.click_through_locked = !self.click_through_locked;
        #[cfg(not(target_os = "windows"))]
        crate::window_ext::set_click_through(window, self.click_through_locked);
        if self.click_through_locked {
            self.editing_cell = None;
            let vp_w = f32::from(window.viewport_size().width);
            let rx = (vp_w - 36.0).max(0.0);
            let unlock_rect = Bounds::new(point(px(rx), px(8.0)), size(px(28.0), px(28.0)));
            crate::window_ext::set_input_region(window, Some(&[unlock_rect]));
        } else {
            crate::window_ext::set_input_region(window, None);
        }
        cx.notify();
    }

    fn finish_with(
        &mut self,
        action: Option<StickyNoteAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Ok(mut slot) = self.selected_action.lock() {
            *slot = action;
        }
        window.remove_window();
        cx.quit();
    }

    fn any_child_editor_focused(&self, window: &Window, cx: &App) -> bool {
        self.source_editor.read(cx).focus_handle.is_focused(window)
            || self.search_input.read(cx).focus_handle.is_focused(window)
            || self.cell_editor.read(cx).focus_handle.is_focused(window)
    }

    fn render_table_body(&self, pal: TintPalette, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let Some(table) = self.active_table().cloned() else {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(rgb(t.text_muted))
                .child("暂无表格数据，切换到「编辑」即可粘贴")
                .into_any_element();
        };

        let query = if self.search_open {
            self.search_input.read(cx).content.trim().to_lowercase()
        } else {
            String::new()
        };
        let col_widths = table.estimate_column_widths(self.font_size);
        let cols = table.col_count();
        let has_header = table.has_header;
        let gutter_w = 36.0f32;
        let total_table_w: f32 = col_widths.iter().sum::<f32>() + gutter_w + 2.0;

        let visible_rows: Vec<usize> = (0..table.row_count())
            .filter(|&row_idx| {
                if query.is_empty() || (has_header && row_idx == 0) {
                    return true;
                }
                table.rows[row_idx]
                    .iter()
                    .any(|c| c.to_lowercase().contains(&query))
            })
            .collect();

        let flash = self.copied_flash.clone();
        let editing_cell = self.editing_cell;
        let cell_editor = self.cell_editor.clone();
        let font_size = self.font_size;

        let hover_cell_bg = if t.is_dark {
            theme::with_alpha(t.accent, 0.14)
        } else {
            theme::with_alpha(t.accent, 0.075)
        };
        let hover_hdr_bg = rgb(t.accent_bg);
        let accent_fg = rgb(t.accent);
        let copied_bg = rgb(t.success_bg);
        let row_divider = t.hairline();
        let col_divider = pal.soft_col_divider;

        let mut grid = div()
            .min_w(px(total_table_w))
            .bg(rgb(pal.card_bg))
            .border_1()
            .border_color(pal.border)
            .rounded(px(10.0))
            .shadow(t.card_shadows())
            .overflow_hidden()
            .flex()
            .flex_col();

        // Calm spreadsheet coordinate strip: `#` copies entire table, `A`/`B`/`C` copies column.
        let mut col_strip = div()
            .w_full()
            .h(px(24.0))
            .bg(rgb(pal.gutter_bg))
            .border_b_1()
            .border_color(row_divider)
            .flex()
            .flex_row()
            .items_center()
            .child(
                div()
                    .id("sticky-tbl-corner")
                    .w(px(gutter_w))
                    .h_full()
                    .flex_shrink_0()
                    .border_r_1()
                    .border_color(row_divider)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(10.5))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(if flash == Some(CopiedFlash::All) {
                        t.success
                    } else {
                        t.text_muted
                    }))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_hdr_bg).text_color(accent_fg))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.copy_all(cx);
                    }))
                    .child("#"),
            );

        for (col_idx, &w) in col_widths.iter().enumerate() {
            let letter = column_letter(col_idx);
            let is_col_flashed =
                flash == Some(CopiedFlash::Col(col_idx)) || flash == Some(CopiedFlash::All);
            let col_label = letter.clone();
            col_strip = col_strip.child(
                div()
                    .id(("sticky-tbl-col-hdr", col_idx))
                    .w(px(w))
                    .h_full()
                    .flex_shrink_0()
                    .when(col_idx + 1 < cols, |d| {
                        d.border_r_1().border_color(col_divider)
                    })
                    .when(is_col_flashed, |d| d.bg(copied_bg))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(10.5))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(rgb(if is_col_flashed {
                        t.success
                    } else {
                        t.text_muted
                    }))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_hdr_bg).text_color(accent_fg))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                        let include_hdr = ev.modifiers().shift;
                        if let Some(tbl) = this.active_table() {
                            let payload = tbl.col_as_lines(col_idx, include_hdr);
                            this.copy_with_feedback(
                                &payload,
                                format!("已复制第 {col_label} 列"),
                                Some(CopiedFlash::Col(col_idx)),
                                cx,
                            );
                        }
                    }))
                    .child(letter),
            );
        }
        grid = grid.child(col_strip);

        // Data & header rows
        if visible_rows.is_empty() || (has_header && visible_rows.len() == 1 && !query.is_empty()) {
            grid = grid.child(
                div()
                    .w_full()
                    .py(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(rgb(t.text_muted))
                    .child("没有匹配的数据行"),
            );
        } else {
            for (vis_pos, &row_idx) in visible_rows.iter().enumerate() {
                let is_header_row = has_header && row_idx == 0;
                let is_row_flashed =
                    flash == Some(CopiedFlash::Row(row_idx)) || flash == Some(CopiedFlash::All);
                let row_bg = if is_row_flashed {
                    t.success_bg
                } else if is_header_row {
                    pal.table_head_bg
                } else if vis_pos % 2 == 1 {
                    pal.stripe_bg
                } else {
                    pal.card_bg
                };

                let row_num_label = if is_header_row {
                    "表头".to_string()
                } else if has_header {
                    row_idx.to_string()
                } else {
                    (row_idx + 1).to_string()
                };

                let mut row_div = div()
                    .w_full()
                    .bg(rgb(row_bg))
                    .when(vis_pos + 1 < visible_rows.len(), |d| {
                        d.border_b_1().border_color(if is_header_row {
                            pal.border
                        } else {
                            row_divider
                        })
                    })
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .child(
                        div()
                            .id(("sticky-tbl-row-num", row_idx))
                            .w(px(gutter_w))
                            .flex_shrink_0()
                            .bg(rgb(if is_row_flashed {
                                t.success_bg
                            } else {
                                pal.gutter_bg
                            }))
                            .border_r_1()
                            .border_color(row_divider)
                            .py(px(8.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(if is_header_row { 9.5 } else { 10.5 }))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(if is_row_flashed {
                                t.success
                            } else {
                                t.text_muted
                            }))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_hdr_bg).text_color(accent_fg))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(tbl) = this.active_table() {
                                    let payload = tbl.row_as_tsv(row_idx);
                                    let display_idx = row_idx + 1;
                                    this.copy_with_feedback(
                                        &payload,
                                        format!("已复制第 {display_idx} 行 (TSV)"),
                                        Some(CopiedFlash::Row(row_idx)),
                                        cx,
                                    );
                                }
                            }))
                            .child(row_num_label),
                    );

                for (col_idx, &w) in col_widths.iter().enumerate() {
                    let cell_text = table.cell(row_idx, col_idx).to_string();
                    let align = table
                        .alignments
                        .get(col_idx)
                        .copied()
                        .unwrap_or(ColumnAlign::Left);
                    let is_editing = editing_cell == Some((row_idx, col_idx));
                    let is_cell_flashed = flash == Some(CopiedFlash::Cell(row_idx, col_idx))
                        || is_row_flashed
                        || flash == Some(CopiedFlash::Col(col_idx));

                    let cell_id = ("sticky-cell", row_idx * 1024 + col_idx);

                    if is_editing {
                        let ed_clone = cell_editor.clone();
                        row_div = row_div.child(
                            div()
                                .id(cell_id)
                                .w(px(w))
                                .flex_shrink_0()
                                .px(px(10.0))
                                .py(px(6.0))
                                .bg(rgb(t.bg_surface))
                                .border_1()
                                .border_color(rgb(t.accent))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(ed_clone),
                        );
                    } else {
                        let is_empty_cell = cell_text.trim().is_empty();
                        let copy_text = cell_text.clone();
                        let preview = truncate_inline(&cell_text, 22);
                        let cell_container = div()
                            .id(cell_id)
                            .w(px(w))
                            .flex_shrink_0()
                            .px(px(12.0))
                            .py(px(8.0))
                            .when(col_idx + 1 < cols, |d| {
                                d.border_r_1().border_color(col_divider)
                            })
                            .when(is_cell_flashed, |d| d.bg(copied_bg))
                            .flex()
                            .items_center()
                            .when(align == ColumnAlign::Right, |d| d.justify_end())
                            .when(align == ColumnAlign::Center, |d| d.justify_center())
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_cell_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    if this.editing_cell.is_some() {
                                        this.commit_cell_edit(cx);
                                    }
                                    if ev.click_count >= 2 {
                                        this.start_cell_edit(row_idx, col_idx, cx);
                                    } else {
                                        this.copy_with_feedback(
                                            &copy_text,
                                            if preview.is_empty() {
                                                "单元格为空".to_string()
                                            } else {
                                                format!("已复制「{preview}」")
                                            },
                                            Some(CopiedFlash::Cell(row_idx, col_idx)),
                                            cx,
                                        );
                                    }
                                }),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .text_size(px(font_size))
                                    .line_height(px((font_size * 1.45).round()))
                                    .font_weight(if is_header_row {
                                        gpui::FontWeight::SEMIBOLD
                                    } else {
                                        gpui::FontWeight::NORMAL
                                    })
                                    .text_color(if is_cell_flashed {
                                        rgb(t.success).into()
                                    } else if is_empty_cell {
                                        theme::with_alpha(t.text_muted, 0.35)
                                    } else {
                                        rgb(t.text_primary).into()
                                    })
                                    .when(align == ColumnAlign::Right, |d| d.text_right())
                                    .when(align == ColumnAlign::Center, |d| d.text_center())
                                    .child(if is_empty_cell {
                                        "—".to_string()
                                    } else {
                                        cell_text
                                    }),
                            );
                        row_div = row_div.child(cell_container);
                    }
                }
                grid = grid.child(row_div);
            }
        }

        div()
            .id("sticky-table-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_scroll()
            .p(px(14.0))
            .child(grid)
            .into_any_element()
    }

    fn render_lines_body(&self, pal: TintPalette, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let content = self.source_editor.read(cx).content.clone();
        let query = if self.search_open {
            self.search_input.read(cx).content.trim().to_lowercase()
        } else {
            String::new()
        };

        let items: Vec<(usize, String)> = content
            .lines()
            .enumerate()
            .filter(|(_, line)| !line.trim().is_empty())
            .filter(|(_, line)| query.is_empty() || line.to_lowercase().contains(&query))
            .map(|(idx, line)| (idx, line.to_string()))
            .collect();

        if items.is_empty() {
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(div().text_sm().text_color(rgb(t.text_muted)).child(
                    if content.trim().is_empty() {
                        "便贴为空，按 Ctrl+V 粘贴或切换到「编辑」输入"
                    } else {
                        "没有匹配的文本行"
                    },
                ))
                .into_any_element();
        }

        let flash = self.copied_flash.clone();
        let font_size = self.font_size;
        let hover_border = rgb(t.accent_border);
        let hover_bg = if t.is_dark {
            theme::with_alpha(t.accent, 0.10)
        } else {
            theme::with_alpha(t.accent, 0.045)
        };
        let copied_bg = rgb(t.success_bg);
        let copied_border = rgb(t.success_border);

        div()
            .id("sticky-lines-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(7.0))
            .children(items.into_iter().map(|(line_idx, line_text)| {
                let is_flashed =
                    flash == Some(CopiedFlash::Line(line_idx)) || flash == Some(CopiedFlash::All);
                let copy_val = line_text.clone();
                let line_no = line_idx + 1;
                let preview = truncate_inline(&line_text, 24);

                div()
                    .id(("sticky-line-row", line_idx))
                    .w_full()
                    .px(px(12.0))
                    .py(px(9.0))
                    .rounded(px(9.0))
                    .bg(if is_flashed {
                        copied_bg
                    } else {
                        rgb(pal.card_bg)
                    })
                    .border_1()
                    .border_color(if is_flashed {
                        copied_border.into()
                    } else {
                        t.hairline()
                    })
                    .shadow(t.raised_pill_shadows())
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(10.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.copy_with_feedback(
                            &copy_val,
                            format!("已复制第 {line_no} 行「{preview}」"),
                            Some(CopiedFlash::Line(line_idx)),
                            cx,
                        );
                    }))
                    .child(
                        div()
                            .h(px(20.0))
                            .min_w(px(24.0))
                            .px(px(5.0))
                            .rounded(px(5.0))
                            .bg(if is_flashed {
                                copied_bg.into()
                            } else {
                                t.ctl_fill()
                            })
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.5))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(if is_flashed { t.success } else { t.text_muted }))
                            .child(format!("{line_no:02}")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(font_size))
                            .line_height(px((font_size * 1.48).round()))
                            .text_color(rgb(if is_flashed {
                                t.success
                            } else {
                                t.text_primary
                            }))
                            .child(line_text),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .h(px(22.0))
                            .px(px(7.0))
                            .rounded(px(6.0))
                            .bg(if is_flashed {
                                rgb(t.success_bg).into()
                            } else {
                                t.ctl_fill()
                            })
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                svg()
                                    .path(if is_flashed {
                                        "dialog-ok.svg"
                                    } else {
                                        "edit-copy.svg"
                                    })
                                    .size(px(11.5))
                                    .text_color(rgb(if is_flashed {
                                        t.success
                                    } else {
                                        t.text_muted
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(if is_flashed {
                                        t.success
                                    } else {
                                        t.text_muted
                                    }))
                                    .child(if is_flashed { "已复制" } else { "复制" }),
                            ),
                    )
            }))
            .into_any_element()
    }

    fn render_edit_body(&self, pal: TintPalette, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let ed = self.source_editor.clone();
        let ed_focus = self.source_editor.clone();
        let is_empty = self.source_editor.read(cx).content.trim().is_empty();
        let detected = self
            .detected_table
            .as_ref()
            .map(|tbl| (tbl.format.badge(), tbl.row_count(), tbl.col_count()));

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .when_some(detected, |col, (fmt, r, c)| {
                let hover_bg = t.primary_pill_hover_bg();
                col.child(
                    div()
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(9.0))
                        .bg(rgb(t.accent_bg))
                        .border_1()
                        .border_color(rgb(t.accent_border))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .child(
                                    svg()
                                        .path("table.svg")
                                        .size(px(14.0))
                                        .text_color(rgb(t.accent)),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(t.accent))
                                        .child(format!("已识别 {fmt} 表格 · {r} 行 × {c} 列")),
                                ),
                        )
                        .child(
                            div()
                                .id("sticky-switch-table-banner")
                                .h(px(24.0))
                                .px(px(10.0))
                                .rounded(px(6.0))
                                .bg(t.primary_pill_bg())
                                .flex()
                                .items_center()
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(rgb(t.accent_fg))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.set_mode(NoteMode::Table, cx);
                                }))
                                .child("切到表格视图"),
                        ),
                )
            })
            .child(
                div()
                    .id("sticky-edit-scroll")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_scroll()
                    .rounded(px(10.0))
                    .bg(rgb(pal.card_bg))
                    .border_1()
                    .border_color(t.hairline())
                    .p(px(16.0))
                    .cursor_text()
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        ed_focus.update(cx, |state, cx| {
                            state.focus_handle.focus(window);
                            cx.notify();
                        });
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .child(div().min_w_full().child(ed))
                    .when(is_empty, |canvas| {
                        let paste_hover = t.ctl_hover();
                        canvas.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .size(px(38.0))
                                        .rounded_full()
                                        .bg(rgb(t.accent_bg))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            svg()
                                                .path("sticky.svg")
                                                .size(px(18.0))
                                                .text_color(rgb(t.accent)),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(t.text_primary))
                                        .child("直接输入，或按 Ctrl+V 粘贴内容"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(t.text_muted))
                                        .child("自动识别 Excel / WPS 表格、Markdown 表格与 CSV"),
                                )
                                .child(
                                    div()
                                        .id("sticky-empty-paste")
                                        .mt(px(4.0))
                                        .h(px(28.0))
                                        .px(px(12.0))
                                        .rounded(px(8.0))
                                        .bg(t.ctl_fill())
                                        .border_1()
                                        .border_color(t.hairline_strong())
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(t.text_primary))
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(paste_hover))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.paste_from_clipboard(cx);
                                        }))
                                        .child(
                                            svg()
                                                .path("paste.svg")
                                                .size(px(13.0))
                                                .text_color(rgb(t.accent)),
                                        )
                                        .child("从剪贴板粘贴"),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Render for StickyNoteView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(self.theme.rem_size_px()));

        // Pending focus choreography
        if self.focus_search_pending {
            self.focus_search_pending = false;
            self.search_input.read(cx).focus_handle.focus(window);
        } else if self.focus_cell_pending {
            self.focus_cell_pending = false;
            self.cell_editor.read(cx).focus_handle.focus(window);
        } else if self.focus_source_pending {
            self.focus_source_pending = false;
            self.source_editor.read(cx).focus_handle.focus(window);
        } else if self.blur_editor_pending {
            self.blur_editor_pending = false;
            self.focus_handle.focus(window);
        } else if !self.any_child_editor_focused(window, cx)
            && !self.focus_handle.is_focused(window)
        {
            self.focus_handle.focus(window);
        }

        let t = &self.theme;
        let pal = self.tint.palette(t);
        let content = self.source_editor.read(cx).content.clone();
        let has_content = !content.trim().is_empty();
        let line_count = content.lines().filter(|l| !l.trim().is_empty()).count();
        let mode = self.mode;
        let locked = self.click_through_locked;

        let (title_text, meta_badge, header_icon) = match (mode, self.active_table()) {
            (NoteMode::Table, Some(tbl)) => (
                "表格便贴",
                Some(format!("{}×{}", tbl.row_count(), tbl.col_count())),
                "table.svg",
            ),
            _ if has_content => ("文本便贴", Some(format!("{line_count} 行")), "sticky.svg"),
            _ => ("新建便贴", None, "sticky.svg"),
        };

        let opacity_pct = (self.pin_opacity * 100.0).round() as i32;
        let has_header = self.active_table().is_some_and(|tbl| tbl.has_header);

        let search_match_label = if self.search_open {
            let q = self.search_input.read(cx).content.trim().to_lowercase();
            if q.is_empty() {
                None
            } else if mode == NoteMode::Table
                && let Some(tbl) = self.active_table()
            {
                let start = usize::from(tbl.has_header);
                let total = tbl.row_count().saturating_sub(start);
                let matched = tbl
                    .rows
                    .iter()
                    .skip(start)
                    .filter(|r| r.iter().any(|c| c.to_lowercase().contains(&q)))
                    .count();
                Some(format!("{matched} / {total} 行"))
            } else {
                let total = line_count;
                let matched = content
                    .lines()
                    .filter(|l| !l.trim().is_empty() && l.to_lowercase().contains(&q))
                    .count();
                Some(format!("{matched} / {total} 行"))
            }
        } else {
            None
        };

        let current_tint = self.tint;
        let is_dark = t.is_dark;
        let pin_img_text = content.clone();
        let toast = self.toast.clone();

        div()
            .relative()
            .track_focus(&self.focus_handle)
            .size_full()
            .rounded(px(14.0))
            .overflow_hidden()
            .opacity(self.pin_opacity)
            .bg(rgb(pal.canvas_bg))
            .border_1()
            .border_color(pal.border)
            .shadow(t.card_shadows())
            .flex()
            .flex_col()
            .on_scroll_wheel(cx.listener(|this, ev: &ScrollWheelEvent, _, cx| {
                if ev.modifiers.alt {
                    let delta = match ev.delta {
                        ScrollDelta::Lines(l) => l.y * 0.04,
                        ScrollDelta::Pixels(p) => f32::from(p.y) * 0.002,
                    };
                    this.pin_opacity = (this.pin_opacity + delta).clamp(0.35, 1.0);
                    this.show_toast(
                        format!("不透明度 {}%", (this.pin_opacity * 100.0).round() as i32),
                        false,
                        cx,
                    );
                } else if ev.modifiers.control || ev.modifiers.platform {
                    let dy = match ev.delta {
                        ScrollDelta::Lines(l) => l.y,
                        ScrollDelta::Pixels(p) => f32::from(p.y),
                    };
                    if dy > 0.0 {
                        this.adjust_font_size(1.0, cx);
                    } else if dy < 0.0 {
                        this.adjust_font_size(-1.0, cx);
                    }
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let key = ev.keystroke.key.to_ascii_lowercase();
                let ctrl = ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform;
                let shift = ev.keystroke.modifiers.shift;

                if ctrl && key == "w" {
                    this.finish_with(None, window, cx);
                    return;
                }
                if ctrl && key == "f" {
                    this.open_search(cx);
                    return;
                }
                if ctrl && shift && key == "v" {
                    this.paste_from_clipboard(cx);
                    return;
                }
                if ctrl && matches!(key.as_str(), "=" | "+") {
                    this.adjust_font_size(1.0, cx);
                    return;
                }
                if ctrl && key == "-" {
                    this.adjust_font_size(-1.0, cx);
                    return;
                }
                if ctrl && key == "0" {
                    let default_fs = (DEFAULT_FONT_SIZE * this.theme.ui_scale()).round();
                    this.adjust_font_size(default_fs - this.font_size, cx);
                    return;
                }

                if this.any_child_editor_focused(window, cx) {
                    return;
                }

                if key == "escape" {
                    if this.search_open {
                        this.close_search(cx);
                    } else {
                        this.finish_with(None, window, cx);
                    }
                } else if ctrl && shift && key == "c" {
                    this.copy_markdown(cx);
                } else if ctrl && key == "c" {
                    this.copy_all(cx);
                } else if ctrl && key == "v" {
                    this.paste_from_clipboard(cx);
                } else if key == "tab" {
                    this.cycle_mode(cx);
                }
            }))
            // Subtle top paper accent ribbon when tinted
            .when_some(pal.accent_strip, |root, strip_hex| {
                root.child(div().w_full().h(px(2.5)).flex_shrink_0().bg(rgb(strip_hex)))
            })
            // Airy, balanced draggable header bar
            .when(!locked, |root| {
                root.child(
                    div()
                        .h(t.sp(44.0))
                        .w_full()
                        .px(px(14.0))
                        .bg(rgb(pal.header_bg))
                        .border_b_1()
                        .border_color(t.hairline())
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .cursor_grab()
                        .on_mouse_down(MouseButton::Left, |_, window, _| {
                            window.start_window_move();
                        })
                        // Left: icon badge + title + calm metadata pill
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .min_w_0()
                                .child(
                                    div()
                                        .size(px(24.0))
                                        .rounded(px(7.0))
                                        .bg(rgb(t.accent_bg))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            svg()
                                                .path(header_icon)
                                                .size(px(13.5))
                                                .text_color(rgb(t.accent)),
                                        ),
                                )
                                .child(
                                    div()
                                        .whitespace_nowrap()
                                        .text_size(t.fs(13.0))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(rgb(t.text_primary))
                                        .child(title_text),
                                )
                                .when_some(meta_badge, |row, badge| {
                                    row.child(
                                        div()
                                            .h(px(19.0))
                                            .px(px(6.5))
                                            .rounded(px(999.0))
                                            .bg(t.ctl_fill())
                                            .flex()
                                            .items_center()
                                            .whitespace_nowrap()
                                            .text_size(px(10.5))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(rgb(t.text_muted))
                                            .child(badge),
                                    )
                                }),
                        )
                        // Right: elevated segmented mode switcher + 4 quiet icon controls
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .p(px(2.5))
                                        .rounded(px(8.0))
                                        .bg(t.ctl_fill())
                                        .border_1()
                                        .border_color(t.hairline())
                                        .flex()
                                        .items_center()
                                        .gap(px(2.0))
                                        .child(mode_pill(
                                            "mode-table",
                                            t,
                                            "表格",
                                            mode == NoteMode::Table,
                                            cx.listener(|this, _, _, cx| {
                                                this.set_mode(NoteMode::Table, cx);
                                            }),
                                        ))
                                        .child(mode_pill(
                                            "mode-lines",
                                            t,
                                            "逐行",
                                            mode == NoteMode::Lines,
                                            cx.listener(|this, _, _, cx| {
                                                this.set_mode(NoteMode::Lines, cx);
                                            }),
                                        ))
                                        .child(mode_pill(
                                            "mode-edit",
                                            t,
                                            "编辑",
                                            mode == NoteMode::Edit,
                                            cx.listener(|this, _, _, cx| {
                                                this.set_mode(NoteMode::Edit, cx);
                                            }),
                                        )),
                                )
                                .child(div().w(px(1.0)).h(px(16.0)).bg(t.hairline()))
                                .when(mode != NoteMode::Edit && has_content, |bar| {
                                    bar.child(header_icon_btn(
                                        "sticky-search",
                                        t,
                                        "search.svg",
                                        self.search_open,
                                        if self.search_open {
                                            t.accent
                                        } else {
                                            t.text_secondary
                                        },
                                        cx.listener(|this, _, _, cx| {
                                            if this.search_open {
                                                this.close_search(cx);
                                            } else {
                                                this.open_search(cx);
                                            }
                                        }),
                                    ))
                                })
                                .child(header_icon_btn(
                                    "sticky-paste",
                                    t,
                                    "paste.svg",
                                    false,
                                    t.text_secondary,
                                    cx.listener(|this, _, _, cx| {
                                        this.paste_from_clipboard(cx);
                                    }),
                                ))
                                .child(header_icon_btn(
                                    "sticky-lock",
                                    t,
                                    "lock.svg",
                                    false,
                                    t.text_secondary,
                                    cx.listener(|this, _, window, cx| {
                                        this.toggle_click_through(window, cx);
                                    }),
                                ))
                                .child(header_icon_btn(
                                    "sticky-close",
                                    t,
                                    "close.svg",
                                    false,
                                    t.text_primary,
                                    cx.listener(|this, _, window, cx| {
                                        this.finish_with(None, window, cx);
                                    }),
                                )),
                        ),
                )
            })
            // Refined inline Search / Filter bar
            .when(
                !locked && self.search_open && mode != NoteMode::Edit,
                |root| {
                    let search_ed = self.search_input.clone();
                    root.child(
                        div()
                            .w_full()
                            .px(px(14.0))
                            .py(px(8.0))
                            .bg(rgb(pal.header_bg))
                            .border_b_1()
                            .border_color(t.hairline())
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px(px(10.0))
                                    .py(px(4.5))
                                    .rounded(px(8.0))
                                    .bg(rgb(pal.card_bg))
                                    .border_1()
                                    .border_color(rgb(t.accent_border))
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(
                                        svg()
                                            .path("search.svg")
                                            .size(px(13.0))
                                            .text_color(rgb(t.text_muted)),
                                    )
                                    .child(div().flex_1().min_w_0().child(search_ed)),
                            )
                            .when_some(search_match_label, |bar, lbl| {
                                bar.child(
                                    div()
                                        .whitespace_nowrap()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(t.text_muted))
                                        .child(lbl),
                                )
                            })
                            .child(header_icon_btn(
                                "sticky-search-clear",
                                t,
                                "close.svg",
                                false,
                                t.text_secondary,
                                cx.listener(|this, _, _, cx| {
                                    this.close_search(cx);
                                }),
                            )),
                    )
                },
            )
            // Main Content Canvas
            .child(match mode {
                NoteMode::Table => self.render_table_body(pal, cx).into_any_element(),
                NoteMode::Lines => self.render_lines_body(pal, cx).into_any_element(),
                NoteMode::Edit => self.render_edit_body(pal, cx).into_any_element(),
            })
            // Calm, spacious Footer Action Bar
            .when(!locked, |root| {
                root.child(
                    div()
                        .h(t.sp(42.0))
                        .w_full()
                        .px(px(14.0))
                        .bg(rgb(pal.header_bg))
                        .border_t_1()
                        .border_color(t.hairline())
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        // Left: tactile paper-tint dots + typography & opacity micro-controls
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div().flex().items_center().gap(px(5.0)).children(
                                        NoteTint::ALL.into_iter().enumerate().map(
                                            |(idx, tint_opt)| {
                                                let active = current_tint == tint_opt;
                                                div()
                                                    .id(("sticky-tint", idx))
                                                    .size(px(15.0))
                                                    .rounded_full()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .border_1()
                                                    .border_color(if active {
                                                        Hsla::from(rgb(t.accent))
                                                    } else {
                                                        Hsla::from(rgba(0x00000000))
                                                    })
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.tint = tint_opt;
                                                        cx.notify();
                                                    }))
                                                    .child(
                                                        div()
                                                            .size(px(10.0))
                                                            .rounded_full()
                                                            .bg(rgb(tint_opt.swatch_hex(is_dark)))
                                                            .border_1()
                                                            .border_color(t.hairline_strong()),
                                                    )
                                            },
                                        ),
                                    ),
                                )
                                .child(div().w(px(1.0)).h(px(14.0)).bg(t.hairline()))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(footer_subtle_btn(
                                            "sticky-font-dec",
                                            t,
                                            "A-",
                                            false,
                                            cx.listener(|this, _, _, cx| {
                                                this.adjust_font_size(-1.0, cx);
                                            }),
                                        ))
                                        .child(footer_subtle_btn(
                                            "sticky-font-inc",
                                            t,
                                            "A+",
                                            false,
                                            cx.listener(|this, _, _, cx| {
                                                this.adjust_font_size(1.0, cx);
                                            }),
                                        ))
                                        .child(footer_subtle_btn(
                                            "sticky-opacity",
                                            t,
                                            format!("{opacity_pct}%"),
                                            opacity_pct < 100,
                                            cx.listener(|this, _, _, cx| {
                                                this.cycle_opacity(cx);
                                            }),
                                        )),
                                ),
                        )
                        // Right: context-aware secondary actions + crisp primary copy CTA
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .when(mode == NoteMode::Table && has_content, |bar| {
                                    bar.child(footer_subtle_btn(
                                        "sticky-toggle-hdr",
                                        t,
                                        "首行表头",
                                        has_header,
                                        cx.listener(|this, _, _, cx| {
                                            this.toggle_header_row(cx);
                                        }),
                                    ))
                                    .child(footer_subtle_btn(
                                        "sticky-copy-md",
                                        t,
                                        "Markdown",
                                        false,
                                        cx.listener(|this, _, _, cx| {
                                            this.copy_markdown(cx);
                                        }),
                                    ))
                                })
                                .when(mode == NoteMode::Edit && has_content, |bar| {
                                    bar.child(footer_subtle_btn(
                                        "sticky-clear",
                                        t,
                                        "清空",
                                        false,
                                        cx.listener(|this, _, _, cx| {
                                            this.clear_content(cx);
                                        }),
                                    ))
                                })
                                .when(has_content, |bar| {
                                    bar.child(footer_subtle_icon_btn(
                                        "sticky-to-image",
                                        t,
                                        "capture-annotate.svg",
                                        "转贴图",
                                        cx.listener(move |this, _, window, cx| {
                                            this.finish_with(
                                                Some(StickyNoteAction::PinAsImage(
                                                    pin_img_text.clone(),
                                                )),
                                                window,
                                                cx,
                                            );
                                        }),
                                    ))
                                    .child(
                                        footer_primary_btn(
                                            "sticky-copy-all",
                                            t,
                                            if mode == NoteMode::Table {
                                                "复制表格"
                                            } else {
                                                "复制全文"
                                            },
                                            cx.listener(|this, _, _, cx| {
                                                this.copy_all(cx);
                                            }),
                                        ),
                                    )
                                }),
                        ),
                )
            })
            // Sleek floating pill toast above the footer (never crowds or shifts controls)
            .when_some(toast.filter(|_| !locked), |root, fb| {
                let (pill_bg, pill_fg, icon_color) = if fb.is_error {
                    (t.danger, 0xFFFFFFu32, 0xFFFFFFu32)
                } else if t.is_dark {
                    (0xF3F4F6, 0x18191C, t.success)
                } else {
                    (0x1C1E24, 0xFAFAFA, 0x5CE1A6)
                };
                root.child(
                    div()
                        .absolute()
                        .bottom(px(52.0))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(px(12.0))
                                .py(px(6.0))
                                .rounded(px(999.0))
                                .bg(rgb(pill_bg))
                                .shadow(t.card_shadows())
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    svg()
                                        .path(if fb.is_error {
                                            "close.svg"
                                        } else {
                                            "dialog-ok.svg"
                                        })
                                        .size(px(12.5))
                                        .text_color(rgb(icon_color)),
                                )
                                .child(
                                    div()
                                        .whitespace_nowrap()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(pill_fg))
                                        .child(fb.message),
                                ),
                        ),
                )
            })
            // Floating unlock button when click-through locked
            .when(locked, |root| {
                root.child(
                    div()
                        .id("sticky-unlock-badge")
                        .absolute()
                        .top(px(8.0))
                        .right(px(8.0))
                        .size(px(28.0))
                        .rounded(px(8.0))
                        .bg(t.primary_pill_bg())
                        .shadow(t.accent_cta_shadows())
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_click_through(window, cx);
                        }))
                        .child(
                            svg()
                                .path("unlock.svg")
                                .size(px(14.0))
                                .text_color(rgb(t.accent_fg)),
                        ),
                )
            })
            .when(!locked, |root| {
                root.child(crate::ui::window_frame::resize_handles())
            })
    }
}

fn column_letter(mut idx: usize) -> String {
    let mut out = Vec::new();
    loop {
        out.push((b'A' + (idx % 26) as u8) as char);
        if idx < 26 {
            break;
        }
        idx = idx / 26 - 1;
    }
    out.into_iter().rev().collect()
}

fn truncate_inline(s: &str, max_chars: usize) -> String {
    let single_line = s.replace(['\r', '\n'], " ");
    let trimmed = single_line.trim();
    let mut out = String::new();
    for (i, ch) in trimmed.chars().enumerate() {
        if i >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn hex_rgb_to_rgba_u8(hex: u32) -> [u8; 4] {
    [
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
        255,
    ]
}

fn mode_pill(
    id: &'static str,
    t: &StudioTheme,
    label: &'static str,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let pill_bg = if active {
        t.segmented_pill_bg()
    } else {
        rgba(0x00000000).into()
    };
    let hover_fg = t.text_primary;
    div()
        .id(id)
        .h(px(23.0))
        .px(px(10.0))
        .rounded(px(6.0))
        .bg(pill_bg)
        .when(active, |d| {
            d.border_1()
                .border_color(t.hairline())
                .shadow(t.raised_pill_shadows())
        })
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .text_size(px(11.5))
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
        .cursor_pointer()
        .hover(move |s| s.text_color(rgb(hover_fg)))
        .on_click(on_click)
        .child(label)
}

fn footer_subtle_btn(
    id: &'static str,
    t: &StudioTheme,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let active_bg = t.ctl_active();
    div()
        .id(id)
        .h(px(25.0))
        .px(px(8.5))
        .rounded(px(7.0))
        .bg(if active {
            rgb(t.accent_bg).into()
        } else {
            t.ctl_fill()
        })
        .border_1()
        .border_color(if active {
            rgb(t.accent_border).into()
        } else {
            t.hairline()
        })
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .text_size(px(11.5))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(if active { t.accent } else { t.text_secondary }))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .on_click(on_click)
        .child(label.into())
}

fn footer_subtle_icon_btn(
    id: &'static str,
    t: &StudioTheme,
    icon: &'static str,
    label: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let active_bg = t.ctl_active();
    div()
        .id(id)
        .h(px(25.0))
        .px(px(8.5))
        .rounded(px(7.0))
        .bg(t.ctl_fill())
        .border_1()
        .border_color(t.hairline())
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.5))
        .whitespace_nowrap()
        .text_size(px(11.5))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(t.text_secondary))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .on_click(on_click)
        .child(
            svg()
                .path(icon)
                .size(px(12.0))
                .text_color(rgb(t.text_secondary)),
        )
        .child(label)
}

fn footer_primary_btn(
    id: &'static str,
    t: &StudioTheme,
    label: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.primary_pill_hover_bg();
    let active_bg = rgb(theme::mix_rgb(t.accent, 0x000000, 0.18));
    div()
        .id(id)
        .h(px(26.0))
        .px(px(11.0))
        .rounded(px(7.5))
        .bg(t.primary_pill_bg())
        .shadow(t.accent_cta_shadows())
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .whitespace_nowrap()
        .text_size(px(11.5))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(t.accent_fg))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .on_click(on_click)
        .child(
            svg()
                .path("edit-copy.svg")
                .size(px(12.0))
                .text_color(rgb(t.accent_fg)),
        )
        .child(label)
}

fn header_icon_btn(
    id: &'static str,
    t: &StudioTheme,
    icon: &'static str,
    active: bool,
    color_hex: u32,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let active_bg = t.ctl_active();
    div()
        .id(id)
        .size(px(27.0))
        .rounded(px(7.0))
        .when(active, |d| {
            d.bg(rgb(t.accent_bg))
                .border_1()
                .border_color(rgb(t.accent_border))
        })
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .on_click(on_click)
        .child(svg().path(icon).size(px(14.0)).text_color(rgb(color_hex)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_letter_matches_spreadsheet_naming() {
        assert_eq!(column_letter(0), "A");
        assert_eq!(column_letter(25), "Z");
        assert_eq!(column_letter(26), "AA");
        assert_eq!(column_letter(27), "AB");
    }

    #[test]
    fn initial_window_size_scales_and_clamps_to_screen() {
        let table = ParsedTable::detect("A\tB\tC\n1\t2\t3\n4\t5\t6").unwrap();
        let ((w, h), (mw, mh)) = resolve_initial_window_size(
            "A\tB\tC\n1\t2\t3",
            Some(&table),
            Some((1920.0, 1080.0)),
            1.0,
        );
        assert!(w >= mw && w <= 860.0);
        assert!(h >= mh && h <= 580.0);

        let ((small_w, small_h), _) =
            resolve_initial_window_size("short", None, Some((600.0, 400.0)), 1.0);
        assert!(small_w <= 516.0);
        assert!(small_h <= 328.0);
    }
}
