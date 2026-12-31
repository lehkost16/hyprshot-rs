//! Toggleable, persistent, multi-tab floating working sticky note (`StickyNoteView`).
//!
//! Designed around real scratchpad usage:
//! - One hotkey (`slate note`) toggles show/hide immediately without losing work.
//! - Multi-tab scratchpad backed by `<data_local_dir>/slate/notes/workspace.json`.
//! - Opens sized to full content (up to screen limit) with native 8-direction resize on Linux/macOS.
//! - Text mode is always editable with hover `[✓] [复制]` micro-actions per logical line;
//!   table mode copies cells in 0ms and restores the pre-click clipboard on double-click edit.

mod structured_view;
mod table_view;
mod text_view;
mod theme;

use self::theme::{NoteTint, NoteTintExt, hex_rgb_to_rgba_u8, ink_alpha, surface_alpha};
use anyhow::Result;
#[cfg(target_os = "windows")]
use gpui::MouseMoveEvent;
use gpui::{
    AnyView, App, AppContext, Application, Bounds, Context, Entity, FocusHandle, Focusable,
    IntoElement, KeyDownEvent, MouseButton, MouseUpEvent, Render, ScrollDelta, ScrollWheelEvent,
    SharedString, Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind,
    WindowOptions, div, prelude::*, px, rgb, size, svg,
};
use slate_core::note_format::{
    ChecklistRow, DetectedFormatKind, ParsedNote, append_checklist_item, detect_note_format,
    update_checklist_item_in_text, update_kv_entry_in_text,
};
use slate_core::note_store::{
    StickyTab, StickyWorkspace, TableState, is_line_checked, load_workspace, now_unix_secs,
    save_workspace,
};
use slate_core::stage as ipc;
use slate_core::table::ParsedTable;
use slate_ui::assets::SlateAssets as EditorAssets;
use slate_ui::clipboard::{
    copy_text_to_clipboard, read_html_from_clipboard, read_text_from_clipboard,
};
use slate_ui::ui::text_input::{HoveredLogicalLine, TextEditor, TextEditorEvent};
use slate_ui::ui::theme::{self as ui_theme, StudioTheme, with_alpha};
use std::collections::BTreeSet;
use std::time::Duration;

pub use slate_core::note_store::{
    StickyNoteSummary, activate_sticky_tab, append_sticky_workspace, list_sticky_notes,
    remove_sticky_tab, rename_sticky_tab, seed_sticky_workspace, set_sticky_workspace_position,
    sticky_workspace_has_content, sticky_workspace_position,
};
pub use slate_core::stage::{StageIpcCommand, send_stage_ipc};

const MIN_WINDOW_W: f32 = 340.0;
const MIN_WINDOW_H: f32 = 160.0;
const WORKING_HEADER_H: f32 = 36.0;
const EPHEMERAL_HEADER_H: f32 = 28.0;
const MIN_FONT_SIZE: f32 = 12.0;
const MAX_FONT_SIZE: f32 = 22.0;
const SYNC_SAVE_MAX_BYTES: usize = 8192;
const DEFERRED_CLICK_COPY_MS: u64 = 220;

/// Returns true only when a plain single click on an already-focused window should
/// schedule a deferred clipboard copy (preventing focus-clicks and double-clicks from
/// clobbering the user's clipboard).
pub(crate) fn should_defer_single_click_copy(
    window_active: bool,
    click_count: usize,
    drag_moved: bool,
) -> bool {
    window_active && click_count == 1 && !drag_moved
}

fn chrome_scale(t: &StudioTheme) -> f32 {
    // Cap header chrome scaling so floating card titlebars stay compact on large desktop fonts.
    t.ui_scale().min(1.12)
}

fn header_px(t: &StudioTheme, base: f32) -> gpui::Pixels {
    px((base * chrome_scale(t)).round())
}

/// Shared line-number gutter width across search, KV, checklist, and code views
/// so the vertical sidebar rule stays aligned when switching views.
pub(crate) fn gutter_col_width(max_line_no: usize, ui_scale: f32) -> f32 {
    ((max_line_no.max(1).to_string().len().max(2) as f32) * (9.0 * ui_scale) + 22.0 * ui_scale)
        .max(40.0 * ui_scale)
        .round()
}

#[derive(Clone, Debug)]
pub struct EphemeralPinSeed {
    pub content: String,
    pub html: Option<String>,
    pub force_table: bool,
}

pub type WindowPositionQuery = std::sync::Arc<dyn Fn() -> Option<(String, i32, i32)> + Send + Sync>;

#[derive(Clone, Default)]
pub struct StickyNoteOptions {
    pub screen_size: Option<(f32, f32)>,
    pub query_window_position: Option<WindowPositionQuery>,
    /// Default appearance and clipboard formatting loaded from `[stage]`.
    pub stage_preferences: slate_ui::StagePreferences,
    /// When `Some`, runs as an independent ephemeral pin card (no workspace history or singleton).
    pub ephemeral: Option<EphemeralPinSeed>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InlineEditTarget {
    Cell(usize, usize),
    Kv(usize),
    Checklist(usize),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TableSelection {
    pub(crate) anchor: (usize, usize),
    pub(crate) cells: BTreeSet<(usize, usize)>,
}

impl TableSelection {
    pub(crate) fn single(row: usize, col: usize) -> Self {
        let mut cells = BTreeSet::new();
        cells.insert((row, col));
        Self {
            anchor: (row, col),
            cells,
        }
    }

    pub(crate) fn contains(&self, row: usize, col: usize) -> bool {
        self.cells.contains(&(row, col))
    }

    pub(crate) fn len(&self) -> usize {
        self.cells.len()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum CopiedFlash {
    Cell(usize, usize),
    Selection,
    Line(usize),
    KvKey(usize),
    KvVal(usize),
    Checklist(usize),
    CodeLine(usize),
    All,
}

#[derive(Clone)]
struct ToastFeedback {
    message: String,
    is_error: bool,
}

#[cfg(target_os = "windows")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum WinEdge {
    Right,
    Bottom,
    BottomRight,
}

#[cfg(target_os = "windows")]
#[derive(Clone, Copy)]
struct WinResizeDrag {
    edge: WinEdge,
    start_x: f32,
    start_y: f32,
    start_w: f32,
    start_h: f32,
}

#[derive(Clone, Copy, Debug)]
struct ScreenFitLayout {
    win_size: (f32, f32),
    min_size: (f32, f32),
    fit_scale: f32,
    compact: bool,
}

/// Scales table column widths proportionally into `max_w` while accounting for the exact
/// rendered horizontal cell padding so short tokens (e.g. `Wayland`, `OCR-MNN`) never wrap mid-word.
pub(crate) fn fit_table_column_widths(
    tbl: &ParsedTable,
    eff_fs: f32,
    max_w: f32,
    ui_scale: f32,
    compact: bool,
) -> Vec<f32> {
    let cols = tbl.col_count();
    if cols == 0 {
        return Vec::new();
    }
    let cell_px = (if compact { 12.0 } else { 16.0 } * ui_scale).round();
    let pad_x_total = cell_px * 2.0 + 1.0;
    let char_px = (eff_fs * 0.68).max(7.5);
    let min_natural = (eff_fs * 4.5 + pad_x_total * 0.5)
        .clamp(68.0 * ui_scale, 116.0 * ui_scale)
        .round();
    let max_natural = (eff_fs * 22.0 + pad_x_total)
        .clamp(260.0 * ui_scale, 440.0 * ui_scale)
        .round();
    let sort_reserve = (14.0 * ui_scale).round();
    let extra_margin = (8.0 * ui_scale).round();

    let mut widths: Vec<f32> = (0..cols)
        .map(|col| {
            let mut max_units = 4.0f32;
            let mut header_is_widest = false;
            for (row_idx, row) in tbl.rows.iter().enumerate() {
                if let Some(cell) = row.get(col) {
                    for line in cell.lines() {
                        let u = slate_core::table::visual_width_units(line);
                        if u > max_units {
                            max_units = u;
                            header_is_widest = tbl.has_header && row_idx == 0;
                        }
                    }
                }
            }
            let header_pad = if header_is_widest { sort_reserve } else { 0.0 };
            (max_units * char_px + pad_x_total + extra_margin + header_pad)
                .clamp(min_natural, max_natural)
                .round()
        })
        .collect();

    let total: f32 = widths.iter().sum();
    if total <= max_w {
        return widths;
    }
    let min_col = (64.0 * ui_scale).round();
    let ratio = max_w / total.max(1.0);
    for w in &mut widths {
        *w = (*w * ratio).max(min_col).floor();
    }
    let excess = widths.iter().sum::<f32>() - max_w;
    if excess > 1.0 {
        let reducible: f32 = widths.iter().map(|&w| (w - min_col).max(0.0)).sum();
        if reducible > 1.0 {
            let take = (excess / reducible).min(1.0);
            for w in &mut widths {
                let slack = (*w - min_col).max(0.0);
                *w = (*w - slack * take).floor();
            }
        }
    }
    widths
}

fn wrapped_line_count(text: &str, max_units_per_line: f32) -> f32 {
    let cap = max_units_per_line.max(8.0);
    let mut rows = 0.0f32;
    for line in text.lines() {
        let units = slate_core::table::visual_width_units(line);
        rows += if units <= 0.1 {
            1.0
        } else {
            (units / cap).ceil()
        };
    }
    rows.max(1.0)
}

#[allow(clippy::too_many_arguments)]
fn estimate_note_box(
    text: &str,
    parsed: &ParsedNote,
    show_table: Option<&ParsedTable>,
    raw_override: bool,
    eff_fs: f32,
    s: f32,
    header_h: f32,
    max_w: f32,
    compact: bool,
    expand_wide: bool,
) -> (f32, f32) {
    let min_h = (MIN_WINDOW_H * s).round();
    let bottom_cap_h = (11.0 * s).round();

    if let Some(tbl) = show_table {
        let col_widths = fit_table_column_widths(tbl, eff_fs, max_w - 2.0, s, compact);
        let grid_w: f32 = col_widths.iter().sum::<f32>() + 2.0;
        let line_h = (eff_fs * if compact { 1.40 } else { 1.54 }).round();
        let pad_x = 2.0 * (if compact { 12.0 } else { 16.0 } * s).round() + 1.0;
        let row_pad = 2.0 * (if compact { 8.0 } else { 12.0 } * s).round();
        let char_px = (eff_fs * 0.66).max(7.2);
        let rows_h: f32 = tbl
            .rows
            .iter()
            .map(|row| {
                let max_lines = row
                    .iter()
                    .enumerate()
                    .map(|(ci, c)| {
                        let cw = col_widths.get(ci).copied().unwrap_or(100.0);
                        let avail_units = ((cw - pad_x) / char_px).max(6.0);
                        wrapped_line_count(c, avail_units)
                    })
                    .fold(1.0f32, f32::max);
                max_lines * line_h + row_pad + 1.0
            })
            .sum();
        return (
            grid_w.max(380.0 * s).min(max_w),
            (rows_h + header_h + bottom_cap_h + 4.0).max(min_h),
        );
    }

    if !raw_override {
        match parsed {
            ParsedNote::KeyValue { entries, .. } => {
                let char_px = eff_fs * 0.58;
                let max_key = entries
                    .iter()
                    .map(|e| slate_core::table::visual_width_units(&e.key))
                    .fold(6.0f32, f32::max)
                    .clamp(6.0, 22.0);
                let key_w = (max_key * (13.0 * s) * 0.60 + 32.0 * s)
                    .clamp(96.0 * s, 232.0 * s)
                    .round();
                let val_cap = if expand_wide { 120.0 } else { 44.0 };
                let max_val = entries
                    .iter()
                    .map(|e| slate_core::table::visual_width_units(&e.copy_value))
                    .fold(14.0f32, f32::max)
                    .clamp(14.0, val_cap);
                let w_cap = if expand_wide {
                    (max_w * 0.96).max(700.0 * s)
                } else {
                    (700.0 * s).min(max_w)
                };
                let val_w =
                    (max_val * char_px + 36.0 * s).clamp(210.0 * s, (w_cap - key_w).max(220.0 * s));
                let w = (key_w + val_w + 4.0).clamp(400.0 * s, w_cap);
                let val_units = ((w - key_w - 32.0 * s) / char_px).max(12.0);
                let line_h = (eff_fs * if compact { 1.42 } else { 1.56 }).round();
                let row_pad = 2.0 * (if compact { 8.0 } else { 12.0 } * s).round();
                let rows_h: f32 = entries
                    .iter()
                    .map(|e| wrapped_line_count(&e.copy_value, val_units) * line_h + row_pad + 1.0)
                    .sum();
                return (w, (rows_h + header_h + bottom_cap_h + 4.0).max(min_h));
            }
            ParsedNote::Checklist { rows } => {
                let char_px = eff_fs * 0.58;
                let unit_cap = if expand_wide { 120.0 } else { 48.0 };
                let max_units = rows
                    .iter()
                    .map(|r| match r {
                        ChecklistRow::Heading { text, .. } | ChecklistRow::Item { text, .. } => {
                            slate_core::table::visual_width_units(text)
                        }
                    })
                    .fold(18.0f32, f32::max)
                    .clamp(18.0, unit_cap);
                let w_cap = if expand_wide {
                    (max_w * 0.94).max(620.0 * s)
                } else {
                    (620.0 * s).min(max_w)
                };
                let w = (max_units * char_px + 84.0 * s).clamp(380.0 * s, w_cap);
                let avail_units = ((w - 84.0 * s) / char_px).max(14.0);
                let line_h = (eff_fs * if compact { 1.42 } else { 1.56 }).round();
                let row_pad = 2.0 * (if compact { 8.0 } else { 12.0 } * s).round();
                let rows_h: f32 = rows
                    .iter()
                    .map(|r| match r {
                        ChecklistRow::Heading { .. } => {
                            if compact {
                                (28.0 * s).round()
                            } else {
                                (34.0 * s).round()
                            }
                        }
                        ChecklistRow::Item { text, .. } => {
                            wrapped_line_count(text, avail_units) * line_h + row_pad + 1.0
                        }
                    })
                    .sum();
                return (
                    w,
                    (rows_h + header_h + (40.0 * s).round() + bottom_cap_h + 4.0).max(200.0 * s),
                );
            }
            ParsedNote::Code(code) => {
                let code_fs = (eff_fs - 0.5).max(11.5);
                let unit_cap = if expand_wide { 140.0 } else { 74.0 };
                let max_units = code
                    .lines
                    .iter()
                    .map(|l| slate_core::table::visual_width_units(l))
                    .fold(20.0f32, f32::max)
                    .clamp(20.0, unit_cap);
                let w_cap = if expand_wide {
                    max_w
                } else {
                    (860.0 * s).min(max_w)
                };
                let w = (max_units * code_fs * 0.62 + 88.0 * s).clamp(420.0 * s, w_cap);
                let row_h = (code_fs * if compact { 1.36 } else { 1.52 }).round()
                    + if compact {
                        (4.0 * s).round()
                    } else {
                        (8.0 * s).round()
                    };
                let h = (code.lines.len().max(1) as f32 * row_h
                    + header_h
                    + (36.0 * s).round()
                    + (16.0 * s).round())
                .max(min_h);
                return (w, h);
            }
            ParsedNote::Table(_) | ParsedNote::Text => {}
        }
    }

    estimate_plain_text_size(text, eff_fs, s, header_h, max_w, compact, expand_wide)
}

fn estimate_plain_text_size(
    text: &str,
    eff_fs: f32,
    s: f32,
    header_h: f32,
    max_w: f32,
    compact: bool,
    expand_wide: bool,
) -> (f32, f32) {
    if text.trim().is_empty() {
        return ((540.0 * s).round(), (360.0 * s).round());
    }
    let char_px = eff_fs * 0.58;
    let unit_cap = if expand_wide { 130.0 } else { 56.0 };
    let max_units = text
        .lines()
        .map(slate_core::table::visual_width_units)
        .fold(20.0f32, f32::max)
        .clamp(22.0, unit_cap);
    let pad_x = if compact {
        (30.0 * s).round()
    } else {
        (44.0 * s).round()
    };
    let w_cap = if expand_wide {
        (max_w * 0.94).max(680.0 * s)
    } else {
        (680.0 * s).min(max_w)
    };
    let w = (max_units * char_px + pad_x).clamp(380.0 * s, w_cap);
    let avail_units = ((w - pad_x) / char_px).max(16.0);
    let vis_lines = wrapped_line_count(text, avail_units);
    let line_h = (eff_fs * 1.45).round();
    let pad_y = if compact {
        (22.0 * s).round()
    } else {
        (36.0 * s).round()
    };
    let h = (vis_lines * line_h + header_h + pad_y).max(180.0 * s);
    (w, h)
}

/// Screen-first adaptive sizing:
/// 1. Short/normal notes stay at full HiDPI font size and comfortable width.
/// 2. Long/tall notes widen up to 92% screen width first to flatten line wraps.
/// 3. If still taller than 90% screen height, switch to compact spacing and scale
///    compact row spacing while keeping font scale fixed at `1.0` (scrolling beats tiny text).
#[allow(clippy::too_many_arguments)]
fn compute_screen_fit_layout(
    text: &str,
    parsed: &ParsedNote,
    show_table: Option<&ParsedTable>,
    raw_override: bool,
    font_size: f32,
    screen_size: Option<(f32, f32)>,
    ui_scale: f32,
    is_ephemeral: bool,
) -> ScreenFitLayout {
    let s = ui_scale.clamp(1.0, 1.3);
    let base_fs = font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE) * s;
    let min_w = (MIN_WINDOW_W * s).round();
    let min_h = (MIN_WINDOW_H * s).round();
    let base_hdr = if is_ephemeral {
        EPHEMERAL_HEADER_H
    } else {
        WORKING_HEADER_H
    };
    let header_h = (base_hdr * s.min(1.12)).round();

    let (max_w, max_h) = screen_size
        .filter(|&(w, h)| w.is_finite() && h.is_finite() && w > 200.0 && h > 200.0)
        .map(|(sw, sh)| {
            (
                (sw * 0.72).floor().min(1120.0),
                (sh * 0.74).floor().min(760.0),
            )
        })
        .unwrap_or((1120.0, 760.0));

    let (mut best_w, mut best_h) = estimate_note_box(
        text,
        parsed,
        show_table,
        raw_override,
        base_fs.round(),
        s,
        header_h,
        max_w,
        false,
        false,
    );
    let best_scale = 1.0f32;
    let mut best_compact = false;

    if best_h > max_h {
        let (wide_w, wide_h) = estimate_note_box(
            text,
            parsed,
            show_table,
            raw_override,
            base_fs.round(),
            s,
            header_h,
            max_w,
            false,
            true,
        );
        best_w = wide_w;
        best_h = wide_h;
    }

    if best_h > max_h {
        best_compact = true;
        let (cw, ch) = estimate_note_box(
            text,
            parsed,
            show_table,
            raw_override,
            base_fs.round(),
            s,
            header_h,
            max_w,
            true,
            true,
        );
        best_w = cw;
        best_h = ch;
    }

    let w = best_w.min(max_w).max(min_w.min(max_w)).round();
    let h = best_h.min(max_h).max(min_h.min(max_h)).round();
    ScreenFitLayout {
        win_size: (w, h),
        min_size: (min_w.min(w), min_h.min(h)),
        fit_scale: best_scale,
        compact: best_compact,
    }
}

fn resolve_tab_layout(
    tab: &StickyTab,
    parsed: &ParsedNote,
    table: Option<&ParsedTable>,
    font_size: f32,
    screen_size: Option<(f32, f32)>,
    ui_scale: f32,
    is_ephemeral: bool,
) -> ScreenFitLayout {
    let auto = compute_screen_fit_layout(
        &tab.content,
        parsed,
        table,
        tab.raw_override,
        font_size,
        screen_size,
        ui_scale,
        is_ephemeral,
    );
    if let Some((cw, ch)) = tab.custom_size {
        let (max_w, max_h) = screen_size
            .filter(|&(w, h)| w > 200.0 && h > 200.0)
            .map(|(sw, sh)| ((sw * 0.92).floor(), (sh * 0.90).floor()))
            .unwrap_or((1800.0, 1200.0));
        let (min_w, min_h) = auto.min_size;
        let w = cw.clamp(min_w, max_w.max(min_w)).round();
        let h = ch.clamp(min_h, max_h.max(min_h)).round();
        ScreenFitLayout {
            win_size: (w, h),
            min_size: (min_w.min(w), min_h.min(h)),
            fit_scale: auto.fit_scale,
            compact: auto.compact,
        }
    } else {
        auto
    }
}

fn build_ephemeral_workspace(
    seed: &EphemeralPinSeed,
    stage_prefs: &slate_ui::StagePreferences,
) -> StickyWorkspace {
    let mut sp = stage_prefs.clone();
    sp.sanitize();
    let html_tbl = seed.html.as_deref().and_then(ParsedTable::from_html);
    let (content, view_as_table, has_header, raw_override) =
        if !sp.auto_format_clipboard && !seed.force_table {
            (seed.content.clone(), false, false, true)
        } else if let Some(tbl) = html_tbl {
            (tbl.to_tsv(), true, tbl.has_header, false)
        } else if let Some(tbl) = ParsedTable::detect(&seed.content) {
            (seed.content.clone(), true, tbl.has_header, false)
        } else if seed.force_table {
            let tbl = ParsedTable::parse_forced(&seed.content);
            (seed.content.clone(), true, tbl.has_header, false)
        } else {
            (seed.content.clone(), false, false, false)
        };
    StickyWorkspace {
        tabs: vec![StickyTab {
            id: "ephemeral".to_string(),
            title: None,
            content,
            view_as_table,
            has_header,
            raw_override,
            custom_size: None,
            updated_at: now_unix_secs(),
        }],
        active_tab: 0,
        tint: sp.note_tint(),
        font_size: sp.default_font_size,
        opacity: crate::shell::clamp_card_opacity(sp.default_opacity),
        monospace: sp.default_monospace,
        window_pos: None,
        layout_version: StickyWorkspace::default().layout_version,
    }
}

pub fn run_sticky_note_window(options: StickyNoteOptions) -> Result<()> {
    let mut stage_prefs = options.stage_preferences.clone();
    stage_prefs.sanitize();
    let is_ephemeral = options.ephemeral.is_some();
    let ws = match options.ephemeral.as_ref() {
        Some(seed) => build_ephemeral_workspace(seed, &stage_prefs),
        None => slate_core::load_workspace_with_defaults(
            stage_prefs.note_tint(),
            stage_prefs.default_font_size,
            stage_prefs.default_opacity,
            stage_prefs.default_monospace,
        ),
    };
    let active = &ws.tabs[ws.active_tab];
    let parsed_init = detect_note_format(&active.content);
    let detected = active.view_as_table.then(|| match &parsed_init {
        ParsedNote::Table(t) => t.clone(),
        _ => ParsedTable::parse_forced(&active.content),
    });
    let ui_scale = StudioTheme::detect_with_ui_scale().ui_scale();
    let opt_screen = options.screen_size;
    let query_window_position = options.query_window_position;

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
        let layout = resolve_tab_layout(
            &ws.tabs[ws.active_tab],
            &parsed_init,
            detected.as_ref(),
            ws.font_size,
            screen_size,
            ui_scale,
            is_ephemeral,
        );
        let (win_w, win_h) = layout.win_size;
        let (min_w, min_h) = layout.min_size;
        let bounds = Bounds::centered(None, size(px(win_w), px(win_h)), cx);

        #[cfg(target_os = "windows")]
        let kind = WindowKind::PopUp;
        #[cfg(not(target_os = "windows"))]
        let kind = WindowKind::Floating;

        let _ = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(min_w), px(min_h))),
                app_id: Some(slate_core::paths::APP_ID.into()),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some(
                        if is_ephemeral {
                            "Slate 浮卡"
                        } else {
                            "Slate 工作便贴"
                        }
                        .into(),
                    ),
                    ..Default::default()
                }),
                window_background: WindowBackgroundAppearance::Transparent,
                window_decorations: Some(WindowDecorations::Client),
                kind,
                is_resizable: true,
                focus: true,
                ..Default::default()
            },
            |window, cx| {
                slate_ui::window_ext::configure_floating_window(window);
                #[cfg(target_os = "windows")]
                window.activate_window();
                cx.new(|cx| {
                    StickyNoteView::new(
                        cx,
                        ws,
                        stage_prefs.clone(),
                        is_ephemeral,
                        screen_size,
                        layout,
                        query_window_position,
                    )
                })
            },
        );
        cx.activate(true);
    });
    Ok(())
}

