//! A focusable, IME-aware text field for GPUI.
//!
//! WHY: GPUI ships no text input widget; key-down handlers on a plain `div`
//! never see typed text unless the div owns focus, and they bypass the
//! platform input method entirely. This follows GPUI's `examples/input.rs`
//! (`EntityInputHandler` + `window.handle_input`) and extends it to wrapped,
//! multi-line text.

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, KeyBinding,
    LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point,
    SharedString, Style, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine,
    actions, div, fill, point, prelude::*, px, relative, size,
};

use crate::theme;

actions!(
    text_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectAll,
        Home,
        End,
        Paste,
        Cut,
        Copy,
        Submit,
        Newline,
        Cancel,
        FocusNext,
    ]
);

const CONTEXT: &str = "TextInput";

/// The keys that add a line instead of sending: Alt+Enter as in the TUI
/// and `koteli-cli chat`, Ctrl+J as in `koteli-cli chat` (I-101 N8).
const NEWLINE_KEYS: [&str; 3] = ["shift-enter", "ctrl-j", "alt-enter"];

/// Register the field's key bindings once per application.
pub fn bind_keys(cx: &mut App) {
    let mut bindings = vec![
        KeyBinding::new("backspace", Backspace, Some(CONTEXT)),
        KeyBinding::new("delete", Delete, Some(CONTEXT)),
        KeyBinding::new("left", Left, Some(CONTEXT)),
        KeyBinding::new("right", Right, Some(CONTEXT)),
        KeyBinding::new("up", Up, Some(CONTEXT)),
        KeyBinding::new("down", Down, Some(CONTEXT)),
        KeyBinding::new("shift-left", SelectLeft, Some(CONTEXT)),
        KeyBinding::new("shift-right", SelectRight, Some(CONTEXT)),
        KeyBinding::new("shift-up", SelectUp, Some(CONTEXT)),
        KeyBinding::new("shift-down", SelectDown, Some(CONTEXT)),
        KeyBinding::new("secondary-a", SelectAll, Some(CONTEXT)),
        KeyBinding::new("home", Home, Some(CONTEXT)),
        KeyBinding::new("end", End, Some(CONTEXT)),
        KeyBinding::new("secondary-v", Paste, Some(CONTEXT)),
        KeyBinding::new("secondary-c", Copy, Some(CONTEXT)),
        KeyBinding::new("secondary-x", Cut, Some(CONTEXT)),
        KeyBinding::new("enter", Submit, Some(CONTEXT)),
        KeyBinding::new("escape", Cancel, Some(CONTEXT)),
        KeyBinding::new("tab", FocusNext, Some(CONTEXT)),
    ];
    bindings.extend(NEWLINE_KEYS.map(|key| KeyBinding::new(key, Newline, Some(CONTEXT))));
    cx.bind_keys(bindings);
}

/// What a field reports to its owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextInputEvent {
    /// Enter was pressed.
    Submit,
    /// Escape was pressed.
    Cancel,
    /// Tab was pressed and no completion list is open.
    FocusNext,
    /// Up was pressed while a completion list is open.
    ListUp,
    /// Down was pressed while a completion list is open.
    ListDown,
    /// Tab accepted the highlighted completion.
    AcceptCompletion,
    /// Typing, deleting, pasting, or IME composition changed the text.
    Changed,
}

/// Shaped text from the last paint, for hit testing and IME bounds.
struct LayoutCache {
    /// Each hard line's byte offset, wrapped layout, and top offset.
    lines: Vec<(usize, WrappedLine, Pixels)>,
    line_height: Pixels,
    bounds: Bounds<Pixels>,
}

/// A completion-list action a key can request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ListAction {
    Up,
    Down,
    Accept,
}

impl ListAction {
    fn event(self) -> TextInputEvent {
        match self {
            ListAction::Up => TextInputEvent::ListUp,
            ListAction::Down => TextInputEvent::ListDown,
            ListAction::Accept => TextInputEvent::AcceptCompletion,
        }
    }
}

