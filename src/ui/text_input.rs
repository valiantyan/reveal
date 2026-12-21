use crate::ui::actions::{
    InputBackspace, InputCopy, InputCut, InputDelete, InputEnd, InputEscape, InputHome, InputLeft,
    InputPaste, InputRight, InputSelectAll, InputSelectLeft, InputSelectRight, InputSubmit,
    InputSubmitCmd,
};
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, Hsla, LayoutId, PaintQuad, Pixels,
    Point, Render, ScrollEvent, ShapedLine, SharedString, Style, TextRun, UTF16Selection, Window,
    div, fill, point, prelude::*, px, size,
};
use std::ops::Range;

#[derive(Debug, Clone)]
pub enum InputEvent {
    Changed(String),
    Submit(String),
    SubmitCmd(String),
    Escape,
}

/// 支持 macOS 中文输入法（IME）与标准文本编辑的单行输入框
pub struct TextInput {
    focus_handle: FocusHandle,
    content: String,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    text_color: Hsla,
    placeholder_color: Hsla,
    selection_bg: Hsla,
    cursor_color: Hsla,
    select_all_on_click: bool,
    scroll_to_end_on_blur: bool,
    disabled: bool,
    scroll_x: Pixels,
    follow_cursor: bool,
    is_selecting: bool,
}

