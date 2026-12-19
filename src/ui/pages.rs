use crate::config::{
    BookmarkEntry, BookmarkStore, SessionState, WindowSession, bookmarks_path, parse_user_path,
    session_path,
};
use crate::model::{TabId, TabKind};
use crate::ui::text_input::TextInput;
use crate::ui::theme::ThemeColors;
use crate::ui::workspace::{WorkspaceView, is_browsable_dir};
use gpui::{
    AnyElement, Context, ElementId, Entity, Focusable, Hsla, MouseButton, MouseDownEvent, Pixels,
    SharedString, Stateful, Window, div, prelude::*, px,
};
use std::path::PathBuf;

fn pill_btn(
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

fn circle_btn(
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

fn input_box(input: Entity<TextInput>, width: Option<Pixels>, colors: ThemeColors) -> gpui::Div {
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

fn badge_chip(label: impl Into<SharedString>, text_color: Hsla, colors: ThemeColors) -> gpui::Div {
    div()
        .px_1p5()
        .py_0p5()
        .rounded_full()
        .bg(colors.control_bg)
        .text_xs()
        .text_color(text_color)
        .child(label.into())
}

impl WorkspaceView {
    /// 渲染内置「收藏夹书签页」(reveal://bookmarks)
    pub(crate) fn render_bookmarks_page(
        &self,
        colors: ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let store = self.services.bookmarks.read().clone();
        let groups = store.groups();
        let filter_q = self.bm_filter_input.read(cx).value().trim().to_lowercase();
        let selected_group = self
            .bm_selected_group
            .as_ref()
            .filter(|g| groups.contains(g))
            .cloned();
        let editing_id = self.bm_editing_id;
        let show_in_bar = self.bm_show_in_bar;
        let bm_file_str = bookmarks_path().display().to_string();

        let filtered: Vec<_> = store
            .items
            .iter()
            .filter(|b| {
                if let Some(g) = &selected_group
                    && &b.group != g
                {
                    return false;
                }
                if !filter_q.is_empty() {
                    let t = b.title.to_lowercase();
                    let p = b.path.to_string_lossy().to_lowercase();
                    let g = b.group.to_lowercase();
                    return t.contains(&filter_q) || p.contains(&filter_q) || g.contains(&filter_q);
                }
                true
            })
            .cloned()
            .collect();

        let total_count = store.items.len();
        let bar_count = store.items.iter().filter(|b| b.show_in_bar).count();

        let group_chip = |id: ElementId, label: String, active: bool| {
            div()
                .id(id)
                .px_2p5()
                .py_1()
                .rounded_full()
                .text_xs()
                .cursor_pointer()
                .when(active, |d| {
                    d.bg(colors.selection_gradient())
                        .text_color(colors.accent_fg)
                        .font_weight(gpui::FontWeight::MEDIUM)
                })
                .when(!active, |d| {
                    d.bg(colors.control_bg)
                        .border_1()
                        .border_color(colors.glass_border)
                        .text_color(colors.text_muted)
                        .hover(|s| {
                            s.bg(colors.control_hover_bg)
                                .text_color(colors.text_primary)
                        })
                })
                .child(label)
        };

        let mut group_chips: Vec<AnyElement> = vec![
            group_chip(
                "bm-group-all".into(),
                format!("全部 ({total_count})"),
                selected_group.is_none(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.bm_selected_group = None;
                    cx.notify();
                }),
            )
            .into_any_element(),
        ];

        for (idx, g) in groups.into_iter().enumerate() {
            let is_sel = selected_group.as_deref() == Some(g.as_str());
            let g_click = g.clone();
            group_chips.push(
                group_chip(("bm-group-chip", idx).into(), g, is_sel)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.bm_selected_group = Some(g_click.clone());
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            );
        }

        let visible_ids: Vec<u64> = filtered.iter().map(|b| b.id).collect();
        let rows: Vec<AnyElement> = filtered
            .into_iter()
            .enumerate()
            .map(|(row_idx, bm)| {
                let bm_id = bm.id;
                let prev_id = row_idx
                    .checked_sub(1)
                    .and_then(|i| visible_ids.get(i).copied());
                let next_id = visible_ids.get(row_idx + 1).copied();
                let bm_path = bm.path.clone();
                let bm_path_newtab = bm.path.clone();
                let bm_for_edit = bm.clone();
                let is_editing_row = editing_id == Some(bm_id);
                let in_bar = bm.show_in_bar;

                div()
                    .id(("bm-row", bm_id))
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .px_3()
                    .py_2()
                    .rounded(px(10.0))
                    .border_1()
                    .when(is_editing_row, |d| {
                        d.bg(colors.control_bg).border_color(colors.accent)
                    })
                    .when(!is_editing_row, |d| {
                        d.bg(gpui::transparent_black())
                            .border_color(colors.border)
                            .hover(|s| s.bg(colors.row_hover_bg))
                    })
                    .child(
                        div()
                            .id(("bm-bar-toggle", bm_id))
                            .w(px(24.0))
                            .h(px(24.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .cursor_pointer()
                            .hover(|s| s.bg(colors.control_hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_bookmark_in_bar(bm_id, cx);
                                }),
                            )
                            .child(self.render_sf_icon(
                                if in_bar { "star.fill" } else { "star" },
                                if in_bar {
                                    0xf59e0b
                                } else {
                                    colors.icon_muted_rgb
                                },
                                13.0,
                                if in_bar { "★" } else { "☆" },
                            )),
                    )
                    .child(
                        div()
                            .id(("bm-open-main", bm_id))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                    this.open_bookmark_path(
                                        bm_path.clone(),
                                        ev.modifiers.platform,
                                        window,
                                        cx,
                                    );
                                }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(colors.text_primary)
                                            .child(bm.title.clone()),
                                    )
                                    .child(badge_chip(bm.group.clone(), colors.text_muted, colors))
                                    .when(in_bar, |d| {
                                        d.child(badge_chip("书签栏", colors.accent, colors))
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(colors.text_muted)
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .child(bm.path.display().to_string()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .child(
                                pill_btn(("bm-newtab", bm_id), "新标签", colors, false)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, window, cx| {
                                            this.open_bookmark_path(
                                                bm_path_newtab.clone(),
                                                true,
                                                window,
                                                cx,
                                            );
                                        }),
                                    ),
                            )
                            .child(circle_btn(("bm-up", bm_id), "↑", colors).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(target_id) = prev_id {
                                        this.swap_bookmarks(bm_id, target_id, cx);
                                    }
                                }),
                            ))
                            .child(circle_btn(("bm-down", bm_id), "↓", colors).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(target_id) = next_id {
                                        this.swap_bookmarks(bm_id, target_id, cx);
                                    }
                                }),
                            ))
                            .child(
                                pill_btn(("bm-edit", bm_id), "编辑", colors, false).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.begin_edit_bookmark(bm_for_edit.clone(), window, cx);
                                    }),
                                ),
                            )
                            .child(
                                pill_btn(("bm-del", bm_id), "删除", colors, true).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.delete_bookmark(bm_id, cx)
                                    }),
                                ),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        div()
            .id("bookmarks-page-scroll")
            .flex_1()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(self.render_sf_icon("star.fill", 0xf59e0b, 16.0, "★"))
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .child("收藏夹书签管理"),
                                    )
                                    .child(badge_chip(
                                        format!("共 {total_count} 项 · 书签栏显示 {bar_count} 项"),
                                        colors.text_muted,
                                        colors,
                                    )),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(colors.text_muted)
                                    .child(format!("数据文件：{bm_file_str}")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .child(
                                pill_btn("bm-open-dir-btn", "定位 JSON 文件", colors, false)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.open_and_select_file(
                                                bookmarks_path(),
                                                true,
                                                window,
                                                cx,
                                            );
                                        }),
                                    ),
                            )
                            .child(
                                pill_btn("bm-reload-disk-btn", "从磁盘重载", colors, false)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.reload_bookmarks_from_disk(cx);
                                        }),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.0))
                    .bg(colors.surface_bg)
                    .border_1()
                    .border_color(if editing_id.is_some() {
                        colors.accent
                    } else {
                        colors.glass_border
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(colors.text_primary)
                                    .child(if editing_id.is_some() {
                                        "编辑书签"
                                    } else {
                                        "新建书签"
                                    }),
                            )
                            .when(editing_id.is_some(), |d| {
                                d.child(
                                    div()
                                        .id("bm-cancel-edit")
                                        .text_color(colors.text_muted)
                                        .hover(|s| s.text_color(colors.text_primary))
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, window, cx| {
                                                this.cancel_edit_bookmark(window, cx);
                                            }),
                                        )
                                        .child("取消编辑"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .child(input_box(
                                self.bm_title_input.clone(),
                                Some(px(152.0)),
                                colors,
                            ))
                            .child(input_box(self.bm_path_input.clone(), None, colors))
                            .child(input_box(
                                self.bm_group_input.clone(),
                                Some(px(136.0)),
                                colors,
                            ))
                            .child(
                                div()
                                    .id("bm-form-bar-check")
                                    .h(px(30.0))
                                    .px_2p5()
                                    .flex()
                                    .items_center()
                                    .rounded(px(8.0))
                                    .border_1()
                                    .when(show_in_bar, |d| {
                                        d.bg(colors.control_hover_bg).border_color(colors.accent)
                                    })
                                    .when(!show_in_bar, |d| {
                                        d.bg(colors.control_bg).border_color(colors.glass_border)
                                    })
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.bm_show_in_bar = !this.bm_show_in_bar;
                                            cx.notify();
                                        }),
                                    )
                                    .child(if show_in_bar {
                                        "★ 书签栏"
                                    } else {
                                        "☆ 仅书签页"
                                    }),
                            )
                            .child(
                                div()
                                    .id("bm-form-submit")
                                    .h(px(30.0))
                                    .px_3()
                                    .flex()
                                    .items_center()
                                    .rounded(px(8.0))
                                    .bg(colors.selection_gradient())
                                    .text_color(colors.accent_fg)
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.submit_bookmark_form(window, cx);
                                        }),
                                    )
                                    .child(if editing_id.is_some() {
                                        "保存修改"
                                    } else {
                                        "添加书签"
                                    }),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .flex_wrap()
                            .children(group_chips),
                    )
                    .child(
                        div()
                            .w(px(220.0))
                            .h(px(28.0))
                            .px_2p5()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .rounded_full()
                            .bg(colors.control_bg)
                            .border_1()
                            .border_color(colors.glass_border)
                            .text_xs()
                            .child(self.render_sf_icon(
                                "magnifyingglass",
                                colors.icon_muted_rgb,
                                11.0,
                                "?",
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .h_full()
                                    .overflow_hidden()
                                    .child(self.bm_filter_input.clone()),
                            ),
                    ),
            )
            .child(if rows.is_empty() {
                div()
                    .py_8()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(colors.text_muted)
                    .child("暂无匹配的收藏夹书签，可在上方新建或在地址栏点击 ☆ 收藏当前文件夹")
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .children(rows)
                    .into_any_element()
            })
            .into_any_element()
    }

    /// 渲染内置「会话记录管理页」(reveal://sessions) —— 对 session.json 中已打开文件夹执行增、删、改与磁盘热同步
    pub(crate) fn render_sessions_page(
        &self,
        colors: ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ses_file_str = session_path().display().to_string();
        let active_id = self.tab_bar.active_id;
        let editing_tab_id = self.session_editing_tab_id;
        let add_pinned = self.session_add_pinned;
        let total_tabs = self.tab_bar.tabs.len();
        let pinned_tabs = self.tab_bar.pinned_count();

        let rows: Vec<AnyElement> = self
            .tab_bar
            .tabs
            .iter()
            .enumerate()
            .map(|(idx, tab)| {
                let id = tab.id;
                let is_pinned = tab.pinned;
                let is_active = id == active_id;
                let is_dir = tab.is_directory_tab();
                let is_editing = editing_tab_id == Some(id);
                let title = tab.title();
                let addr = tab.address_display();
                let current_addr_for_edit = addr.clone();

                div()
                    .id(("ses-row", id))
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .px_3()
                    .py_2()
                    .rounded(px(10.0))
                    .border_1()
                    .when(is_editing, |d| {
                        d.bg(colors.control_bg).border_color(colors.accent)
                    })
                    .when(!is_editing, |d| {
                        d.bg(gpui::transparent_black())
                            .border_color(colors.border)
                            .hover(|s| s.bg(colors.row_hover_bg))
                    })
                    .child(
                        div()
                            .w(px(22.0))
                            .text_xs()
                            .text_color(colors.text_muted)
                            .child(format!("#{}", idx + 1)),
                    )
                    .child(
                        div()
                            .id(("ses-pin", id))
                            .w(px(24.0))
                            .h(px(24.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .cursor_pointer()
                            .hover(|s| s.bg(colors.control_hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| this.toggle_pin_tab(id, cx)),
                            )
                            .child(self.render_sf_icon(
                                if is_pinned { "pin.fill" } else { "pin" },
                                if is_pinned {
                                    colors.accent_rgb
                                } else {
                                    colors.icon_muted_rgb
                                },
                                12.0,
                                if is_pinned { "📌" } else { "📍" },
                            )),
                    )
                    .child(if is_editing {
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .child(
                                input_box(self.session_edit_input.clone(), None, colors)
                                    .bg(colors.surface_bg)
                                    .border_color(colors.accent),
                            )
                            .child(
                                div()
                                    .id(("ses-edit-save", id))
                                    .px_2p5()
                                    .py_1()
                                    .rounded_full()
                                    .bg(colors.selection_gradient())
                                    .text_color(colors.accent_fg)
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.commit_session_path_edit(window, cx);
                                        }),
                                    )
                                    .child("保存"),
                            )
                            .child(
                                pill_btn(("ses-edit-cancel", id), "取消", colors, false)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.session_editing_tab_id = None;
                                            window.focus(&this.focus_handle, cx);
                                            cx.notify();
                                        }),
                                    ),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(colors.text_primary)
                                            .child(title),
                                    )
                                    .when(is_pinned, |d| {
                                        d.child(badge_chip("已固定", colors.accent, colors))
                                    })
                                    .when(is_active, |d| {
                                        d.child(badge_chip("当前页", colors.text_muted, colors))
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(colors.text_muted)
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .child(SharedString::from(addr)),
                            )
                            .into_any_element()
                    })
                    .when(!is_editing, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_xs()
                                .child(
                                    pill_btn(("ses-goto", id), "前往", colors, false)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, window, cx| {
                                                this.switch_to_tab(id, window, cx);
                                            }),
                                        ),
                                )
                                .when(is_dir, |row| {
                                    row.child(
                                        pill_btn(("ses-edit", id), "改路径", colors, false)
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, window, cx| {
                                                    cx.stop_propagation();
                                                    this.begin_edit_session_tab(
                                                        id,
                                                        current_addr_for_edit.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                            ),
                                    )
                                })
                                .child(circle_btn(("ses-up", id), "↑", colors).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        if this.tab_bar.move_tab_by_offset(id, -1) {
                                            this.save_session_or_toast(cx);
                                            cx.notify();
                                        }
                                    }),
                                ))
                                .child(circle_btn(("ses-down", id), "↓", colors).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        if this.tab_bar.move_tab_by_offset(id, 1) {
                                            this.save_session_or_toast(cx);
                                            cx.notify();
                                        }
                                    }),
                                ))
                                .child(
                                    div()
                                        .id(("ses-del", id))
                                        .px_2()
                                        .py_1()
                                        .rounded_full()
                                        .bg(colors.control_bg)
                                        .border_1()
                                        .border_color(colors.glass_border)
                                        .when(is_pinned, |b| {
                                            b.opacity(0.45).text_color(colors.text_muted)
                                        })
                                        .when(!is_pinned, |b| {
                                            b.text_color(colors.danger)
                                                .hover(|s| s.bg(colors.control_hover_bg))
                                                .cursor_pointer()
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, window, cx| {
                                                this.remove_session_tab(id, window, cx);
                                            }),
                                        )
                                        .child(if is_pinned { "已固定" } else { "删除" }),
                                ),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        div()
            .id("sessions-page-scroll")
            .flex_1()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(self.render_sf_icon(
                                        "clock.arrow.circlepath",
                                        colors.accent_rgb,
                                        16.0,
                                        "↺",
                                    ))
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .child("已打开文件夹会话记录"),
                                    )
                                    .child(badge_chip(
                                        format!(
                                            "{total_tabs} 个标签 · {pinned_tabs} 个固定 · 防断电 fsync + .bak"
                                        ),
                                        colors.text_muted,
                                        colors,
                                    )),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(colors.text_muted)
                                    .child(format!(
                                        "持久化文件（支持增删改与外部编辑）：{ses_file_str}"
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .child(
                                pill_btn("ses-open-json-dir", "定位 session.json", colors, false)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.open_and_select_file(
                                                session_path(),
                                                true,
                                                window,
                                                cx,
                                            );
                                        }),
                                    ),
                            )
                            .child(
                                pill_btn("ses-reload-disk", "从磁盘重载 JSON", colors, false)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.reload_session_from_disk(window, cx);
                                        }),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.0))
                    .bg(colors.surface_bg)
                    .border_1()
                    .border_color(colors.glass_border)
                    .text_xs()
                    .child(input_box(self.session_add_input.clone(), None, colors))
                    .child(
                        div()
                            .id("ses-add-pin-toggle")
                            .h(px(30.0))
                            .px_2p5()
                            .flex()
                            .items_center()
                            .rounded(px(8.0))
                            .border_1()
                            .when(add_pinned, |d| {
                                d.bg(colors.control_hover_bg).border_color(colors.accent)
                            })
                            .when(!add_pinned, |d| {
                                d.bg(colors.control_bg).border_color(colors.glass_border)
                            })
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.session_add_pinned = !this.session_add_pinned;
                                    cx.notify();
                                }),
                            )
                            .child(if add_pinned { "📌 同时固定" } else { "普通标签" }),
                    )
                    .child(
                        div()
                            .id("ses-add-submit")
                            .h(px(30.0))
                            .px_3()
                            .flex()
                            .items_center()
                            .rounded(px(8.0))
                            .bg(colors.selection_gradient())
                            .text_color(colors.accent_fg)
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.submit_add_session_tab(window, cx);
                                }),
                            )
                            .child("新增并打开"),
                    ),
            )
            .child(div().flex().flex_col().gap_1p5().children(rows))
            .into_any_element()
    }

    // ---- 书签与会话 CRUD 动作 ----

    pub(crate) fn open_bookmark_path(
        &mut self,
        path: PathBuf,
        in_new_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if is_browsable_dir(&path) {
            self.navigate_to(path, in_new_tab, cx);
            window.focus(&self.focus_handle, cx);
        } else if path.exists() {
            self.open_and_select_file(path, in_new_tab, window, cx);
        } else {
            self.show_toast(format!("书签路径不存在: {}", path.display()), true, cx);
        }
    }

    pub(crate) fn toggle_bookmark_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let (added, save_res) = {
            let mut store = self.services.bookmarks.write();
            let added = store.toggle_path(path.clone());
            let res = store.save();
            (added, res)
        };
        if let Err(err) = save_res {
            self.show_toast(format!("保存 bookmarks.json 失败: {err}"), true, cx);
        } else if added {
            self.show_toast(format!("已加入收藏夹: {}", path.display()), false, cx);
        } else {
            self.show_toast(format!("已从收藏夹移除: {}", path.display()), false, cx);
        }
    }

    pub(crate) fn toggle_bookmark_in_bar(&mut self, id: u64, cx: &mut Context<Self>) {
        let save_res = {
            let mut store = self.services.bookmarks.write();
            if let Some(item) = store.items.iter_mut().find(|b| b.id == id) {
                item.show_in_bar = !item.show_in_bar;
                Some(store.save())
            } else {
                None
            }
        };
        match save_res {
            Some(Ok(())) => cx.notify(),
            Some(Err(err)) => {
                self.show_toast(format!("保存 bookmarks.json 失败: {err}"), true, cx);
            }
            None => {}
        }
    }

    pub(crate) fn begin_edit_bookmark(
        &mut self,
        bm: BookmarkEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bm_editing_id = Some(bm.id);
        self.bm_show_in_bar = bm.show_in_bar;
        self.bm_title_input
            .update(cx, |i, cx| i.set_value(bm.title, cx));
        self.bm_path_input
            .update(cx, |i, cx| i.set_value(bm.path.display().to_string(), cx));
        self.bm_group_input
            .update(cx, |i, cx| i.set_value(bm.group, cx));
        let handle = self.bm_title_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub(crate) fn cancel_edit_bookmark(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bm_editing_id = None;
        self.bm_show_in_bar = true;
        self.bm_title_input.update(cx, |i, cx| i.set_value("", cx));
        self.bm_path_input.update(cx, |i, cx| i.set_value("", cx));
        self.bm_group_input.update(cx, |i, cx| i.set_value("", cx));
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn sync_selected_bookmark_group(&mut self) {
        if let Some(sel) = &self.bm_selected_group {
            let exists = self.services.bookmarks.read().groups().contains(sel);
            if !exists {
                self.bm_selected_group = None;
            }
        }
    }

    pub(crate) fn submit_bookmark_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.bm_title_input.read(cx).value().trim().to_string();
        let raw_path = self.bm_path_input.read(cx).value().trim().to_string();
        let group = self.bm_group_input.read(cx).value().trim().to_string();
        let path = parse_user_path(&raw_path);

        if raw_path.is_empty() || !path.is_absolute() {
            self.show_toast("请输入以 / 或 ~ 开头的绝对路径", true, cx);
            return;
        }
        if !path.exists() {
            self.show_toast(format!("目标路径不存在: {}", path.display()), true, cx);
            return;
        }

        let show_in_bar = self.bm_show_in_bar;
        let outcome = {
            let mut store = self.services.bookmarks.write();
            if let Some(edit_id) = self.bm_editing_id {
                if !store.update(edit_id, title, path, group, show_in_bar) {
                    None
                } else {
                    Some(("已更新书签并保存", store.save()))
                }
            } else {
                store.add(title, path, group, show_in_bar);
                Some(("已添加书签并保存", store.save()))
            }
        };
        let Some((msg, save_res)) = outcome else {
            // 保留表单当前输入内容并退出编辑态，用户可直接点「添加书签」重新保存
            self.bm_editing_id = None;
            self.show_toast("目标书签已不存在，可直接点击「添加书签」重新保存", true, cx);
            return;
        };
        self.sync_selected_bookmark_group();
        self.cancel_edit_bookmark(window, cx);
        match save_res {
            Ok(()) => self.show_toast(msg, false, cx),
            Err(err) => self.show_toast(format!("保存 bookmarks.json 失败: {err}"), true, cx),
        }
    }

    pub(crate) fn delete_bookmark(&mut self, id: u64, cx: &mut Context<Self>) {
        let (removed, save_res) = {
            let mut store = self.services.bookmarks.write();
            let ok = store.remove(id);
            let res = if ok { store.save() } else { Ok(()) };
            (ok, res)
        };
        if self.bm_editing_id == Some(id) {
            self.bm_editing_id = None;
        }
        self.sync_selected_bookmark_group();
        if removed {
            match save_res {
                Ok(()) => self.show_toast("已删除书签", false, cx),
                Err(err) => self.show_toast(format!("保存 bookmarks.json 失败: {err}"), true, cx),
            }
        }
    }

    pub(crate) fn swap_bookmarks(&mut self, a: u64, b: u64, cx: &mut Context<Self>) {
        let save_res = {
            let mut store = self.services.bookmarks.write();
            if store.swap_by_id(a, b) {
                Some(store.save())
            } else {
                None
            }
        };
        match save_res {
            Some(Ok(())) => cx.notify(),
            Some(Err(err)) => {
                self.show_toast(format!("保存 bookmarks.json 失败: {err}"), true, cx);
            }
            None => {}
        }
    }

    pub(crate) fn reload_bookmarks_from_disk(&mut self, cx: &mut Context<Self>) {
        match BookmarkStore::load_strict() {
            Ok(fresh) => {
                *self.services.bookmarks.write() = fresh;
                self.sync_selected_bookmark_group();
                self.show_toast("已从磁盘重新加载 bookmarks.json", false, cx);
            }
            Err(err) => {
                self.show_toast(
                    format!("解析 bookmarks.json 失败（未覆盖磁盘）: {err}"),
                    true,
                    cx,
                );
            }
        }
    }

    pub(crate) fn submit_add_session_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.session_add_input.read(cx).value().trim().to_string();
        let path = parse_user_path(&raw);
        if raw.is_empty() || !path.is_absolute() {
            self.show_toast("请输入以 / 或 ~ 开头的绝对路径", true, cx);
            return;
        }
        if !is_browsable_dir(&path) {
            self.show_toast(format!("文件夹不存在: {}", path.display()), true, cx);
            return;
        }
        let vm = self.tab_bar.active().view_mode;
        let new_id = self.tab_bar.open_directory_tab(path, vm, false);
        if self.session_add_pinned {
            self.tab_bar.toggle_pin(new_id);
        }
        self.session_add_input
            .update(cx, |i, cx| i.set_value("", cx));
        self.sync_watched_dirs();
        window.focus(&self.focus_handle, cx);
        match self.save_session() {
            Ok(()) => self.show_toast("已新增会话文件夹记录并落盘 session.json", false, cx),
            Err(err) => self.show_toast(format!("写入 session.json 失败: {err}"), true, cx),
        }
    }

    pub(crate) fn begin_edit_session_tab(
        &mut self,
        id: TabId,
        current_addr: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.session_editing_tab_id = Some(id);
        self.session_edit_input.update(cx, |i, cx| {
            i.set_value(current_addr, cx);
            i.select_all_text(cx);
        });
        let handle = self.session_edit_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub(crate) fn commit_session_path_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.session_editing_tab_id else {
            return;
        };
        let raw = self.session_edit_input.read(cx).value().trim().to_string();
        let path = parse_user_path(&raw);
        if raw.is_empty() || !path.is_absolute() {
            self.show_toast("请输入以 / 或 ~ 开头的绝对路径", true, cx);
            return;
        }
        if !is_browsable_dir(&path) {
            self.show_toast(format!("目录不存在: {}", path.display()), true, cx);
            return;
        }
        if self.tab_bar.update_tab_path(id, path) {
            self.session_editing_tab_id = None;
            if self.tab_bar.active_id == id {
                self.reload_active_tab(cx);
            }
            self.sync_watched_dirs();
            window.focus(&self.focus_handle, cx);
            match self.save_session() {
                Ok(()) => self.show_toast("已更新会话路径并同步 session.json", false, cx),
                Err(err) => self.show_toast(format!("写入 session.json 失败: {err}"), true, cx),
            }
        }
    }

    pub(crate) fn remove_session_tab(
        &mut self,
        id: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_tab_by_id(
            id,
            true,
            Some("已删除会话记录并更新 session.json"),
            window,
            cx,
        );
    }

    pub(crate) fn reload_session_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let disk = match SessionState::load_strict() {
            Ok(s) => s,
            Err(err) => {
                self.show_toast(
                    format!("解析 session.json 失败（未覆盖磁盘）: {err}"),
                    true,
                    cx,
                );
                return;
            }
        };

        // 按本窗口在已排序会话表中的序号定位对应窗口，避免多窗口互相覆写
        let win_idx = self.session_window_index();
        let Some(win_session) = disk.windows.get(win_idx).cloned() else {
            self.show_toast(
                format!(
                    "session.json 中不存在第 {} 个窗口记录（共 {} 个窗口）",
                    win_idx + 1,
                    disk.windows.len()
                ),
                true,
                cx,
            );
            return;
        };

        let active_idx = win_session.active_index;
        match crate::model::TabBarModel::from_restored(win_session.into_tab_states(), active_idx) {
            Some(new_bar) => {
                self.tab_bar = new_bar;
                self.session_editing_tab_id = None;
                self.reload_active_tab(cx);
                self.sync_watched_dirs();
                // 仅更新内存会话映射，绝不立刻回写覆盖用户刚手工编辑的磁盘文件
                let snapshot =
                    WindowSession::from_tabs(&self.tab_bar.tabs, self.tab_bar.active_index());
                self.services
                    .window_sessions
                    .write()
                    .insert(self.window_id, snapshot);
                window.focus(&self.focus_handle, cx);
                self.show_toast("已从磁盘 session.json 热重载当前窗口标签页", false, cx);
            }
            None => {
                self.show_toast(
                    "session.json 中当前窗口没有有效的绝对路径标签记录",
                    true,
                    cx,
                );
            }
        }
    }

    /// 导航到指定文件所在的父目录并高亮选中该文件（用于地址栏输入文件路径 / 定位 JSON 文件）
    pub(crate) fn open_and_select_file(
        &mut self,
        file_path: PathBuf,
        in_new_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(parent) = file_path.parent().map(PathBuf::from) else {
            return;
        };
        if !is_browsable_dir(&parent) {
            return;
        }
        self.pending_select_path = Some(file_path);
        if in_new_tab {
            let vm = self.tab_bar.active().view_mode;
            self.tab_bar.open_directory_tab(parent, vm, true);
        } else if self.search_results.is_none()
            && matches!(&self.tab_bar.active().kind, TabKind::Directory(cur) if *cur == parent)
        {
            self.apply_pending_select();
            self.sync_address_bar(cx);
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        } else {
            self.tab_bar.active_mut().navigate(parent);
        }
        self.reload_active_tab(cx);
        self.sync_watched_dirs();
        self.save_session_or_toast(cx);
        window.focus(&self.focus_handle, cx);
    }
}