pub(crate) struct StickyNoteView {
    focus_handle: FocusHandle,
    pub(crate) theme: StudioTheme,
    ws: StickyWorkspace,
    stage_preferences: slate_ui::StagePreferences,
    is_ephemeral: bool,
    switcher_open: bool,
    actions_menu_open: bool,
    renaming_tab: Option<usize>,
    pending_ipc: std::collections::VecDeque<StageIpcCommand>,
    _ipc_server: Option<ipc::StageIpcServer>,
    #[allow(dead_code)]
    screen_size: Option<(f32, f32)>,
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    min_win_size: (f32, f32),
    expected_auto_size: (f32, f32),
    last_win_size: (f32, f32),
    resize_grace_frames: u8,
    query_window_position: Option<WindowPositionQuery>,
    #[cfg(target_os = "windows")]
    win_resize: Option<WinResizeDrag>,

    pub(crate) font_size: f32,
    pub(crate) auto_fit_scale: f32,
    pub(crate) compact_layout: bool,
    pub(crate) pin_opacity: f32,
    pub(crate) monospace: bool,

    pub(crate) source_editor: Entity<TextEditor>,
    pub(crate) search_input: Entity<TextEditor>,
    pub(crate) cell_editor: Entity<TextEditor>,
    title_editor: Entity<TextEditor>,
    pub(crate) search_open: bool,
    focus_search_pending: bool,
    focus_cell_pending: bool,
    focus_title_pending: bool,
    focus_source_pending: bool,
    blur_editor_pending: bool,

    pub(crate) cached_content_empty: bool,
    pub(crate) hovered_line: Option<HoveredLogicalLine>,
    pub(crate) parsed_note: ParsedNote,
    pub(crate) detected_table: Option<TableState>,
    forced_table: Option<TableState>,
    pub(crate) editing_item: Option<InlineEditTarget>,
    pub(crate) pending_copy_gen: u64,
    pub(crate) selected_cells: Option<TableSelection>,
    pub(crate) table_drag_anchor: Option<(usize, usize)>,
    pub(crate) table_drag_moved: bool,
    pub(crate) table_drag_had_focus: bool,
    pub(crate) hovered_table_row: Option<usize>,
    pub(crate) hide_done_items: bool,
    pub(crate) code_wrap: bool,

    pub(crate) copied_flash: Option<CopiedFlash>,
    flash_gen: u64,
    toast: Option<ToastFeedback>,
    toast_gen: u64,
    save_gen: u64,
}

