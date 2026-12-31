use gpui::{
    Bounds, Context, ElementInputHandler, EntityInputHandler, FocusHandle, Focusable, Hsla,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Point, Render, ShapedLine, SharedString, StrikethroughStyle, Styled,
    TextRun, UTF16Selection, UnderlineStyle, Window, canvas, div, fill, point, px, rgba, size,
};
use std::ops::Range;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq)]
pub struct HoveredLogicalLine {
    pub line_idx: usize,
    pub byte_range: Range<usize>,
    /// Y offset relative to `bounds.origin.y` of the first visual row of this logical line.
    pub rel_top_y: f32,
    pub line_height: f32,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineVisualKind {
    Normal,
    Checked,
    Unchecked,
    Heading,
    Bullet,
    Divider,
}

#[derive(Clone)]
struct ShapedLineEntry {
    logical_line_idx: usize,
    is_first_visual_row: bool,
    is_last_visual_row: bool,
    is_empty_line: bool,
    line_kind: LineVisualKind,
    byte_start: usize,
    byte_end: usize,
    shaped: ShapedLine,
}

#[derive(Default)]
struct TextEditorLayout {
    bounds: Bounds<Pixels>,
    outer_origin_x: Pixels,
    line_height: Pixels,
    scroll_x: Pixels,
    last_width: f32,
    lines: Vec<ShapedLineEntry>,
}

const MAX_UNDO_STEPS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
struct EditorSnapshot {
    content: String,
    anchor: usize,
    cursor: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UndoKind {
    Typing,
    Delete,
    Other,
}

impl TextEditorLayout {
    fn line_and_x_for_byte(&self, byte_idx: usize) -> (usize, Pixels) {
        if self.lines.is_empty() {
            return (0, px(0.0));
        }
        for (idx, line) in self.lines.iter().enumerate() {
            if byte_idx >= line.byte_start && byte_idx <= line.byte_end {
                let rel = byte_idx.saturating_sub(line.byte_start);
                return (idx, line.shaped.x_for_index(rel));
            }
        }
        let last_idx = self.lines.len() - 1;
        let last = &self.lines[last_idx];
        (last_idx, last.shaped.x_for_index(last.shaped.len()))
    }

    fn byte_for_point(&self, pos: Point<Pixels>, content_len: usize) -> usize {
        if self.lines.is_empty() || f32::from(self.line_height) <= 0.0 {
            return content_len;
        }
        let rel_y = f32::from(pos.y - self.bounds.origin.y).max(0.0);
        let line_idx = ((rel_y / f32::from(self.line_height)).floor() as usize)
            .min(self.lines.len().saturating_sub(1));
        let line = &self.lines[line_idx];
        let local_x = pos.x - self.bounds.origin.x + self.scroll_x;
        let rel_byte = if f32::from(local_x) <= 0.0 {
            0
        } else {
            line.shaped.closest_index_for_x(local_x)
        };
        (line.byte_start + rel_byte)
            .min(line.byte_end)
            .min(content_len)
    }

    fn caret_bounds(&self, byte_idx: usize) -> Option<Bounds<Pixels>> {
        if self.lines.is_empty() || f32::from(self.bounds.size.height) <= 0.0 {
            return None;
        }
        let (line_idx, caret_x) = self.line_and_x_for_byte(byte_idx);
        let x = self.bounds.origin.x - self.scroll_x + caret_x;
        let y = self.bounds.origin.y + self.line_height * line_idx as f32;
        Some(Bounds::new(
            point(x, y),
            size(px(2.0), self.line_height.max(px(14.0))),
        ))
    }
}

pub struct TextEditor {
    pub focus_handle: FocusHandle,
    pub content: String,
    pub selected_range: Range<usize>,
    pub marked_range: Option<Range<usize>>,
    pub color: [u8; 4],
    pub font_size: f32,
    pub auto_focus: bool,
    pub fill_container: bool,
    pub min_height: f32,
    pub vertical_padding: f32,
    pub right_padding: f32,
    pub placeholder: String,
    pub placeholder_color: [u8; 4],
    pub single_line: bool,
    pub enter_inserts_newline: bool,
    pub tab_inserts_tab: bool,
    pub soft_wrap: bool,
    pub monospace: bool,
    pub show_line_numbers: bool,
    pub gutter_color: [u8; 4],
    pub gutter_divider_color: [u8; 4],
    pub gutter_bg_color: Option<[u8; 4]>,
    pub highlight_checked_lines: bool,
    pub check_accent_color: [u8; 4],
    pub muted_text_color: [u8; 4],
    pub caret_color: [u8; 4],
    pub selection_color: [u8; 4],
    anchor: usize,
    cursor: usize,
    is_selecting: bool,
    undo_stack: Vec<EditorSnapshot>,
    redo_stack: Vec<EditorSnapshot>,
    last_undo_kind: Option<UndoKind>,
    layout_cache: Arc<Mutex<TextEditorLayout>>,
}

impl TextEditor {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: String::new(),
            selected_range: 0..0,
            marked_range: None,
            color: [255, 69, 58, 255],
            font_size: 28.0,
            auto_focus: true,
            fill_container: false,
            min_height: 0.0,
            vertical_padding: 0.0,
            right_padding: 0.0,
            placeholder: String::new(),
            placeholder_color: [142, 142, 152, 200],
            single_line: false,
            enter_inserts_newline: false,
            tab_inserts_tab: false,
            soft_wrap: false,
            monospace: false,
            show_line_numbers: false,
            gutter_color: [118, 120, 126, 255],
            gutter_divider_color: [0, 0, 0, 22],
            gutter_bg_color: None,
            highlight_checked_lines: false,
            check_accent_color: [36, 122, 87, 255],
            muted_text_color: [94, 96, 104, 255],
            caret_color: [0x25, 0x58, 0xB8, 0xFF],
            selection_color: [0x25, 0x58, 0xB8, 0x3D],
            anchor: 0,
            cursor: 0,
            is_selecting: false,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_undo_kind: None,
            layout_cache: Arc::new(Mutex::new(TextEditorLayout::default())),
        }
    }

    pub fn reset(&mut self, initial: &str) {
        self.content = initial.to_string();
        let end = self.content.len();
        self.anchor = end;
        self.cursor = end;
        self.selected_range = end..end;
        self.marked_range = None;
        self.is_selecting = false;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.last_undo_kind = None;
        if let Ok(mut layout) = self.layout_cache.lock() {
            layout.scroll_x = px(0.0);
        }
    }

    /// Syncs ink, placeholder, muted, gutter, caret, and selection colors from `StudioTheme`.
    pub fn apply_theme(&mut self, t: &crate::ui::theme::StudioTheme) {
        self.color = crate::ui::theme::rgb_u32_to_rgba_u8(t.text_primary);
        self.placeholder_color = crate::ui::theme::rgb_u32_to_rgba_u8(t.text_muted);
        self.muted_text_color = crate::ui::theme::rgb_u32_to_rgba_u8(t.text_muted);
        self.gutter_color = crate::ui::theme::rgb_u32_to_rgba_u8(t.text_muted);
        self.check_accent_color = crate::ui::theme::rgb_u32_to_rgba_u8(t.success);
        self.caret_color = t.caret_rgba();
        self.selection_color = t.selection_rgba();
    }

    pub fn hovered_logical_line(&self, window_pos: Point<Pixels>) -> Option<HoveredLogicalLine> {
        let layout = self
            .layout_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let line_ranges: Vec<(usize, usize)> = layout
            .lines
            .iter()
            .map(|l| (l.byte_start, l.byte_end))
            .collect();
        let gutter_extra = (layout.bounds.origin.x - layout.outer_origin_x).max(px(0.0));
        let hover_bounds = Bounds::new(
            point(
                layout.bounds.origin.x - gutter_extra,
                layout.bounds.origin.y,
            ),
            size(
                layout.bounds.size.width + gutter_extra,
                layout.bounds.size.height,
            ),
        );
        resolve_hovered_logical_line(
            &self.content,
            &line_ranges,
            hover_bounds,
            f32::from(layout.line_height),
            window_pos,
        )
    }

    pub fn replace_line(
        &mut self,
        line_idx: usize,
        new_line: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let ranges = split_line_ranges(&self.content);
        let Some(range) = ranges.get(line_idx).cloned() else {
            return false;
        };
        self.apply_replacement(range, new_line, window, cx);
        true
    }

