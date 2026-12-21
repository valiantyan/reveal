use crate::macos::IconCache;
use crate::ui::text_input::TextInput;
use crate::ui::theme::ThemeColors;
use gpui::{
    AnyElement, AnyView, App, Context, ElementId, Entity, Hsla, Pixels, Render, SharedString,
    Stateful, Window, div, img, prelude::*, px, rgb,
};
use std::time::Duration;

pub(crate) const TOOLTIP_DELAY: Duration = Duration::from_millis(250);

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

struct TooltipPill {
    label: SharedString,
    shortcut: Option<SharedString>,
    colors: ThemeColors,
}

impl Render for TooltipPill {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().pt(px(14.0)).px_1().child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .px_2p5()
                .py_1()
                .rounded_full()
                .bg(self.colors.surface_bg)
                .border_1()
                .border_color(self.colors.glass_border_strong)
                .shadow(self.colors.pill_shadows())
                .text_size(px(13.0))
                .line_height(px(18.0))
                .whitespace_nowrap()
                .child(
                    div()
                        .text_color(self.colors.text_primary)
                        .child(self.label.clone()),
                )
                .when_some(self.shortcut.clone(), |d, key| {
                    d.child(div().text_color(self.colors.text_muted).child(key))
                }),
        )
    }
}

pub(crate) fn icon_tooltip(
    label: impl Into<SharedString>,
    shortcut: Option<&'static str>,
    colors: ThemeColors,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let label = label.into();
    let shortcut = shortcut.map(SharedString::from);
    move |_window, cx| {
        let label = label.clone();
        let shortcut = shortcut.clone();
        cx.new(move |_| TooltipPill {
            label,
            shortcut,
            colors,
        })
        .into()
    }
}

struct FullTextTooltip {
    title: SharedString,
    body: SharedString,
    colors: ThemeColors,
}

impl Render for FullTextTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().pt(px(14.0)).px_1().child(
            div()
                .max_w(px(560.0))
                .flex()
                .flex_col()
                .gap_0p5()
                .px_3()
                .py_1p5()
                .rounded(px(12.0))
                .bg(self.colors.surface_bg)
                .border_1()
                .border_color(self.colors.glass_border_strong)
                .shadow(self.colors.pill_shadows())
                .child(
                    div()
                        .text_size(px(12.0))
                        .line_height(px(16.0))
                        .text_color(self.colors.text_muted)
                        .child(self.title.clone()),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .line_height(px(18.0))
                        .text_color(self.colors.text_primary)
                        .child(self.body.clone()),
                ),
        )
    }
}

pub(crate) fn full_text_tooltip(
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    colors: ThemeColors,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let title = title.into();
    let body = body.into();
    move |_window, cx| {
        let title = title.clone();
        let body = body.clone();
        cx.new(move |_| FullTextTooltip {
            title,
            body,
            colors,
        })
        .into()
    }
}