impl Focusable for StickyNoteView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl StickyNoteView {
    fn new(
        cx: &mut Context<Self>,
        ws: StickyWorkspace,
        stage_preferences: slate_ui::StagePreferences,
        is_ephemeral: bool,
        screen_size: Option<(f32, f32)>,
        initial_layout: ScreenFitLayout,
        query_window_position: Option<WindowPositionQuery>,
    ) -> Self {
        let theme = StudioTheme::detect_with_ui_scale();
        let ui_scale = theme.ui_scale();
        let font_size = ws.font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        let auto_fit_scale = initial_layout.fit_scale;
        let compact_layout = initial_layout.compact;
        let eff_font_px = (font_size * ui_scale * auto_fit_scale).round().max(11.5);
        let pin_opacity = crate::shell::clamp_card_opacity(ws.opacity);
        let monospace = ws.monospace;

        let active = ws.tabs[ws.active_tab].clone();
        let parsed_note = detect_note_format(&active.content);
        let (detected_table, forced_table) = parse_tab_tables(&active);
        let is_empty = active.content.trim().is_empty();
        let start_in_text =
            active.raw_override || (!active.view_as_table && !parsed_note.is_structured());

        let init_content = active.content.clone();
        let source_editor = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.apply_theme(&theme);
            ed.auto_focus = false;
            ed.fill_container = false;
            ed.soft_wrap = true;
            ed.monospace = monospace;
            ed.min_height = (108.0 * ui_scale).round();
            ed.vertical_padding = if compact_layout {
                (8.0 * ui_scale).round()
            } else {
                (12.0 * ui_scale).round()
            };
            ed.font_size = eff_font_px;
            let pal = ws.tint.palette(&theme);
            let mut g_bg = hex_rgb_to_rgba_u8(pal.gutter_bg);
            g_bg[3] = (pin_opacity.clamp(0.18, 1.0) * 255.0).round() as u8;
            ed.gutter_bg_color = Some(g_bg);
            ed.gutter_divider_color = if theme.is_dark {
                [255, 255, 255, 24]
            } else {
                [0, 0, 0, 20]
            };
            ed.show_line_numbers = !is_empty;
            ed.highlight_checked_lines = true;
            ed.enter_inserts_newline = true;
            ed.tab_inserts_tab = true;
            ed.reset(&init_content);
            ed
        });

        let search_input = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.apply_theme(&theme);
            ed.auto_focus = false;
            ed.fill_container = true;
            ed.single_line = true;
            ed.min_height = (20.0 * ui_scale).round();
            ed.font_size = (13.0 * ui_scale).round();
            ed.placeholder = "筛选内容，Esc 返回".to_string();
            ed
        });

        let cell_editor = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.apply_theme(&theme);
            ed.auto_focus = false;
            ed.fill_container = true;
            ed.single_line = false;
            ed.monospace = monospace;
            ed.min_height = (20.0 * ui_scale).round();
            ed.font_size = eff_font_px;
            ed
        });

        let title_cs = chrome_scale(&theme);
        let title_editor = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.apply_theme(&theme);
            ed.auto_focus = false;
            ed.fill_container = true;
            ed.single_line = true;
            ed.min_height = (20.0 * title_cs).round();
            ed.font_size = (12.0 * title_cs).round();
            ed.placeholder = "输入名称（留空恢复默认）".to_string();
            ed
        });

        cx.subscribe(
            &source_editor,
            |this: &mut StickyNoteView, _, ev: &TextEditorEvent, cx| match ev {
                TextEditorEvent::Changed => {
                    let content = this.source_editor.read(cx).content.clone();
                    this.cached_content_empty = content.trim().is_empty();
                    this.ws.tabs[this.ws.active_tab].content = content.clone();
                    this.refresh_parsed_table(&content);
                    // Keep focus in the editor while typing; show the banner to switch to structured view.
                    if this.cached_content_empty {
                        this.ws.tabs[this.ws.active_tab].raw_override = false;
                    } else if this.parsed_note.is_structured() {
                        this.ws.tabs[this.ws.active_tab].raw_override = true;
                    }
                    this.sync_source_editor_style(cx);
                    this.persist_workspace_smart(cx);
                    cx.notify();
                }
                TextEditorEvent::Commit => {
                    let content = this.source_editor.read(cx).content.clone();
                    this.ws.tabs[this.ws.active_tab].content = content.clone();
                    this.refresh_parsed_table(&content);
                    this.persist_workspace_smart(cx);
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
                TextEditorEvent::Cancel => this.close_search(cx),
            },
        )
        .detach();

        cx.subscribe(
            &cell_editor,
            |this: &mut StickyNoteView, _, ev: &TextEditorEvent, cx| match ev {
                TextEditorEvent::Changed => {}
                TextEditorEvent::Commit => this.commit_inline_edit(cx),
                TextEditorEvent::Cancel => {
                    this.editing_item = None;
                    this.blur_editor_pending = true;
                    cx.notify();
                }
            },
        )
        .detach();

        cx.subscribe(
            &title_editor,
            |this: &mut StickyNoteView, _, ev: &TextEditorEvent, cx| match ev {
                TextEditorEvent::Changed => {}
                TextEditorEvent::Commit => this.commit_rename_tab(cx),
                TextEditorEvent::Cancel => this.cancel_rename_tab(cx),
            },
        )
        .detach();

        let (ipc_server, ipc_rx) = if !is_ephemeral {
            match ipc::StageIpcServer::start() {
                Some((srv, rx)) => (Some(srv), Some(rx)),
                None => (None, None),
            }
        } else {
            (None, None)
        };
        if let Some(rx) = ipc_rx {
            let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
            cx.spawn(async move |this, cx| {
                loop {
                    let rx_step = rx.clone();
                    let next = cx
                        .background_executor()
                        .spawn(async move { rx_step.lock().ok().and_then(|r| r.recv().ok()) })
                        .await;
                    let Some(cmd) = next else {
                        break;
                    };
                    let alive = this
                        .update(cx, |view, cx| {
                            if matches!(cmd, StageIpcCommand::Close) {
                                view.persist_before_quit(cx);
                                cx.quit();
                                return;
                            }
                            view.pending_ipc.push_back(cmd);
                            cx.notify();
                        })
                        .is_ok();
                    if !alive {
                        break;
                    }
                }
            })
            .detach();
        }

        Self {
            focus_handle: cx.focus_handle(),
            theme,
            ws,
            stage_preferences,
            is_ephemeral,
            switcher_open: false,
            actions_menu_open: false,
            renaming_tab: None,
            pending_ipc: std::collections::VecDeque::new(),
            _ipc_server: ipc_server,
            screen_size,
            min_win_size: initial_layout.min_size,
            expected_auto_size: initial_layout.win_size,
            last_win_size: initial_layout.win_size,
            resize_grace_frames: 8,
            query_window_position,
            #[cfg(target_os = "windows")]
            win_resize: None,
            font_size,
            auto_fit_scale,
            compact_layout,
            pin_opacity,
            monospace,
            source_editor,
            search_input,
            cell_editor,
            title_editor,
            search_open: false,
            focus_search_pending: false,
            focus_cell_pending: false,
            focus_title_pending: false,
            focus_source_pending: is_empty && start_in_text,
            blur_editor_pending: false,
            cached_content_empty: is_empty,
            hovered_line: None,
            parsed_note,
            detected_table,
            forced_table,
            editing_item: None,
            pending_copy_gen: 0,
            selected_cells: None,
            table_drag_anchor: None,
            table_drag_moved: false,
            table_drag_had_focus: false,
            hovered_table_row: None,
            hide_done_items: false,
            code_wrap: false,
            copied_flash: None,
            flash_gen: 0,
            toast: None,
            toast_gen: 0,
            save_gen: 0,
        }
    }

    pub(crate) fn effective_font_px(&self) -> f32 {
        (self.font_size * self.theme.ui_scale() * self.auto_fit_scale)
            .round()
            .max(11.5)
    }

    fn is_table_mode(&self) -> bool {
        self.ws.tabs[self.ws.active_tab].view_as_table
    }

    pub(crate) fn effective_format(&self) -> DetectedFormatKind {
        let tab = &self.ws.tabs[self.ws.active_tab];
        if tab.view_as_table {
            DetectedFormatKind::Table
        } else if tab.raw_override {
            DetectedFormatKind::Text
        } else {
            self.parsed_note.kind()
        }
    }

    pub(crate) fn active_table_state_ref(&self) -> Option<&TableState> {
        self.detected_table.as_ref().or(self.forced_table.as_ref())
    }

    pub(crate) fn active_table_state_mut(&mut self) -> Option<&mut TableState> {
        if self.detected_table.is_some() {
            self.detected_table.as_mut()
        } else {
            self.forced_table.as_mut()
        }
    }

    fn refresh_parsed_table(&mut self, content: &str) {
        self.parsed_note = detect_note_format(content);
        self.detected_table = match &self.parsed_note {
            ParsedNote::Table(t) => Some(TableState::new(t.clone())),
            _ => None,
        };
        if self.is_table_mode() && self.detected_table.is_none() {
            self.forced_table = Some(TableState::new(ParsedTable::parse_forced(content)));
        } else if self.detected_table.is_some() {
            self.forced_table = None;
        }
    }

    pub(crate) fn apply_raw_content_update(&mut self, next: String, cx: &mut Context<Self>) {
        self.cached_content_empty = next.trim().is_empty();
        self.sync_source_editor_style(cx);
        self.ws.tabs[self.ws.active_tab].content = next.clone();
        self.source_editor.update(cx, |ed, cx| {
            ed.reset(&next);
            cx.notify();
        });
        self.refresh_parsed_table(&next);
        self.persist_workspace_smart(cx);
        cx.notify();
    }

    fn persist_workspace_now(&mut self) {
        if self.is_ephemeral {
            return;
        }
        self.ws.font_size = self.font_size;
        self.ws.opacity = self.pin_opacity;
        self.ws.monospace = self.monospace;
        save_workspace(&self.ws);
    }

    fn persist_workspace_smart(&mut self, cx: &mut Context<Self>) {
        if self.is_ephemeral {
            return;
        }
        // Save typical scratchpad notes synchronously so instant SIGTERM toggles never lose keystrokes.
        if self.ws.tabs[self.ws.active_tab].content.len() <= SYNC_SAVE_MAX_BYTES {
            self.persist_workspace_now();
            return;
        }
        self.save_gen = self.save_gen.wrapping_add(1);
        let token = self.save_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = this.update(cx, |view, _| {
                if view.save_gen == token {
                    view.persist_workspace_now();
                }
            });
        })
        .detach();
    }

    fn start_rename_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_ephemeral || idx >= self.ws.tabs.len() {
            return;
        }
        if idx != self.ws.active_tab {
            self.switch_tab(idx, window, cx);
        }
        self.switcher_open = false;
        self.actions_menu_open = false;
        let current = self.ws.tabs[idx].title.clone().unwrap_or_default();
        self.title_editor.update(cx, |ed, cx| {
            ed.reset(&current);
            cx.notify();
        });
        self.renaming_tab = Some(idx);
        self.focus_title_pending = true;
        cx.notify();
    }

    fn commit_rename_tab(&mut self, cx: &mut Context<Self>) {
        let Some(idx) = self.renaming_tab.take() else {
            return;
        };
        if let Some(tab) = self.ws.tabs.get_mut(idx) {
            let raw = self.title_editor.read(cx).content.clone();
            let had_custom = tab.title.is_some();
            tab.set_custom_title(Some(&raw));
            let now_custom = tab.title.is_some();
            self.persist_workspace_now();
            if now_custom {
                self.show_toast("已重命名便贴", false, cx);
            } else if had_custom {
                self.show_toast("已恢复默认标题", false, cx);
            }
        }
        self.blur_editor_pending = true;
        cx.notify();
    }

    fn cancel_rename_tab(&mut self, cx: &mut Context<Self>) {
        if self.renaming_tab.take().is_some() {
            self.blur_editor_pending = true;
            cx.notify();
        }
    }

    fn append_text_live(&mut self, addition: &str, cx: &mut Context<Self>) {
        let trimmed = addition.trim_end_matches(['\r', '\n']);
        if trimmed.trim().is_empty() {
            self.show_toast("追加内容为空", true, cx);
            return;
        }
        if self.editing_item.is_some() {
            self.commit_inline_edit(cx);
        }
        let cur = self.source_editor.read(cx).content.clone();
        let next = if cur.trim().is_empty() {
            trimmed.to_string()
        } else {
            format!("{}\n{trimmed}", cur.trim_end_matches(['\r', '\n']))
        };
        let keep_raw = self.ws.tabs[self.ws.active_tab].raw_override
            || !self.stage_preferences.auto_format_clipboard;
        let tab = &mut self.ws.tabs[self.ws.active_tab];
        tab.content = next.clone();
        tab.updated_at = now_unix_secs();
        self.cached_content_empty = false;
        self.sync_source_editor_style(cx);
        if keep_raw {
            if !self.is_table_mode() {
                self.parsed_note = ParsedNote::Text;
                self.detected_table = None;
                self.forced_table = None;
            } else {
                self.refresh_parsed_table(&next);
            }
        } else {
            self.refresh_parsed_table(&next);
            self.ws.tabs[self.ws.active_tab].view_as_table = self.detected_table.is_some();
            if let Some(state) = self.detected_table.as_ref() {
                self.ws.tabs[self.ws.active_tab].has_header = state.table().has_header;
            }
        }
        self.source_editor.update(cx, |ed, cx| {
            ed.reset(&next);
            cx.notify();
        });
        // Preserve existing window size & font scale on append instead of jumping/resizing.
        self.persist_workspace_now();
        self.show_toast("已追加内容", false, cx);
    }

    fn append_from_clipboard(&mut self, cx: &mut Context<Self>) {
        // Read Wayland clipboard off the UI thread so a slow/stalled owner can never freeze the note.
        cx.spawn(async move |this, cx| {
            let clip = cx
                .background_executor()
                .spawn(async move { read_text_from_clipboard() })
                .await;
            let _ = this.update(cx, |view, cx| {
                let text = clip
                    .or_else(|| cx.read_from_clipboard().and_then(|item| item.text()))
                    .filter(|s| !s.trim().is_empty());
                let Some(raw) = text else {
                    view.show_toast("剪贴板中没有文本", true, cx);
                    return;
                };
                view.append_text_live(&raw, cx);
            });
        })
        .detach();
    }

    fn copy_as_card_image(&mut self, cx: &mut Context<Self>) {
        let content = self.source_editor.read(cx).content.clone();
        if content.trim().is_empty() {
            self.show_toast("内容为空", true, cx);
            return;
        }
        let rgba = slate_ui::renderer::render_text_card(content.trim());
        match slate_ui::clipboard::copy_to_clipboard(&rgba) {
            Ok(()) => self.show_toast("已复制卡片图片", false, cx),
            Err(err) => self.show_toast(format!("复制卡片失败: {err}"), true, cx),
        }
    }

    fn annotate_as_image_card(&mut self, cx: &mut Context<Self>) {
        let content = self.source_editor.read(cx).content.clone();
        if content.trim().is_empty() {
            self.show_toast("内容为空", true, cx);
            return;
        }
        let rgba = slate_ui::renderer::render_text_card(content.trim());
        let path = match crate::shell::stage_handoff_png(&rgba, "note-card") {
            Ok(p) => p,
            Err(err) => {
                self.show_toast(format!("生成卡片图失败: {err}"), true, cx);
                return;
            }
        };
        let path_str = path.to_string_lossy().into_owned();
        if crate::shell::spawn_self_detached(["edit", &path_str]) {
            self.show_toast("已在图片卡中打开标注", false, cx);
        } else {
            self.show_toast("打开图片卡失败", true, cx);
        }
    }

    fn promote_to_working_note(&mut self, cx: &mut Context<Self>) {
        let content = self.source_editor.read(cx).content.clone();
        if content.trim().is_empty() {
            self.show_toast("内容为空", true, cx);
            return;
        }
        let is_table = self.is_table_mode();
        let _ = slate_core::seed_sticky_workspace(Some(content), None, is_table, false);
        let opened = ipc::send_stage_ipc(&StageIpcCommand::Reload)
            || crate::shell::spawn_self_detached(["note", "--serve"]);
        if opened {
            self.show_toast("已收入工作便贴", false, cx);
        } else {
            self.show_toast("打开工作便贴失败", true, cx);
        }
    }

    fn detach_tab_to_pin(&mut self, content: String, force_table: bool, cx: &mut Context<Self>) {
        if content.trim().is_empty() {
            self.show_toast("内容为空", true, cx);
            return;
        }
        let mut args = vec!["pin", "--text", content.as_str()];
        if force_table {
            args.push("--table");
        }
        if crate::shell::spawn_self_detached(args) {
            self.show_toast("已拆为独立浮卡", false, cx);
        } else {
            self.show_toast("启动浮卡失败", true, cx);
        }
    }

    fn open_qr_card(&mut self, cx: &mut Context<Self>) {
        let content = self.source_editor.read(cx).content.clone();
        if content.trim().is_empty() {
            self.show_toast("内容为空", true, cx);
            return;
        }
        if crate::shell::spawn_self_detached(["qr", content.trim()]) {
            self.show_toast("已生成二维码贴图", false, cx);
        } else {
            self.show_toast("生成二维码失败", true, cx);
        }
    }

    fn send_to_translate_workbench(&mut self, cx: &mut Context<Self>) {
        let content = self.source_editor.read(cx).content.clone();
        if content.trim().is_empty() {
            self.show_toast("内容为空", true, cx);
            return;
        }
        let dir = slate_core::paths::runtime_dir();
        let _ = std::fs::create_dir_all(&dir);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = dir.join(format!("note-ocr-{stamp}.txt"));
        if std::fs::write(&path, content.as_bytes()).is_err() {
            self.show_toast("写入临时文件失败", true, cx);
            return;
        }
        let path_str = path.to_string_lossy().into_owned();
        if crate::shell::spawn_self_detached(["ocr-result", "--file", &path_str, "--delete-after"])
        {
            self.show_toast("已发送到识字翻译", false, cx);
        } else {
            let _ = std::fs::remove_file(&path);
            self.show_toast("启动翻译工作台失败", true, cx);
        }
    }

    fn step_tab(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_ephemeral || self.ws.tabs.len() <= 1 {
            return;
        }
        let len = self.ws.tabs.len() as isize;
        let next = (self.ws.active_tab as isize + delta).rem_euclid(len) as usize;
        self.switch_tab(next, window, cx);
    }

    pub(crate) fn sync_workspace_from_table(&mut self, cx: &mut Context<Self>) {
        let Some((text, has_hdr)) = self
            .active_table_state_ref()
            .map(|s| (s.table().to_source_text(), s.table().has_header))
        else {
            return;
        };
        self.cached_content_empty = text.trim().is_empty();
        self.ws.tabs[self.ws.active_tab].content = text.clone();
        self.ws.tabs[self.ws.active_tab].has_header = has_hdr;
        self.parsed_note = detect_note_format(&text);
        self.source_editor.update(cx, |ed, cx| {
            ed.reset(&text);
            cx.notify();
        });
        self.persist_workspace_smart(cx);
        cx.notify();
    }

    fn load_active_tab_into_view(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.editing_item = None;
        self.renaming_tab = None;
        self.hovered_line = None;
        self.selected_cells = None;
        self.table_drag_anchor = None;
        self.table_drag_moved = false;
        self.switcher_open = false;
        self.search_open = false;
        self.search_input.update(cx, |ed, _| ed.reset(""));
        let active = self.ws.tabs[self.ws.active_tab].clone();
        self.parsed_note = detect_note_format(&active.content);
        let (det, forced) = parse_tab_tables(&active);
        self.detected_table = det;
        self.forced_table = forced;
        self.cached_content_empty = active.content.trim().is_empty();
        self.source_editor.update(cx, |ed, cx| {
            ed.reset(&active.content);
            cx.notify();
        });
        if self.effective_format() == DetectedFormatKind::Text {
            self.focus_source_pending = true;
        } else {
            self.blur_editor_pending = true;
        }
        // Preserve the current window size across tab creation, switching, and closing
        // so creating a blank note never shrinks the card or jumps wildly when content loads.
        self.sync_source_editor_style(cx);
        self.persist_workspace_now();
        cx.notify();
    }

    fn switch_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if idx >= self.ws.tabs.len() || idx == self.ws.active_tab {
            return;
        }
        if self.editing_item.is_some() {
            self.commit_inline_edit(cx);
        }
        if self.renaming_tab.is_some() {
            self.commit_rename_tab(cx);
        }
        self.ws.active_tab = idx;
        self.load_active_tab_into_view(window, cx);
    }

    fn new_blank_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing_item.is_some() {
            self.commit_inline_edit(cx);
        }
        let tab = StickyTab::empty();
        let insert_at = (self.ws.active_tab + 1).min(self.ws.tabs.len());
        self.ws.tabs.insert(insert_at, tab);
        self.ws.active_tab = insert_at;
        self.ws.normalize();
        self.load_active_tab_into_view(window, cx);
    }

    fn close_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.ws.tabs.len() <= 1 {
            self.hide_window(window, cx);
            return;
        }
        if idx >= self.ws.tabs.len() {
            return;
        }
        self.ws.tabs.remove(idx);
        if self.ws.active_tab >= self.ws.tabs.len() {
            self.ws.active_tab = self.ws.tabs.len() - 1;
        } else if idx < self.ws.active_tab {
            self.ws.active_tab = self.ws.active_tab.saturating_sub(1);
        }
        self.load_active_tab_into_view(window, cx);
    }

    pub(crate) fn set_raw_override(
        &mut self,
        want_raw: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing_item.is_some() {
            self.commit_inline_edit(cx);
        }
        let content = self.source_editor.read(cx).content.clone();
        self.refresh_parsed_table(&content);
        self.hovered_line = None;
        self.selected_cells = None;
        self.table_drag_anchor = None;
        self.table_drag_moved = false;

        let tab = &mut self.ws.tabs[self.ws.active_tab];
        if want_raw {
            tab.raw_override = true;
            tab.view_as_table = false;
            self.focus_source_pending = true;
        } else {
            tab.raw_override = false;
            if matches!(self.parsed_note, ParsedNote::Table(_)) || self.detected_table.is_some() {
                tab.view_as_table = true;
            }
            self.blur_editor_pending = true;
        }
        // Keep current window size when toggling between structured and raw views.
        self.persist_workspace_now();
        cx.notify();
    }

    fn sync_source_editor_style(&mut self, cx: &mut Context<Self>) {
        let pal = self.ws.tint.palette(&self.theme);
        let mut g_bg = hex_rgb_to_rgba_u8(pal.gutter_bg);
        g_bg[3] = (self.pin_opacity.clamp(0.18, 1.0) * 255.0).round() as u8;
        let show_nums = !self.cached_content_empty;
        let divider = if self.theme.is_dark {
            [255, 255, 255, 24]
        } else {
            [0, 0, 0, 20]
        };
        let muted = hex_rgb_to_rgba_u8(self.theme.text_muted);
        let success = hex_rgb_to_rgba_u8(self.theme.success);
        self.source_editor.update(cx, |ed, _| {
            ed.show_line_numbers = show_nums;
            ed.highlight_checked_lines = true;
            ed.vertical_padding = if self.compact_layout {
                (8.0 * self.theme.ui_scale()).round()
            } else {
                (12.0 * self.theme.ui_scale()).round()
            };
            ed.gutter_bg_color = Some(g_bg);
            ed.gutter_divider_color = divider;
            ed.gutter_color = muted;
            ed.muted_text_color = muted;
            ed.check_accent_color = success;
        });
    }

    pub(crate) fn clear_table_selection_fields(&mut self) {
        self.selected_cells = None;
        self.table_drag_anchor = None;
        self.table_drag_moved = false;
        self.table_drag_had_focus = false;
        self.hovered_table_row = None;
    }

    pub(crate) fn cancel_pending_copy(&mut self) {
        self.pending_copy_gen = self.pending_copy_gen.wrapping_add(1);
    }

    /// Defers single-click copy briefly so double-click inline editing cancels cleanly
    /// without ever polluting the clipboard or clipboard history.
    pub(crate) fn schedule_deferred_copy(
        &mut self,
        text: String,
        label: String,
        flash: Option<CopiedFlash>,
        cx: &mut Context<Self>,
    ) {
        self.pending_copy_gen = self.pending_copy_gen.wrapping_add(1);
        let token = self.pending_copy_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(DEFERRED_CLICK_COPY_MS))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.pending_copy_gen == token && view.editing_item.is_none() {
                    view.copy_with_feedback(&text, label, flash, cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn clear_table_selection(&mut self, cx: &mut Context<Self>) {
        self.clear_table_selection_fields();
        cx.notify();
    }

    pub(crate) fn select_table_rect(&mut self, anchor: (usize, usize), end: (usize, usize)) {
        let Some(state) = self.active_table_state_ref() else {
            return;
        };
        let visible = state.visible_rows();
        let (Some(p0), Some(p1)) = (
            visible.iter().position(|&r| r == anchor.0),
            visible.iter().position(|&r| r == end.0),
        ) else {
            return;
        };
        let (r_lo, r_hi) = if p0 <= p1 { (p0, p1) } else { (p1, p0) };
        let (c_lo, c_hi) = if anchor.1 <= end.1 {
            (anchor.1, end.1)
        } else {
            (end.1, anchor.1)
        };
        let mut cells = BTreeSet::new();
        for &row_idx in &visible[r_lo..=r_hi] {
            for col_idx in c_lo..=c_hi {
                cells.insert((row_idx, col_idx));
            }
        }
        self.selected_cells = Some(TableSelection { anchor, cells });
    }

    pub(crate) fn toggle_table_cell(&mut self, row: usize, col: usize) {
        let mut sel = self.selected_cells.take().unwrap_or_default();
        if sel.cells.contains(&(row, col)) {
            sel.cells.remove(&(row, col));
        } else {
            sel.cells.insert((row, col));
        }
        sel.anchor = (row, col);
        self.selected_cells = if sel.cells.is_empty() {
            None
        } else {
            Some(sel)
        };
    }

    pub(crate) fn selected_table_tsv(&self) -> Option<(String, usize, usize, usize)> {
        let sel = self.selected_cells.as_ref()?;
        if sel.cells.is_empty() {
            return None;
        }
        let state = self.active_table_state_ref()?;
        let table = state.table();
        let visible = state.visible_rows();
        let mut cols_set = BTreeSet::new();
        let mut rows_set = BTreeSet::new();
        for &(r, c) in &sel.cells {
            rows_set.insert(r);
            cols_set.insert(c);
        }
        let cols: Vec<usize> = cols_set.into_iter().collect();
        let mut lines = Vec::new();
        for &r in visible {
            if !rows_set.contains(&r) {
                continue;
            }
            let row_vals: Vec<&str> = cols
                .iter()
                .map(|&c| {
                    if sel.cells.contains(&(r, c)) {
                        table.cell(r, c)
                    } else {
                        ""
                    }
                })
                .collect();
            lines.push(row_vals.join("\t"));
        }
        if lines.is_empty() {
            return None;
        }
        let row_cnt = lines.len();
        let col_cnt = cols.len();
        Some((lines.join("\n"), sel.cells.len(), row_cnt, col_cnt))
    }

    pub(crate) fn copy_selected_table_cells(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((tsv, cell_cnt, row_cnt, col_cnt)) = self.selected_table_tsv() else {
            return false;
        };
        let label = if cell_cnt == 1 {
            let preview = truncate_inline(&tsv, 22);
            if preview.is_empty() {
                "单元格为空".to_string()
            } else {
                format!("已复制「{preview}」")
            }
        } else if cell_cnt == row_cnt * col_cnt {
            format!("已复制 {row_cnt}×{col_cnt} 区域（{cell_cnt} 格）")
        } else {
            format!("已复制 {cell_cnt} 个单元格")
        };
        let flash = if cell_cnt == 1 {
            self.selected_cells
                .as_ref()
                .and_then(|s| s.cells.iter().next().copied())
                .map(|(r, c)| CopiedFlash::Cell(r, c))
        } else {
            Some(CopiedFlash::Selection)
        };
        self.copy_with_feedback(&tsv, label, flash, cx);
        true
    }

    pub(crate) fn finish_table_drag(&mut self, cx: &mut Context<Self>) {
        let anchor = self.table_drag_anchor.take();
        let moved = std::mem::take(&mut self.table_drag_moved);
        let had_focus = std::mem::take(&mut self.table_drag_had_focus);
        let Some((row, col)) = anchor else {
            return;
        };
        if moved {
            self.cancel_pending_copy();
            self.copy_selected_table_cells(cx);
        } else if should_defer_single_click_copy(had_focus, 1, false)
            && let Some(cell_text) = self
                .active_table_state_ref()
                .map(|s| s.table().cell(row, col).to_string())
        {
            let preview = truncate_inline(&cell_text, 22);
            let label = if preview.is_empty() {
                "单元格为空".to_string()
            } else {
                format!("已复制「{preview}」")
            };
            self.schedule_deferred_copy(cell_text, label, Some(CopiedFlash::Cell(row, col)), cx);
        }
    }

    fn search_match_counts(&self, query: &str, cx: &App) -> (usize, usize) {
        let q = query.trim().to_lowercase();
        match self.effective_format() {
            DetectedFormatKind::Table => {
                if let Some(state) = self.active_table_state_ref() {
                    let tbl = state.table();
                    let has_hdr = tbl.has_header;
                    let total = tbl.row_count().saturating_sub(usize::from(has_hdr));
                    let matched = state
                        .visible_rows()
                        .iter()
                        .filter(|&&r| !(has_hdr && r == 0))
                        .count();
                    (matched, total)
                } else {
                    (0, 0)
                }
            }
            DetectedFormatKind::KeyValue => {
                if let ParsedNote::KeyValue { entries, .. } = &self.parsed_note {
                    let total = entries.len();
                    let matched = if q.is_empty() {
                        total
                    } else {
                        entries
                            .iter()
                            .filter(|e| {
                                e.key.to_lowercase().contains(&q)
                                    || e.copy_value.to_lowercase().contains(&q)
                            })
                            .count()
                    };
                    (matched, total)
                } else {
                    (0, 0)
                }
            }
            DetectedFormatKind::Checklist => {
                if let ParsedNote::Checklist { rows } = &self.parsed_note {
                    let total = rows.len();
                    let matched = if q.is_empty() {
                        total
                    } else {
                        rows.iter()
                            .filter(|r| match r {
                                ChecklistRow::Heading { text, .. }
                                | ChecklistRow::Item { text, .. } => {
                                    text.to_lowercase().contains(&q)
                                }
                            })
                            .count()
                    };
                    (matched, total)
                } else {
                    (0, 0)
                }
            }
            DetectedFormatKind::Code => {
                if let ParsedNote::Code(code) = &self.parsed_note {
                    let total = code.lines.len();
                    let matched = if q.is_empty() {
                        total
                    } else {
                        code.lines
                            .iter()
                            .filter(|line| line.to_lowercase().contains(&q))
                            .count()
                    };
                    (matched, total)
                } else {
                    (0, 0)
                }
            }
            DetectedFormatKind::Text => {
                let content = &self.source_editor.read(cx).content;
                let non_empty = content.lines().filter(|l| !l.trim().is_empty());
                let total = non_empty.clone().count();
                let matched = if q.is_empty() {
                    total
                } else {
                    non_empty.filter(|l| l.to_lowercase().contains(&q)).count()
                };
                (matched, total)
            }
        }
    }

    fn cycle_tint(&mut self, cx: &mut Context<Self>) {
        let cur = NoteTint::ALL
            .iter()
            .position(|&t| t == self.ws.tint)
            .unwrap_or(0);
        self.ws.tint = NoteTint::ALL[(cur + 1) % NoteTint::ALL.len()];
        self.sync_source_editor_style(cx);
        self.persist_workspace_now();
        cx.notify();
    }

    pub(crate) fn start_cell_edit(&mut self, row: usize, col: usize, cx: &mut Context<Self>) {
        let Some(val) = self
            .active_table_state_ref()
            .map(|s| s.table().cell(row, col).to_string())
        else {
            return;
        };
        self.open_inline_editor(InlineEditTarget::Cell(row, col), &val, self.monospace, cx);
    }

    pub(crate) fn start_kv_edit(&mut self, idx: usize, cx: &mut Context<Self>) {
        let val = match &self.parsed_note {
            ParsedNote::KeyValue { entries, .. } => entries.get(idx).map(|e| e.copy_value.clone()),
            _ => None,
        };
        if let Some(v) = val {
            self.open_inline_editor(InlineEditTarget::Kv(idx), &v, true, cx);
        }
    }

    pub(crate) fn start_checklist_edit(&mut self, line_idx: usize, cx: &mut Context<Self>) {
        let val = match &self.parsed_note {
            ParsedNote::Checklist { rows } => rows.iter().find_map(|r| match r {
                ChecklistRow::Item {
                    line_idx: li, text, ..
                } if *li == line_idx => Some(text.clone()),
                _ => None,
            }),
            _ => None,
        };
        if let Some(v) = val {
            self.open_inline_editor(
                InlineEditTarget::Checklist(line_idx),
                &v,
                self.monospace,
                cx,
            );
        }
    }

    pub(crate) fn add_checklist_item(&mut self, cx: &mut Context<Self>) {
        let cur = self.source_editor.read(cx).content.clone();
        let (updated, new_line_idx) = append_checklist_item(&cur, "");
        self.apply_raw_content_update(updated, cx);
        self.start_checklist_edit(new_line_idx, cx);
    }

    pub(crate) fn clear_done_checklist_items(&mut self, cx: &mut Context<Self>) {
        let cur = self.source_editor.read(cx).content.clone();
        let mut removed = 0usize;
        let kept: Vec<&str> = cur
            .lines()
            .filter(|line| {
                if is_line_checked(line) {
                    removed += 1;
                    false
                } else {
                    true
                }
            })
            .collect();
        if removed == 0 {
            return;
        }
        self.hide_done_items = false;
        self.apply_raw_content_update(kept.join("\n"), cx);
        self.show_toast(format!("已清除 {removed} 条已完成项"), false, cx);
    }

    pub(crate) fn toggle_table_sort(&mut self, col_idx: usize, cx: &mut Context<Self>) {
        let Some(state) = self.active_table_state_mut() else {
            return;
        };
        let header_name = state
            .table()
            .has_header
            .then(|| state.table().cell(0, col_idx).trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("第 {} 列", col_idx + 1));
        let (_, order) = state.toggle_sort(col_idx);
        let msg = match order {
            slate_core::table::SortOrder::Asc => format!("按「{header_name}」升序"),
            slate_core::table::SortOrder::Desc => format!("按「{header_name}」降序"),
            slate_core::table::SortOrder::None => "已恢复原始顺序".to_string(),
        };
        self.show_toast(msg, false, cx);
    }

    pub(crate) fn copy_table_column(&mut self, col_idx: usize, cx: &mut Context<Self>) {
        let Some(state) = self.active_table_state_ref() else {
            return;
        };
        let table = state.table();
        let visible = state.visible_rows();
        let has_header = table.has_header;
        let header_name = has_header
            .then(|| table.cell(0, col_idx).trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("第 {} 列", col_idx + 1));
        let values: Vec<String> = visible
            .iter()
            .filter(|&&r| !(has_header && r == 0))
            .map(|&r| table.cell(r, col_idx).to_string())
            .collect();
        let count = values.len();
        let text = values.join("\n");
        self.copy_with_feedback(
            &text,
            format!("已复制「{header_name}」整列（{count} 行）"),
            Some(CopiedFlash::Selection),
            cx,
        );
    }

    pub(crate) fn copy_table_row(&mut self, row_idx: usize, cx: &mut Context<Self>) {
        let Some(state) = self.active_table_state_ref() else {
            return;
        };
        let table = state.table();
        let cols = table.col_count();
        let text = (0..cols)
            .map(|c| table.cell(row_idx, c))
            .collect::<Vec<_>>()
            .join("\t");
        let label = if table.has_header && row_idx == 0 {
            "已复制表头整行".to_string()
        } else {
            format!("已复制第 {} 行", row_idx + 1)
        };
        self.copy_with_feedback(&text, label, Some(CopiedFlash::Selection), cx);
    }

    fn open_inline_editor(
        &mut self,
        target: InlineEditTarget,
        val: &str,
        monospace: bool,
        cx: &mut Context<Self>,
    ) {
        let eff_fs = self.effective_font_px();
        self.cell_editor.update(cx, |ed, cx| {
            ed.font_size = eff_fs;
            ed.monospace = monospace;
            ed.reset(val);
            cx.notify();
        });
        self.editing_item = Some(target);
        self.focus_cell_pending = true;
        cx.notify();
    }

    pub(crate) fn commit_inline_edit(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.editing_item.take() else {
            return;
        };
        let new_val = self.cell_editor.read(cx).content.clone();
        match target {
            InlineEditTarget::Cell(row, col) => {
                if let Some(state) = self.active_table_state_mut() {
                    state.mutate(|tbl| tbl.set_cell(row, col, new_val));
                }
                self.sync_workspace_from_table(cx);
                self.blur_editor_pending = true;
                self.show_toast("单元格已更新", false, cx);
            }
            InlineEditTarget::Kv(idx) => {
                let meta = match &self.parsed_note {
                    ParsedNote::KeyValue {
                        is_json,
                        entries,
                        fence,
                    } => entries.get(idx).cloned().map(|e| (e, *is_json, *fence)),
                    _ => None,
                };
                if let Some((entry, is_json, fence)) = meta {
                    let cur = self.source_editor.read(cx).content.clone();
                    let updated = update_kv_entry_in_text(&cur, &entry, is_json, fence, &new_val);
                    self.apply_raw_content_update(updated, cx);
                    self.show_toast("已更新键值", false, cx);
                }
                self.blur_editor_pending = true;
            }
            InlineEditTarget::Checklist(line_idx) => {
                let cur = self.source_editor.read(cx).content.clone();
                let updated = update_checklist_item_in_text(&cur, line_idx, &new_val);
                self.apply_raw_content_update(updated, cx);
                self.blur_editor_pending = true;
                self.show_toast("已更新清单项", false, cx);
            }
        }
    }

    pub(crate) fn paste_from_clipboard(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let auto_fmt = self.stage_preferences.auto_format_clipboard;
        let html_tbl = if auto_fmt {
            read_html_from_clipboard().and_then(|h| ParsedTable::from_html(&h))
        } else {
            None
        };
        let (text, is_table, has_header, raw_override, toast_msg) = if let Some(tbl) = html_tbl {
            let r = tbl.row_count();
            let c = tbl.col_count();
            (
                tbl.to_tsv(),
                true,
                tbl.has_header,
                false,
                format!("已粘贴表格 ({r}×{c})"),
            )
        } else {
            let clip = read_text_from_clipboard()
                .or_else(|| cx.read_from_clipboard().and_then(|item| item.text()));
            let Some(raw) = clip.filter(|s| !s.trim().is_empty()) else {
                self.show_toast("剪贴板中没有文本", true, cx);
                return;
            };
            if !auto_fmt {
                (raw, false, false, true, "已粘贴纯文本".to_string())
            } else {
                match detect_note_format(&raw) {
                    ParsedNote::Table(tbl) => {
                        let r = tbl.row_count();
                        let c = tbl.col_count();
                        (
                            raw,
                            true,
                            tbl.has_header,
                            false,
                            format!("已粘贴表格 ({r}×{c})"),
                        )
                    }
                    ParsedNote::KeyValue { entries, .. } => {
                        let n = entries.len();
                        (raw, false, false, false, format!("已粘贴键值 ({n} 项)"))
                    }
                    ParsedNote::Checklist { rows } => {
                        let n = rows
                            .iter()
                            .filter(|r| matches!(r, ChecklistRow::Item { .. }))
                            .count();
                        (raw, false, false, false, format!("已粘贴清单 ({n} 项)"))
                    }
                    ParsedNote::Code(code) => {
                        let n = code.lines.len();
                        (raw, false, false, false, format!("已粘贴代码 ({n} 行)"))
                    }
                    ParsedNote::Text => (raw, false, false, false, "已粘贴剪贴板文本".to_string()),
                }
            }
        };

        self.editing_item = None;
        self.hovered_line = None;
        self.clear_table_selection_fields();
        let tab = &mut self.ws.tabs[self.ws.active_tab];
        tab.content = text.clone();
        tab.view_as_table = is_table;
        tab.has_header = has_header;
        tab.raw_override = raw_override;
        self.cached_content_empty = text.trim().is_empty();
        self.source_editor.update(cx, |ed, cx| {
            ed.reset(&text);
            cx.notify();
        });
        self.refresh_parsed_table(&text);
        if self.effective_format() != DetectedFormatKind::Text {
            self.blur_editor_pending = true;
        }
        // Preserve current window size when pasting so the window doesn't suddenly jump huge.
        self.sync_source_editor_style(cx);
        self.persist_workspace_now();
        self.show_toast(toast_msg, false, cx);
    }

    fn clear_current_tab(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.editing_item = None;
        self.hovered_line = None;
        self.clear_table_selection_fields();
        self.parsed_note = ParsedNote::Text;
        self.detected_table = None;
        self.forced_table = None;
        self.cached_content_empty = true;
        let tab = &mut self.ws.tabs[self.ws.active_tab];
        tab.content.clear();
        tab.view_as_table = false;
        tab.has_header = false;
        tab.raw_override = false;
        self.source_editor.update(cx, |ed, cx| {
            ed.reset("");
            cx.notify();
        });
        // Preserve current window size when clearing so it doesn't suddenly shrink.
        self.sync_source_editor_style(cx);
        self.focus_source_pending = true;
        self.persist_workspace_now();
        self.show_toast("已清空当前便贴", false, cx);
    }

    pub(crate) fn copy_with_feedback(
        &mut self,
        text: &str,
        label: String,
        flash: Option<CopiedFlash>,
        cx: &mut Context<Self>,
    ) {
        if text.is_empty() {
            self.show_toast("内容为空", true, cx);
            return;
        }
        // Single clipboard owner per platform: on Wayland avoid double-write racing clipboard-serve.
        #[cfg(not(target_os = "linux"))]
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

    pub(crate) fn copy_all(&mut self, cx: &mut Context<Self>) {
        if self.is_table_mode()
            && let Some(state) = self.active_table_state_ref()
        {
            let tsv = state.table().to_tsv();
            self.copy_with_feedback(
                &tsv,
                "已复制表格 (TSV)".to_string(),
                Some(CopiedFlash::All),
                cx,
            );
            return;
        }
        if self.effective_format() == DetectedFormatKind::Code
            && let ParsedNote::Code(code) = &self.parsed_note
        {
            let clean = code.clean_text.clone();
            self.copy_with_feedback(
                &clean,
                "已复制整段代码".to_string(),
                Some(CopiedFlash::All),
                cx,
            );
            return;
        }
        let text = self.source_editor.read(cx).content.clone();
        self.copy_with_feedback(&text, "已复制全部".to_string(), Some(CopiedFlash::All), cx);
    }

    pub(crate) fn copy_markdown(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.active_table_state_ref() else {
            self.copy_all(cx);
            return;
        };
        let md = state.table().to_markdown();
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
                .timer(Duration::from_millis(1000))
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

    pub(crate) fn show_toast(
        &mut self,
        message: impl Into<String>,
        is_error: bool,
        cx: &mut Context<Self>,
    ) {
        self.toast_gen = self.toast_gen.wrapping_add(1);
        let token = self.toast_gen;
        self.toast = Some(ToastFeedback {
            message: message.into(),
            is_error,
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1600))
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
        self.auto_fit_scale = 1.0;
        let eff_fs = self.effective_font_px();
        self.source_editor.update(cx, |ed, cx| {
            ed.font_size = eff_fs;
            cx.notify();
        });
        self.cell_editor.update(cx, |ed, cx| {
            ed.font_size = eff_fs;
            cx.notify();
        });
        self.persist_workspace_now();
        self.show_toast(format!("字号 {}px", eff_fs.round() as i32), false, cx);
    }

    fn persist_before_quit(&mut self, cx: &mut Context<Self>) {
        if self.editing_item.is_some() {
            self.commit_inline_edit(cx);
        }
        if self.renaming_tab.is_some() {
            self.commit_rename_tab(cx);
        }
        if !self.is_ephemeral {
            if let Some(ref query) = self.query_window_position
                && let Some(pos) = query()
            {
                self.ws.window_pos = Some(pos);
            }
            self.persist_workspace_now();
        }
    }

    fn hide_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.persist_before_quit(cx);
        window.remove_window();
        cx.quit();
    }

    fn any_child_editor_focused(&self, window: &Window, cx: &App) -> bool {
        self.source_editor.read(cx).focus_handle.is_focused(window)
            || self.search_input.read(cx).focus_handle.is_focused(window)
            || self.cell_editor.read(cx).focus_handle.is_focused(window)
            || self.title_editor.read(cx).focus_handle.is_focused(window)
    }

    #[cfg(target_os = "windows")]
    fn apply_win_resize(
        &mut self,
        ev: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(drag) = self.win_resize else {
            return false;
        };
        if ev.pressed_button != Some(MouseButton::Left) {
            self.win_resize = None;
            self.persist_workspace_now();
            return true;
        }
        let dx = f32::from(ev.position.x) - drag.start_x;
        let dy = f32::from(ev.position.y) - drag.start_y;
        let w = match drag.edge {
            WinEdge::Right | WinEdge::BottomRight => drag.start_w + dx,
            WinEdge::Bottom => drag.start_w,
        }
        .clamp(self.min_win_size.0, 4000.0);
        let h = match drag.edge {
            WinEdge::Bottom | WinEdge::BottomRight => drag.start_h + dy,
            WinEdge::Right => drag.start_h,
        }
        .clamp(self.min_win_size.1, 4000.0);
        window.resize(size(px(w.round()), px(h.round())));
        cx.notify();
        true
    }
}

fn parse_tab_tables(tab: &StickyTab) -> (Option<TableState>, Option<TableState>) {
    let detected = ParsedTable::detect(&tab.content).map(|mut t| {
        if tab.view_as_table {
            t.has_header = tab.has_header;
        }
        TableState::new(t)
    });
    let forced = if tab.view_as_table && detected.is_none() {
        let mut t = ParsedTable::parse_forced(&tab.content);
        t.has_header = tab.has_header;
        Some(TableState::new(t))
    } else {
        None
    };
    (detected, forced)
}

impl Render for StickyNoteView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(self.theme.rem_size_px()));
        while let Some(cmd) = self.pending_ipc.pop_front() {
            match cmd {
                StageIpcCommand::Reload => {
                    self.ws = load_workspace();
                    self.load_active_tab_into_view(window, cx);
                    window.activate_window();
                }
                StageIpcCommand::Append { text } => {
                    self.append_text_live(&text, cx);
                    window.activate_window();
                }
                StageIpcCommand::ActivateTab { id } => {
                    self.ws = load_workspace();
                    if let Some(idx) = self.ws.tabs.iter().position(|t| t.id == id) {
                        self.ws.active_tab = idx;
                    }
                    self.load_active_tab_into_view(window, cx);
                    window.activate_window();
                }
                StageIpcCommand::Close => {
                    self.hide_window(window, cx);
                    break;
                }
                StageIpcCommand::PinClipboard => {
                    crate::shell::spawn_self_detached(["pin"]);
                }
                StageIpcCommand::FocusHub => {
                    crate::shell::open_or_focus_hub();
                }
            }
        }
        let vp = window.viewport_size();
        let (vp_w, vp_h) = (f32::from(vp.width), f32::from(vp.height));
        if self.resize_grace_frames > 0 {
            self.resize_grace_frames -= 1;
            if vp_w > 100.0 && vp_h > 80.0 {
                self.last_win_size = (vp_w, vp_h);
                self.expected_auto_size = (vp_w, vp_h);
            }
        } else if vp_w > 100.0
            && vp_h > 80.0
            && ((vp_w - self.last_win_size.0).abs() > 2.0
                || (vp_h - self.last_win_size.1).abs() > 2.0)
        {
            self.last_win_size = (vp_w, vp_h);
            if (vp_w - self.expected_auto_size.0).abs() > 6.0
                || (vp_h - self.expected_auto_size.1).abs() > 6.0
            {
                self.ws.tabs[self.ws.active_tab].custom_size = Some((vp_w, vp_h));
                self.persist_workspace_smart(cx);
            }
        }

        if self.focus_search_pending {
            self.focus_search_pending = false;
            self.search_input.read(cx).focus_handle.focus(window);
        } else if self.focus_title_pending {
            self.focus_title_pending = false;
            self.title_editor.read(cx).focus_handle.focus(window);
        } else if self.focus_cell_pending {
            self.focus_cell_pending = false;
            self.cell_editor.read(cx).focus_handle.focus(window);
        } else if self.focus_source_pending {
            self.focus_source_pending = false;
            self.source_editor.read(cx).focus_handle.focus(window);
        } else if self.blur_editor_pending {
            self.blur_editor_pending = false;
            self.focus_handle.focus(window);
        }

        let t = self.theme.clone();
        let opacity = self.pin_opacity;
        let current_tint = self.ws.tint;
        let pal = current_tint.palette(&t);
        let is_table = self.is_table_mode();
        let is_ephemeral = self.is_ephemeral;
        let switcher_open = !is_ephemeral && self.switcher_open;
        let actions_menu_open = !is_ephemeral && self.actions_menu_open;
        let is_renaming = !is_ephemeral && self.renaming_tab.is_some();
        let effective_fmt = self.effective_format();
        let structured_kind = if is_table {
            Some(DetectedFormatKind::Table)
        } else if self.parsed_note.is_structured() {
            Some(self.parsed_note.kind())
        } else {
            None
        };
        let has_content = !self.cached_content_empty;
        let active_idx = self.ws.active_tab;
        let active_label = self.ws.tabs[active_idx].tab_label(active_idx);
        let tab_count = self.ws.tabs.len();
        let tabs_meta: Vec<(usize, &'static str, String, bool)> = if switcher_open {
            self.ws
                .tabs
                .iter()
                .enumerate()
                .map(|(i, tab)| (i, tab.format_short_tag(), tab.tab_label(i), i == active_idx))
                .collect()
        } else {
            Vec::new()
        };
        let icon_hover = t.ctl_hover();
        let toast = self.toast.clone();
        let vp_h = f32::from(window.viewport_size().height);
        let popover_max_h = (vp_h - f32::from(header_px(&t, WORKING_HEADER_H + 12.0))).max(72.0);

        // Keep the plain-text editor canvas at least as tall as the visible card body
        // so the line-number gutter and trailing row numbers span the full popup height.
        let hdr_h = (if is_ephemeral {
            EPHEMERAL_HEADER_H
        } else {
            WORKING_HEADER_H
        } * chrome_scale(&t))
        .round();
        let search_h = if self.search_open {
            (40.0 * t.ui_scale()).round()
        } else {
            0.0
        };
        let eff_vp_h = if vp_h > 80.0 {
            vp_h
        } else {
            self.last_win_size.1
        };
        let body_min_h = if self.cached_content_empty {
            0.0
        } else {
            (eff_vp_h - hdr_h - search_h - 2.0).floor().max(80.0)
        };
        let pad_x_f32 = if self.compact_layout {
            (14.0 * t.ui_scale()).round()
        } else {
            (20.0 * t.ui_scale()).round()
        };
        self.source_editor.update(cx, |ed, _| {
            if (ed.min_height - body_min_h).abs() > 0.5 {
                ed.min_height = body_min_h;
            }
            if (ed.right_padding - pad_x_f32).abs() > 0.5 {
                ed.right_padding = pad_x_f32;
            }
        });

        let body = match effective_fmt {
            DetectedFormatKind::Table => self.render_table_body(pal, cx).into_any_element(),
            DetectedFormatKind::KeyValue => {
                if let ParsedNote::KeyValue { entries, .. } = self.parsed_note.clone() {
                    self.render_kv_body(&entries, pal, cx).into_any_element()
                } else {
                    self.render_text_body(pal, cx).into_any_element()
                }
            }
            DetectedFormatKind::Checklist => {
                if let ParsedNote::Checklist { rows } = self.parsed_note.clone() {
                    self.render_checklist_body(&rows, pal, cx)
                        .into_any_element()
                } else {
                    self.render_text_body(pal, cx).into_any_element()
                }
            }
            DetectedFormatKind::Code => {
                if let ParsedNote::Code(code) = self.parsed_note.clone() {
                    self.render_code_body(&code, pal, cx).into_any_element()
                } else {
                    self.render_text_body(pal, cx).into_any_element()
                }
            }
            DetectedFormatKind::Text => self.render_text_body(pal, cx).into_any_element(),
        };

        let search_query_now = if self.search_open {
            self.search_input.read(cx).content.clone()
        } else {
            String::new()
        };
        let search_counts = self
            .search_open
            .then(|| self.search_match_counts(&search_query_now, cx));

        let ephemeral_badge: Option<String> = if is_ephemeral && has_content {
            match effective_fmt {
                DetectedFormatKind::Table => self.active_table_state_ref().map(|s| {
                    let t_data = s.table();
                    let r = t_data.rows.len();
                    let c = t_data.rows.iter().map(|row| row.len()).max().unwrap_or(0);
                    format!("表格 {r}×{c}")
                }),
                DetectedFormatKind::Checklist => match &self.parsed_note {
                    ParsedNote::Checklist { rows } => {
                        let total = rows
                            .iter()
                            .filter(|r| matches!(r, ChecklistRow::Item { .. }))
                            .count();
                        let done = rows
                            .iter()
                            .filter(|r| matches!(r, ChecklistRow::Item { checked: true, .. }))
                            .count();
                        Some(format!("清单 {done}/{total}"))
                    }
                    _ => None,
                },
                DetectedFormatKind::Code => match &self.parsed_note {
                    ParsedNote::Code(c) => {
                        let lang = c.language.as_deref().unwrap_or("代码");
                        Some(format!("{lang} · {}行", c.lines.len()))
                    }
                    _ => None,
                },
                DetectedFormatKind::KeyValue => match &self.parsed_note {
                    ParsedNote::KeyValue { entries, .. } => {
                        Some(format!("键值 {}项", entries.len()))
                    }
                    _ => None,
                },
                DetectedFormatKind::Text => {
                    let n = self.ws.tabs[active_idx].content.lines().count().max(1);
                    Some(format!("{n} 行"))
                }
            }
        } else {
            None
        };

        let (_, inner_r) = crate::shell::card_radii(t.ui_scale());

        // Omit outer drop shadow on tight transparent Wayland surfaces so blur pixels
        // never get clipped into dark square corner triangles; match child corner radii
        // concentrically since GPUI `overflow_hidden` clips to a rectangle.
        let mut root = crate::shell::card_root_shell(
            &self.focus_handle,
            t.ui_scale(),
            surface_alpha(pal.card_bg, opacity),
            pal.border,
        )
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _: &MouseUpEvent, _, cx| {
                if this.table_drag_anchor.is_some() {
                    this.finish_table_drag(cx);
                }
            }),
        )
        .on_scroll_wheel(cx.listener(|this, ev: &ScrollWheelEvent, _, cx| {
            if ev.modifiers.alt {
                let delta = match ev.delta {
                    ScrollDelta::Lines(l) => l.y * 0.04,
                    ScrollDelta::Pixels(p) => f32::from(p.y) * 0.002,
                };
                this.pin_opacity = crate::shell::clamp_card_opacity(this.pin_opacity + delta);
                this.persist_workspace_now();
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

            if !this.is_ephemeral && key == "f2" {
                let idx = this.ws.active_tab;
                this.start_rename_tab(idx, window, cx);
                return;
            }
            if !this.is_ephemeral && ctrl && key == "t" {
                this.new_blank_tab(window, cx);
                return;
            }
            if !this.is_ephemeral && ctrl && key == "w" {
                let idx = this.ws.active_tab;
                this.close_tab(idx, window, cx);
                return;
            }
            if !this.is_ephemeral
                && ctrl
                && key.len() == 1
                && let Some(digit) = key.chars().next().and_then(|c| c.to_digit(10))
                && (1..=9).contains(&digit)
            {
                let target = (digit as usize) - 1;
                if target < this.ws.tabs.len() {
                    this.switch_tab(target, window, cx);
                }
                return;
            }
            if !this.is_ephemeral
                && ((ctrl && key == "tab") || (ev.keystroke.modifiers.alt && key == "]"))
            {
                this.step_tab(if shift { -1 } else { 1 }, window, cx);
                return;
            }
            if !this.is_ephemeral && ev.keystroke.modifiers.alt && key == "[" {
                this.step_tab(-1, window, cx);
                return;
            }
            if ctrl && key == "f" {
                this.switcher_open = false;
                this.open_search(cx);
                return;
            }
            if !this.is_ephemeral && ctrl && shift && key == "v" {
                this.append_from_clipboard(cx);
                return;
            }
            if ctrl && shift && key == "c" {
                this.copy_as_card_image(cx);
                return;
            }
            if ctrl && key == "q" {
                this.open_qr_card(cx);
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
                let default_fs = this.stage_preferences.default_font_size;
                this.adjust_font_size(default_fs - this.font_size, cx);
                return;
            }

            if this.any_child_editor_focused(window, cx) {
                return;
            }

            if key == "escape" {
                if this.actions_menu_open {
                    this.actions_menu_open = false;
                    cx.notify();
                } else if this.switcher_open {
                    this.switcher_open = false;
                    cx.notify();
                } else if this.selected_cells.is_some() {
                    this.clear_table_selection(cx);
                } else if this.search_open {
                    this.close_search(cx);
                } else {
                    this.hide_window(window, cx);
                }
            } else if ctrl && key == "a" && this.is_table_mode() {
                if let Some(tbl_state) = this.active_table_state_ref() {
                    let tbl = tbl_state.table();
                    let r_count = tbl.rows.len();
                    let c_count = tbl.rows.iter().map(|r| r.len()).max().unwrap_or(0);
                    if r_count > 0 && c_count > 0 {
                        this.select_table_rect((0, 0), (r_count - 1, c_count - 1));
                        this.show_toast(format!("已全选 {r_count}×{c_count} 表格"), false, cx);
                    }
                }
            } else if ctrl && key == "c" {
                if !this.is_table_mode() || !this.copy_selected_table_cells(cx) {
                    this.copy_all(cx);
                }
            } else if !this.is_ephemeral && ctrl && key == "v" {
                this.paste_from_clipboard(window, cx);
            }
        }))
        // Compact top bar: minimal view/edit handle for ephemeral pins, balanced titlebar for working notes.
        .child(if is_ephemeral {
            div()
                .flex_shrink_0()
                .h(header_px(&t, EPHEMERAL_HEADER_H))
                .w_full()
                .px(header_px(&t, 8.0))
                .rounded_t(inner_r)
                .bg(surface_alpha(pal.card_bg, opacity))
                .border_b_1()
                .border_color(t.hairline())
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .cursor_grab()
                .on_mouse_move(cx.listener(|this, _, _, cx| {
                    if this.hovered_line.take().is_some() {
                        cx.notify();
                    }
                }))
                .on_mouse_down(MouseButton::Left, |_, window, _| {
                    window.start_window_move();
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .w(px(26.0))
                                .h(px(3.0))
                                .rounded_full()
                                .bg(t.hairline_strong()),
                        )
                        .when_some(ephemeral_badge, |bar, badge| {
                            bar.child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(ui_theme::SPACE_2))
                                    .py(px(2.0))
                                    .rounded(px(ui_theme::R_BADGE))
                                    .bg(t.ctl_fill())
                                    .font_family(t.mono_font())
                                    .text_size(header_px(&t, 12.0))
                                    .text_color(ink_alpha(t.text_muted, opacity))
                                    .child(badge),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .when_some(structured_kind, |bar, kind| {
                            let is_raw = effective_fmt == DetectedFormatKind::Text;
                            let next_raw = !is_raw;
                            bar.child(
                                div()
                                    .id("ephemeral-toggle-edit")
                                    .h(header_px(&t, 20.0))
                                    .px(header_px(&t, 8.0))
                                    .rounded(px(ui_theme::R_BADGE))
                                    .when(is_raw, |d| {
                                        d.bg(t.segmented_pill_bg())
                                            .border_1()
                                            .border_color(t.border_subtle())
                                    })
                                    .flex()
                                    .items_center()
                                    .text_size(header_px(&t, 12.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(if is_raw { t.accent } else { t.text_muted }))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(icon_hover))
                                    .tooltip(note_tooltip(
                                        &t,
                                        if is_raw {
                                            "切换回结构化视图"
                                        } else {
                                            "切换为原文编辑"
                                        },
                                    ))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.set_raw_override(next_raw, window, cx);
                                    }))
                                    .child(if is_raw { kind.label() } else { "原文" }),
                            )
                        })
                        .when(has_content, |bar| {
                            bar.child(compact_icon_btn(
                                "ephemeral-promote",
                                &t,
                                "plus.svg",
                                t.text_secondary,
                                "收入工作便贴",
                                cx.listener(|this, _, _, cx| this.promote_to_working_note(cx)),
                            ))
                            .child(compact_icon_btn(
                                "ephemeral-copy",
                                &t,
                                "edit-copy.svg",
                                t.text_secondary,
                                "复制全部 (Ctrl+C)",
                                cx.listener(|this, _, _, cx| this.copy_all(cx)),
                            ))
                        })
                        .child(
                            div()
                                .id("ephemeral-close")
                                .size(header_px(&t, 20.0))
                                .rounded(px(ui_theme::R_BADGE))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| {
                                    s.bg(with_alpha(t.danger, if t.is_dark { 0.24 } else { 0.14 }))
                                })
                                .active(|s| {
                                    s.bg(with_alpha(t.danger, if t.is_dark { 0.34 } else { 0.22 }))
                                })
                                .tooltip(note_tooltip(&t, "关闭浮卡 (Esc)"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.hide_window(window, cx);
                                }))
                                .child(
                                    svg()
                                        .path("close.svg")
                                        .size(header_px(&t, 12.0))
                                        .text_color(rgb(t.text_secondary)),
                                ),
                        ),
                )
                .into_any_element()
        } else {
            let trigger_bg = if switcher_open {
                t.ctl_active()
            } else {
                theme::transparent()
            };
            let title_ed = self.title_editor.clone();
            div()
                .flex_shrink_0()
                .h(header_px(&t, WORKING_HEADER_H))
                .w_full()
                .px(header_px(&t, 10.0))
                .rounded_t(inner_r)
                .bg(surface_alpha(pal.header_bg, opacity))
                .border_b_1()
                .border_color(
                    pal.accent_strip
                        .map(|hex| surface_alpha(hex, opacity.max(0.75)))
                        .unwrap_or_else(|| t.hairline()),
                )
                .flex()
                .items_center()
                .justify_between()
                .gap(header_px(&t, 6.0))
                .cursor_grab()
                .on_mouse_move(cx.listener(|this, _, _, cx| {
                    if this.hovered_line.take().is_some() {
                        cx.notify();
                    }
                }))
                .on_mouse_down(MouseButton::Left, |_, window, _| {
                    window.start_window_move();
                })
                .child(if is_renaming {
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h(header_px(&t, 24.0))
                                .px(px(ui_theme::SPACE_2))
                                .rounded(px(ui_theme::R_BADGE))
                                .bg(surface_alpha(pal.card_bg, opacity))
                                .border_1()
                                .border_color(rgb(t.accent))
                                .flex()
                                .items_center()
                                .child(div().flex_1().min_w_0().child(title_ed)),
                        )
                        .child(compact_icon_btn(
                            "sticky-rename-ok",
                            &t,
                            "dialog-ok.svg",
                            t.success,
                            "保存名称 (Enter)",
                            cx.listener(|this, _, _, cx| this.commit_rename_tab(cx)),
                        ))
                        .child(compact_icon_btn(
                            "sticky-rename-cancel",
                            &t,
                            "close.svg",
                            t.text_muted,
                            "取消重命名 (Esc)",
                            cx.listener(|this, _, _, cx| this.cancel_rename_tab(cx)),
                        ))
                        .into_any_element()
                } else {
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(
                            div()
                                .id("sticky-switcher-trigger")
                                .max_w_full()
                                .min_w_0()
                                .h(header_px(&t, 24.0))
                                .px(header_px(&t, 8.0))
                                .rounded(px(ui_theme::R_BADGE))
                                .bg(trigger_bg)
                                .flex()
                                .items_center()
                                .gap(px(ui_theme::SPACE_1))
                                .cursor_pointer()
                                .hover(move |s| s.bg(icon_hover))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.actions_menu_open = false;
                                    this.switcher_open = !this.switcher_open;
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_size(header_px(&t, 13.0))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(ink_alpha(t.text_primary, opacity))
                                        .child(active_label),
                                )
                                .when(tab_count > 1, |btn| {
                                    btn.child(
                                        div()
                                            .flex_shrink_0()
                                            .whitespace_nowrap()
                                            .text_size(header_px(&t, 12.0))
                                            .font_family(t.mono_font())
                                            .text_color(ink_alpha(t.text_muted, opacity))
                                            .child(format!("{}/{tab_count}", active_idx + 1)),
                                    )
                                })
                                .child(
                                    svg()
                                        .path("chevron-down.svg")
                                        .size(header_px(&t, 12.0))
                                        .text_color(ink_alpha(t.text_muted, opacity)),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(compact_icon_btn(
                                    "sticky-rename-btn",
                                    &t,
                                    "pencil.svg",
                                    t.text_muted,
                                    "重命名页签 (F2)",
                                    cx.listener(move |this, _, window, cx| {
                                        this.start_rename_tab(active_idx, window, cx);
                                    }),
                                )),
                        )
                        .into_any_element()
                })
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .when_some(structured_kind, |bar, kind| {
                            let is_raw = effective_fmt == DetectedFormatKind::Text;
                            bar.child(
                                div()
                                    .mr(px(2.0))
                                    .p(px(2.0))
                                    .h(header_px(&t, 24.0))
                                    .rounded(px(ui_theme::R_CONTROL))
                                    .bg(t.ctl_fill())
                                    .border_1()
                                    .border_color(t.border_subtle())
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .child(seg_mode_btn(
                                        "sticky-seg-structured",
                                        &t,
                                        kind.label(),
                                        !is_raw,
                                        cx.listener(|this, _, window, cx| {
                                            this.set_raw_override(false, window, cx);
                                        }),
                                    ))
                                    .child(seg_mode_btn(
                                        "sticky-seg-raw",
                                        &t,
                                        "原文",
                                        is_raw,
                                        cx.listener(|this, _, window, cx| {
                                            this.set_raw_override(true, window, cx);
                                        }),
                                    )),
                            )
                        })
                        .child(
                            div()
                                .id("sticky-tint-cycle")
                                .size(header_px(&t, 24.0))
                                .rounded(px(ui_theme::R_BADGE))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(icon_hover))
                                .tooltip(note_tooltip(&t, "切换便贴底色"))
                                .on_click(cx.listener(|this, _, _, cx| this.cycle_tint(cx)))
                                .child(
                                    div()
                                        .size(header_px(&t, 12.0))
                                        .rounded_full()
                                        .bg(rgb(current_tint.swatch_hex(t.is_dark)))
                                        .border_1()
                                        .border_color(t.border_strong()),
                                ),
                        )
                        .when(has_content, |bar| {
                            bar.child(header_icon_btn(
                                "sticky-copy-all",
                                &t,
                                "edit-copy.svg",
                                false,
                                t.text_secondary,
                                "复制全部 (Ctrl+C)",
                                cx.listener(|this, _, _, cx| this.copy_all(cx)),
                            ))
                        })
                        .child(header_icon_btn(
                            "sticky-actions-menu",
                            &t,
                            "more-horizontal.svg",
                            actions_menu_open,
                            if actions_menu_open {
                                t.accent
                            } else {
                                t.text_secondary
                            },
                            "更多操作与快捷键",
                            cx.listener(|this, _, _, cx| {
                                this.switcher_open = false;
                                this.actions_menu_open = !this.actions_menu_open;
                                cx.notify();
                            }),
                        ))
                        .child(
                            div()
                                .id("sticky-hide")
                                .size(header_px(&t, 24.0))
                                .rounded(px(ui_theme::R_BADGE))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| {
                                    s.bg(with_alpha(t.danger, if t.is_dark { 0.24 } else { 0.14 }))
                                })
                                .active(|s| {
                                    s.bg(with_alpha(t.danger, if t.is_dark { 0.34 } else { 0.22 }))
                                })
                                .tooltip(note_tooltip(&t, "隐藏便贴 (Esc)"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.hide_window(window, cx);
                                }))
                                .child(
                                    svg()
                                        .path("close.svg")
                                        .size(header_px(&t, 14.0))
                                        .text_color(rgb(t.text_primary)),
                                ),
                        ),
                )
                .into_any_element()
        })
        // Inline search bar (`Ctrl+F`) with live tabular-mono match counter
        .when(self.search_open, |root| {
            let search_ed = self.search_input.clone();
            let has_query = !search_query_now.trim().is_empty();
            let (matched, total) = search_counts.unwrap_or((0, 0));
            let count_text = if has_query {
                format!("{matched}/{total}")
            } else {
                format!("{total} 项")
            };
            let count_color = if has_query && matched == 0 {
                t.danger
            } else if has_query {
                t.text_secondary
            } else {
                t.text_muted
            };
            let show_text_filter_cue = has_query && effective_fmt == DetectedFormatKind::Text;
            root.child(
                div()
                    .flex_shrink_0()
                    .w_full()
                    .px(t.sp(12.0))
                    .py(t.sp(8.0))
                    .bg(surface_alpha(pal.header_bg, opacity))
                    .border_b_1()
                    .border_color(t.border_subtle())
                    .flex()
                    .items_center()
                    .gap(t.sp(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(t.sp(8.0))
                            .py(t.sp(4.0))
                            .rounded(px(ui_theme::R_CONTROL))
                            .bg(surface_alpha(pal.card_bg, opacity))
                            .border_1()
                            .border_color(t.border_strong())
                            .flex()
                            .items_center()
                            .gap(t.sp(8.0))
                            .child(
                                svg()
                                    .path("search.svg")
                                    .size(t.sp(14.0))
                                    .text_color(ink_alpha(t.text_muted, opacity)),
                            )
                            .child(div().flex_1().min_w_0().child(search_ed))
                            .when(show_text_filter_cue, |bar| {
                                bar.child(
                                    div()
                                        .flex_shrink_0()
                                        .px(t.sp(8.0))
                                        .py(px(2.0))
                                        .rounded(px(ui_theme::R_BADGE))
                                        .bg(t.ctl_fill())
                                        .text_size(t.fs(12.0))
                                        .text_color(ink_alpha(t.text_muted, opacity))
                                        .whitespace_nowrap()
                                        .child("点击复制 · Esc 编辑"),
                                )
                            })
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(t.mono_font())
                                    .text_size(t.fs(12.0))
                                    .text_color(ink_alpha(count_color, opacity))
                                    .whitespace_nowrap()
                                    .child(count_text),
                            ),
                    )
                    .child(header_icon_btn(
                        "sticky-search-close",
                        &t,
                        "close.svg",
                        false,
                        t.text_secondary,
                        "关闭搜索 (Esc)",
                        cx.listener(|this, _, _, cx| this.close_search(cx)),
                    )),
            )
        })
        .child(body)
        // Compact vertical note switcher popover (working scratchpad mode only)
        .when(switcher_open, |root| {
            let row_hover = t.ctl_hover();
            let show_del = tab_count > 1;
            root.child(
                div()
                    .id("sticky-switcher-scrim")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.switcher_open = false;
                            cx.notify();
                        }),
                    ),
            )
            .child(
                div()
                    .id("sticky-switcher-popover")
                    .absolute()
                    .top(header_px(&t, WORKING_HEADER_H + 4.0))
                    .left(header_px(&t, 8.0))
                    .w(t.sp(256.0))
                    .max_h(px(f32::from(t.sp(312.0)).min(popover_max_h)))
                    .rounded(px(ui_theme::R_TROUGH))
                    .bg(surface_alpha(pal.header_bg, 0.98))
                    .border_1()
                    .border_color(t.border_strong())
                    .shadow(t.float_shadows())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .id("sticky-switcher-list")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .py(px(4.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .children(tabs_meta.into_iter().map(
                                |(idx, fmt_tag, label, active)| {
                                    div()
                                        .id(("sticky-sw-row", idx))
                                        .flex_shrink_0()
                                        .mx(px(4.0))
                                        .h(t.sp(32.0))
                                        .px(t.sp(8.0))
                                        .rounded(ui_theme::inner_radius(ui_theme::R_TROUGH, 4.0))
                                        .bg(if active {
                                            surface_alpha(pal.card_bg, 0.96)
                                        } else {
                                            theme::transparent()
                                        })
                                        .when(active, |d| {
                                            d.border_1().border_color(t.border_subtle())
                                        })
                                        .flex()
                                        .items_center()
                                        .gap(t.sp(8.0))
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(row_hover))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.switcher_open = false;
                                            this.switch_tab(idx, window, cx);
                                        }))
                                        .child(
                                            div()
                                                .w(t.sp(18.0))
                                                .flex_shrink_0()
                                                .text_center()
                                                .text_size(t.fs(12.0))
                                                .text_color(ink_alpha(
                                                    if active { t.accent } else { t.text_muted },
                                                    opacity,
                                                ))
                                                .child(fmt_tag),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_size(t.fs(13.0))
                                                .font_weight(if active {
                                                    gpui::FontWeight::MEDIUM
                                                } else {
                                                    gpui::FontWeight::NORMAL
                                                })
                                                .text_color(ink_alpha(
                                                    if active {
                                                        t.text_primary
                                                    } else {
                                                        t.text_secondary
                                                    },
                                                    opacity,
                                                ))
                                                .child(label),
                                        )
                                        .child(
                                            div()
                                                .id(("sticky-sw-rename", idx))
                                                .size(t.sp(24.0))
                                                .flex_shrink_0()
                                                .rounded(px(ui_theme::R_BADGE))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .hover(move |s| s.bg(row_hover))
                                                .tooltip(note_tooltip(&t, "重命名页签"))
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        cx.stop_propagation();
                                                        this.start_rename_tab(idx, window, cx);
                                                    },
                                                ))
                                                .child(
                                                    svg()
                                                        .path("pencil.svg")
                                                        .size(t.sp(12.0))
                                                        .text_color(ink_alpha(
                                                            t.text_muted,
                                                            opacity,
                                                        )),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id(("sticky-sw-detach", idx))
                                                .size(t.sp(24.0))
                                                .flex_shrink_0()
                                                .rounded(px(ui_theme::R_BADGE))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .hover(move |s| s.bg(row_hover))
                                                .tooltip(note_tooltip(&t, "拆为独立浮卡"))
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    if let Some(tab) =
                                                        this.ws.tabs.get(idx).cloned()
                                                    {
                                                        this.switcher_open = false;
                                                        this.detach_tab_to_pin(
                                                            tab.content,
                                                            tab.view_as_table,
                                                            cx,
                                                        );
                                                    }
                                                }))
                                                .child(
                                                    svg()
                                                        .path("open-external.svg")
                                                        .size(t.sp(12.0))
                                                        .text_color(ink_alpha(
                                                            t.text_muted,
                                                            opacity,
                                                        )),
                                                ),
                                        )
                                        .when(show_del, |row| {
                                            row.child(
                                                div()
                                                    .id(("sticky-sw-del", idx))
                                                    .size(t.sp(24.0))
                                                    .flex_shrink_0()
                                                    .rounded(px(ui_theme::R_BADGE))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .hover(move |s| s.bg(row_hover))
                                                    .tooltip(note_tooltip(&t, "关闭页签"))
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        cx.stop_propagation()
                                                    })
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            cx.stop_propagation();
                                                            this.close_tab(idx, window, cx);
                                                        },
                                                    ))
                                                    .child(
                                                        svg()
                                                            .path("close.svg")
                                                            .size(t.sp(12.0))
                                                            .text_color(ink_alpha(
                                                                t.text_muted,
                                                                opacity,
                                                            )),
                                                    ),
                                            )
                                        })
                                },
                            )),
                    )
                    .child(
                        div()
                            .id("sticky-switcher-add")
                            .flex_shrink_0()
                            .h(t.sp(36.0))
                            .px(t.sp(12.0))
                            .border_t_1()
                            .border_color(t.border_subtle())
                            .flex()
                            .items_center()
                            .gap(t.sp(8.0))
                            .text_size(t.fs(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(t.accent))
                            .cursor_pointer()
                            .hover(move |s| s.bg(row_hover))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.switcher_open = false;
                                this.new_blank_tab(window, cx);
                            }))
                            .child(
                                svg()
                                    .path("plus.svg")
                                    .size(t.sp(14.0))
                                    .text_color(rgb(t.accent)),
                            )
                            .child("新建空白便贴"),
                    ),
            )
        })
        // Compact workflow actions popover (always displays shortcut guide, even on blank notes)
        .when(actions_menu_open, |root| {
            let row_hover = t.ctl_hover();
            root.child(
                div()
                    .id("sticky-actions-scrim")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.actions_menu_open = false;
                            cx.notify();
                        }),
                    ),
            )
            .child(
                div()
                    .id("sticky-actions-popover")
                    .absolute()
                    .top(header_px(&t, WORKING_HEADER_H + 4.0))
                    .right(header_px(&t, 8.0))
                    .w(t.sp(224.0))
                    .max_h(px(popover_max_h))
                    .rounded(px(ui_theme::R_TROUGH))
                    .bg(surface_alpha(pal.header_bg, 0.98))
                    .border_1()
                    .border_color(t.border_strong())
                    .shadow(t.float_shadows())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .id("sticky-actions-scroll")
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .py(px(4.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(menu_action_row(
                                "sticky-act-rename",
                                &t,
                                "pencil.svg",
                                "重命名便贴",
                                Some("F2"),
                                row_hover,
                                cx.listener(move |this, _, window, cx| {
                                    this.actions_menu_open = false;
                                    this.start_rename_tab(active_idx, window, cx);
                                }),
                            ))
                            .child(menu_action_row(
                                "sticky-act-paste",
                                &t,
                                "paste.svg",
                                "粘贴替换",
                                Some("Ctrl+V"),
                                row_hover,
                                cx.listener(|this, _, window, cx| {
                                    this.actions_menu_open = false;
                                    this.paste_from_clipboard(window, cx);
                                }),
                            ))
                            .child(menu_action_row(
                                "sticky-act-append",
                                &t,
                                "paste.svg",
                                "追加剪贴板",
                                Some("Ctrl+Shift+V"),
                                row_hover,
                                cx.listener(|this, _, _, cx| {
                                    this.actions_menu_open = false;
                                    this.append_from_clipboard(cx);
                                }),
                            ))
                            .child(menu_action_row(
                                "sticky-act-hub",
                                &t,
                                "studio-home.svg",
                                "打开舞台",
                                None,
                                row_hover,
                                cx.listener(|this, _, _, cx| {
                                    this.actions_menu_open = false;
                                    if !crate::shell::open_or_focus_hub() {
                                        this.show_toast("打开舞台失败", true, cx);
                                    }
                                    cx.notify();
                                }),
                            ))
                            .when(has_content, |m| {
                                m.child(menu_action_row(
                                    "sticky-act-detach",
                                    &t,
                                    "open-external.svg",
                                    "拆为独立浮卡",
                                    None,
                                    row_hover,
                                    cx.listener(|this, _, _, cx| {
                                        this.actions_menu_open = false;
                                        let content = this.source_editor.read(cx).content.clone();
                                        let is_tbl = this.is_table_mode();
                                        this.detach_tab_to_pin(content, is_tbl, cx);
                                    }),
                                ))
                                .child(menu_action_row(
                                    "sticky-act-card-img",
                                    &t,
                                    "edit-copy.svg",
                                    "复制卡片图片",
                                    Some(crate::shell::SHORTCUT_COPY_CARD_IMAGE),
                                    row_hover,
                                    cx.listener(|this, _, _, cx| {
                                        this.actions_menu_open = false;
                                        this.copy_as_card_image(cx);
                                    }),
                                ))
                                .when(is_table, |m| {
                                    m.child(menu_action_row(
                                        "sticky-act-copy-md",
                                        &t,
                                        "table.svg",
                                        "复制 Markdown 表格",
                                        None,
                                        row_hover,
                                        cx.listener(|this, _, _, cx| {
                                            this.actions_menu_open = false;
                                            this.copy_markdown(cx);
                                        }),
                                    ))
                                })
                                .child(menu_action_row(
                                    "sticky-act-annotate-img",
                                    &t,
                                    "capture-annotate.svg",
                                    "在图片卡中标注",
                                    None,
                                    row_hover,
                                    cx.listener(|this, _, _, cx| {
                                        this.actions_menu_open = false;
                                        this.annotate_as_image_card(cx);
                                    }),
                                ))
                                .child(menu_action_row(
                                    "sticky-act-qr",
                                    &t,
                                    "qr-code.svg",
                                    "生成二维码浮卡",
                                    Some(crate::shell::SHORTCUT_QR_CARD),
                                    row_hover,
                                    cx.listener(|this, _, _, cx| {
                                        this.actions_menu_open = false;
                                        this.open_qr_card(cx);
                                    }),
                                ))
                                .child(menu_action_row(
                                    "sticky-act-translate",
                                    &t,
                                    "translate.svg",
                                    "发送到识字翻译",
                                    None,
                                    row_hover,
                                    cx.listener(|this, _, _, cx| {
                                        this.actions_menu_open = false;
                                        this.send_to_translate_workbench(cx);
                                    }),
                                ))
                                .child(menu_action_row(
                                    "sticky-act-clear",
                                    &t,
                                    "trash.svg",
                                    "清空当前便贴",
                                    None,
                                    row_hover,
                                    cx.listener(|this, _, window, cx| {
                                        this.actions_menu_open = false;
                                        this.clear_current_tab(window, cx);
                                    }),
                                ))
                            })
                            .child(
                                div()
                                    .mt(t.sp(4.0))
                                    .pt(t.sp(8.0))
                                    .px(t.sp(8.0))
                                    .pb(t.sp(4.0))
                                    .border_t_1()
                                    .border_color(t.border_subtle())
                                    .flex()
                                    .flex_col()
                                    .gap(t.sp(4.0))
                                    .child(
                                        div()
                                            .text_size(t.fs(12.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(ink_alpha(t.text_muted, opacity))
                                            .child("快捷键速查"),
                                    )
                                    .children(
                                        [
                                            ("Ctrl+T / W", "新建 / 关闭页签"),
                                            ("Ctrl+1~9", "直达页签"),
                                            ("Ctrl+Tab / Alt+[]", "切换页签"),
                                            ("F2", "重命名页签"),
                                            ("Ctrl+F", "页内搜索 / 筛选"),
                                            ("Ctrl+A", "表格全选"),
                                            ("Ctrl+Shift+V", "追加粘贴"),
                                            ("Ctrl+Shift+C", "复制卡片图片"),
                                            ("Ctrl+滚轮 / Alt+滚轮", "字号 / 不透明度"),
                                        ]
                                        .into_iter()
                                        .map(|(k, v)| {
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(t.sp(8.0))
                                                .text_size(t.fs(12.0))
                                                .child(
                                                    div()
                                                        .text_color(ink_alpha(
                                                            t.text_muted,
                                                            opacity,
                                                        ))
                                                        .child(v),
                                                )
                                                .child(
                                                    div()
                                                        .font_family(t.mono_font())
                                                        .text_size(t.fs(12.0))
                                                        .text_color(ink_alpha(
                                                            t.text_secondary,
                                                            opacity,
                                                        ))
                                                        .child(k),
                                                )
                                        }),
                                    ),
                            ),
                    ),
            )
        })
        .when_some(toast, |root, fb| {
            let (pill_bg, pill_fg, icon_color, pill_border) = if fb.is_error {
                let fg = ui_theme::contrast_fg(t.danger);
                (t.danger, fg, fg, with_alpha(fg, 0.20))
            } else {
                (t.bg_surface, t.text_primary, t.success, t.border_strong())
            };
            root.child(
                div()
                    .absolute()
                    .bottom(t.sp(12.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px(t.sp(12.0))
                            .py(t.sp(8.0))
                            .rounded(px(ui_theme::R_CONTROL))
                            .bg(rgb(pill_bg))
                            .border_1()
                            .border_color(pill_border)
                            .shadow(t.float_shadows())
                            .flex()
                            .items_center()
                            .gap(t.sp(8.0))
                            .child(
                                svg()
                                    .path(if fb.is_error {
                                        "close.svg"
                                    } else {
                                        "dialog-ok.svg"
                                    })
                                    .size(t.sp(14.0))
                                    .text_color(rgb(icon_color)),
                            )
                            .child(
                                div()
                                    .whitespace_nowrap()
                                    .text_size(t.fs(12.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(pill_fg))
                                    .child(fb.message),
                            ),
                    ),
            )
        })
        // Subtle bottom-right visual grip indicator inset clear of rounded corner
        .child(
            div()
                .absolute()
                .right(t.sp(6.0))
                .bottom(t.sp(6.0))
                .size(px(7.0))
                .border_r_2()
                .border_b_2()
                .border_color(t.hairline_strong()),
        );

        #[cfg(not(target_os = "windows"))]
        {
            root = root.child(slate_ui::ui::window_frame::resize_handles());
        }

        #[cfg(target_os = "windows")]
        {
            use gpui::{CursorStyle, DispatchPhase, MouseDownEvent, canvas};
            let entity_move = cx.entity().clone();
            let entity_up = cx.entity().clone();
            let win_resize_layer = canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let entity_m = entity_move.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        if entity_m.update(cx, |this, cx| this.apply_win_resize(ev, window, cx)) {
                            cx.stop_propagation();
                        }
                    });
                    let entity_u = entity_up.clone();
                    window.on_mouse_event(move |_ev: &MouseUpEvent, phase, _window, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        entity_u.update(cx, |this, _| {
                            if this.win_resize.take().is_some() {
                                this.persist_workspace_now();
                            }
                        });
                    });
                },
            )
            .absolute()
            .size_0();
            let start_resize = |edge: WinEdge| {
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let vp = window.viewport_size();
                    this.win_resize = Some(WinResizeDrag {
                        edge,
                        start_x: f32::from(ev.position.x),
                        start_y: f32::from(ev.position.y),
                        start_w: f32::from(vp.width),
                        start_h: f32::from(vp.height),
                    });
                })
            };
            root = root
                .child(win_resize_layer)
                .child(
                    div()
                        .id("sn-resize-r")
                        .absolute()
                        .top(px(36.0))
                        .bottom(px(16.0))
                        .right_0()
                        .w(px(6.0))
                        .cursor(CursorStyle::ResizeLeftRight)
                        .on_mouse_down(MouseButton::Left, start_resize(WinEdge::Right)),
                )
                .child(
                    div()
                        .id("sn-resize-b")
                        .absolute()
                        .left_0()
                        .right(px(16.0))
                        .bottom_0()
                        .h(px(6.0))
                        .cursor(CursorStyle::ResizeUpDown)
                        .on_mouse_down(MouseButton::Left, start_resize(WinEdge::Bottom)),
                )
                .child(
                    div()
                        .id("sn-resize-br")
                        .absolute()
                        .right_0()
                        .bottom_0()
                        .size(px(16.0))
                        .cursor(CursorStyle::ResizeUpLeftDownRight)
                        .on_mouse_down(MouseButton::Left, start_resize(WinEdge::BottomRight)),
                );
        }

        root
    }
}

