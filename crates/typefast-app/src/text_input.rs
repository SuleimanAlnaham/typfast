use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, FocusHandle, Focusable, GlobalElementId, KeyBinding, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point,
    ShapedLine, SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine,
    actions, div, fill, point, prelude::*, px, relative, rgb, rgba, size,
};
use std::{
    ops::Range,
    time::{Duration, Instant},
};

actions!(
    typefast_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        Enter,
        Paste,
        Cut,
        Copy,
    ]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("TypeFastInput")),
        KeyBinding::new("delete", Delete, Some("TypeFastInput")),
        KeyBinding::new("left", Left, Some("TypeFastInput")),
        KeyBinding::new("right", Right, Some("TypeFastInput")),
        KeyBinding::new("up", Up, Some("TypeFastInput")),
        KeyBinding::new("down", Down, Some("TypeFastInput")),
        KeyBinding::new("shift-left", SelectLeft, Some("TypeFastInput")),
        KeyBinding::new("shift-right", SelectRight, Some("TypeFastInput")),
        KeyBinding::new("ctrl-a", SelectAll, Some("TypeFastInput")),
        KeyBinding::new("ctrl-v", Paste, Some("TypeFastInput")),
        KeyBinding::new("ctrl-c", Copy, Some("TypeFastInput")),
        KeyBinding::new("ctrl-x", Cut, Some("TypeFastInput")),
        KeyBinding::new("home", Home, Some("TypeFastInput")),
        KeyBinding::new("end", End, Some("TypeFastInput")),
        KeyBinding::new("enter", Enter, Some("TypeFastInput")),
    ]);
}

struct WrappedParagraph {
    start: usize,
    end: usize,
    top: Pixels,
    height: Pixels,
    line: WrappedLine,
}

struct CachedLayout {
    text: String,
    line_height: Pixels,
    paragraphs: Vec<WrappedParagraph>,
}

impl CachedLayout {
    fn position_for_index(&self, offset: usize) -> Point<Pixels> {
        let clamped = offset.min(self.text.len());
        for p in &self.paragraphs {
            if clamped >= p.start && clamped <= p.end {
                let local = clamped - p.start;
                let pt = p
                    .line
                    .position_for_index(local, self.line_height)
                    .unwrap_or(point(px(0.), px(0.)));
                return point(pt.x, p.top + pt.y);
            }
        }
        if let Some(last) = self.paragraphs.last() {
            let local = last.end - last.start;
            let pt = last
                .line
                .position_for_index(local, self.line_height)
                .unwrap_or(point(px(0.), px(0.)));
            return point(pt.x, last.top + pt.y);
        }
        point(px(0.), px(0.))
    }

    fn closest_index_for_position(&self, pos: Point<Pixels>) -> usize {
        if self.paragraphs.is_empty() {
            return 0;
        }
        if pos.y < px(0.) {
            return 0;
        }
        for p in &self.paragraphs {
            if pos.y >= p.top && pos.y < p.top + p.height {
                let local_pos = point(pos.x.max(px(0.)), (pos.y - p.top).max(px(0.)));
                let local = match p
                    .line
                    .closest_index_for_position(local_pos, self.line_height)
                {
                    Ok(i) | Err(i) => i,
                };
                return (p.start + local).min(p.end);
            }
        }
        self.text.len()
    }