pub struct TextInput {
    focus_handle: FocusHandle,
    content: String,
    placeholder: SharedString,
    multiline: bool,
    /// WHETHER Up/Down and Tab drive a completion list instead of the caret.
    list_navigation: bool,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    layout: Option<LayoutCache>,
    is_selecting: bool,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl TextInput {
    pub fn new(
        cx: &mut Context<Self>,
        placeholder: impl Into<SharedString>,
        multiline: bool,
    ) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: String::new(),
            placeholder: placeholder.into(),
            multiline,
            list_navigation: false,
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            layout: None,
            is_selecting: false,
        }
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    pub fn is_empty(&self) -> bool {
        self.content.trim().is_empty()
    }

    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.content = text.into();
        let end = self.content.len();
        self.selected_range = end..end;
        self.selection_reversed = false;
        self.marked_range = None;
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.set_text(String::new(), cx);
    }

    /// Whether Up/Down and Tab drive a completion list instead of the caret.
    pub fn set_list_navigation(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.list_navigation != active {
            self.list_navigation = active;
            cx.notify();
        }
    }

    /// Emit the control event for `action` while a completion list is open.
    fn emit_list_action(&self, action: ListAction, cx: &mut Context<Self>) -> bool {
        if !self.list_navigation {
            return false;
        }
        cx.emit(action.event());
        true
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), cx);
        } else {
            self.move_to(self.selected_range.start, cx)
        }
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), cx);
        } else {
            self.move_to(self.selected_range.end, cx)
        }
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if self.emit_list_action(ListAction::Up, cx) {
            return;
        }
        let target = self.vertical_target(-1).unwrap_or(0);
        self.move_to(target, cx);
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if self.emit_list_action(ListAction::Down, cx) {
            return;
        }
        let target = self.vertical_target(1).unwrap_or(self.content.len());
        self.move_to(target, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), cx);
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        if self.emit_list_action(ListAction::Up, cx) {
            return;
        }
        let target = self.vertical_target(-1).unwrap_or(0);
        self.select_to(target, cx);
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        if self.emit_list_action(ListAction::Down, cx) {
            return;
        }
        let target = self.vertical_target(1).unwrap_or(self.content.len());
        self.select_to(target, cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
        self.select_to(self.content.len(), cx)
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        let line_start = self.content[..self.cursor_offset()]
            .rfind('\n')
            .map_or(0, |index| index + 1);
        self.move_to(line_start, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        let cursor = self.cursor_offset();
        let line_end = self.content[cursor..]
            .find('\n')
            .map_or(self.content.len(), |index| cursor + index);
        self.move_to(line_end, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.previous_boundary(self.cursor_offset()), cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.next_boundary(self.cursor_offset()), cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Submit);
    }

    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        if self.multiline {
            self.replace_text_in_range(None, "\n", window, cx);
        } else {
            cx.emit(TextInputEvent::Submit);
        }
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Cancel);
    }

    fn focus_next(&mut self, _: &FocusNext, _: &mut Window, cx: &mut Context<Self>) {
        if !self.emit_list_action(ListAction::Accept, cx) {
            cx.emit(TextInputEvent::FocusNext);
        }
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let text = if self.multiline {
                text.replace("\r\n", "\n")
            } else {
                text.replace(['\r', '\n'], " ")
            };
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        self.is_selecting = true;
        let index = self.index_for_position(event.position);
        if event.modifiers.shift {
            self.select_to(index, cx);
        } else {
            self.move_to(index, cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            self.select_to(self.index_for_position(event.position), cx);
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        cx.notify()
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        cx.notify()
    }

    /// Where the cursor lands one visual row up (`-1`) or down (`1`), or
    /// `None` past the first or last row.
    fn vertical_target(&self, direction: i32) -> Option<usize> {
        let layout = self.layout.as_ref()?;
        let position = position_for_offset(layout, self.cursor_offset())?;
        let y = position.y + layout.line_height * (direction as f32 + 0.5);
        if y < Pixels::ZERO {
            return None;
        }
        let total = layout
            .lines
            .last()
            .map(|(_, line, top)| *top + line.size(layout.line_height).height)
            .unwrap_or_default();
        if y >= total {
            return None;
        }
        Some(offset_for_local(layout, point(position.x, y)))
    }

    fn index_for_position(&self, position: Point<Pixels>) -> usize {
        let Some(layout) = self.layout.as_ref() else {
            return self.content.len();
        };
        if self.content.is_empty() {
            return 0;
        }
        offset_for_local(layout, position - layout.bounds.origin)
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    // WHY char boundaries, not grapheme clusters: graphemes need a new
    // production dependency; a char step never splits UTF-8 and only splits
    // combined emoji sequences.
    fn previous_boundary(&self, offset: usize) -> usize {
        self.content[..offset]
            .char_indices()
            .next_back()
            .map_or(0, |(index, _)| index)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content[offset..]
            .chars()
            .next()
            .map_or(self.content.len(), |ch| offset + ch.len_utf8())
    }
}

/// Byte offset closest to `local`, a point relative to the text origin.
fn offset_for_local(layout: &LayoutCache, local: Point<Pixels>) -> usize {
    let mut chosen = layout.lines.first();
    for entry in &layout.lines {
        if entry.2 <= local.y {
            chosen = Some(entry);
        }
    }
    let Some((start, line, top)) = chosen else {
        return 0;
    };
    let within = point(
        local.x.max(Pixels::ZERO),
        (local.y - *top).max(Pixels::ZERO),
    );
    let index = match line.closest_index_for_position(within, layout.line_height) {
        Ok(index) | Err(index) => index,
    };
    start + index.min(line.len())
}

/// Position of `offset` relative to the text origin.
fn position_for_offset(layout: &LayoutCache, offset: usize) -> Option<Point<Pixels>> {
    let (start, line, top) = layout
        .lines
        .iter()
        .rev()
        .find(|(start, _, _)| *start <= offset)?;
    let local = line.position_for_index(offset - start, layout.line_height)?;
    Some(point(local.x, local.y + *top))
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
        Some(self.content[range].to_string())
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

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let new_text = if self.multiline {
            new_text.to_string()
        } else {
            new_text.replace('\n', " ")
        };
        self.content.replace_range(range.clone(), &new_text);
        let cursor = range.start + new_text.len();
        self.selected_range = cursor..cursor;
        self.selection_reversed = false;
        self.marked_range.take();
        cx.notify();
        cx.emit(TextInputEvent::Changed);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        self.content.replace_range(range.clone(), new_text);
        self.marked_range =
            (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
        // WHY: the IME reports the new selection relative to the marked text.
        self.selected_range = new_selected_range_utf16
            .map(|selection| {
                let to_utf8 = |utf16: usize| {
                    let mut bytes = 0;
                    let mut units = 0;
                    for ch in new_text.chars() {
                        if units >= utf16 {
                            break;
                        }
                        units += ch.len_utf16();
                        bytes += ch.len_utf8();
                    }
                    bytes
                };
                range.start + to_utf8(selection.start)..range.start + to_utf8(selection.end)
            })
            .unwrap_or_else(|| {
                let cursor = range.start + new_text.len();
                cursor..cursor
            });
        cx.notify();
        cx.emit(TextInputEvent::Changed);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        let range = self.range_from_utf16(&range_utf16);
        let start = position_for_offset(layout, range.start)?;
        let origin = layout.bounds.origin;
        Some(Bounds::new(
            point(origin.x + start.x, origin.y + start.y),
            size(px(2.), layout.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let index = self.index_for_position(point);
        Some(self.offset_to_utf16(index))
    }
}

struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    lines: Vec<(usize, WrappedLine, Pixels)>,
    line_height: Pixels,
    cursor: Option<PaintQuad>,
    selections: Vec<PaintQuad>,
}

impl IntoElement for TextElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

/// The text a field paints and the runs that style it.
fn display_runs(input: &TextInput, window: &Window) -> (SharedString, Vec<TextRun>) {
    let style = window.text_style();
    let (text, color) = if input.content.is_empty() {
        (input.placeholder.clone(), theme::TEXT_MUTED.into())
    } else {
        (SharedString::from(input.content.clone()), style.color)
    };
    let run = TextRun {
        len: text.len(),
        font: style.font(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let runs = match input.marked_range.as_ref() {
        Some(marked) if !input.content.is_empty() => vec![
            TextRun {
                len: marked.start,
                ..run.clone()
            },
            TextRun {
                len: marked.end - marked.start,
                underline: Some(UnderlineStyle {
                    color: Some(run.color),
                    thickness: px(1.0),
                    wavy: false,
                }),
                ..run.clone()
            },
            TextRun {
                len: text.len() - marked.end,
                ..run
            },
        ]
        .into_iter()
        .filter(|run| run.len > 0)
        .collect(),
        _ => vec![run],
    };
    (text, runs)
}

/// Shape `text` into one wrapped layout per hard line, with top offsets.
fn shape_lines(
    text: &SharedString,
    runs: &[TextRun],
    width: Pixels,
    window: &Window,
) -> (Vec<(usize, WrappedLine, Pixels)>, Pixels) {
    let style = window.text_style();
    let font_size = style.font_size.to_pixels(window.rem_size());
    let line_height = window.line_height();
    let wrapped = window
        .text_system()
        .shape_text(text.clone(), font_size, runs, Some(width), None)
        .unwrap_or_default();
    let mut lines = Vec::with_capacity(wrapped.len());
    let mut start = 0;
    let mut top = Pixels::ZERO;
    for line in wrapped {
        let height = line.size(line_height).height;
        let len = line.len();
        lines.push((start, line, top));
        start += len + 1;
        top += height;
    }
    (lines, top.max(line_height))
}

impl Element for TextElement {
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
        let (text, runs) = display_runs(self.input.read(cx), window);
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let layout_id =
            window.request_measured_layout(style, move |known, available, window, _cx| {
                let width = known.width.unwrap_or(match available.width {
                    gpui::AvailableSpace::Definite(width) => width,
                    _ => px(600.),
                });
                let (_, height) = shape_lines(&text, &runs, width, window);
                size(width, height)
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
        let (text, runs) = display_runs(input, window);
        let (lines, _) = shape_lines(&text, &runs, bounds.size.width, window);
        let line_height = window.line_height();
        let cache = LayoutCache {
            lines: lines.clone(),
            line_height,
            bounds,
        };
        let origin = bounds.origin;
        let at = |offset: usize| {
            if input.content.is_empty() {
                Some(Point::default())
            } else {
                position_for_offset(&cache, offset)
            }
        };

        let selected = input.selected_range.clone();
        let mut selections = Vec::new();
        let mut cursor = None;
        if selected.is_empty() {
            if let Some(position) = at(input.cursor_offset()) {
                cursor = Some(fill(
                    Bounds::new(
                        point(origin.x + position.x, origin.y + position.y),
                        size(px(2.), line_height),
                    ),
                    theme::ACCENT_BLUE,
                ));
            }
        } else if let (Some(start), Some(end)) = (at(selected.start), at(selected.end)) {
            // INVARIANT: one quad per visual row the selection touches.
            let mut row_top = start.y;
            while row_top <= end.y {
                let left = if row_top == start.y {
                    start.x
                } else {
                    Pixels::ZERO
                };
                let right = if row_top == end.y {
                    end.x
                } else {
                    bounds.size.width
                };
                selections.push(fill(
                    Bounds::from_corners(
                        point(origin.x + left, origin.y + row_top),
                        point(
                            origin.x + right.max(left + px(4.)),
                            origin.y + row_top + line_height,
                        ),
                    ),
                    theme::SELECTION,
                ));
                row_top += line_height;
            }
        }
        PrepaintState {
            lines,
            line_height,
            cursor,
            selections,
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
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        for selection in prepaint.selections.drain(..) {
            window.paint_quad(selection);
        }
        for (_, line, top) in &prepaint.lines {
            let origin = point(bounds.origin.x, bounds.origin.y + *top);
            // A failed paint leaves this frame's line blank; the next frame
            // reshapes it, so there is nothing to recover here.
            let _ = line.paint(
                origin,
                prepaint.line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
        if focus_handle.is_focused(window)
            && let Some(cursor) = prepaint.cursor.take()
        {
            window.paint_quad(cursor);
        }
        let lines = std::mem::take(&mut prepaint.lines);
        let line_height = prepaint.line_height;
        self.input.update(cx, |input, _cx| {
            input.layout = Some(LayoutCache {
                lines,
                line_height,
                bounds,
            });
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .w_full()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::focus_next))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .text_color(theme::TEXT_PRIMARY)
            .text_size(px(14.))
            .line_height(px(21.))
            .child(TextElement { input: cx.entity() })
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// I-101 N8: Alt+Enter adds a line here as in the TUI and `koteli-cli
    /// chat`, and Ctrl+J as in `koteli-cli chat`; each key is one gpui reads.
    #[test]
    fn alt_enter_and_ctrl_j_add_a_line() {
        for key in ["alt-enter", "ctrl-j", "shift-enter"] {
            assert!(NEWLINE_KEYS.contains(&key), "{key}");
        }
        for key in NEWLINE_KEYS {
            assert!(gpui::Keystroke::parse(key).is_ok(), "{key}");
        }
    }

    #[test]
    fn list_keys_map_to_their_events() {
        assert_eq!(ListAction::Up.event(), TextInputEvent::ListUp);
        assert_eq!(ListAction::Down.event(), TextInputEvent::ListDown);
        assert_eq!(ListAction::Accept.event(), TextInputEvent::AcceptCompletion);
    }
}
