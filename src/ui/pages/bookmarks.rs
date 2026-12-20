use crate::config::{BookmarkEntry, BookmarkStore, ThemeMode, bookmarks_path, parse_user_path};
use crate::macos::IconCache;
use crate::ui::components::{
    badge_chip, circle_btn, input_box, pill_btn, sf_icon, sync_input_colors,
};
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::theme::ThemeColors;
use gpui::{
    AnyElement, App, Context, ElementId, Entity, EventEmitter, Focusable, IntoElement, MouseButton,
    MouseDownEvent, Render, Subscription, Window, div, prelude::*, px,
};
use parking_lot::RwLock;
use std::path::PathBuf;
use std::sync::Arc;

pub enum BookmarksPageEvent {
    OpenPath { path: PathBuf, in_new_tab: bool },
    OpenFileLocation(PathBuf),
    BookmarksChanged,
    Toast { message: String, is_error: bool },
    RequestWorkspaceFocus,
}

/// 独立 GPUI Entity：内置「收藏夹书签页」(reveal://bookmarks)
pub struct BookmarksPage {
    bookmarks: Arc<RwLock<BookmarkStore>>,
    icons: Arc<IconCache>,
    theme_mode: ThemeMode,
    filter_input: Entity<TextInput>,
    selected_group: Option<String>,
    editing_id: Option<u64>,
    title_input: Entity<TextInput>,
    path_input: Entity<TextInput>,
    group_input: Entity<TextInput>,
    show_in_bar: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<BookmarksPageEvent> for BookmarksPage {}

impl BookmarksPage {
    pub fn new(
        bookmarks: Arc<RwLock<BookmarkStore>>,
        icons: Arc<IconCache>,
        theme_mode: ThemeMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter_input = cx.new(|cx| TextInput::new("搜索书签名称、路径或分组...", cx));
        let title_input = cx.new(|cx| TextInput::new("名称（可选）", cx));
        let path_input = cx.new(|cx| TextInput::new("目标绝对路径，如 ~/Projects", cx));
        let group_input = cx.new(|cx| TextInput::new("分组（默认分组）", cx));

        let mut subscriptions = Vec::new();
        for input in [&title_input, &path_input, &group_input] {
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                |this, _, event: &InputEvent, _, cx| match event {
                    InputEvent::Submit(_) | InputEvent::SubmitCmd(_) => {
                        this.submit_form(cx);
                    }
                    InputEvent::Escape => {
                        this.cancel_edit(cx);
                    }
                    InputEvent::Changed(_) => {}
                },
            ));
        }