    fn selection_quads(
        &self,
        origin: Point<Pixels>,
        range: &Range<usize>,
    ) -> Vec<PaintQuad> {
        let start = range.start.min(self.text.len());
        let end = range.end.min(self.text.len());
        if start >= end {
            return Vec::new();
        }
        let mut quads = Vec::new();
        let line_h = self.line_height;
        for p in &self.paragraphs {
            if end <= p.start || start >= p.end {
                continue;
            }
            let s = start.max(p.start);
            let e = end.min(p.end);
            let p_start = p
                .line
                .position_for_index(s - p.start, line_h)
                .unwrap_or(point(px(0.), px(0.)));
            let p_end = p
                .line
                .position_for_index(e - p.start, line_h)
                .unwrap_or(point(p.line.width(), p.height - line_h));
            let row_w = p.line.width().max(px(20.));
            if (p_start.y - p_end.y).abs() < px(1.) {
                let left = p_start.x.min(p_end.x);
                let right = p_start.x.max(p_end.x).max(left + px(4.));
                quads.push(fill(
                    Bounds::from_corners(
                        point(origin.x + left, origin.y + p.top + p_start.y),
                        point(origin.x + right, origin.y + p.top + p_start.y + line_h),
                    ),
                    rgba(0x6655d935),
                ));
            } else {
                // First visual row
                quads.push(fill(
                    Bounds::from_corners(
                        point(origin.x + p_start.x, origin.y + p.top + p_start.y),
                        point(origin.x + row_w, origin.y + p.top + p_start.y + line_h),
                    ),
                    rgba(0x6655d935),
                ));
                // Middle full visual rows
                let mut y = p_start.y + line_h;
                while y + px(1.) < p_end.y {
                    quads.push(fill(
                        Bounds::from_corners(
                            point(origin.x, origin.y + p.top + y),
                            point(origin.x + row_w, origin.y + p.top + y + line_h),
                        ),
                        rgba(0x6655d935),
                    ));
                    y += line_h;
                }
                // Last visual row
                quads.push(fill(
                    Bounds::from_corners(
                        point(origin.x, origin.y + p.top + p_end.y),
                        point(
                            origin.x + p_end.x.max(px(4.)),
                            origin.y + p.top + p_end.y + line_h,
                        ),
                    ),
                    rgba(0x6655d935),
                ));
            }
        }
        quads
    }
}

pub struct TextInput {
    pub focus_handle: FocusHandle,
    content: String,
    placeholder: SharedString,
    multiline: bool,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_single_layout: Option<ShapedLine>,
    last_wrapped_layout: Option<CachedLayout>,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    pub on_change: Option<Box<dyn Fn(&str, &mut Window, &mut Context<Self>) + 'static>>,
    pub on_submit: Option<Box<dyn Fn(&str, &mut Window, &mut Context<Self>) + 'static>>,
    dark: bool,
    accent_rgb: u32,
    borderless: bool,
    last_blink_reset: Instant,
    is_focused_last: bool,
}

