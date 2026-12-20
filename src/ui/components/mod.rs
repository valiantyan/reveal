use crate::macos::IconCache;
use crate::ui::text_input::TextInput;
use crate::ui::theme::ThemeColors;
use gpui::{
    AnyElement, App, ElementId, Entity, Hsla, Pixels, SharedString, Stateful, div, img, prelude::*,
    px, rgb,
};

pub(crate) fn pill_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    colors: ThemeColors,
    danger: bool,
) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_full()
        .bg(colors.control_bg)
        .border_1()
        .border_color(colors.glass_border)
        .when(danger, |d| d.text_color(colors.danger))
        .hover(|s| s.bg(colors.control_hover_bg))
        .cursor_pointer()
        .child(label.into())
}

pub(crate) fn circle_btn(
    id: impl Into<ElementId>,
    label: &'static str,
    colors: ThemeColors,
) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .w(px(24.0))
        .h(px(24.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(colors.control_bg)
        .border_1()
        .border_color(colors.glass_border)
        .hover(|s| s.bg(colors.control_hover_bg))
        .cursor_pointer()
        .child(label)
}

pub(crate) fn input_box(
    input: Entity<TextInput>,
    width: Option<Pixels>,
    colors: ThemeColors,
) -> gpui::Div {
    div()
        .when_some(width, |d, w| d.w(w))
        .when(width.is_none(), |d| d.flex_1())
        .h(px(30.0))
        .px_2p5()
        .flex()
        .items_center()
        .rounded(px(8.0))
        .bg(colors.control_bg)
        .border_1()
        .border_color(colors.glass_border)
        .child(input)
}

pub(crate) fn badge_chip(
    label: impl Into<SharedString>,
    text_color: Hsla,
    colors: ThemeColors,
) -> gpui::Div {
    div()
        .px_1p5()
        .py_0p5()
        .rounded_full()
        .bg(colors.control_bg)
        .text_xs()
        .text_color(text_color)
        .child(label.into())
}

pub(crate) fn sf_icon(
    icons: &IconCache,
    symbol: &str,
    tint_rgb: u32,
    size_px: f32,
    fallback: &'static str,
) -> AnyElement {
    if let Some(icon) = icons.sf_symbol(symbol, tint_rgb, size_px.round().max(10.0) as u32) {
        img(icon)
            .w(px(size_px))
            .h(px(size_px))
            .flex_shrink_0()
            .into_any_element()
    } else {
        div()
            .w(px(size_px))
            .h(px(size_px))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .text_color(rgb(tint_rgb))
            .child(fallback)
            .into_any_element()
    }
}

pub(crate) fn sync_input_colors(inputs: &[&Entity<TextInput>], colors: ThemeColors, cx: &mut App) {
    for input in inputs {
        input.update(cx, |i, _| {
            i.set_colors(
                colors.text_primary,
                colors.text_muted,
                colors.selection_bg.opacity(0.4),
                colors.accent,
            );
        });
    }
}
