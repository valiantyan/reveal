use crate::config::{BookmarkStore, SessionState, bookmarks_path, parse_user_path, session_path};
use crate::model::{TabId, TabKind};
use crate::ui::theme::ThemeColors;
use crate::ui::workspace::{WorkspaceView, is_browsable_dir};
use gpui::{
    AnyElement, Context, Focusable, MouseButton, MouseDownEvent, SharedString, Window, div,
    prelude::*, px,
};
use std::path::PathBuf;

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
        let selected_group = self.bm_selected_group.clone();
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

        let mut group_chips: Vec<AnyElement> = Vec::new();
        let all_active = selected_group.is_none();
        group_chips.push(
            div()
                .id("bm-group-all")
                .px_2p5()
                .py_1()
                .rounded_full()
                .text_xs()
                .cursor_pointer()
                .when(all_active, |d| {
                    d.bg(colors.selection_gradient())
                        .text_color(colors.accent_fg)
                        .font_weight(gpui::FontWeight::MEDIUM)
                })
                .when(!all_active, |d| {
                    d.bg(colors.control_bg)
                        .border_1()
                        .border_color(colors.glass_border)
                        .text_color(colors.text_muted)
                        .hover(|s| s.bg(colors.control_hover_bg).text_color(colors.text_primary))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.bm_selected_group = None;
                        cx.notify();
                    }),
                )
                .child(format!("全部 ({total_count})"))
                .into_any_element(),
        );

        for (idx, g) in groups.into_iter().enumerate() {
            let is_sel = selected_group.as_deref() == Some(g.as_str());
            let g_click = g.clone();
            group_chips.push(
                div()
                    .id(("bm-group-chip", idx))
                    .px_2p5()
                    .py_1()
                    .rounded_full()
                    .text_xs()
                    .cursor_pointer()
                    .when(is_sel, |d| {
                        d.bg(colors.selection_gradient())
                            .text_color(colors.accent_fg)
                            .font_weight(gpui::FontWeight::MEDIUM)
                    })
                    .when(!is_sel, |d| {
                        d.bg(colors.control_bg)
                            .border_1()
                            .border_color(colors.glass_border)
                            .text_color(colors.text_muted)
                            .hover(|s| s.bg(colors.control_hover_bg).text_color(colors.text_primary))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.bm_selected_group = Some(g_click.clone());
                            cx.notify();
                        }),
                    )
                    .child(g)
                    .into_any_element(),
            );
        }

        let rows: Vec<AnyElement> = filtered
            .into_iter()
            .map(|bm| {
                let bm_id = bm.id;
                let bm_path = bm.path.clone();
                let bm_path_newtab = bm.path.clone();
                let bm_for_edit = bm.clone();
                let is_editing_row = editing_id == Some(bm_id);
                let in_bar = bm.show_in_bar;
                let path_exists = bm.path.exists();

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
                        // 点击星标切换是否在顶部书签栏显示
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
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    this.open_bookmark_path(
                                        bm_path.clone(),
                                        ev.modifiers.platform,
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
                                    .child(
                                        div()
                                            .px_2()
                                            .py_0p5()
                                            .rounded_full()
                                            .bg(colors.control_bg)
                                            .border_1()
                                            .border_color(colors.glass_border)
                                            .text_xs()
                                            .text_color(colors.text_muted)
                                            .child(bm.group.clone()),
                                    )
                                    .when(in_bar, |d| {
                                        d.child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded_full()
                                                .bg(colors.control_bg)
                                                .text_xs()
                                                .text_color(colors.accent)
                                                .child("书签栏"),
                                        )
                                    })
                                    .when(!path_exists, |d| {
                                        d.child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded_full()
                                                .text_xs()
                                                .text_color(colors.danger)
                                                .child("路径不可访问"),
                                        )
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
                                div()
                                    .id(("bm-newtab", bm_id))
                                    .px_2()
                                    .py_1()
                                    .rounded_full()
                                    .bg(colors.control_bg)
                                    .border_1()
                                    .border_color(colors.glass_border)
                                    .hover(|s| s.bg(colors.control_hover_bg))
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.open_bookmark_path(bm_path_newtab.clone(), true, cx);
                                        }),
                                    )
                                    .child("新标签"),
                            )
                            .child(
                                div()
                                    .id(("bm-up", bm_id))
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
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.move_bookmark(bm_id, -1, cx);
                                        }),
                                    )
                                    .child("↑"),
                            )
                            .child(
                                div()
                                    .id(("bm-down", bm_id))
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
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.move_bookmark(bm_id, 1, cx);
                                        }),
                                    )
                                    .child("↓"),
                            )
                            .child(
                                div()
                                    .id(("bm-edit", bm_id))
                                    .px_2()
                                    .py_1()
                                    .rounded_full()
                                    .bg(colors.control_bg)
                                    .border_1()
                                    .border_color(colors.glass_border)
                                    .hover(|s| s.bg(colors.control_hover_bg))
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, window, cx| {
                                            this.begin_edit_bookmark(
                                                bm_for_edit.clone(),
                                                window,
                                                cx,
                                            );
                                        }),
                                    )
                                    .child("编辑"),
                            )
                            .child(
                                div()
                                    .id(("bm-del", bm_id))
                                    .px_2()
                                    .py_1()
                                    .rounded_full()
                                    .bg(colors.control_bg)
                                    .border_1()
                                    .border_color(colors.glass_border)
                                    .text_color(colors.danger)
                                    .hover(|s| s.bg(colors.control_hover_bg))
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.delete_bookmark(bm_id, cx);
                                        }),
                                    )
                                    .child("删除"),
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
                // 顶部标题与文件操作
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
                                    .child(
                                        div()
                                            .px_2()
                                            .py_0p5()
                                            .rounded_full()
                                            .bg(colors.control_bg)
                                            .border_1()
                                            .border_color(colors.glass_border)
                                            .text_xs()
                                            .text_color(colors.text_muted)
                                            .child(format!(
                                                "共 {total_count} 项 · 书签栏显示 {bar_count} 项"
                                            )),
                                    ),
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
                                div()
                                    .id("bm-open-dir-btn")
                                    .px_2p5()
                                    .py_1()
                                    .rounded_full()
                                    .bg(colors.control_bg)
                                    .border_1()
                                    .border_color(colors.glass_border)
                                    .hover(|s| s.bg(colors.control_hover_bg))
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            let p = bookmarks_path();
                                            this.open_and_select_file(p, true, cx);
                                        }),
                                    )
                                    .child("定位 JSON 文件"),
                            )
                            .child(
                                div()
                                    .id("bm-reload-disk-btn")
                                    .px_2p5()
                                    .py_1()
                                    .rounded_full()
                                    .bg(colors.control_bg)
                                    .border_1()
                                    .border_color(colors.glass_border)
                                    .hover(|s| s.bg(colors.control_hover_bg))
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            let fresh = BookmarkStore::load();
                                            *this.services.bookmarks.write() = fresh;
                                            this.show_toast("已从磁盘重新加载 bookmarks.json", false, cx);
                                        }),
                                    )
                                    .child("从磁盘重载"),
                            ),
                    ),
            )
            .child(
                // 新建 / 编辑书签表单卡片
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
                            .child(
                                div()
                                    .w(px(152.0))
                                    .h(px(30.0))
                                    .px_2p5()
                                    .flex()
                                    .items_center()
                                    .rounded(px(8.0))
                                    .bg(colors.control_bg)
                                    .border_1()
                                    .border_color(colors.glass_border)
                                    .child(self.bm_title_input.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .h(px(30.0))
                                    .px_2p5()
                                    .flex()
                                    .items_center()
                                    .rounded(px(8.0))
                                    .bg(colors.control_bg)
                                    .border_1()
                                    .border_color(colors.glass_border)
                                    .child(self.bm_path_input.clone()),
                            )
                            .child(
                                div()
                                    .w(px(136.0))
                                    .h(px(30.0))
                                    .px_2p5()
                                    .flex()
                                    .items_center()
                                    .rounded(px(8.0))
                                    .bg(colors.control_bg)
                                    .border_1()
                                    .border_color(colors.glass_border)
                                    .child(self.bm_group_input.clone()),
                            )
                            .child(
                                div()
                                    .id("bm-form-bar-check")
                                    .h(px(30.0))
                                    .px_2p5()
                                    .flex()
                                    .items_center()
                                    .gap_1()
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
                                    .child(if show_in_bar { "★ 书签栏" } else { "☆ 仅书签页" }),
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
                // 分组筛选 + 关键词搜索栏
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().flex().items_center().gap_1p5().flex_wrap().children(group_chips))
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
                            .child(div().flex_1().h_full().overflow_hidden().child(self.bm_filter_input.clone())),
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
                div().flex().flex_col().gap_1p5().children(rows).into_any_element()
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
                let path_ok = !is_dir || tab.current_dir().exists();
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
                                cx.listener(move |this, _, _, cx| {
                                    this.toggle_pin_tab(id, cx);
                                }),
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
                                div()
                                    .flex_1()
                                    .h(px(28.0))
                                    .px_2p5()
                                    .flex()
                                    .items_center()
                                    .rounded(px(8.0))
                                    .bg(colors.surface_bg)
                                    .border_1()
                                    .border_color(colors.accent)
                                    .child(self.session_edit_input.clone()),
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
                                div()
                                    .id(("ses-edit-cancel", id))
                                    .px_2p5()
                                    .py_1()
                                    .rounded_full()
                                    .bg(colors.control_bg)
                                    .border_1()
                                    .border_color(colors.glass_border)
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.session_editing_tab_id = None;
                                            window.focus(&this.focus_handle, cx);
                                            cx.notify();
                                        }),
                                    )
                                    .child("取消"),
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
                                        d.child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded_full()
                                                .bg(colors.control_bg)
                                                .text_xs()
                                                .text_color(colors.accent)
                                                .child("已固定"),
                                        )
                                    })
                                    .when(is_active, |d| {
                                        d.child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded_full()
                                                .bg(colors.control_bg)
                                                .text_xs()
                                                .text_color(colors.text_muted)
                                                .child("当前页"),
                                        )
                                    })
                                    .when(!path_ok, |d| {
                                        d.child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded_full()
                                                .text_xs()
                                                .text_color(colors.danger)
                                                .child("路径不可访问"),
                                        )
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
                                    div()
                                        .id(("ses-goto", id))
                                        .px_2()
                                        .py_1()
                                        .rounded_full()
                                        .bg(colors.control_bg)
                                        .border_1()
                                        .border_color(colors.glass_border)
                                        .hover(|s| s.bg(colors.control_hover_bg))
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.switch_to_tab(id, cx);
                                            }),
                                        )
                                        .child("前往"),
                                )
                                .when(is_dir, |row| {
                                    row.child(
                                        div()
                                            .id(("ses-edit", id))
                                            .px_2()
                                            .py_1()
                                            .rounded_full()
                                            .bg(colors.control_bg)
                                            .border_1()
                                            .border_color(colors.glass_border)
                                            .hover(|s| s.bg(colors.control_hover_bg))
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, window, cx| {
                                                    this.begin_edit_session_tab(
                                                        id,
                                                        current_addr_for_edit.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .child("改路径"),
                                    )
                                })
                                .child(
                                    div()
                                        .id(("ses-up", id))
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
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                if this.tab_bar.move_tab_by_offset(id, -1) {
                                                    this.save_session();
                                                    cx.notify();
                                                }
                                            }),
                                        )
                                        .child("↑"),
                                )
                                .child(
                                    div()
                                        .id(("ses-down", id))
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
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                if this.tab_bar.move_tab_by_offset(id, 1) {
                                                    this.save_session();
                                                    cx.notify();
                                                }
                                            }),
                                        )
                                        .child("↓"),
                                )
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
                                            cx.listener(move |this, _, _, cx| {
                                                this.remove_session_tab(id, cx);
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
                                    .child(
                                        div()
                                            .px_2()
                                            .py_0p5()
                                            .rounded_full()
                                            .bg(colors.control_bg)
                                            .border_1()
                                            .border_color(colors.glass_border)
                                            .text_xs()
                                            .text_color(colors.text_muted)
                                            .child(format!(
                                                "{total_tabs} 个标签 · {pinned_tabs} 个固定 · 防断电 fsync + .bak"
                                            )),
                                    ),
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
                                div()
                                    .id("ses-open-json-dir")
                                    .px_2p5()
                                    .py_1()
                                    .rounded_full()
                                    .bg(colors.control_bg)
                                    .border_1()
                                    .border_color(colors.glass_border)
                                    .hover(|s| s.bg(colors.control_hover_bg))
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.open_and_select_file(session_path(), true, cx);
                                        }),
                                    )
                                    .child("定位 session.json"),
                            )
                            .child(
                                div()
                                    .id("ses-reload-disk")
                                    .px_2p5()
                                    .py_1()
                                    .rounded_full()
                                    .bg(colors.control_bg)
                                    .border_1()
                                    .border_color(colors.glass_border)
                                    .hover(|s| s.bg(colors.control_hover_bg))
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.reload_session_from_disk(cx);
                                        }),
                                    )
                                    .child("从磁盘重载 JSON"),
                            ),
                    ),
            )
            .child(
                // 新增已打开文件夹记录表单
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
                    .child(
                        div()
                            .flex_1()
                            .h(px(30.0))
                            .px_2p5()
                            .flex()
                            .items_center()
                            .rounded(px(8.0))
                            .bg(colors.control_bg)
                            .border_1()
                            .border_color(colors.glass_border)
                            .child(self.session_add_input.clone()),
                    )
                    .child(
                        div()
                            .id("ses-add-pin-toggle")
                            .h(px(30.0))
                            .px_2p5()
                            .flex()
                            .items_center()
                            .gap_1()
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
        cx: &mut Context<Self>,
    ) {
        if is_browsable_dir(&path) {
            self.navigate_to(path, in_new_tab, cx);
        } else if path.exists() {
            self.open_and_select_file(path, in_new_tab, cx);
        } else {
            self.show_toast(format!("书签路径不存在: {}", path.display()), true, cx);
        }
    }

    pub(crate) fn toggle_bookmark_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let added = {
            let mut store = self.services.bookmarks.write();
            let added = store.toggle_path(path.clone());
            let _ = store.save();
            added
        };
        if added {
            self.show_toast(format!("已加入收藏夹: {}", path.display()), false, cx);
        } else {
            self.show_toast(format!("已从收藏夹移除: {}", path.display()), false, cx);
        }
    }

    pub(crate) fn toggle_bookmark_in_bar(&mut self, id: u64, cx: &mut Context<Self>) {
        let changed = {
            let mut store = self.services.bookmarks.write();
            if let Some(item) = store.items.iter_mut().find(|b| b.id == id) {
                item.show_in_bar = !item.show_in_bar;
                let _ = store.save();
                true
            } else {
                false
            }
        };
        if changed {
            cx.notify();
        }
    }

    pub(crate) fn begin_edit_bookmark(
        &mut self,
        bm: crate::config::BookmarkEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bm_editing_id = Some(bm.id);
        self.bm_show_in_bar = bm.show_in_bar;
        self.bm_title_input.update(cx, |i, cx| i.set_value(bm.title, cx));
        self.bm_path_input
            .update(cx, |i, cx| i.set_value(bm.path.display().to_string(), cx));
        self.bm_group_input.update(cx, |i, cx| i.set_value(bm.group, cx));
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

    pub(crate) fn submit_bookmark_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.bm_title_input.read(cx).value().trim().to_string();
        let raw_path = self.bm_path_input.read(cx).value().trim().to_string();
        let group = self.bm_group_input.read(cx).value().trim().to_string();
        let path = parse_user_path(&raw_path);

        if raw_path.is_empty() || path.as_os_str().is_empty() {
            self.show_toast("请填写书签目标路径", true, cx);
            return;
        }
        if !path.exists() {
            self.show_toast(format!("目标路径不存在: {}", path.display()), true, cx);
            return;
        }

        let show_in_bar = self.bm_show_in_bar;
        let msg = {
            let mut store = self.services.bookmarks.write();
            let msg = if let Some(edit_id) = self.bm_editing_id {
                store.update(edit_id, title, path, group, show_in_bar);
                "已更新书签并保存"
            } else {
                store.add(title, path, group, show_in_bar);
                "已添加书签并保存"
            };
            let _ = store.save();
            msg
        };
        self.cancel_edit_bookmark(window, cx);
        self.show_toast(msg, false, cx);
    }

    pub(crate) fn delete_bookmark(&mut self, id: u64, cx: &mut Context<Self>) {
        let removed = {
            let mut store = self.services.bookmarks.write();
            let ok = store.remove(id);
            if ok {
                let _ = store.save();
            }
            ok
        };
        if self.bm_editing_id == Some(id) {
            self.bm_editing_id = None;
        }
        if removed {
            self.show_toast("已删除书签", false, cx);
        }
    }

    pub(crate) fn move_bookmark(&mut self, id: u64, delta: isize, cx: &mut Context<Self>) {
        let moved = {
            let mut store = self.services.bookmarks.write();
            let ok = store.move_by_offset(id, delta);
            if ok {
                let _ = store.save();
            }
            ok
        };
        if moved {
            cx.notify();
        }
    }

    pub(crate) fn submit_add_session_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.session_add_input.read(cx).value().trim().to_string();
        let path = parse_user_path(&raw);
        if raw.is_empty() || !is_browsable_dir(&path) {
            self.show_toast(format!("文件夹不存在: {}", path.display()), true, cx);
            return;
        }
        let vm = self.tab_bar.active().view_mode;
        let new_id = self.tab_bar.open_directory_tab(path, vm, false);
        if self.session_add_pinned {
            self.tab_bar.toggle_pin(new_id);
        }
        self.session_add_input.update(cx, |i, cx| i.set_value("", cx));
        self.sync_watched_dirs();
        self.save_session();
        window.focus(&self.focus_handle, cx);
        self.show_toast("已新增会话文件夹记录并落盘 session.json", false, cx);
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
        if raw.is_empty() || !is_browsable_dir(&path) {
            self.show_toast(format!("目录不存在: {}", path.display()), true, cx);
            return;
        }
        if self.tab_bar.update_tab_path(id, path) {
            self.session_editing_tab_id = None;
            if self.tab_bar.active_id == id {
                self.reload_active_tab(cx);
            }
            self.sync_watched_dirs();
            self.save_session();
            window.focus(&self.focus_handle, cx);
            self.show_toast("已更新会话路径并同步 session.json", false, cx);
        }
    }

    pub(crate) fn remove_session_tab(&mut self, id: TabId, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab_bar.tabs.iter().find(|t| t.id == id)
            && tab.pinned
        {
            self.show_toast("固定标签页受保护，请先点击图钉取消固定后再删除", false, cx);
            return;
        }
        let prev_active = self.tab_bar.active_id;
        if self.tab_bar.close_tab(id, false) {
            if self.session_editing_tab_id == Some(id) {
                self.session_editing_tab_id = None;
            }
            if self.tab_bar.active_id != prev_active {
                self.reload_active_tab(cx);
            } else {
                cx.notify();
            }
            self.sync_watched_dirs();
            self.save_session();
            self.show_toast("已删除会话记录并更新 session.json", false, cx);
        } else {
            self.show_toast("至少保留一个标签页", false, cx);
        }
    }

    pub(crate) fn reload_session_from_disk(&mut self, cx: &mut Context<Self>) {
        let disk = SessionState::load();
        let restored = disk
            .windows
            .into_iter()
            .next()
            .and_then(|w| {
                let idx = w.active_index;
                crate::model::TabBarModel::from_restored(w.into_tab_states(), idx)
            });
        match restored {
            Some(new_bar) => {
                self.tab_bar = new_bar;
                self.session_editing_tab_id = None;
                self.reload_active_tab(cx);
                self.sync_watched_dirs();
                self.save_session();
                self.show_toast("已从磁盘 session.json 热重载标签页", false, cx);
            }
            None => {
                self.show_toast("session.json 中没有可恢复的有效标签记录", true, cx);
            }
        }
    }

    /// 导航到指定文件所在的父目录并高亮选中该文件（用于地址栏输入文件路径 / 定位 JSON 文件）
    pub(crate) fn open_and_select_file(
        &mut self,
        file_path: PathBuf,
        in_new_tab: bool,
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
        } else if matches!(&self.tab_bar.active().kind, TabKind::Directory(cur) if *cur == parent) {
            // 已在父目录中，直接定位选中
            self.apply_pending_select();
            self.sync_address_bar(cx);
            cx.notify();
            return;
        } else {
            self.tab_bar.active_mut().navigate(parent);
        }
        self.reload_active_tab(cx);
        self.sync_watched_dirs();
        self.save_session();
    }
}