pub(crate) fn truncate_inline(s: &str, max_chars: usize) -> String {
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

fn menu_action_row(
    id: &'static str,
    t: &StudioTheme,
    icon: &'static str,
    label: &'static str,
    shortcut: Option<&'static str>,
    hover_bg: gpui::Hsla,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .mx(px(4.0))
        .h(t.sp(32.0))
        .px(t.sp(8.0))
        .rounded(ui_theme::inner_radius(ui_theme::R_TROUGH, 4.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(t.sp(8.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .on_click(on_click)
        .child(
            div()
                .flex()
                .items_center()
                .gap(t.sp(8.0))
                .child(
                    svg()
                        .path(icon)
                        .size(t.sp(14.0))
                        .text_color(rgb(t.text_secondary)),
                )
                .child(
                    div()
                        .whitespace_nowrap()
                        .text_size(t.fs(12.0))
                        .text_color(rgb(t.text_primary))
                        .child(label),
                ),
        )
        .when_some(shortcut, |row, sc| {
            row.child(
                div()
                    .whitespace_nowrap()
                    .text_size(t.fs(12.0))
                    .font_family(t.mono_font())
                    .text_color(rgb(t.text_muted))
                    .child(sc),
            )
        })
}

fn seg_mode_btn(
    id: &'static str,
    t: &StudioTheme,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_fg = rgb(t.text_primary);
    let press_bg = t.ctl_active();
    div()
        .id(id)
        .h_full()
        .px(header_px(t, 8.0))
        .rounded(ui_theme::inner_radius(ui_theme::R_CONTROL, 2.0))
        .bg(if active {
            t.segmented_pill_bg()
        } else {
            theme::transparent()
        })
        .when(active, |d| {
            d.border_1()
                .border_color(t.border_subtle())
                .shadow(t.raised_pill_shadows())
        })
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .text_size(header_px(t, 12.0))
        .font_weight(if active {
            gpui::FontWeight::MEDIUM
        } else {
            gpui::FontWeight::NORMAL
        })
        .text_color(rgb(if active { t.text_primary } else { t.text_muted }))
        .cursor_pointer()
        .hover(move |s| s.text_color(hover_fg))
        .active(move |s| s.bg(press_bg))
        .on_click(on_click)
        .child(label.into())
}

pub(crate) fn ghost_action_btn(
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
        .h(t.sp(24.0))
        .px(t.sp(8.0))
        .rounded(px(ui_theme::R_CONTROL))
        .bg(if active {
            t.segmented_pill_bg()
        } else {
            theme::transparent()
        })
        .when(active, |d| d.border_1().border_color(t.border_strong()))
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .text_size(t.fs(12.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(if active { t.accent } else { t.text_secondary }))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .on_click(on_click)
        .child(label.into())
}

pub(crate) fn note_tooltip(
    t: &StudioTheme,
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    crate::shell::card_tooltip(t, text)
}

pub(crate) fn header_icon_btn(
    id: impl Into<gpui::ElementId>,
    t: &StudioTheme,
    icon: &'static str,
    active: bool,
    color_hex: u32,
    tip: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let active_bg = t.ctl_active();
    div()
        .id(id)
        .size(header_px(t, 24.0))
        .rounded(px(ui_theme::R_BADGE))
        .when(active, |d| {
            d.bg(t.segmented_pill_bg())
                .border_1()
                .border_color(t.border_strong())
        })
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .tooltip(note_tooltip(t, tip))
        .on_click(on_click)
        .child(
            svg()
                .path(icon)
                .size(header_px(t, 14.0))
                .text_color(rgb(color_hex)),
        )
}

fn compact_icon_btn(
    id: impl Into<gpui::ElementId>,
    t: &StudioTheme,
    icon: &'static str,
    color_hex: u32,
    tip: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let active_bg = t.ctl_active();
    div()
        .id(id)
        .size(header_px(t, 20.0))
        .rounded(px(ui_theme::R_BADGE))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .tooltip(note_tooltip(t, tip))
        .on_click(on_click)
        .child(
            svg()
                .path(icon)
                .size(header_px(t, 12.0))
                .text_color(rgb(color_hex)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_fit_layout_adapts_large_table_and_wide_columns_to_screen() {
        let mut raw = String::from("ColA\tColB\tColC\tColD\tColE\tColF\n");
        for i in 0..34 {
            raw.push_str(&format!(
                "service-{i}\trunning\t10.0.0.{i}\t8080\tproduction-east-1\thealthy and serving traffic\n"
            ));
        }
        let table = ParsedTable::detect(&raw).unwrap();
        let parsed = ParsedNote::Table(table.clone());

        let layout = compute_screen_fit_layout(
            &raw,
            &parsed,
            Some(&table),
            false,
            14.5,
            Some((2048.0, 1280.0)),
            1.24,
            false,
        );
        assert!(
            layout.compact,
            "35-row table should activate compact screen fit"
        );
        assert_eq!(
            layout.fit_scale, 1.0,
            "tall table must keep font scale fixed at 1.0 instead of shrinking text"
        );
        assert!(layout.win_size.0 <= (2048.0f32 * 0.92).ceil());
        assert!(layout.win_size.1 <= (1280.0f32 * 0.90).ceil());

        let fitted =
            fit_table_column_widths(&table, 15.0, layout.win_size.0 - 2.0, 1.24, layout.compact);
        assert!(fitted.iter().sum::<f32>() <= layout.win_size.0);
    }

    #[test]
    fn small_ephemeral_table_fits_all_rows_without_mid_word_wrap() {
        let raw = "Service\tLatency\tScale\tStatus\nWayland\t1.2ms\t1.25x\tReady\nGPUI\t3.4ms\t1.25x\tActive\nOCR-MNN\t18ms\t1.0x\tIdle";
        let table = ParsedTable::detect(raw).unwrap();
        let parsed = ParsedNote::Table(table.clone());
        let ui_scale = 1.24;
        let layout = compute_screen_fit_layout(
            raw,
            &parsed,
            Some(&table),
            false,
            14.5,
            Some((2048.0, 1280.0)),
            ui_scale,
            true,
        );
        assert!(!layout.compact);
        let eff_fs = (14.5 * ui_scale).round();
        let widths =
            fit_table_column_widths(&table, eff_fs, layout.win_size.0 - 2.0, ui_scale, false);
        let pad_x = 2.0 * (16.0 * ui_scale).round() + 1.0;
        // Col 0 must comfortably fit 7-char tokens ("Wayland", "OCR-MNN") with zero mid-word break.
        assert!(
            widths[0] - pad_x >= 7.0 * (eff_fs * 0.68),
            "col 0 content width {} too tight for Wayland at {}px",
            widths[0] - pad_x,
            eff_fs
        );
        // Height must fit header + all 4 rows + rounded bottom cap without clipping row 4.
        let hdr_h = (EPHEMERAL_HEADER_H * ui_scale.min(1.12)).round();
        let row_h = (eff_fs * 1.54).round() + 2.0 * (12.0 * ui_scale).round() + 1.0;
        let cap_h = (11.0 * ui_scale).round();
        assert!(
            layout.win_size.1 >= hdr_h + 4.0 * row_h + cap_h,
            "window height {} clips row 4 (needed >= {})",
            layout.win_size.1,
            hdr_h + 4.0 * row_h + cap_h
        );
    }

    #[test]
    fn prose_note_wraps_short_and_widens_long_content_to_avoid_scrolling() {
        let short_prose = "这是一个很长的段落用于验证高分屏下不会因为单行很长就把便贴窗口拉宽到一千八百像素从而导致右边全是空白。\n第二行内容正常展示。\n第三行继续补充说明。";
        let short_layout = compute_screen_fit_layout(
            short_prose,
            &ParsedNote::Text,
            None,
            false,
            14.5,
            Some((2048.0, 1280.0)),
            1.24,
            false,
        );
        assert!(!short_layout.compact);
        assert_eq!(short_layout.fit_scale, 1.0);
        assert!(short_layout.win_size.0 <= 860.0);

        let long_prose = (0..50)
            .map(|i| format!("第 {i} 行：这是一段较长的记录内容，用于验证超长文本会优先扩展宽度并自适应紧凑排版以尽量单屏看完。"))
            .collect::<Vec<_>>()
            .join("\n");
        let long_layout = compute_screen_fit_layout(
            &long_prose,
            &ParsedNote::Text,
            None,
            false,
            14.5,
            Some((2048.0, 1280.0)),
            1.24,
            false,
        );
        assert!(long_layout.win_size.0 > short_layout.win_size.0);
        assert!(long_layout.compact);
        assert_eq!(long_layout.fit_scale, 1.0);
    }

    #[test]
    fn ephemeral_workspace_detects_formats_without_touching_saved_tabs() {
        let prefs = slate_ui::StagePreferences::default();
        let ws = build_ephemeral_workspace(
            &EphemeralPinSeed {
                content: "A\tB\n1\t2".to_string(),
                html: None,
                force_table: false,
            },
            &prefs,
        );
        assert_eq!(ws.tabs.len(), 1);
        assert!(ws.tabs[0].view_as_table);
        assert_eq!(ws.tabs[0].format_short_tag(), "表");

        let kv_ws = build_ephemeral_workspace(
            &EphemeralPinSeed {
                content: "HOST=127.0.0.1\nPORT=5432".to_string(),
                html: None,
                force_table: false,
            },
            &prefs,
        );
        assert!(!kv_ws.tabs[0].view_as_table);
        assert_eq!(kv_ws.tabs[0].format_short_tag(), "键");

        let raw_prefs = slate_ui::StagePreferences {
            auto_format_clipboard: false,
            default_tint: "Amber".into(),
            default_opacity: 0.85,
            ..Default::default()
        };
        let raw_ws = build_ephemeral_workspace(
            &EphemeralPinSeed {
                content: "A\tB\n1\t2".to_string(),
                html: None,
                force_table: false,
            },
            &raw_prefs,
        );
        assert!(!raw_ws.tabs[0].view_as_table);
        assert!(raw_ws.tabs[0].raw_override);
        assert_eq!(raw_ws.tint, slate_core::NoteTint::Amber);
        assert_eq!(raw_ws.opacity, 0.85);
    }

    #[test]
    fn deferred_single_click_copy_guards_focus_double_click_and_drag() {
        assert!(should_defer_single_click_copy(true, 1, false));
        assert!(!should_defer_single_click_copy(false, 1, false));
        assert!(!should_defer_single_click_copy(true, 2, false));
        assert!(!should_defer_single_click_copy(true, 1, true));
    }
}