    fn record_undo(&mut self, kind: UndoKind) {
        let should_coalesce = matches!(
            (self.last_undo_kind, kind),
            (Some(UndoKind::Typing), UndoKind::Typing) | (Some(UndoKind::Delete), UndoKind::Delete)
        ) && !self.undo_stack.is_empty();
        if !should_coalesce {
            push_snapshot(
                &mut self.undo_stack,
                EditorSnapshot {
                    content: self.content.clone(),
                    anchor: self.anchor,
                    cursor: self.cursor,
                },
            );
        }
        self.redo_stack.clear();
        self.last_undo_kind = Some(kind);
    }

    fn apply_undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        push_snapshot(
            &mut self.redo_stack,
            EditorSnapshot {
                content: self.content.clone(),
                anchor: self.anchor,
                cursor: self.cursor,
            },
        );
        self.content = prev.content;
        self.anchor = prev.anchor;
        self.cursor = prev.cursor;
        self.sync_selection();
        self.marked_range = None;
        self.last_undo_kind = None;
        true
    }

    fn apply_redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        push_snapshot(
            &mut self.undo_stack,
            EditorSnapshot {
                content: self.content.clone(),
                anchor: self.anchor,
                cursor: self.cursor,
            },
        );
        self.content = next.content;
        self.anchor = next.anchor;
        self.cursor = next.cursor;
        self.sync_selection();
        self.marked_range = None;
        self.last_undo_kind = None;
        true
    }

    fn sync_selection(&mut self) {
        self.anchor = clamp_char_boundary(&self.content, self.anchor);
        self.cursor = clamp_char_boundary(&self.content, self.cursor);
        let start = self.anchor.min(self.cursor);
        let end = self.anchor.max(self.cursor);
        self.selected_range = start..end;
    }

    fn set_cursor(&mut self, pos: usize, extend_selection: bool) {
        let clamped = clamp_char_boundary(&self.content, pos);
        self.cursor = clamped;
        if !extend_selection {
            self.anchor = clamped;
        }
        self.sync_selection();
    }

    fn apply_replacement(
        &mut self,
        range: Range<usize>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sanitized: String;
        let replacement = if self.single_line && new_text.contains(['\n', '\r']) {
            sanitized = new_text.replace("\r\n", " ").replace(['\n', '\r'], " ");
            sanitized.as_str()
        } else {
            new_text
        };
        let kind = if replacement.is_empty() {
            UndoKind::Delete
        } else if replacement.chars().count() == 1 && !replacement.contains(['\n', '\r']) {
            UndoKind::Typing
        } else {
            UndoKind::Other
        };
        self.record_undo(kind);
        let start = clamp_char_boundary(&self.content, range.start);
        let end = clamp_char_boundary(&self.content, range.end).max(start);
        self.content.replace_range(start..end, replacement);
        let next_pos = start + replacement.len();
        self.anchor = next_pos;
        self.cursor = next_pos;
        self.selected_range = next_pos..next_pos;
        self.marked_range = None;
        window.invalidate_character_coordinates();
        cx.emit(TextEditorEvent::Changed);
        cx.notify();
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        utf16_to_utf8(&self.content, offset)
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        utf8_to_utf16(&self.content, offset)
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn handle_mouse_down(
        &mut self,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_selection();
        self.focus_handle.focus(window);
        let clicked = {
            let layout = self
                .layout_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            layout.byte_for_point(ev.position, self.content.len())
        };
        match ev.click_count {
            0 | 1 => {
                self.set_cursor(clicked, ev.modifiers.shift);
                self.is_selecting = true;
            }
            2 => {
                let (start, end) = word_range_at(&self.content, clicked);
                self.anchor = start;
                self.cursor = end;
                self.sync_selection();
                self.is_selecting = false;
            }
            _ => {
                self.anchor = 0;
                self.cursor = self.content.len();
                self.sync_selection();
                self.is_selecting = false;
            }
        }
        self.marked_range = None;
        window.invalidate_character_coordinates();
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    fn handle_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_selecting {
            return;
        }
        if ev.pressed_button != Some(MouseButton::Left) {
            self.is_selecting = false;
            return;
        }
        let pos = {
            let layout = self
                .layout_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            layout.byte_for_point(ev.position, self.content.len())
        };
        if pos != self.cursor {
            self.set_cursor(pos, true);
            window.invalidate_character_coordinates();
            cx.notify();
        }
    }

    fn handle_mouse_up(
        &mut self,
        _ev: &MouseUpEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        self.is_selecting = false;
    }

    fn handle_key_down(
        &mut self,
        ev: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_selection();
        let ctrl = ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform;
        let shift = ev.keystroke.modifiers.shift;
        let key_lower = ev.keystroke.key.to_ascii_lowercase();

        if ctrl {
            match key_lower.as_str() {
                "z" => {
                    let changed = if shift {
                        self.apply_redo()
                    } else {
                        self.apply_undo()
                    };
                    if changed {
                        window.invalidate_character_coordinates();
                        cx.emit(TextEditorEvent::Changed);
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "y" => {
                    if self.apply_redo() {
                        window.invalidate_character_coordinates();
                        cx.emit(TextEditorEvent::Changed);
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "a" => {
                    self.anchor = 0;
                    self.cursor = self.content.len();
                    self.sync_selection();
                    self.marked_range = None;
                    window.invalidate_character_coordinates();
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                "v" => {
                    let clip = cx
                        .read_from_clipboard()
                        .and_then(|item| item.text())
                        .or_else(crate::clipboard::read_text_from_clipboard);
                    if let Some(text) = clip {
                        let range = self.selected_range.clone();
                        self.apply_replacement(range, &text, window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "c" if !self.selected_range.is_empty() => {
                    if let Some(slice) = self.content.get(self.selected_range.clone()) {
                        // Single clipboard owner per platform: on Wayland avoid racing `clipboard-serve`.
                        #[cfg(not(target_os = "linux"))]
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(slice.to_string()));
                        let _ = crate::clipboard::copy_text_to_clipboard(slice);
                    }
                    cx.stop_propagation();
                    return;
                }
                "x" if !self.selected_range.is_empty() => {
                    if let Some(slice) = self.content.get(self.selected_range.clone()) {
                        #[cfg(not(target_os = "linux"))]
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(slice.to_string()));
                        let _ = crate::clipboard::copy_text_to_clipboard(slice);
                    }
                    let range = self.selected_range.clone();
                    self.apply_replacement(range, "", window, cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }

        match key_lower.as_str() {
            "left" => {
                cx.stop_propagation();
                self.marked_range = None;
                let changed = move_cursor_left(
                    &self.content,
                    &mut self.anchor,
                    &mut self.cursor,
                    ctrl,
                    shift,
                );
                self.sync_selection();
                if changed {
                    window.invalidate_character_coordinates();
                    cx.notify();
                }
            }
            "right" => {
                cx.stop_propagation();
                self.marked_range = None;
                let changed = move_cursor_right(
                    &self.content,
                    &mut self.anchor,
                    &mut self.cursor,
                    ctrl,
                    shift,
                );
                self.sync_selection();
                if changed {
                    window.invalidate_character_coordinates();
                    cx.notify();
                }
            }
            "up" => {
                cx.stop_propagation();
                self.marked_range = None;
                let changed = if self.single_line {
                    let next = 0;
                    let prev = (self.anchor, self.cursor);
                    self.set_cursor(next, shift);
                    prev != (self.anchor, self.cursor)
                } else {
                    move_cursor_vertical(
                        &self.content,
                        &mut self.anchor,
                        &mut self.cursor,
                        -1,
                        shift,
                    )
                };
                self.sync_selection();
                if changed {
                    window.invalidate_character_coordinates();
                    cx.notify();
                }
            }
            "down" => {
                cx.stop_propagation();
                self.marked_range = None;
                let changed = if self.single_line {
                    let next = self.content.len();
                    let prev = (self.anchor, self.cursor);
                    self.set_cursor(next, shift);
                    prev != (self.anchor, self.cursor)
                } else {
                    move_cursor_vertical(
                        &self.content,
                        &mut self.anchor,
                        &mut self.cursor,
                        1,
                        shift,
                    )
                };
                self.sync_selection();
                if changed {
                    window.invalidate_character_coordinates();
                    cx.notify();
                }
            }
            "home" => {
                cx.stop_propagation();
                self.marked_range = None;
                let target = if ctrl {
                    0
                } else {
                    line_start_for(&self.content, self.cursor)
                };
                self.set_cursor(target, shift);
                window.invalidate_character_coordinates();
                cx.notify();
            }
            "end" => {
                cx.stop_propagation();
                self.marked_range = None;
                let target = if ctrl {
                    self.content.len()
                } else {
                    line_end_for(&self.content, self.cursor)
                };
                self.set_cursor(target, shift);
                window.invalidate_character_coordinates();
                cx.notify();
            }
            "enter" | "return" => {
                cx.stop_propagation();
                if self.enter_inserts_newline && !self.single_line {
                    if ctrl {
                        cx.emit(TextEditorEvent::Commit);
                    } else {
                        let range = self.selected_range.clone();
                        self.apply_replacement(range, "\n", window, cx);
                    }
                } else if shift && !self.single_line {
                    let range = self.selected_range.clone();
                    self.apply_replacement(range, "\n", window, cx);
                } else {
                    cx.emit(TextEditorEvent::Commit);
                }
            }
            "tab" if self.tab_inserts_tab && !self.single_line && !ctrl => {
                cx.stop_propagation();
                let range = self.selected_range.clone();
                self.apply_replacement(range, "\t", window, cx);
            }
            "escape" => {
                cx.stop_propagation();
                cx.emit(TextEditorEvent::Cancel);
            }
            "backspace" => {
                cx.stop_propagation();
                self.record_undo(UndoKind::Delete);
                if delete_backward(&mut self.content, &mut self.anchor, &mut self.cursor, ctrl) {
                    self.sync_selection();
                    self.marked_range = None;
                    window.invalidate_character_coordinates();
                    cx.emit(TextEditorEvent::Changed);
                    cx.notify();
                } else {
                    self.undo_stack.pop();
                    self.last_undo_kind = None;
                }
            }
            "delete" => {
                cx.stop_propagation();
                self.record_undo(UndoKind::Delete);
                if delete_forward(&mut self.content, &mut self.anchor, &mut self.cursor, ctrl) {
                    self.sync_selection();
                    self.marked_range = None;
                    window.invalidate_character_coordinates();
                    cx.emit(TextEditorEvent::Changed);
                    cx.notify();
                } else {
                    self.undo_stack.pop();
                    self.last_undo_kind = None;
                }
            }
            _ => {}
        }
    }
}

impl EntityInputHandler for TextEditor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content.get(range)?.to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        self.sync_selection();
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.cursor < self.anchor,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_selection();
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        self.apply_replacement(range, new_text, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_selection();
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());

        let start = clamp_char_boundary(&self.content, range.start);
        let end = clamp_char_boundary(&self.content, range.end).max(start);
        self.content.replace_range(start..end, new_text);

        if !new_text.is_empty() {
            self.marked_range = Some(start..start + new_text.len());
        } else {
            self.marked_range = None;
        }

        if let Some(rel_utf16) = new_selected_range_utf16 {
            let rel_start = utf16_to_utf8(new_text, rel_utf16.start);
            let rel_end = utf16_to_utf8(new_text, rel_utf16.end);
            self.anchor = start + rel_start;
            self.cursor = start + rel_end;
        } else {
            self.anchor = start + new_text.len();
            self.cursor = self.anchor;
        }
        self.sync_selection();
        window.invalidate_character_coordinates();
        cx.emit(TextEditorEvent::Changed);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let byte_start = self.offset_from_utf16(range_utf16.start);
        let layout = self
            .layout_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Some(layout.caret_bounds(byte_start).unwrap_or(bounds))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let byte_idx = {
            let layout = self
                .layout_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            layout.byte_for_point(point, self.content.len())
        };
        Some(self.offset_to_utf16(byte_idx))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEditorEvent {
    Commit,
    Cancel,
    Changed,
}

impl gpui::EventEmitter<TextEditorEvent> for TextEditor {}

impl Focusable for TextEditor {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn rgba_to_hsla(c: [u8; 4]) -> Hsla {
    let u = ((c[0] as u32) << 24) | ((c[1] as u32) << 16) | ((c[2] as u32) << 8) | (c[3] as u32);
    rgba(u).into()
}

impl Render for TextEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_selection();
        if self.auto_focus && !self.focus_handle.is_focused(window) {
            self.focus_handle.focus(window);
        }
        let is_focused = self.focus_handle.is_focused(window);
        let entity = cx.entity().clone();
        let focus_handle = self.focus_handle.clone();
        let layout_cache = self.layout_cache.clone();

        let mut font = window.text_style().font();
        if self.monospace {
            font.family = crate::ui::theme::FONT_MONO.into();
        }
        let text_hsla = rgba_to_hsla(self.color);
        let placeholder_hsla = rgba_to_hsla(self.placeholder_color);
        let font_size_px = px(self.font_size);
        let line_h = if self.fill_container || self.soft_wrap {
            (self.font_size * 1.62).round()
        } else {
            self.font_size
        };
        let line_h_px = px(line_h);
        let vertical_padding = if self.single_line {
            0.0
        } else {
            self.vertical_padding.max(0.0)
        };
        let right_padding = if self.single_line {
            0.0
        } else {
            self.right_padding.max(0.0)
        };

        let (prev_scroll_x, last_width) = {
            let guard = self
                .layout_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (f32::from(guard.scroll_x), guard.last_width)
        };
        let wrap_limit = if self.soft_wrap && !self.single_line && last_width >= 80.0 {
            Some((last_width - 4.0).max(40.0))
        } else {
            None
        };

        let line_ranges = split_line_ranges(&self.content);
        let logical_line_count = line_ranges.len().max(1);
        let show_line_numbers = self.show_line_numbers && !self.single_line;
        let highlight_checked_lines = self.highlight_checked_lines && !self.single_line;
        let gutter_font_px = (self.font_size * 0.80)
            .max(crate::ui::theme::FS_META)
            .round();
        let est_min_rows = if show_line_numbers && self.min_height > 0.0 {
            ((self.min_height - vertical_padding * 2.0) / line_h)
                .ceil()
                .max(1.0) as usize
        } else {
            1
        };
        let gutter_w = if show_line_numbers {
            let digits = logical_line_count
                .max(est_min_rows)
                .to_string()
                .len()
                .max(2) as f32;
            (digits * gutter_font_px * 0.62 + 22.0).max(40.0).round()
        } else {
            0.0
        };
        let gutter_gap = if show_line_numbers { 14.0 } else { 0.0 };
        let gutter_total_w = gutter_w + gutter_gap;
        let is_dark_surface = text_hsla.l > 0.5;
        let gutter_hsla = Hsla {
            a: if is_dark_surface { 0.68 } else { 0.72 },
            ..rgba_to_hsla(self.gutter_color)
        };
        let gutter_ghost_hsla = Hsla {
            a: if is_dark_surface { 0.28 } else { 0.25 },
            ..rgba_to_hsla(self.gutter_color)
        };
        let gutter_active_hsla = text_hsla;
        let gutter_divider_hsla = rgba_to_hsla(self.gutter_divider_color);
        let gutter_bg_hsla = self.gutter_bg_color.map(rgba_to_hsla);
        let check_accent_hsla = rgba_to_hsla(self.check_accent_color);
        let muted_hsla = rgba_to_hsla(self.muted_text_color);
        let mut mono_font = font.clone();
        mono_font.family = crate::ui::theme::FONT_MONO.into();

        let gutter_num_shaped: Vec<ShapedLine> = if show_line_numbers {
            (1..=logical_line_count)
                .map(|n| {
                    let s = n.to_string();
                    let run = TextRun {
                        len: s.len(),
                        font: mono_font.clone(),
                        color: gutter_hsla,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    window.text_system().shape_line(
                        SharedString::from(s),
                        px(gutter_font_px),
                        &[run],
                        None,
                    )
                })
                .collect()
        } else {
            Vec::new()
        };

        let mut shaped_lines = Vec::with_capacity(line_ranges.len());
        let mut max_line_w = 0.0f32;
        for (logical_line_idx, range) in line_ranges.into_iter().enumerate() {
            let line_str = &self.content[range.clone()];
            let is_empty_line = line_str.trim().is_empty();
            let visual_meta = highlight_checked_lines
                .then(|| logical_line_visual_meta(line_str))
                .flatten();
            let (line_kind, check_style) = match visual_meta {
                Some((kind, marker_start, marker_end, body_start)) => (
                    kind,
                    Some(LineCheckStyle {
                        kind,
                        marker_start: range.start + marker_start,
                        marker_end: range.start + marker_end,
                        body_start: range.start + body_start,
                        accent: check_accent_hsla,
                        muted: muted_hsla,
                    }),
                ),
                None => (LineVisualKind::Normal, None),
            };
            if let Some(max_w) = wrap_limit
                && !line_str.is_empty()
            {
                let mut offset = 0usize;
                let mut seg_idx = 0usize;
                while offset < line_str.len() {
                    let sub = &line_str[offset..];
                    let seg_start = range.start + offset;
                    let runs = build_line_runs(
                        sub.len(),
                        seg_start,
                        self.marked_range.as_ref(),
                        font.clone(),
                        text_hsla,
                        check_style,
                    );
                    let shaped = window.text_system().shape_line(
                        SharedString::from(sub.to_string()),
                        font_size_px,
                        &runs,
                        None,
                    );
                    if f32::from(shaped.width) <= max_w {
                        max_line_w = max_line_w.max(f32::from(shaped.width));
                        shaped_lines.push(ShapedLineEntry {
                            logical_line_idx,
                            is_first_visual_row: seg_idx == 0,
                            is_last_visual_row: true,
                            is_empty_line,
                            line_kind,
                            byte_start: seg_start,
                            byte_end: range.end,
                            shaped,
                        });
                        break;
                    }
                    let raw_split = shaped.closest_index_for_x(px(max_w));
                    let mut split_rel = clamp_char_boundary(sub, raw_split);
                    if split_rel == 0 {
                        split_rel = next_char_boundary(sub, 0);
                    } else if let Some(ws) = sub[..split_rel].rfind(char::is_whitespace)
                        && ws > split_rel / 2
                    {
                        split_rel = next_char_boundary(sub, ws);
                    }
                    let piece = &sub[..split_rel];
                    let piece_runs = build_line_runs(
                        piece.len(),
                        seg_start,
                        self.marked_range.as_ref(),
                        font.clone(),
                        text_hsla,
                        check_style,
                    );
                    let piece_shaped = window.text_system().shape_line(
                        SharedString::from(piece.to_string()),
                        font_size_px,
                        &piece_runs,
                        None,
                    );
                    max_line_w = max_line_w.max(f32::from(piece_shaped.width));
                    let next_offset = offset + split_rel;
                    shaped_lines.push(ShapedLineEntry {
                        logical_line_idx,
                        is_first_visual_row: seg_idx == 0,
                        is_last_visual_row: next_offset >= line_str.len(),
                        is_empty_line,
                        line_kind,
                        byte_start: seg_start,
                        byte_end: seg_start + split_rel,
                        shaped: piece_shaped,
                    });
                    offset = next_offset;
                    seg_idx += 1;
                }
            } else {
                let runs = build_line_runs(
                    line_str.len(),
                    range.start,
                    self.marked_range.as_ref(),
                    font.clone(),
                    text_hsla,
                    check_style,
                );
                let shaped = window.text_system().shape_line(
                    SharedString::from(line_str.to_string()),
                    font_size_px,
                    &runs,
                    None,
                );
                max_line_w = max_line_w.max(f32::from(shaped.width));
                shaped_lines.push(ShapedLineEntry {
                    logical_line_idx,
                    is_first_visual_row: true,
                    is_last_visual_row: true,
                    is_empty_line,
                    line_kind,
                    byte_start: range.start,
                    byte_end: range.end,
                    shaped,
                });
            }
        }

        let placeholder_shaped = if self.content.is_empty() && !self.placeholder.is_empty() {
            let run = TextRun {
                len: self.placeholder.len(),
                font: font.clone(),
                color: placeholder_hsla,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window.text_system().shape_line(
                SharedString::from(self.placeholder.clone()),
                font_size_px,
                &[run],
                None,
            );
            max_line_w = max_line_w.max(f32::from(shaped.width));
            Some(shaped)
        } else {
            None
        };

        let total_h = (shaped_lines.len().max(1) as f32 * line_h + vertical_padding * 2.0)
            .max(self.min_height);
        let font_size = self.font_size;
        let selected_range = self.selected_range.clone();
        let cursor = self.cursor;
        let single_line = self.single_line;
        let fill_container = self.fill_container;
        let soft_wrap = self.soft_wrap;
        let caret_color: Hsla = if fill_container {
            rgba_to_hsla(self.caret_color)
        } else {
            text_hsla
        };
        let selection_color: Hsla = rgba_to_hsla(self.selection_color);

        let container = div()
            .id(("text-editor", cx.entity_id()))
            .track_focus(&self.focus_handle)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::handle_mouse_down))
            .on_mouse_move(cx.listener(Self::handle_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::handle_mouse_up))
            .on_key_down(cx.listener(Self::handle_key_down));

        let styled = if self.fill_container || self.soft_wrap {
            container
                .w_full()
                .min_w_0()
                .h(px(total_h))
                .overflow_hidden()
                .cursor_text()
        } else {
            let w = (max_line_w + 6.0).max(8.0);
            container.min_w(px(w)).h(px(total_h)).cursor_text()
        };

        styled.p(px(0.0)).m(px(0.0)).border_0().relative().child(
            canvas(
                move |_bounds, _window, _cx| (),
                move |outer_bounds, (), window, cx| {
                    let vpad_px = px(vertical_padding);
                    let rpad_px = px(right_padding);
                    let content_h = (outer_bounds.size.height - vpad_px * 2.0).max(px(1.0));
                    let bounds = if show_line_numbers {
                        Bounds::new(
                            point(
                                outer_bounds.origin.x + px(gutter_total_w),
                                outer_bounds.origin.y + vpad_px,
                            ),
                            size(
                                (outer_bounds.size.width - px(gutter_total_w) - rpad_px)
                                    .max(px(1.0)),
                                content_h,
                            ),
                        )
                    } else {
                        Bounds::new(
                            point(outer_bounds.origin.x, outer_bounds.origin.y + vpad_px),
                            size((outer_bounds.size.width - rpad_px).max(px(1.0)), content_h),
                        )
                    };

                    window.handle_input(
                        &focus_handle,
                        ElementInputHandler::new(bounds, entity.clone()),
                        cx,
                    );

                    // Compute horizontal scroll offset for single-line inputs overflowing width.
                    let mut scroll_x = if single_line && fill_container {
                        prev_scroll_x.max(0.0)
                    } else {
                        0.0
                    };
                    let (caret_line_idx, caret_x_px) = {
                        let tmp = TextEditorLayout {
                            bounds,
                            outer_origin_x: outer_bounds.origin.x,
                            line_height: line_h_px,
                            scroll_x: px(0.0),
                            last_width: 0.0,
                            lines: shaped_lines.clone(),
                        };
                        tmp.line_and_x_for_byte(cursor)
                    };
                    if single_line && fill_container {
                        let caret_x = f32::from(caret_x_px);
                        let avail_w = (f32::from(bounds.size.width) - 4.0).max(16.0);
                        if caret_x - scroll_x > avail_w {
                            scroll_x = caret_x - avail_w;
                        } else if caret_x < scroll_x {
                            scroll_x = (caret_x - 12.0).max(0.0);
                        }
                        if max_line_w <= avail_w {
                            scroll_x = 0.0;
                        }
                    }

                    let width_changed = {
                        let mut guard = layout_cache
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        let prev_w = guard.last_width;
                        let new_w = f32::from(bounds.size.width);
                        guard.bounds = bounds;
                        guard.outer_origin_x = outer_bounds.origin.x;
                        guard.line_height = line_h_px;
                        guard.scroll_x = px(scroll_x);
                        guard.last_width = new_w;
                        guard.lines = shaped_lines.clone();
                        soft_wrap && !single_line && new_w >= 80.0 && (prev_w - new_w).abs() > 1.0
                    };
                    if width_changed {
                        let ent = entity.clone();
                        window.defer(cx, move |_win, cx| {
                            ent.update(cx, |_, cx| cx.notify());
                        });
                    }

                    let scroll_px = px(scroll_x);

                    // 0. Paint optional line-number gutter + semantic row guides & task highlights
                    let active_logical_line = if is_focused && selected_range.is_empty() {
                        shaped_lines.get(caret_line_idx).map(|l| l.logical_line_idx)
                    } else {
                        None
                    };
                    let checked_row_bg = Hsla {
                        a: if is_dark_surface { 0.125 } else { 0.075 },
                        ..check_accent_hsla
                    };
                    let checked_gutter_bg = Hsla {
                        a: if is_dark_surface { 0.11 } else { 0.065 },
                        ..check_accent_hsla
                    };
                    let heading_row_bg = Hsla {
                        a: if is_dark_surface { 0.045 } else { 0.03 },
                        ..text_hsla
                    };
                    let active_row_bg = Hsla {
                        a: if is_dark_surface { 0.04 } else { 0.028 },
                        ..text_hsla
                    };
                    let row_rule_color = Hsla {
                        a: if is_dark_surface { 0.055 } else { 0.045 },
                        ..text_hsla
                    };
                    let heading_rule_color = Hsla {
                        a: if is_dark_surface { 0.14 } else { 0.11 },
                        ..text_hsla
                    };
                    let unchecked_rail_color = Hsla {
                        a: if is_dark_surface { 0.34 } else { 0.26 },
                        ..muted_hsla
                    };
                    let divider_rule_color = Hsla {
                        a: if is_dark_surface { 0.20 } else { 0.16 },
                        ..muted_hsla
                    };

                    if show_line_numbers {
                        if let Some(bg) = gutter_bg_hsla {
                            window.paint_quad(fill(
                                Bounds::new(
                                    outer_bounds.origin,
                                    size(px(gutter_w), outer_bounds.size.height),
                                ),
                                bg,
                            ));
                        }
                        window.paint_quad(fill(
                            Bounds::new(
                                point(
                                    outer_bounds.origin.x + px(gutter_w - 1.0),
                                    outer_bounds.origin.y,
                                ),
                                size(px(1.0), outer_bounds.size.height),
                            ),
                            gutter_divider_hsla,
                        ));
                    }

                    let row_x = if show_line_numbers {
                        outer_bounds.origin.x + px(gutter_w)
                    } else {
                        bounds.origin.x
                    };
                    let row_w = if show_line_numbers {
                        (outer_bounds.size.width - px(gutter_w)).max(px(0.0))
                    } else {
                        bounds.size.width
                    };

                    for (idx, line) in shaped_lines.iter().enumerate() {
                        let row_y = bounds.origin.y + line_h_px * idx as f32;
                        let is_active_line = active_logical_line == Some(line.logical_line_idx);
                        match line.line_kind {
                            LineVisualKind::Checked => {
                                if show_line_numbers {
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(outer_bounds.origin.x, row_y),
                                            size(px(gutter_w - 1.0), line_h_px),
                                        ),
                                        checked_gutter_bg,
                                    ));
                                }
                                window.paint_quad(fill(
                                    Bounds::new(point(row_x, row_y), size(row_w, line_h_px)),
                                    checked_row_bg,
                                ));
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(row_x, row_y + px(2.0)),
                                        size(px(3.0), (line_h_px - px(4.0)).max(px(4.0))),
                                    ),
                                    check_accent_hsla,
                                ));
                            }
                            LineVisualKind::Unchecked => {
                                if is_active_line {
                                    window.paint_quad(fill(
                                        Bounds::new(point(row_x, row_y), size(row_w, line_h_px)),
                                        active_row_bg,
                                    ));
                                }
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(row_x, row_y + px(4.0)),
                                        size(px(2.5), (line_h_px - px(8.0)).max(px(4.0))),
                                    ),
                                    unchecked_rail_color,
                                ));
                            }
                            LineVisualKind::Heading => {
                                window.paint_quad(fill(
                                    Bounds::new(point(row_x, row_y), size(row_w, line_h_px)),
                                    heading_row_bg,
                                ));
                            }
                            LineVisualKind::Divider => {
                                let mid_y = row_y + line_h_px * 0.5;
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(bounds.origin.x, mid_y),
                                        size((bounds.size.width - px(10.0)).max(px(0.0)), px(1.0)),
                                    ),
                                    divider_rule_color,
                                ));
                            }
                            LineVisualKind::Normal | LineVisualKind::Bullet => {
                                if is_active_line && !single_line {
                                    window.paint_quad(fill(
                                        Bounds::new(point(row_x, row_y), size(row_w, line_h_px)),
                                        active_row_bg,
                                    ));
                                }
                            }
                        }

                        // Subtle horizontal rule between distinct logical lines (keeps wrapped lines bonded).
                        if highlight_checked_lines
                            && !single_line
                            && line.is_last_visual_row
                            && !line.is_empty_line
                            && line.line_kind != LineVisualKind::Divider
                        {
                            let next_non_empty =
                                shaped_lines.get(idx + 1).is_some_and(|n| !n.is_empty_line);
                            if line.line_kind == LineVisualKind::Heading {
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(row_x, row_y + line_h_px - px(1.0)),
                                        size(row_w, px(1.0)),
                                    ),
                                    heading_rule_color,
                                ));
                            } else if next_non_empty {
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(row_x, row_y + line_h_px - px(1.0)),
                                        size(row_w, px(1.0)),
                                    ),
                                    row_rule_color,
                                ));
                            }
                        }

                        if show_line_numbers && line.is_first_visual_row {
                            if is_active_line && line.line_kind != LineVisualKind::Checked {
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(outer_bounds.origin.x, row_y),
                                        size(px(gutter_w - 1.0), line_h_px),
                                    ),
                                    active_row_bg,
                                ));
                            }
                            if let Some(num) = gutter_num_shaped.get(line.logical_line_idx) {
                                let x = (outer_bounds.origin.x + px(gutter_w - 9.0) - num.width)
                                    .max(outer_bounds.origin.x + px(4.0));
                                if is_active_line {
                                    let s = (line.logical_line_idx + 1).to_string();
                                    let active_run = TextRun {
                                        len: s.len(),
                                        font: mono_font.clone(),
                                        color: gutter_active_hsla,
                                        background_color: None,
                                        underline: None,
                                        strikethrough: None,
                                    };
                                    let active_num = window.text_system().shape_line(
                                        SharedString::from(s),
                                        px(gutter_font_px),
                                        &[active_run],
                                        None,
                                    );
                                    let _ =
                                        active_num.paint(point(x, row_y), line_h_px, window, cx);
                                } else {
                                    let _ = num.paint(point(x, row_y), line_h_px, window, cx);
                                }
                            }
                        } else if show_line_numbers {
                            let dot_run = TextRun {
                                len: "·".len(),
                                font: mono_font.clone(),
                                color: gutter_ghost_hsla,
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            };
                            let dot = window.text_system().shape_line(
                                SharedString::from("·"),
                                px(gutter_font_px),
                                &[dot_run],
                                None,
                            );
                            let x = (outer_bounds.origin.x + px(gutter_w - 9.0) - dot.width)
                                .max(outer_bounds.origin.x + px(4.0));
                            let _ = dot.paint(point(x, row_y), line_h_px, window, cx);
                        }
                    }

                    // Extend subtle trailing line numbers down to match the full container height
                    // so the sidebar stays visually unified with the popup height.
                    if show_line_numbers && !single_line {
                        let bottom_limit =
                            outer_bounds.origin.y + outer_bounds.size.height - vpad_px * 0.5;
                        let mut vis_row = shaped_lines.len();
                        let mut next_no = logical_line_count + 1;
                        loop {
                            let row_y = bounds.origin.y + line_h_px * vis_row as f32;
                            if row_y + line_h_px * 0.55 > bottom_limit {
                                break;
                            }
                            let label = next_no.to_string();
                            let ghost_run = TextRun {
                                len: label.len(),
                                font: mono_font.clone(),
                                color: gutter_ghost_hsla,
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            };
                            let ghost_num = window.text_system().shape_line(
                                SharedString::from(label),
                                px(gutter_font_px),
                                &[ghost_run],
                                None,
                            );
                            let x = (outer_bounds.origin.x + px(gutter_w - 9.0) - ghost_num.width)
                                .max(outer_bounds.origin.x + px(4.0));
                            let _ = ghost_num.paint(point(x, row_y), line_h_px, window, cx);
                            vis_row += 1;
                            next_no += 1;
                        }
                    }

                    // 1. Paint selection highlights
                    if is_focused && !selected_range.is_empty() {
                        for (idx, line) in shaped_lines.iter().enumerate() {
                            let sel_start = selected_range.start.max(line.byte_start);
                            let sel_end = selected_range.end.min(line.byte_end);
                            let spans_newline = selected_range.end > line.byte_end
                                && selected_range.start <= line.byte_end;
                            if sel_start < sel_end || spans_newline {
                                let x0 = line
                                    .shaped
                                    .x_for_index(sel_start.saturating_sub(line.byte_start));
                                let mut x1 = line
                                    .shaped
                                    .x_for_index(sel_end.saturating_sub(line.byte_start));
                                if spans_newline {
                                    x1 += px(6.0);
                                }
                                let w = (x1 - x0).max(px(2.0));
                                let rect = Bounds::new(
                                    point(
                                        bounds.origin.x - scroll_px + x0,
                                        bounds.origin.y + line_h_px * idx as f32,
                                    ),
                                    size(w, line_h_px),
                                );
                                window.paint_quad(fill(rect, selection_color));
                            }
                        }
                    }

                    // 2. Paint placeholder or shaped text lines
                    if let Some(ph) = &placeholder_shaped {
                        let _ = ph.paint(bounds.origin, line_h_px, window, cx);
                    } else {
                        for (idx, line) in shaped_lines.iter().enumerate() {
                            if !line.shaped.text.is_empty() {
                                let origin = point(
                                    bounds.origin.x - scroll_px,
                                    bounds.origin.y + line_h_px * idx as f32,
                                );
                                let _ = line.shaped.paint(origin, line_h_px, window, cx);
                            }
                        }
                    }

                    // 3. Paint crisp vertical caret bar (never injects literal `|` characters)
                    if is_focused && selected_range.is_empty() {
                        let caret_h = (line_h - 2.0).max(font_size * 0.85);
                        let caret_y_pad = ((line_h - caret_h) * 0.5).max(0.0);
                        let caret_origin = point(
                            bounds.origin.x - scroll_px + caret_x_px,
                            bounds.origin.y + line_h_px * caret_line_idx as f32 + px(caret_y_pad),
                        );
                        window.paint_quad(fill(
                            Bounds::new(caret_origin, size(px(1.5), px(caret_h))),
                            caret_color,
                        ));
                    }
                },
            )
            .size_full(),
        )
    }
}