        subscriptions.push(cx.subscribe_in(
            &filter_input,
            window,
            |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::Changed(_) => cx.notify(),
                InputEvent::Escape => {
                    this.filter_input.update(cx, |i, cx| i.set_value("", cx));
                    cx.emit(BookmarksPageEvent::RequestWorkspaceFocus);
                    cx.notify();
                }
                _ => {}
            },
        ));

        Self {
            bookmarks,
            icons,
            theme_mode,
            filter_input,
            selected_group: None,
            editing_id: None,
            title_input,
            path_input,
            group_input,
            show_in_bar: true,
            _subscriptions: subscriptions,
        }
    }

    pub fn set_theme_mode(&mut self, mode: ThemeMode) {
        self.theme_mode = mode;
    }

    pub fn has_focused_input(&self, window: &Window, cx: &App) -> bool {
        [
            &self.filter_input,
            &self.title_input,
            &self.path_input,
            &self.group_input,
        ]
        .iter()
        .any(|i| i.read(cx).focus_handle(cx).is_focused(window))
    }

    fn emit_toast(&self, message: impl Into<String>, is_error: bool, cx: &mut Context<Self>) {
        cx.emit(BookmarksPageEvent::Toast {
            message: message.into(),
            is_error,
        });
    }

    fn sync_selected_group(&mut self) {
        if let Some(sel) = &self.selected_group {
            let exists = self.bookmarks.read().groups().contains(sel);
            if !exists {
                self.selected_group = None;
            }
        }
    }

    fn toggle_in_bar(&mut self, id: u64, cx: &mut Context<Self>) {
        let save_res = {
            let mut store = self.bookmarks.write();
            if let Some(item) = store.items.iter_mut().find(|b| b.id == id) {
                item.show_in_bar = !item.show_in_bar;
                Some(store.save())
            } else {
                None
            }
        };
        match save_res {
            Some(Ok(())) => {
                cx.emit(BookmarksPageEvent::BookmarksChanged);
                cx.notify();
            }
            Some(Err(err)) => {
                self.emit_toast(format!("保存 bookmarks.json 失败: {err}"), true, cx);
            }
            None => {}
        }
    }

    fn begin_edit(&mut self, bm: BookmarkEntry, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_id = Some(bm.id);
        self.show_in_bar = bm.show_in_bar;
        self.title_input
            .update(cx, |i, cx| i.set_value(bm.title, cx));
        self.path_input
            .update(cx, |i, cx| i.set_value(bm.path.display().to_string(), cx));
        self.group_input
            .update(cx, |i, cx| i.set_value(bm.group, cx));
        let handle = self.title_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn cancel_edit(&mut self, cx: &mut Context<Self>) {
        self.editing_id = None;
        self.show_in_bar = true;
        self.title_input.update(cx, |i, cx| i.set_value("", cx));
        self.path_input.update(cx, |i, cx| i.set_value("", cx));
        self.group_input.update(cx, |i, cx| i.set_value("", cx));
        cx.emit(BookmarksPageEvent::RequestWorkspaceFocus);
        cx.notify();
    }

    fn submit_form(&mut self, cx: &mut Context<Self>) {
        let title = self.title_input.read(cx).value().trim().to_string();
        let raw_path = self.path_input.read(cx).value().trim().to_string();
        let group = self.group_input.read(cx).value().trim().to_string();
        let path = parse_user_path(&raw_path);

        if raw_path.is_empty() || !path.is_absolute() {
            self.emit_toast("请输入以 / 或 ~ 开头的绝对路径", true, cx);
            return;
        }
        if !path.exists() {
            self.emit_toast(format!("目标路径不存在: {}", path.display()), true, cx);
            return;
        }

        let show_in_bar = self.show_in_bar;
        let outcome = {
            let mut store = self.bookmarks.write();
            if let Some(edit_id) = self.editing_id {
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
            self.editing_id = None;
            self.emit_toast("目标书签已不存在，可直接点击「添加书签」重新保存", true, cx);
            cx.notify();
            return;
        };
        self.sync_selected_group();
        self.cancel_edit(cx);
        cx.emit(BookmarksPageEvent::BookmarksChanged);
        match save_res {
            Ok(()) => self.emit_toast(msg, false, cx),
            Err(err) => self.emit_toast(format!("保存 bookmarks.json 失败: {err}"), true, cx),
        }
    }

    fn delete_bookmark(&mut self, id: u64, cx: &mut Context<Self>) {
        let (removed, save_res) = {
            let mut store = self.bookmarks.write();
            let ok = store.remove(id);
            let res = if ok { store.save() } else { Ok(()) };
            (ok, res)
        };
        if self.editing_id == Some(id) {
            self.editing_id = None;
        }
        self.sync_selected_group();
        if removed {
            cx.emit(BookmarksPageEvent::BookmarksChanged);
            match save_res {
                Ok(()) => self.emit_toast("已删除书签", false, cx),
                Err(err) => self.emit_toast(format!("保存 bookmarks.json 失败: {err}"), true, cx),
            }
            cx.notify();
        }
    }

    fn swap_bookmarks(&mut self, a: u64, b: u64, cx: &mut Context<Self>) {
        let save_res = {
            let mut store = self.bookmarks.write();
            if store.swap_by_id(a, b) {
                Some(store.save())
            } else {
                None
            }
        };
        match save_res {
            Some(Ok(())) => {
                cx.emit(BookmarksPageEvent::BookmarksChanged);
                cx.notify();
            }
            Some(Err(err)) => {
                self.emit_toast(format!("保存 bookmarks.json 失败: {err}"), true, cx);
            }
            None => {}
        }
    }

    fn reload_from_disk(&mut self, cx: &mut Context<Self>) {
        match BookmarkStore::load_strict() {
            Ok(fresh) => {
                *self.bookmarks.write() = fresh;
                self.sync_selected_group();
                cx.emit(BookmarksPageEvent::BookmarksChanged);
                self.emit_toast("已从磁盘重新加载 bookmarks.json", false, cx);
                cx.notify();
            }
            Err(err) => {
                self.emit_toast(
                    format!("解析 bookmarks.json 失败（未覆盖磁盘）: {err}"),
                    true,
                    cx,
                );
            }
        }
    }
}

/// 计算筛选后可见列表中指定行的前/后相邻书签 ID（用于筛选态下邻项互换）
pub(crate) fn visible_swap_neighbors(
    visible_ids: &[u64],
    row_idx: usize,
) -> (Option<u64>, Option<u64>) {
    let prev = row_idx
        .checked_sub(1)
        .and_then(|i| visible_ids.get(i).copied());
    let next = visible_ids.get(row_idx + 1).copied();
    (prev, next)
}

impl Render for BookmarksPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = ThemeColors::resolve(self.theme_mode, window.appearance());
        sync_input_colors(
            &[
                &self.filter_input,
                &self.title_input,
                &self.path_input,
                &self.group_input,
            ],
            colors,
            cx,
        );

        let store = self.bookmarks.read().clone();
        let groups = store.groups();
        let filter_q = self.filter_input.read(cx).value().trim().to_lowercase();
        let selected_group = self
            .selected_group
            .as_ref()
            .filter(|g| groups.contains(g))
            .cloned();
        let editing_id = self.editing_id;
        let show_in_bar = self.show_in_bar;
        let bm_file_str = bookmarks_path().display().to_string();

        let filtered: Vec<_> = store
            .filter_items(selected_group.as_deref(), &filter_q)
            .into_iter()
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
                    this.selected_group = None;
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
                            this.selected_group = Some(g_click.clone());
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
                let (prev_id, next_id) = visible_swap_neighbors(&visible_ids, row_idx);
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
                                    this.toggle_in_bar(bm_id, cx);
                                }),
                            )
                            .child(sf_icon(
                                &self.icons,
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
                                cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
                                    cx.emit(BookmarksPageEvent::OpenPath {
                                        path: bm_path.clone(),
                                        in_new_tab: ev.modifiers.platform,
                                    });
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
                                        cx.listener(move |_, _, _, cx| {
                                            cx.emit(BookmarksPageEvent::OpenPath {
                                                path: bm_path_newtab.clone(),
                                                in_new_tab: true,
                                            });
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
                                        this.begin_edit(bm_for_edit.clone(), window, cx);
                                    }),
                                ),
                            )
                            .child(
                                pill_btn(("bm-del", bm_id), "删除", colors, true).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.delete_bookmark(bm_id, cx);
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
                                    .child(sf_icon(&self.icons, "star.fill", 0xf59e0b, 16.0, "★"))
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
                                        cx.listener(|_, _, _, cx| {
                                            cx.emit(BookmarksPageEvent::OpenFileLocation(
                                                bookmarks_path(),
                                            ));
                                        }),
                                    ),
                            )
                            .child(
                                pill_btn("bm-reload-disk-btn", "从磁盘重载", colors, false)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.reload_from_disk(cx);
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
                                            cx.listener(|this, _, _, cx| {
                                                this.cancel_edit(cx);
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
                            .child(input_box(self.title_input.clone(), Some(px(152.0)), colors))
                            .child(input_box(self.path_input.clone(), None, colors))
                            .child(input_box(self.group_input.clone(), Some(px(136.0)), colors))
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
                                            this.show_in_bar = !this.show_in_bar;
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
                                        cx.listener(|this, _, _, cx| {
                                            this.submit_form(cx);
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
                            .child(sf_icon(
                                &self.icons,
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
                                    .child(self.filter_input.clone()),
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_swap_neighbors_handles_bounds_and_middle() {
        let ids = [10, 20, 30];
        assert_eq!(visible_swap_neighbors(&ids, 0), (None, Some(20)));
        assert_eq!(visible_swap_neighbors(&ids, 1), (Some(10), Some(30)));
        assert_eq!(visible_swap_neighbors(&ids, 2), (Some(20), None));
        assert_eq!(visible_swap_neighbors(&[], 0), (None, None));
    }
}