impl EventEmitter<InputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: String::new(),
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            text_color: gpui::rgb(0xe8eaed).into(),
            placeholder_color: gpui::rgb(0x9aa0aa).into(),
            selection_bg: gpui::rgba(0x3b82f655).into(),
            cursor_color: gpui::rgb(0x3b82f6).into(),
            select_all_on_click: false,
            scroll_to_end_on_blur: false,
            disabled: false,
            scroll_x: px(0.0),
            follow_cursor: true,
            is_selecting: false,
        }
    }

    /// 浏览器地址栏模式：未聚焦状态下首次单击自动全选，已聚焦后单击定位光标
    pub fn with_select_all_on_click(mut self, enabled: bool) -> Self {
        self.select_all_on_click = enabled;
        self
    }

    /// 路径栏模式：未聚焦且内容溢出时默认滚至末尾，优先展示当前目录与最近父目录
    pub fn with_scroll_to_end_on_blur(mut self, enabled: bool) -> Self {
        self.scroll_to_end_on_blur = enabled;
        self
    }

    /// 禁用态：禁止聚焦与编辑，但保留末尾优先显示与横向滚轮浏览
    pub fn set_disabled(&mut self, disabled: bool) {
        self.disabled = disabled;
        if disabled {
            self.is_selecting = false;
        }
    }

    /// 恢复自动跟随模式（如失焦后让地址栏重新滚回末尾）
    pub fn reset_manual_scroll(&mut self, cx: &mut Context<Self>) {
        self.follow_cursor = true;
        cx.notify();
    }

    /// 当前输入内容是否超出可视宽度
    pub fn is_overflowing(&self) -> bool {
        if self.content.is_empty() {
            return false;
        }
        let (Some(bounds), Some(layout)) = (self.last_bounds, self.last_layout.as_ref()) else {
            return false;
        };
        layout.x_for_index(self.content.len()) > bounds.size.width - px(2.0)
    }

    fn max_scroll_x(&self) -> Pixels {
        if self.content.is_empty() {
            return px(0.0);
        }
        let (Some(bounds), Some(layout)) = (self.last_bounds, self.last_layout.as_ref()) else {
            return px(0.0);
        };
        let text_w = layout.x_for_index(self.content.len());
        (text_w + px(6.0) - bounds.size.width).max(px(0.0))
    }

    pub fn set_colors(
        &mut self,
        text_color: Hsla,
        placeholder_color: Hsla,
        selection_bg: Hsla,
        cursor_color: Hsla,
    ) {
        self.text_color = text_color;
        self.placeholder_color = placeholder_color;
        self.selection_bg = selection_bg;
        self.cursor_color = cursor_color;
    }

    pub fn value(&self) -> &str {
        &self.content
    }

    pub fn set_value(&mut self, value: impl Into<String>, cx: &mut Context<Self>) {
        self.content = value.into();
        let len = self.content.len();
        self.selected_range = len..len;
        self.selection_reversed = false;
        self.marked_range = None;
        self.follow_cursor = true;
        self.is_selecting = false;
        cx.notify();
    }

    pub fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        self.follow_cursor = true;
        self.is_selecting = false;
        cx.notify();
    }

    pub fn select_stem(&mut self, cx: &mut Context<Self>) {
        let end = match self.content.rfind('.') {
            Some(pos) if pos > 0 => pos,
            _ => self.content.len(),
        };
        self.selected_range = 0..end;
        self.selection_reversed = false;
        self.follow_cursor = true;
        self.is_selecting = false;
        cx.notify();
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        let clamped = self.clamp_boundary(offset);
        self.selected_range = clamped..clamped;
        self.selection_reversed = false;
        self.follow_cursor = true;
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        let offset = self.clamp_boundary(offset);
        let (range, reversed) =
            extend_selection_to(self.selected_range.clone(), self.selection_reversed, offset);
        self.selected_range = range;
        self.selection_reversed = reversed;
        self.follow_cursor = true;
        cx.notify();
    }

    fn index_for_mouse_x(&self, mouse_x: Pixels) -> Option<usize> {
        if self.content.is_empty() {
            return Some(0);
        }
        let (bounds, layout) = (self.last_bounds?, self.last_layout.as_ref()?);
        let local_x = (mouse_x - bounds.left() + self.scroll_x).max(px(0.0));
        Some(layout.closest_index_for_x(local_x))
    }

    fn prev_boundary(&self, offset: usize) -> usize {
        let mut idx = offset.min(self.content.len());
        if idx == 0 {
            return 0;
        }
        idx -= 1;
        while idx > 0 && !self.content.is_char_boundary(idx) {
            idx -= 1;
        }
        idx
    }

    fn next_boundary(&self, offset: usize) -> usize {
        let mut idx = offset.min(self.content.len());
        if idx >= self.content.len() {
            return self.content.len();
        }
        idx += 1;
        while idx < self.content.len() && !self.content.is_char_boundary(idx) {
            idx += 1;
        }
        idx
    }

    fn clamp_boundary(&self, offset: usize) -> usize {
        let mut idx = offset.min(self.content.len());
        while idx > 0 && !self.content.is_char_boundary(idx) {
            idx -= 1;
        }
        idx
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

    fn on_backspace(&mut self, _: &InputBackspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.prev_boundary(self.cursor_offset());
            self.selected_range = prev..self.cursor_offset();
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn on_delete(&mut self, _: &InputDelete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            self.selected_range = self.cursor_offset()..next;
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn on_left(&mut self, _: &InputLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.prev_boundary(self.cursor_offset()), cx);
        } else {
            self.move_to(self.selected_range.start, cx);
        }
    }

    fn on_right(&mut self, _: &InputRight, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.cursor_offset()), cx);
        } else {
            self.move_to(self.selected_range.end, cx);
        }
    }

    fn on_select_left(&mut self, _: &InputSelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.prev_boundary(self.cursor_offset()), cx);
    }

    fn on_select_right(&mut self, _: &InputSelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), cx);
    }

    fn on_home(&mut self, _: &InputHome, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }

    fn on_end(&mut self, _: &InputEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), cx);
    }

    fn on_select_all(&mut self, _: &InputSelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.select_all_text(cx);
    }

    fn on_copy(&mut self, _: &InputCopy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }

    fn on_cut(&mut self, _: &InputCut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn on_paste(&mut self, _: &InputPaste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let single_line = text.replace(['\r', '\n'], " ");
            self.replace_text_in_range(None, &single_line, window, cx);
        }
    }

    fn on_submit(&mut self, _: &InputSubmit, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(InputEvent::Submit(self.content.clone()));
    }

    fn on_submit_cmd(&mut self, _: &InputSubmitCmd, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(InputEvent::SubmitCmd(self.content.clone()));
    }

    fn on_escape(&mut self, _: &InputEscape, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(InputEvent::Escape);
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
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.content = format!(
            "{}{}{}",
            &self.content[..range.start],
            new_text,
            &self.content[range.end..]
        );
        let new_cursor = range.start + new_text.len();
        self.selected_range = new_cursor..new_cursor;
        self.selection_reversed = false;
        self.marked_range = None;
        self.follow_cursor = true;
        cx.emit(InputEvent::Changed(self.content.clone()));
        cx.notify();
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
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.content = format!(
            "{}{}{}",
            &self.content[..range.start],
            new_text,
            &self.content[range.end..]
        );
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        let max_end = range.start + new_text.len();
        self.selected_range = new_selected_range_utf16
            .as_ref()
            .map(|r| {
                let rel = utf16_range_to_utf8(new_text, r);
                (range.start + rel.start).min(max_end)..(range.start + rel.end).min(max_end)
            })
            .unwrap_or(max_end..max_end);
        self.selection_reversed = false;
        self.follow_cursor = true;
        cx.emit(InputEvent::Changed(self.content.clone()));
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let last_layout = self.last_layout.as_ref()?;
        let range = self.range_from_utf16(&range_utf16);
        let x_start = (bounds.left() + last_layout.x_for_index(range.start) - self.scroll_x)
            .clamp(bounds.left(), bounds.right());
        let x_end = (bounds.left() + last_layout.x_for_index(range.end) - self.scroll_x)
            .clamp(bounds.left(), bounds.right());
        Some(Bounds::from_corners(
            point(x_start, bounds.top()),
            point(x_end, bounds.bottom()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let line_point = self.last_bounds?.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;
        let utf8_index =
            last_layout.closest_index_for_x((line_point.x + self.scroll_x).max(px(0.0)));
        Some(self.offset_to_utf16(utf8_index))
    }
}

struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    line: Option<ShapedLine>,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
    scroll_x: Pixels,
}

impl gpui::Element for TextElement {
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
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = gpui::relative(1.0).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let content = input.content.clone();
        let selected_range = input.selected_range.clone();
        let cursor = input.cursor_offset();
        let is_focused = !input.disabled && input.focus_handle.is_focused(window);
        let current_scroll = input.scroll_x;
        let follow_cursor = input.follow_cursor;
        let scroll_to_end_on_blur = input.scroll_to_end_on_blur;
        let style = window.text_style();

        let (display_text, text_color) = if content.is_empty() {
            (input.placeholder.clone(), input.placeholder_color)
        } else if input.disabled {
            (SharedString::from(content.clone()), input.placeholder_color)
        } else {
            (SharedString::from(content.clone()), input.text_color)
        };

        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(display_text, font_size, &[run], None);

        let cursor_pos = if content.is_empty() {
            px(0.0)
        } else {
            line.x_for_index(cursor)
        };
        let text_width = if content.is_empty() {
            px(0.0)
        } else {
            line.x_for_index(content.len())
        };
        let scroll_x = px(compute_horizontal_scroll(
            f32::from(current_scroll),
            f32::from(text_width),
            f32::from(bounds.size.width),
            f32::from(cursor_pos),
            is_focused,
            follow_cursor,
            scroll_to_end_on_blur,
        ));

        let (selection, cursor_quad) = if selected_range.is_empty() {
            let cursor_x = bounds.left() + cursor_pos - scroll_x;
            let quad = (cursor_x >= bounds.left() - px(1.0)
                && cursor_x <= bounds.right() + px(1.0))
            .then(|| {
                fill(
                    Bounds::new(
                        point(cursor_x, bounds.top()),
                        size(px(1.5), bounds.bottom() - bounds.top()),
                    ),
                    input.cursor_color,
                )
            });
            (None, quad)
        } else {
            let sel_left = (bounds.left() + line.x_for_index(selected_range.start) - scroll_x)
                .clamp(bounds.left(), bounds.right());
            let sel_right = (bounds.left() + line.x_for_index(selected_range.end) - scroll_x)
                .clamp(bounds.left(), bounds.right());
            let quad = (sel_right > sel_left).then(|| {
                fill(
                    Bounds::from_corners(
                        point(sel_left, bounds.top()),
                        point(sel_right, bounds.bottom()),
                    ),
                    input.selection_bg,
                )
            });
            (quad, None)
        };

        PrepaintState {
            line: Some(line),
            cursor: cursor_quad,
            selection,
            scroll_x,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (focus_handle, disabled) = {
            let input = self.input.read(cx);
            (input.focus_handle.clone(), input.disabled)
        };
        let scroll_x = prepaint.scroll_x;
        if !disabled {
            window.handle_input(
                &focus_handle,
                ElementInputHandler::new(bounds, self.input.clone()),
                cx,
            );
            // 窗口级监听拖动与松开，保证指针划出输入框左右/上下边界时仍能选至首尾并可靠结束选区
            let input_for_move = self.input.clone();
            window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, window, cx| {
                if phase != gpui::DispatchPhase::Capture || !input_for_move.read(cx).is_selecting {
                    return;
                }
                input_for_move.update(cx, |input, cx| {
                    if input.disabled || !ev.dragging() || !input.focus_handle.is_focused(window) {
                        input.is_selecting = false;
                        return;
                    }
                    if let Some(idx) = input.index_for_mouse_x(ev.position.x)
                        && idx != input.cursor_offset()
                    {
                        input.select_to(idx, cx);
                    }
                });
            });
            let input_for_up = self.input.clone();
            window.on_mouse_event(move |ev: &gpui::MouseUpEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Capture
                    && ev.button == gpui::MouseButton::Left
                    && input_for_up.read(cx).is_selecting
                {
                    input_for_up.update(cx, |input, _| {
                        input.is_selecting = false;
                    });
                }
            });
        }
        let painted_line = prepaint.line.take();
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if !disabled
                && focus_handle.is_focused(window)
                && let Some(selection) = prepaint.selection.take()
            {
                window.paint_quad(selection);
            }
            if let Some(line) = painted_line.as_ref() {
                let _ = line.paint(
                    point(bounds.origin.x - scroll_x, bounds.origin.y),
                    window.line_height(),
                    gpui::TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
            if !disabled
                && focus_handle.is_focused(window)
                && let Some(cursor) = prepaint.cursor.take()
            {
                window.paint_quad(cursor);
            }
        });
        self.input.update(cx, |input, _| {
            input.scroll_x = scroll_x;
            if let Some(line) = painted_line {
                input.last_layout = Some(line);
                input.last_bounds = Some(bounds);
            }
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let disabled = self.disabled;
        div()
            .when(!disabled, |d| {
                d.key_context("TextInput")
                    .track_focus(&self.focus_handle)
                    .on_action(cx.listener(Self::on_backspace))
                    .on_action(cx.listener(Self::on_delete))
                    .on_action(cx.listener(Self::on_left))
                    .on_action(cx.listener(Self::on_right))
                    .on_action(cx.listener(Self::on_select_left))
                    .on_action(cx.listener(Self::on_select_right))
                    .on_action(cx.listener(Self::on_home))
                    .on_action(cx.listener(Self::on_end))
                    .on_action(cx.listener(Self::on_select_all))
                    .on_action(cx.listener(Self::on_copy))
                    .on_action(cx.listener(Self::on_cut))
                    .on_action(cx.listener(Self::on_paste))
                    .on_action(cx.listener(Self::on_submit))
                    .on_action(cx.listener(Self::on_submit_cmd))
                    .on_action(cx.listener(Self::on_escape))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, ev: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let was_focused = this.focus_handle.is_focused(window);
                            window.focus(&this.focus_handle, cx);
                            if (!was_focused && this.select_all_on_click) || ev.click_count >= 2 {
                                this.is_selecting = false;
                                this.select_all_text(cx);
                            } else if let Some(idx) = this.index_for_mouse_x(ev.position.x) {
                                if ev.modifiers.shift {
                                    this.select_to(idx, cx);
                                } else {
                                    this.move_to(idx, cx);
                                }
                                this.is_selecting = true;
                            }
                        }),
                    )
                    .cursor_text()
            })
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                let max_scroll = this.max_scroll_x();
                if max_scroll <= px(0.0) {
                    return;
                }
                let delta = ev.delta.pixel_delta(px(20.0));
                let dx = if delta.x.abs() > delta.y.abs() {
                    delta.x
                } else {
                    delta.y
                };
                if dx != px(0.0) {
                    cx.stop_propagation();
                    this.follow_cursor = false;
                    this.scroll_x = (this.scroll_x - dx).clamp(px(0.0), max_scroll);
                    cx.notify();
                }
            }))
            .w_full()
            .h_full()
            .flex()
            .items_center()
            .overflow_hidden()
            .child(TextElement {
                input: cx.entity().clone(),
            })
    }
}