impl TextInput {
    pub fn new(
        placeholder: impl Into<SharedString>,
        multiline: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(530))
                    .await;
                let keep_going = weak.update(cx, |this, cx| {
                    if this.is_focused_last {
                        cx.notify();
                    }
                });
                if keep_going.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            focus_handle: cx.focus_handle(),
            content: String::new(),
            placeholder: placeholder.into(),
            multiline,
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_single_layout: None,
            last_wrapped_layout: None,
            last_bounds: None,
            is_selecting: false,
            on_change: None,
            on_submit: None,
            dark: false,
            accent_rgb: 0x6655d9,
            borderless: false,
            last_blink_reset: Instant::now(),
            is_focused_last: false,
        }
    }

    pub fn set_appearance(&mut self, dark: bool, accent_rgb: u32) {
        self.dark = dark;
        self.accent_rgb = accent_rgb;
    }

    pub fn set_borderless(&mut self, borderless: bool) {
        self.borderless = borderless;
    }

    fn reset_blink(&mut self) {
        self.last_blink_reset = Instant::now();
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.content = text.into();
        let end = self.content.len();
        self.selected_range = end..end;
        self.selection_reversed = false;
        self.marked_range = None;
        self.last_single_layout = None;
        self.last_wrapped_layout = None;
        cx.notify();
    }

    pub fn append_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        if !self.content.is_empty() && !self.content.ends_with(|c: char| c.is_whitespace()) {
            self.content.push(' ');
        }
        self.content.push_str(trimmed);
        let end = self.content.len();
        self.selected_range = end..end;
        self.selection_reversed = false;
        self.marked_range = None;
        self.last_single_layout = None;
        self.last_wrapped_layout = None;
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.content.clear();
        self.selected_range = 0..0;
        self.selection_reversed = false;
        self.marked_range = None;
        self.last_single_layout = None;
        self.last_wrapped_layout = None;
        cx.notify();
    }

    fn emit_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_blink();
        if let Some(cb) = self.on_change.take() {
            let snapshot = self.content.clone();
            cb(&snapshot, window, cx);
            self.on_change = Some(cb);
        }
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx);
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx);
        }
    }

    fn up(&mut self, _: &Up, window: &mut Window, cx: &mut Context<Self>) {
        if !self.multiline {
            return;
        }
        if let Some(layout) = &self.last_wrapped_layout {
            let pos = layout.position_for_index(self.cursor_offset());
            let target = point(pos.x, (pos.y - layout.line_height * 0.6).max(px(0.)));
            if pos.y <= px(1.) {
                self.move_to(0, window, cx);
            } else {
                let idx = layout.closest_index_for_position(target);
                self.move_to(idx, window, cx);
            }
        }
    }

    fn down(&mut self, _: &Down, window: &mut Window, cx: &mut Context<Self>) {
        if !self.multiline {
            return;
        }
        if let Some(layout) = &self.last_wrapped_layout {
            let pos = layout.position_for_index(self.cursor_offset());
            let target = point(pos.x, pos.y + layout.line_height * 1.4);
            let idx = layout.closest_index_for_position(target);
            self.move_to(idx, window, cx);
        }
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx);
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        if self.multiline {
            // Jump to start of current paragraph
            let cur = self.cursor_offset();
            let start = self.content[..cur].rfind('\n').map(|i| i + 1).unwrap_or(0);
            self.move_to(start, window, cx);
        } else {
            self.move_to(0, window, cx);
        }
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        if self.multiline {
            let cur = self.cursor_offset();
            let end = self.content[cur..]
                .find('\n')
                .map(|i| cur + i)
                .unwrap_or(self.content.len());
            self.move_to(end, window, cx);
        } else {
            self.move_to(self.content.len(), window, cx);
        }
    }

    fn enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if self.multiline {
            self.replace_text_in_range(None, "\n", window, cx);
        } else if let Some(cb) = self.on_submit.take() {
            let snapshot = self.content.clone();
            cb(&snapshot, window, cx);
            self.on_submit = Some(cb);
        }
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if self.cursor_offset() == prev {
                return;
            }
            self.select_to(prev, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if self.cursor_offset() == next {
                return;
            }
            self.select_to(next, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let normalized = if self.multiline {
                text.replace("\r\n", "\n").replace('\r', "\n")
            } else {
                text.replace(['\r', '\n'], " ")
            };
            self.replace_text_in_range(None, &normalized, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_owned(),
            ));
        } else if !self.content.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.content.clone()));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_owned(),
            ));
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reset_blink();
        self.is_selecting = true;
        window.focus(&self.focus_handle, cx);
        let idx = self.index_for_mouse_position(event.position);
        if event.modifiers.shift {
            self.select_to(idx, window, cx);
        } else {
            self.move_to(idx, window, cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_selecting {
            let idx = self.index_for_mouse_position(event.position);
            self.select_to(idx, window, cx);
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        let clamped = offset.min(self.content.len());
        self.selected_range = clamped..clamped;
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        let Some(bounds) = self.last_bounds.as_ref() else {
            return self.content.len();
        };
        if self.multiline {
            if let Some(layout) = self.last_wrapped_layout.as_ref() {
                let rel = point(position.x - bounds.left(), position.y - bounds.top());
                return layout.closest_index_for_position(rel);
            }
            return self.content.len();
        }
        let Some(line) = self.last_single_layout.as_ref() else {
            return self.content.len();
        };
        if position.y < bounds.top() {
            return 0;
        }
        if position.y > bounds.bottom() {
            return self.content.len();
        }
        line.closest_index_for_x(position.x - bounds.left())
            .min(self.content.len())
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        let clamped = offset.min(self.content.len());
        if self.selection_reversed {
            self.selected_range.start = clamped;
        } else {
            self.selected_range.end = clamped;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8 = 0;
        let mut utf16 = 0;
        for ch in self.content.chars() {
            if utf16 >= offset {
                break;
            }
            utf16 += ch.len_utf16();
            utf8 += ch.len_utf8();
        }
        utf8
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16 = 0;
        let mut utf8 = 0;
        for ch in self.content.chars() {
            if utf8 >= offset {
                break;
            }
            utf8 += ch.len_utf8();
            utf16 += ch.len_utf16();
        }
        utf16
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        let mut prev = 0;
        for (idx, _) in self.content.char_indices() {
            if idx >= offset {
                break;
            }
            prev = idx;
        }
        prev
    }

    fn next_boundary(&self, offset: usize) -> usize {
        for (idx, _) in self.content.char_indices() {
            if idx > offset {
                return idx;
            }
        }
        self.content.len()
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        let start = range.start.min(self.content.len());
        let end = range.end.min(self.content.len());
        self.content = format!(
            "{}{}{}",
            &self.content[..start],
            new_text,
            &self.content[end..]
        );
        let cursor = start + new_text.len();
        self.selected_range = cursor..cursor;
        self.selection_reversed = false;
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        self.emit_change(window, cx);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        let start = range.start.min(self.content.len());
        let end = range.end.min(self.content.len());
        self.content = format!(
            "{}{}{}",
            &self.content[..start],
            new_text,
            &self.content[end..]
        );
        self.marked_range = (!new_text.is_empty()).then_some(start..start + new_text.len());
        let insert_utf16 = self.offset_to_utf16(start);
        let len_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|sel| {
                self.range_from_utf16(
                    &(insert_utf16 + sel.start.min(len_utf16)
                        ..insert_utf16 + sel.end.min(len_utf16)),
                )
            })
            .unwrap_or_else(|| start + new_text.len()..start + new_text.len());
        self.selection_reversed = false;
        window.notify_text_input_changed(&self.focus_handle);
        self.emit_change(window, cx);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        if self.multiline {
            let layout = self.last_wrapped_layout.as_ref()?;
            let a = layout.position_for_index(range.start);
            let b = layout.position_for_index(range.end);
            return Some(Bounds::from_corners(
                point(bounds.left() + a.x, bounds.top() + a.y),
                point(bounds.left() + b.x, bounds.top() + b.y + layout.line_height),
            ));
        }
        let last_layout = self.last_single_layout.as_ref()?;
        if last_layout.text != self.content.as_str() {
            return None;
        }
        Some(Bounds::from_corners(
            point(
                bounds.left() + last_layout.x_for_index(range.start),
                bounds.top(),
            ),
            point(
                bounds.left() + last_layout.x_for_index(range.end),
                bounds.bottom(),
            ),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point_arg: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let local = self.last_bounds?.localize(&point_arg)?;
        if self.multiline {
            let layout = self.last_wrapped_layout.as_ref()?;
            let utf8 = layout.closest_index_for_position(local);
            return Some(self.offset_to_utf16(utf8));
        }
        let last_layout = self.last_single_layout.as_ref()?;
        if last_layout.text != self.content.as_str() {
            return None;
        }
        let utf8 = last_layout.closest_index_for_x(local.x);
        Some(self.offset_to_utf16(utf8))
    }
}

struct InputElement {
    input: Entity<TextInput>,
}

fn shape_wrapped_layout(
    text: &str,
    wrap_width: Pixels,
    window: &Window,
    placeholder: &SharedString,
    marked_range: Option<&Range<usize>>,
) -> (CachedLayout, Pixels, bool) {
    let style = window.text_style();
    let line_height = window.line_height();
    let font_size = style.font_size.to_pixels(window.rem_size());
    let is_placeholder = text.is_empty();
    let source = if is_placeholder {
        placeholder.as_ref()
    } else {
        text
    };
    let text_color = if is_placeholder {
        rgb(0x98a2b3).into()
    } else {
        style.color
    };

    let mut paragraphs = Vec::new();
    let mut top = px(0.);
    let mut byte_pos = 0usize;
    let width = wrap_width.max(px(60.));

    for seg in source.split('\n') {
        let start = byte_pos;
        let end = start + seg.len();
        let display: SharedString = if seg.is_empty() {
            " ".into()
        } else {
            seg.to_owned().into()
        };
        let run = TextRun {
            len: display.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs: Vec<TextRun> = if !is_placeholder
            && let Some(marked) = marked_range
            && marked.end > start
            && marked.start < end
        {
            let ms = marked.start.saturating_sub(start).min(seg.len());
            let me = (marked.end - start).min(seg.len());
            vec![
                TextRun { len: ms, ..run.clone() },
                TextRun {
                    len: me - ms,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: seg.len() - me,
                    ..run
                },
            ]
            .into_iter()
            .filter(|r| r.len > 0)
            .collect()
        } else {
            vec![run]
        };

        let shaped = window
            .text_system()
            .shape_text(display, font_size, &runs, Some(width), None)
            .unwrap_or_default();
        let para_h = if let Some(first_wl) = shaped.into_iter().next() {
            let sz = first_wl.size(line_height);
            let h = sz.height.max(line_height);
            paragraphs.push(WrappedParagraph {
                start,
                end,
                top,
                height: h,
                line: first_wl,
            });
            h
        } else {
            line_height
        };
        top += para_h;
        byte_pos = end + 1; // skip '\n'
    }

    let total_h = top.max(line_height);
    (
        CachedLayout {
            text: if is_placeholder {
                String::new()
            } else {
                text.to_owned()
            },
            line_height,
            paragraphs,
        },
        total_h,
        is_placeholder,
    )
}

struct PrepaintState {
    single_line: Option<ShapedLine>,
    wrapped: Option<CachedLayout>,
    cursor: Option<PaintQuad>,
    selections: Vec<PaintQuad>,
    is_placeholder: bool,
}

impl Element for InputElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let multiline = self.input.read(cx).multiline;
        if !multiline {
            let mut style = Style::default();
            style.size.width = relative(1.).into();
            style.size.height = window.line_height().into();
            return (window.request_layout(style, [], cx), ());
        }

        let input_entity = self.input.clone();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let layout_id = window.request_measured_layout(style, move |known, available, window, cx| {
            let width = known
                .width
                .or(match available.width {
                    gpui::AvailableSpace::Definite(w) => Some(w),
                    _ => None,
                })
                .unwrap_or(px(640.))
                .max(px(80.));
            let (content, placeholder, marked, borderless) = {
                let inp = input_entity.read(cx);
                (
                    inp.content.clone(),
                    inp.placeholder.clone(),
                    inp.marked_range.clone(),
                    inp.borderless,
                )
            };
            let (_, total_h, _) =
                shape_wrapped_layout(&content, width, window, &placeholder, marked.as_ref());
            let min_h = if borderless { px(26.) } else { px(200.) };
            size(width, total_h.max(min_h))
        });
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let multiline = input.multiline;
        let selected_range = input.selected_range.clone();
        let cursor_idx = input.cursor_offset();

        if multiline {
            let (cached, _, is_placeholder) = shape_wrapped_layout(
                &input.content,
                bounds.size.width,
                window,
                &input.placeholder,
                input.marked_range.as_ref(),
            );
            let (selections, cursor) = if selected_range.is_empty() || is_placeholder {
                let pos = if is_placeholder {
                    point(px(0.), px(0.))
                } else {
                    cached.position_for_index(cursor_idx)
                };
                (
                    Vec::new(),
                    Some(fill(
                        Bounds::new(
                            point(bounds.left() + pos.x, bounds.top() + pos.y),
                            size(px(2.), cached.line_height),
                        ),
                        rgb(0x6655d9),
                    )),
                )
            } else {
                (cached.selection_quads(bounds.origin, &selected_range), None)
            };
            return PrepaintState {
                single_line: None,
                wrapped: Some(cached),
                cursor,
                selections,
                is_placeholder,
            };
        }

        // Single-line mode (search, repo input, path input)
        let content: SharedString = input.content.clone().into();
        let style = window.text_style();
        let is_placeholder = content.is_empty();
        let (display_text, text_color) = if is_placeholder {
            (input.placeholder.clone(), rgb(0x98a2b3).into())
        } else {
            (content, style.color)
        };
        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if !is_placeholder
            && let Some(marked) = input.marked_range.as_ref()
        {
            let ms = marked.start.min(display_text.len());
            let me = marked.end.min(display_text.len());
            vec![
                TextRun { len: ms, ..run.clone() },
                TextRun {
                    len: me - ms,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len() - me,
                    ..run
                },
            ]
            .into_iter()
            .filter(|r| r.len > 0)
            .collect()
        } else {
            vec![run]
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(display_text, font_size, &runs, None);
        let cursor_pos = line.x_for_index(cursor_idx.min(line.text.len()));
        let (selections, cursor) = if selected_range.is_empty() || is_placeholder {
            (
                Vec::new(),
                Some(fill(
                    Bounds::new(
                        point(bounds.left() + if is_placeholder { px(0.) } else { cursor_pos }, bounds.top()),
                        size(px(2.), bounds.bottom() - bounds.top()),
                    ),
                    rgb(0x6655d9),
                )),
            )
        } else {
            (
                vec![fill(
                    Bounds::from_corners(
                        point(
                            bounds.left()
                                + line.x_for_index(selected_range.start.min(line.text.len())),
                            bounds.top(),
                        ),
                        point(
                            bounds.left()
                                + line.x_for_index(selected_range.end.min(line.text.len())),
                            bounds.bottom(),
                        ),
                    ),
                    rgba(0x6655d935),
                )],
                None,
            )
        };
        PrepaintState {
            single_line: Some(line),
            wrapped: None,
            cursor,
            selections,
            is_placeholder,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (focus_handle, show_blink) = {
            let inp = self.input.read(cx);
            let elapsed_ms = inp.last_blink_reset.elapsed().as_millis();
            let blink_on = (elapsed_ms % 1060) < 530;
            (inp.focus_handle.clone(), blink_on)
        };
        let is_focused = focus_handle.is_focused(window);
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        for sel in prepaint.selections.drain(..) {
            window.paint_quad(sel);
        }

        if let Some(wrapped) = prepaint.wrapped.take() {
            for p in &wrapped.paragraphs {
                if !prepaint.is_placeholder || p.start == 0 {
                    let _ = p.line.paint(
                        point(bounds.left(), bounds.top() + p.top),
                        wrapped.line_height,
                        gpui::TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
            }
            if is_focused
                && show_blink
                && let Some(cursor) = prepaint.cursor.take()
            {
                window.paint_quad(cursor);
            }
            self.input.update(cx, |input, _cx| {
                if is_focused && !input.is_focused_last {
                    input.reset_blink();
                }
                input.is_focused_last = is_focused;
                input.last_wrapped_layout = Some(wrapped);
                input.last_single_layout = None;
                input.last_bounds = Some(bounds);
            });
            return;
        }

        if let Some(line) = prepaint.single_line.take() {
            let _ = line.paint(
                bounds.origin,
                window.line_height(),
                gpui::TextAlign::Left,
                None,
                window,
                cx,
            );
            if is_focused
                && show_blink
                && let Some(cursor) = prepaint.cursor.take()
            {
                window.paint_quad(cursor);
            }
            self.input.update(cx, |input, _cx| {
                if is_focused && !input.is_focused_last {
                    input.reset_blink();
                }
                input.is_focused_last = is_focused;
                input.last_single_layout = Some(line);
                input.last_wrapped_layout = None;
                input.last_bounds = Some(bounds);
            });
        }
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);
        let multiline = self.multiline;
        let borderless = self.borderless;
        let bg = if borderless {
            rgba(0x00000000)
        } else if self.dark {
            rgba((if multiline { 0x1e1f2e } else { 0x191a27 } << 8) | 0xff)
        } else if multiline {
            rgba((0xfbfcfe << 8) | 0xff)
        } else {
            rgba(0xffffffff)
        };
        let border = if focused {
            self.accent_rgb
        } else if self.dark {
            0x32344a
        } else {
            0xd8dce6
        };
        let fg = if self.dark { 0xf1f2f8 } else { 0x252438 };
        div()
            .w_full()
            .key_context("TypeFastInput")
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .when(borderless, |el| el.px_0().py_0())
            .when(!borderless, |el| {
                el.px(if multiline { px(16.) } else { px(12.) })
                    .py(if multiline { px(14.) } else { px(8.) })
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(border))
            })
            .bg(bg)
            .when(multiline, |el| el.text_base().line_height(px(26.)))
            .when(!multiline, |el| el.text_sm().line_height(px(22.)))
            .text_color(rgb(fg))
            .overflow_hidden()
            .child(InputElement { input: cx.entity() })
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