#[derive(Clone, Copy)]
struct LineCheckStyle {
    kind: LineVisualKind,
    marker_start: usize,
    marker_end: usize,
    body_start: usize,
    accent: Hsla,
    muted: Hsla,
}

fn logical_line_visual_meta(line: &str) -> Option<(LineVisualKind, usize, usize, usize)> {
    const CHECK_MARKERS: &[(&str, LineVisualKind)] = &[
        ("- [ ] ", LineVisualKind::Unchecked),
        ("- [x] ", LineVisualKind::Checked),
        ("- [X] ", LineVisualKind::Checked),
        ("* [ ] ", LineVisualKind::Unchecked),
        ("* [x] ", LineVisualKind::Checked),
        ("* [X] ", LineVisualKind::Checked),
        ("[ ] ", LineVisualKind::Unchecked),
        ("[x] ", LineVisualKind::Checked),
        ("[X] ", LineVisualKind::Checked),
    ];
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("✓ ") {
        return Some((
            LineVisualKind::Checked,
            indent,
            indent + "✓".len(),
            indent + "✓ ".len(),
        ));
    }
    for &(marker, kind) in CHECK_MARKERS {
        if trimmed.starts_with(marker) {
            let trimmed_marker_len = marker.trim_end().len();
            return Some((
                kind,
                indent,
                indent + trimmed_marker_len,
                indent + marker.len(),
            ));
        }
    }
    if trimmed.len() >= 3
        && (trimmed.chars().all(|c| c == '-' || c == ' ')
            || trimmed.chars().all(|c| c == '=' || c == ' ')
            || trimmed.chars().all(|c| c == '*' || c == ' '))
        && trimmed.chars().filter(|c| !c.is_whitespace()).count() >= 3
    {
        return Some((LineVisualKind::Divider, 0, line.len(), line.len()));
    }
    for prefix in ["### ", "## ", "# "] {
        if trimmed.starts_with(prefix) {
            let hash_len = prefix.trim_end().len();
            return Some((
                LineVisualKind::Heading,
                indent,
                indent + hash_len,
                indent + prefix.len(),
            ));
        }
    }
    for prefix in ["- ", "* ", "• ", "· "] {
        if trimmed.starts_with(prefix) {
            let mlen = prefix.trim_end().len();
            return Some((
                LineVisualKind::Bullet,
                indent,
                indent + mlen,
                indent + prefix.len(),
            ));
        }
    }
    // Numbered list prefix like "1. " / "12. "
    let digit_end = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if (1..=3).contains(&digit_end) && trimmed[digit_end..].starts_with(". ") {
        return Some((
            LineVisualKind::Bullet,
            indent,
            indent + digit_end + 1,
            indent + digit_end + 2,
        ));
    }
    None
}