/// 将活动选区端延伸至 `offset`（需为合法 UTF-8 边界），跨越锚点时自动翻转选区方向
pub(crate) fn extend_selection_to(
    mut range: Range<usize>,
    mut reversed: bool,
    offset: usize,
) -> (Range<usize>, bool) {
    if reversed {
        range.start = offset;
    } else {
        range.end = offset;
    }
    if range.end < range.start {
        reversed = !reversed;
        range = range.end..range.start;
    }
    (range, reversed)
}

/// 计算单行输入框的水平视口滚动偏移（px >= 0）
pub(crate) fn compute_horizontal_scroll(
    current_scroll: f32,
    text_width: f32,
    viewport_width: f32,
    cursor_x: f32,
    focused: bool,
    follow_cursor: bool,
    scroll_to_end_on_blur: bool,
) -> f32 {
    let cursor_pad = 6.0_f32;
    let max_scroll = (text_width + cursor_pad - viewport_width).max(0.0);
    if max_scroll <= 0.0 {
        return 0.0;
    }
    if !focused {
        if scroll_to_end_on_blur && follow_cursor {
            return max_scroll;
        }
        return current_scroll.clamp(0.0, max_scroll);
    }
    if !follow_cursor {
        return current_scroll.clamp(0.0, max_scroll);
    }
    let mut next = current_scroll.clamp(0.0, max_scroll);
    let margin = 12.0_f32.min(viewport_width * 0.2);
    let visible_left = next + margin;
    let visible_right = next + (viewport_width - margin).max(cursor_pad);
    if cursor_x < visible_left {
        next = (cursor_x - margin).max(0.0);
    } else if cursor_x > visible_right {
        next = (cursor_x + margin - viewport_width).min(max_scroll);
    }
    next.clamp(0.0, max_scroll)
}

