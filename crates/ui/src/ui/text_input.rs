use gpui::{
    Bounds, Context, ElementInputHandler, EntityInputHandler, FocusHandle, Focusable, Hsla,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Point, Render, ShapedLine, SharedString, Styled, TextRun,
    UTF16Selection, UnderlineStyle, Window, canvas, div, fill, point, px, rgba, size,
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

#[derive(Clone)]
struct ShapedLineEntry {
    byte_start: usize,
    byte_end: usize,
    shaped: ShapedLine,
}

#[derive(Default)]
struct TextEditorLayout {
    bounds: Bounds<Pixels>,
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
    pub placeholder: String,
    pub placeholder_color: [u8; 4],
    pub single_line: bool,
    pub enter_inserts_newline: bool,
    pub tab_inserts_tab: bool,
    pub soft_wrap: bool,
    pub monospace: bool,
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
            placeholder: String::new(),
            placeholder_color: [142, 142, 152, 200],
            single_line: false,
            enter_inserts_newline: false,
            tab_inserts_tab: false,
            soft_wrap: false,
            monospace: false,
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
        resolve_hovered_logical_line(
            &self.content,
            &line_ranges,
            layout.bounds,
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
            font.family = "monospace".into();
        }
        let text_hsla = rgba_to_hsla(self.color);
        let placeholder_hsla = rgba_to_hsla(self.placeholder_color);
        let font_size_px = px(self.font_size);
        let line_h = if self.fill_container || self.soft_wrap {
            (self.font_size * 1.45).round()
        } else {
            self.font_size
        };
        let line_h_px = px(line_h);

        let (prev_scroll_x, last_width) = {
            let guard = self
                .layout_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (f32::from(guard.scroll_x), guard.last_width)
        };
        let wrap_limit = if self.soft_wrap && !self.single_line && last_width >= 80.0 {
            Some(last_width - 4.0)
        } else {
            None
        };

        let line_ranges = split_line_ranges(&self.content);
        let mut shaped_lines = Vec::with_capacity(line_ranges.len());
        let mut max_line_w = 0.0f32;
        for range in line_ranges {
            let line_str = &self.content[range.clone()];
            if let Some(max_w) = wrap_limit
                && !line_str.is_empty()
            {
                let mut offset = 0usize;
                while offset < line_str.len() {
                    let sub = &line_str[offset..];
                    let runs = build_line_runs(
                        sub.len(),
                        range.start + offset,
                        self.marked_range.as_ref(),
                        font.clone(),
                        text_hsla,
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
                            byte_start: range.start + offset,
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
                        range.start + offset,
                        self.marked_range.as_ref(),
                        font.clone(),
                        text_hsla,
                    );
                    let piece_shaped = window.text_system().shape_line(
                        SharedString::from(piece.to_string()),
                        font_size_px,
                        &piece_runs,
                        None,
                    );
                    max_line_w = max_line_w.max(f32::from(piece_shaped.width));
                    shaped_lines.push(ShapedLineEntry {
                        byte_start: range.start + offset,
                        byte_end: range.start + offset + split_rel,
                        shaped: piece_shaped,
                    });
                    offset += split_rel;
                }
            } else {
                let runs = build_line_runs(
                    line_str.len(),
                    range.start,
                    self.marked_range.as_ref(),
                    font.clone(),
                    text_hsla,
                );
                let shaped = window.text_system().shape_line(
                    SharedString::from(line_str.to_string()),
                    font_size_px,
                    &runs,
                    None,
                );
                max_line_w = max_line_w.max(f32::from(shaped.width));
                shaped_lines.push(ShapedLineEntry {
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

        let total_h = (shaped_lines.len().max(1) as f32 * line_h).max(self.min_height);
        let font_size = self.font_size;
        let selected_range = self.selected_range.clone();
        let cursor = self.cursor;
        let single_line = self.single_line;
        let fill_container = self.fill_container;
        let soft_wrap = self.soft_wrap;
        let caret_color: Hsla = if fill_container {
            rgba(0x0A7C_FFFF).into()
        } else {
            text_hsla
        };
        let selection_color: Hsla = rgba(0x0A7C_FF3D).into();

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
                move |bounds, (), window, cx| {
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

fn build_line_runs(
    line_len: usize,
    line_byte_start: usize,
    marked_range: Option<&Range<usize>>,
    font: gpui::Font,
    color: Hsla,
) -> Vec<TextRun> {
    if line_len == 0 {
        return Vec::new();
    }
    let line_end = line_byte_start + line_len;
    let Some(marked) = marked_range else {
        return vec![TextRun {
            len: line_len,
            font,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }];
    };
    let m_start = marked.start.max(line_byte_start).min(line_end);
    let m_end = marked.end.max(line_byte_start).min(line_end);
    if m_start >= m_end {
        return vec![TextRun {
            len: line_len,
            font,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }];
    }
    let mut runs = Vec::with_capacity(3);
    if m_start > line_byte_start {
        runs.push(TextRun {
            len: m_start - line_byte_start,
            font: font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    runs.push(TextRun {
        len: m_end - m_start,
        font: font.clone(),
        color,
        background_color: None,
        underline: Some(UnderlineStyle {
            thickness: px(1.0),
            color: Some(color),
            wavy: false,
        }),
        strikethrough: None,
    });
    if m_end < line_end {
        runs.push(TextRun {
            len: line_end - m_end,
            font,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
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
}