fn build_line_runs(
    line_len: usize,
    line_byte_start: usize,
    marked_range: Option<&Range<usize>>,
    font: gpui::Font,
    color: Hsla,
    check_style: Option<LineCheckStyle>,
) -> Vec<TextRun> {
    if line_len == 0 {
        return Vec::new();
    }
    let line_end = line_byte_start + line_len;
    let marked_bounds = marked_range.and_then(|marked| {
        let s = marked.start.max(line_byte_start).min(line_end);
        let e = marked.end.max(line_byte_start).min(line_end);
        (s < e).then_some((s, e))
    });

    if marked_bounds.is_none() && check_style.is_none() {
        return vec![TextRun {
            len: line_len,
            font,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }];
    }

    let mut stops = vec![line_byte_start, line_end];
    if let Some((ms, me)) = marked_bounds {
        stops.push(ms);
        stops.push(me);
    }
    if let Some(cs) = check_style {
        stops.push(cs.marker_start.clamp(line_byte_start, line_end));
        stops.push(cs.marker_end.clamp(line_byte_start, line_end));
        stops.push(cs.body_start.clamp(line_byte_start, line_end));
    }
    stops.sort_unstable();
    stops.dedup();

    let mut runs = Vec::with_capacity(stops.len().saturating_sub(1));
    for pair in stops.windows(2) {
        let (s, e) = (pair[0], pair[1]);
        if s >= e {
            continue;
        }
        let is_marked = marked_bounds.is_some_and(|(ms, me)| s >= ms && e <= me);
        let mut run_font = font.clone();
        let mut run_color = color;
        let mut bg = None;
        let mut strikethrough = None;

        if let Some(cs) = check_style {
            match cs.kind {
                LineVisualKind::Checked => {
                    if s >= cs.marker_start && e <= cs.marker_end {
                        run_font.weight = gpui::FontWeight::BOLD;
                        run_color = cs.accent;
                        bg = Some(Hsla {
                            a: 0.24,
                            ..cs.accent
                        });
                    } else if s >= cs.body_start {
                        run_color = Hsla {
                            a: 0.78,
                            ..cs.muted
                        };
                        strikethrough = Some(StrikethroughStyle {
                            thickness: px(1.0),
                            color: Some(Hsla {
                                a: 0.65,
                                ..cs.muted
                            }),
                        });
                    }
                }
                LineVisualKind::Unchecked => {
                    if s >= cs.marker_start && e <= cs.marker_end {
                        run_font.weight = gpui::FontWeight::SEMIBOLD;
                        run_color = Hsla {
                            a: 0.88,
                            ..cs.muted
                        };
                        bg = Some(Hsla {
                            a: 0.12,
                            ..cs.muted
                        });
                    }
                }
                LineVisualKind::Heading => {
                    if s >= cs.marker_start && e <= cs.marker_end {
                        run_color = Hsla {
                            a: 0.58,
                            ..cs.muted
                        };
                    } else if s >= cs.body_start {
                        run_font.weight = gpui::FontWeight::SEMIBOLD;
                    }
                }
                LineVisualKind::Bullet => {
                    if s >= cs.marker_start && e <= cs.marker_end {
                        run_font.weight = gpui::FontWeight::SEMIBOLD;
                        run_color = Hsla {
                            a: 0.72,
                            ..cs.muted
                        };
                    }
                }
                LineVisualKind::Divider => {
                    run_color = Hsla {
                        a: 0.22,
                        ..cs.muted
                    };
                }
                LineVisualKind::Normal => {}
            }
        }

        let underline = is_marked.then_some(UnderlineStyle {
            thickness: px(1.0),
            color: Some(run_color),
            wavy: false,
        });

        runs.push(TextRun {
            len: e - s,
            font: run_font,
            color: run_color,
            background_color: bg,
            underline,
            strikethrough,
        });
    }
    runs
}