/// 将相对于单段文本 `text` 的 UTF-16 偏移转换为合法的 UTF-8 字节偏移
pub(crate) fn utf16_offset_to_utf8(text: &str, utf16_offset: usize) -> usize {
    let mut utf8 = 0;
    let mut utf16 = 0;
    for ch in text.chars() {
        if utf16 >= utf16_offset {
            break;
        }
        utf16 += ch.len_utf16();
        utf8 += ch.len_utf8();
    }
    utf8
}

pub(crate) fn utf16_range_to_utf8(text: &str, range_utf16: &Range<usize>) -> Range<usize> {
    let start = utf16_offset_to_utf8(text, range_utf16.start);
    let end = utf16_offset_to_utf8(text, range_utf16.end);
    start..end.max(start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ime_utf16_relative_range_with_chinese_prefix() {
        // 模拟输入框已有中文 "文"（3 字节），在其后组合输入 "你好"（2 个 UTF-16 单元，6 字节）
        let prefix = "文";
        let marked = "你好";
        let content = format!("{prefix}{marked}");
        let rel = utf16_range_to_utf8(marked, &(1..2));
        let start = prefix.len() + rel.start;
        let end = prefix.len() + rel.end;
        assert!(content.is_char_boundary(start));
        assert!(content.is_char_boundary(end));
        assert_eq!(&content[start..end], "好");

        // 组合输入 ASCII 拼音 "n"（1 个 UTF-16 单元）时不会越界
        let marked_ascii = "n";
        let content2 = format!("{prefix}{marked_ascii}");
        let rel2 = utf16_range_to_utf8(marked_ascii, &(1..1));
        let pos = prefix.len() + rel2.start;
        assert_eq!(pos, content2.len());
        assert!(content2.is_char_boundary(pos));
    }

    #[test]
    fn horizontal_scroll_follows_cursor_and_anchors_tail_on_blur() {
        // 短文本永不偏移
        assert_eq!(
            compute_horizontal_scroll(0.0, 120.0, 200.0, 120.0, true, true, true),
            0.0
        );
        // 地址栏失焦且开启末尾优先时，自动滚至最右端展示当前目录
        assert_eq!(
            compute_horizontal_scroll(0.0, 500.0, 200.0, 0.0, false, true, true),
            306.0
        );
        // 失焦后用户手动滚轮左滑时保留手动位置
        assert_eq!(
            compute_horizontal_scroll(80.0, 500.0, 200.0, 500.0, false, false, true),
            80.0
        );
        // 聚焦输入时，光标移到右侧超出可视区会自动右滚跟随
        let scrolled_right = compute_horizontal_scroll(0.0, 500.0, 200.0, 480.0, true, true, false);
        assert!((280.0..=306.0).contains(&scrolled_right));
        // 光标按 Home 回到 0 时自动滚回左侧起点
        assert_eq!(
            compute_horizontal_scroll(scrolled_right, 500.0, 200.0, 0.0, true, true, false),
            0.0
        );
    }

    #[test]
    fn drag_selection_extends_forward_backward_and_across_anchor() {
        let path = "/Users/yanhao/Desktop/allsaints_code/vansound-5-7";
        let anchor = path.find("vansound-5-7").unwrap();
        let end = path.len();

        // 光标在 vansound-5-7 前向后拖选至末尾
        let (range, reversed) = extend_selection_to(anchor..anchor, false, end);
        assert_eq!(&path[range.clone()], "vansound-5-7");
        assert!(!reversed);

        // 拖回锚点前跨越锚点，自动反转为向左选区
        let before = path.find("allsaints_code").unwrap();
        let (range, reversed) = extend_selection_to(range, reversed, before);
        assert_eq!(&path[range.clone()], "allsaints_code/");
        assert!(reversed);

        // 再次向右跨越锚点，恢复正向选区
        let (range, reversed) = extend_selection_to(range, reversed, end);
        assert_eq!(&path[range.clone()], "vansound-5-7");
        assert!(!reversed);

        // 拖回锚点收起选区
        let (range, reversed) = extend_selection_to(range, reversed, anchor);
        assert_eq!(range, anchor..anchor);
        assert!(!reversed);
    }
}