fn split_line_ranges(text: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0usize;
    for (idx, ch) in text.char_indices() {
        if ch == '\n' {
            ranges.push(start..idx);
            start = idx + 1;
        }
    }
    ranges.push(start..text.len());
    ranges
}

fn clamp_char_boundary(s: &str, idx: usize) -> usize {
    let mut pos = idx.min(s.len());
    while pos > 0 && !s.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

fn utf16_to_utf8(s: &str, offset_utf16: usize) -> usize {
    let mut utf8_offset = 0;
    let mut utf16_count = 0;
    for ch in s.chars() {
        if utf16_count >= offset_utf16 {
            break;
        }
        utf16_count += ch.len_utf16();
        utf8_offset += ch.len_utf8();
    }
    utf8_offset
}

fn utf8_to_utf16(s: &str, offset_utf8: usize) -> usize {
    let target = clamp_char_boundary(s, offset_utf8);
    let mut utf16_offset = 0;
    let mut utf8_count = 0;
    for ch in s.chars() {
        if utf8_count >= target {
            break;
        }
        utf8_count += ch.len_utf8();
        utf16_offset += ch.len_utf16();
    }
    utf16_offset
}

fn prev_char_boundary(s: &str, idx: usize) -> usize {
    let pos = clamp_char_boundary(s, idx);
    s[..pos].char_indices().next_back().map_or(0, |(i, _)| i)
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    let pos = clamp_char_boundary(s, idx);
    s[pos..]
        .chars()
        .next()
        .map_or(s.len(), |ch| pos + ch.len_utf8())
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn prev_word_boundary(s: &str, idx: usize) -> usize {
    let mut pos = clamp_char_boundary(s, idx);
    if pos == 0 {
        return 0;
    }
    let mut iter = s[..pos].char_indices().rev().peekable();
    while let Some(&(i, ch)) = iter.peek() {
        if ch.is_whitespace() {
            pos = i;
            iter.next();
        } else {
            break;
        }
    }
    let Some(&(_, first)) = iter.peek() else {
        return pos;
    };
    let word = is_word_char(first);
    for (i, ch) in iter {
        if ch.is_whitespace() || is_word_char(ch) != word {
            break;
        }
        pos = i;
    }
    pos
}

fn next_word_boundary(s: &str, idx: usize) -> usize {
    let start = clamp_char_boundary(s, idx);
    let mut pos = start;
    if pos >= s.len() {
        return s.len();
    }
    let mut iter = s[pos..].char_indices().peekable();
    let Some(&(_, first)) = iter.peek() else {
        return s.len();
    };
    if first.is_whitespace() {
        while let Some(&(rel, ch)) = iter.peek() {
            if ch.is_whitespace() {
                pos = start + rel + ch.len_utf8();
                iter.next();
            } else {
                break;
            }
        }
        return pos.min(s.len());
    }
    let word = is_word_char(first);
    for (rel, ch) in iter {
        if ch.is_whitespace() || is_word_char(ch) != word {
            break;
        }
        pos = start + rel + ch.len_utf8();
    }
    pos.min(s.len())
}

fn word_range_at(s: &str, idx: usize) -> (usize, usize) {
    let pos = clamp_char_boundary(s, idx);
    if s.is_empty() {
        return (0, 0);
    }
    let probe = if pos < s.len() {
        pos
    } else {
        prev_char_boundary(s, pos)
    };
    let Some(ch) = s[probe..].chars().next() else {
        return (pos, pos);
    };
    let kind_ws = ch.is_whitespace();
    let kind_word = is_word_char(ch);
    let matches_kind = |c: char| {
        if kind_ws {
            c.is_whitespace()
        } else {
            !c.is_whitespace() && is_word_char(c) == kind_word
        }
    };
    let mut start = probe;
    for (i, c) in s[..probe].char_indices().rev() {
        if matches_kind(c) {
            start = i;
        } else {
            break;
        }
    }
    let mut end = probe + ch.len_utf8();
    for (rel, c) in s[end..].char_indices() {
        if matches_kind(c) {
            end = probe + ch.len_utf8() + rel + c.len_utf8();
        } else {
            break;
        }
    }
    (start, end)
}

fn line_start_for(s: &str, idx: usize) -> usize {
    let pos = clamp_char_boundary(s, idx);
    s[..pos].rfind('\n').map_or(0, |nl| nl + 1)
}

fn line_end_for(s: &str, idx: usize) -> usize {
    let pos = clamp_char_boundary(s, idx);
    s[pos..].find('\n').map_or(s.len(), |rel| pos + rel)
}

fn move_cursor_left(
    content: &str,
    anchor: &mut usize,
    cursor: &mut usize,
    word: bool,
    shift: bool,
) -> bool {
    let prev = (*anchor, *cursor);
    if !shift && *anchor != *cursor {
        let start = (*anchor).min(*cursor);
        *anchor = start;
        *cursor = start;
    } else {
        let next = if word {
            prev_word_boundary(content, *cursor)
        } else {
            prev_char_boundary(content, *cursor)
        };
        *cursor = next;
        if !shift {
            *anchor = next;
        }
    }
    prev != (*anchor, *cursor)
}

fn move_cursor_right(
    content: &str,
    anchor: &mut usize,
    cursor: &mut usize,
    word: bool,
    shift: bool,
) -> bool {
    let prev = (*anchor, *cursor);
    if !shift && *anchor != *cursor {
        let end = (*anchor).max(*cursor);
        *anchor = end;
        *cursor = end;
    } else {
        let next = if word {
            next_word_boundary(content, *cursor)
        } else {
            next_char_boundary(content, *cursor)
        };
        *cursor = next;
        if !shift {
            *anchor = next;
        }
    }
    prev != (*anchor, *cursor)
}

fn move_cursor_vertical(
    content: &str,
    anchor: &mut usize,
    cursor: &mut usize,
    dir: isize,
    shift: bool,
) -> bool {
    let prev = (*anchor, *cursor);
    let ranges = split_line_ranges(content);
    let cur = clamp_char_boundary(content, *cursor);
    let Some(cur_line) = ranges.iter().position(|r| cur >= r.start && cur <= r.end) else {
        return false;
    };
    let target_line = if dir < 0 {
        if cur_line == 0 {
            *cursor = 0;
            if !shift {
                *anchor = 0;
            }
            return prev != (*anchor, *cursor);
        }
        cur_line - 1
    } else if cur_line + 1 >= ranges.len() {
        *cursor = content.len();
        if !shift {
            *anchor = content.len();
        }
        return prev != (*anchor, *cursor);
    } else {
        cur_line + 1
    };
    let col_chars = content[ranges[cur_line].start..cur].chars().count();
    let target_range = &ranges[target_line];
    let target_slice = &content[target_range.clone()];
    let mut byte_in_line = target_slice.len();
    for (idx, (b, _)) in target_slice.char_indices().enumerate() {
        if idx == col_chars {
            byte_in_line = b;
            break;
        }
    }
    *cursor = target_range.start + byte_in_line;
    if !shift {
        *anchor = *cursor;
    }
    prev != (*anchor, *cursor)
}

fn delete_backward(
    content: &mut String,
    anchor: &mut usize,
    cursor: &mut usize,
    word: bool,
) -> bool {
    let a = clamp_char_boundary(content, *anchor);
    let c = clamp_char_boundary(content, *cursor);
    if a != c {
        let start = a.min(c);
        let end = a.max(c);
        content.replace_range(start..end, "");
        *anchor = start;
        *cursor = start;
        return true;
    }
    if c == 0 {
        return false;
    }
    let start = if word {
        prev_word_boundary(content, c)
    } else {
        prev_char_boundary(content, c)
    };
    if start == c {
        return false;
    }
    content.replace_range(start..c, "");
    *anchor = start;
    *cursor = start;
    true
}

fn delete_forward(
    content: &mut String,
    anchor: &mut usize,
    cursor: &mut usize,
    word: bool,
) -> bool {
    let a = clamp_char_boundary(content, *anchor);
    let c = clamp_char_boundary(content, *cursor);
    if a != c {
        let start = a.min(c);
        let end = a.max(c);
        content.replace_range(start..end, "");
        *anchor = start;
        *cursor = start;
        return true;
    }
    if c >= content.len() {
        return false;
    }
    let end = if word {
        next_word_boundary(content, c)
    } else {
        next_char_boundary(content, c)
    };
    if end == c {
        return false;
    }
    content.replace_range(c..end, "");
    *anchor = c;
    *cursor = c;
    true
}

fn resolve_hovered_logical_line(
    content: &str,
    visual_ranges: &[(usize, usize)],
    bounds: Bounds<Pixels>,
    line_h: f32,
    window_pos: Point<Pixels>,
) -> Option<HoveredLogicalLine> {
    if visual_ranges.is_empty() || line_h <= 0.0 {
        return None;
    }
    let min_x = bounds.origin.x;
    let max_x = bounds.origin.x + bounds.size.width + px(96.0);
    if window_pos.x < min_x || window_pos.x > max_x {
        return None;
    }
    let rel_y = f32::from(window_pos.y - bounds.origin.y);
    let total_h = visual_ranges.len() as f32 * line_h;
    if rel_y < 0.0 || rel_y >= total_h {
        return None;
    }
    let vis_idx = ((rel_y / line_h).floor() as usize).min(visual_ranges.len() - 1);
    let probe_byte = visual_ranges[vis_idx].0.min(content.len());
    let log_start = line_start_for(content, probe_byte);
    let log_end = line_end_for(content, probe_byte);
    let first_vis = visual_ranges
        .iter()
        .position(|&(s, e)| e > log_start || (log_start == log_end && s == log_start))
        .unwrap_or(vis_idx);
    let line_idx = content[..log_start].bytes().filter(|&b| b == b'\n').count();
    Some(HoveredLogicalLine {
        line_idx,
        byte_range: log_start..log_end,
        rel_top_y: first_vis as f32 * line_h,
        line_height: line_h,
        text: content[log_start..log_end].to_string(),
    })
}

fn push_snapshot(stack: &mut Vec<EditorSnapshot>, snap: EditorSnapshot) {
    if stack
        .last()
        .is_some_and(|last| last.content == snap.content)
    {
        return;
    }
    if stack.len() >= MAX_UNDO_STEPS {
        stack.remove(0);
    }
    stack.push(snap);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_cjk_movement_and_delete_stay_on_char_boundaries() {
        let mut s = "你好 world\n第二行".to_string();
        let mut anchor = s.len();
        let mut cursor = s.len();

        // Move up to line 0 at same char column (3)
        assert!(move_cursor_vertical(
            &s,
            &mut anchor,
            &mut cursor,
            -1,
            false
        ));
        assert_eq!(&s[..cursor], "你好 ");

        // Shift+Right selects "w"
        assert!(move_cursor_right(&s, &mut anchor, &mut cursor, false, true));
        assert_eq!(&s[anchor..cursor], "w");

        // Backspace deletes selection only
        assert!(delete_backward(&mut s, &mut anchor, &mut cursor, false));
        assert_eq!(s, "你好 orld\n第二行");

        // Forward word delete removes "orld"
        assert!(delete_forward(&mut s, &mut anchor, &mut cursor, true));
        assert_eq!(s, "你好 \n第二行");

        // Backward word delete removes "你好 "
        assert!(delete_backward(&mut s, &mut anchor, &mut cursor, true));
        assert_eq!(s, "\n第二行");
    }

    #[test]
    fn word_range_and_line_bounds_handle_mixed_text() {
        let s = "foo_bar baz\n中文词";
        let (a, b) = word_range_at(s, 2);
        assert_eq!(&s[a..b], "foo_bar");
        assert_eq!(line_start_for(s, s.len()), 12);
        assert_eq!(line_end_for(s, 2), 11);
    }

    #[test]
    fn push_snapshot_deduplicates_and_bounds_history() {
        let mut stack = Vec::new();
        for i in 0..(MAX_UNDO_STEPS + 10) {
            push_snapshot(
                &mut stack,
                EditorSnapshot {
                    content: format!("v{i}"),
                    anchor: 0,
                    cursor: 0,
                },
            );
        }
        assert_eq!(stack.len(), MAX_UNDO_STEPS);
        assert_eq!(stack.first().unwrap().content, "v10");
        let last_content = stack.last().unwrap().content.clone();
        push_snapshot(
            &mut stack,
            EditorSnapshot {
                content: last_content,
                anchor: 1,
                cursor: 1,
            },
        );
        assert_eq!(stack.len(), MAX_UNDO_STEPS);
    }

    #[test]
    fn hovered_logical_line_maps_wrapped_segments_to_first_row() {
        let content = "alpha beta gamma\nsecond";
        // Simulate logical line 0 wrapped across 2 visual rows, line 1 on row 2.
        let visual = vec![(0, 10), (10, 16), (17, 23)];
        let bounds = Bounds::new(point(px(20.0), px(30.0)), size(px(200.0), px(60.0)));
        let hl =
            resolve_hovered_logical_line(content, &visual, bounds, 20.0, point(px(50.0), px(55.0)))
                .expect("should match second wrapped row");
        assert_eq!(hl.line_idx, 0);
        assert_eq!(hl.byte_range, 0..16);
        assert_eq!(hl.rel_top_y, 0.0);
        assert_eq!(hl.text, "alpha beta gamma");

        let hl2 = resolve_hovered_logical_line(
            content,
            &visual,
            bounds,
            20.0,
            point(px(250.0), px(72.0)),
        )
        .expect("should allow hover onto floating action pill area");
        assert_eq!(hl2.line_idx, 1);
        assert_eq!(hl2.rel_top_y, 40.0);
        assert_eq!(hl2.text, "second");

        assert!(
            resolve_hovered_logical_line(content, &visual, bounds, 20.0, point(px(5.0), px(35.0)))
                .is_none()
        );
    }

    #[test]
    fn logical_line_visual_meta_splits_marker_from_body() {
        let m1 = logical_line_visual_meta("✓ 买牛奶").unwrap();
        assert_eq!(m1, (LineVisualKind::Checked, 0, "✓".len(), "✓ ".len()));

        let m2 = logical_line_visual_meta("  - [x] 提交日报").unwrap();
        assert_eq!(m2, (LineVisualKind::Checked, 2, 7, 8));

        let m3 = logical_line_visual_meta("- [ ] 写单测").unwrap();
        assert_eq!(m3, (LineVisualKind::Unchecked, 0, 5, 6));

        let m4 = logical_line_visual_meta("## 今日事项").unwrap();
        assert_eq!(m4, (LineVisualKind::Heading, 0, 2, 3));

        let m5 = logical_line_visual_meta("1. 第一条").unwrap();
        assert_eq!(m5, (LineVisualKind::Bullet, 0, 2, 3));

        let m6 = logical_line_visual_meta("---").unwrap();
        assert_eq!(m6.0, LineVisualKind::Divider);

        assert!(logical_line_visual_meta("普通文本").is_none());

        let runs = build_line_runs(
            "✓ 买牛奶".len(),
            0,
            None,
            gpui::font("sans-serif"),
            rgba(0x18191cff).into(),
            Some(LineCheckStyle {
                kind: m1.0,
                marker_start: m1.1,
                marker_end: m1.2,
                body_start: m1.3,
                accent: rgba(0x2a8c64ff).into(),
                muted: rgba(0x76787eff).into(),
            }),
        );
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), "✓ 买牛奶".len());
        assert_eq!(runs.len(), 3);
        assert!(runs[0].background_color.is_some());
        assert!(runs[1].strikethrough.is_none());
        assert!(runs[2].strikethrough.is_some());
    }
}
