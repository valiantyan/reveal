use crate::config::{ThemeMode, session_path};
use crate::macos::IconCache;
use crate::model::TabId;
use crate::ui::components::{
    badge_chip, circle_btn, input_box, pill_btn, sf_icon, sync_input_colors,
};
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::theme::ThemeColors;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, Focusable, IntoElement, MouseButton, Render,
    SharedString, Subscription, Window, div, prelude::*, px,
};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, PartialEq, Eq)]
pub struct SessionTabRow {
    pub id: TabId,
    pub title: String,
    pub address: String,
    pub pinned: bool,
    pub is_active: bool,
    pub is_directory: bool,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct SessionPageSnapshot {
    pub rows: Vec<SessionTabRow>,
    pub pinned_count: usize,
}

pub enum SessionsPageEvent {
    SwitchTab(TabId),
    TogglePin(TabId),
    MoveTab { id: TabId, offset: isize },
    RemoveTab(TabId),
    AddTab { raw_path: String, pinned: bool },
    CommitEditTab { id: TabId, raw_path: String },
    ReloadFromDisk,
    OpenFileLocation(PathBuf),
    RequestWorkspaceFocus,
}

/// 独立 GPUI Entity：内置「会话记录管理页」(reveal://sessions)
pub struct SessionsPage {
    icons: Arc<IconCache>,
    theme_mode: ThemeMode,
    snapshot: SessionPageSnapshot,
    add_input: Entity<TextInput>,
    add_pinned: bool,
    editing_tab_id: Option<TabId>,
    edit_input: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SessionsPageEvent> for SessionsPage {}

impl SessionsPage {
    pub fn new(
        icons: Arc<IconCache>,
        theme_mode: ThemeMode,
        snapshot: SessionPageSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let add_input = cx.new(|cx| TextInput::new("输入要记录并打开的文件夹绝对路径...", cx));
        let edit_input = cx.new(|cx| TextInput::new("修改为新的绝对路径...", cx));

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe_in(
            &add_input,
            window,
            |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::Submit(_) | InputEvent::SubmitCmd(_) => {
                    this.submit_add(cx);
                }
                InputEvent::Escape => {
                    this.add_input.update(cx, |i, cx| i.set_value("", cx));
                    cx.emit(SessionsPageEvent::RequestWorkspaceFocus);
                    cx.notify();
                }
                InputEvent::Changed(_) => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &edit_input,
            window,
            |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::Submit(_) | InputEvent::SubmitCmd(_) => {
                    this.submit_edit(cx);
                }
                InputEvent::Escape => {
                    this.editing_tab_id = None;
                    cx.emit(SessionsPageEvent::RequestWorkspaceFocus);
                    cx.notify();
                }
                InputEvent::Changed(_) => {}
            },
        ));

        Self {
            icons,
            theme_mode,
            snapshot,
            add_input,
            add_pinned: false,
            editing_tab_id: None,
            edit_input,
            _subscriptions: subscriptions,
        }
    }

    pub fn set_theme_mode(&mut self, mode: ThemeMode) {
        self.theme_mode = mode;
    }

    pub fn sync_snapshot(&mut self, snapshot: SessionPageSnapshot) {
        if let Some(edit_id) = self.editing_tab_id
            && !snapshot.rows.iter().any(|r| r.id == edit_id)
        {
            self.editing_tab_id = None;
        }
        self.snapshot = snapshot;
    }

    pub fn is_editing(&self) -> bool {
        self.editing_tab_id.is_some()
    }

    pub fn clear_editing(&mut self) {
        self.editing_tab_id = None;
    }

    pub fn clear_add_input(&mut self, cx: &mut Context<Self>) {
        self.add_input.update(cx, |i, cx| i.set_value("", cx));
    }

    pub fn has_focused_input(&self, window: &Window, cx: &App) -> bool {
        [&self.add_input, &self.edit_input]
            .iter()
            .any(|i| i.read(cx).focus_handle(cx).is_focused(window))
    }

    fn begin_edit(
        &mut self,
        id: TabId,
        current_addr: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing_tab_id = Some(id);
        self.edit_input.update(cx, |i, cx| {
            i.set_value(current_addr, cx);
            i.select_all_text(cx);
        });
        let handle = self.edit_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn submit_add(&mut self, cx: &mut Context<Self>) {
        let raw_path = self.add_input.read(cx).value().trim().to_string();
        cx.emit(SessionsPageEvent::AddTab {
            raw_path,
            pinned: self.add_pinned,
        });
    }

    fn submit_edit(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.editing_tab_id else {
            return;
        };
        let raw_path = self.edit_input.read(cx).value().trim().to_string();
        cx.emit(SessionsPageEvent::CommitEditTab { id, raw_path });
    }
}

impl Render for SessionsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = ThemeColors::resolve(self.theme_mode, window.appearance());
        sync_input_colors(&[&self.add_input, &self.edit_input], colors, cx);

        let ses_file_str = session_path().display().to_string();
        let editing_tab_id = self.editing_tab_id;
        let add_pinned = self.add_pinned;
        let total_tabs = self.snapshot.rows.len();
        let pinned_tabs = self.snapshot.pinned_count;

        let rows: Vec<AnyElement> = self
            .snapshot
            .rows
            .iter()
            .enumerate()
            .map(|(idx, row)| {
                let id = row.id;
                let is_pinned = row.pinned;
                let is_active = row.is_active;
                let is_dir = row.is_directory;
                let is_editing = editing_tab_id == Some(id);
                let title = row.title.clone();
                let addr = row.address.clone();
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
                                cx.listener(move |_, _, _, cx| {
                                    cx.emit(SessionsPageEvent::TogglePin(id));
                                }),
                            )
                            .child(sf_icon(
                                &self.icons,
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
                                input_box(self.edit_input.clone(), None, colors)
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
                                        cx.listener(|this, _, _, cx| {
                                            this.submit_edit(cx);
                                        }),
                                    )
                                    .child("保存"),
                            )
                            .child(
                                pill_btn(("ses-edit-cancel", id), "取消", colors, false)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.editing_tab_id = None;
                                            cx.emit(SessionsPageEvent::RequestWorkspaceFocus);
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
                                            cx.listener(move |_, _, _, cx| {
                                                cx.emit(SessionsPageEvent::SwitchTab(id));
                                            }),
                                        ),
                                )
                                .when(is_dir, |row_div| {
                                    row_div.child(
                                        div()
                                            .id(("ses-edit", id))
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
                                                b.hover(|s| s.bg(colors.control_hover_bg))
                                                    .cursor_pointer()
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(move |this, _, window, cx| {
                                                            cx.stop_propagation();
                                                            this.begin_edit(
                                                                id,
                                                                current_addr_for_edit.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        }),
                                                    )
                                            })
                                            .child("改路径"),
                                    )
                                })
                                .child(circle_btn(("ses-up", id), "↑", colors).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |_, _, _, cx| {
                                        cx.emit(SessionsPageEvent::MoveTab { id, offset: -1 });
                                    }),
                                ))
                                .child(circle_btn(("ses-down", id), "↓", colors).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |_, _, _, cx| {
                                        cx.emit(SessionsPageEvent::MoveTab { id, offset: 1 });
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
                                            cx.listener(move |_, _, _, cx| {
                                                cx.emit(SessionsPageEvent::RemoveTab(id));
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
                                    .child(sf_icon(
                                        &self.icons,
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
                                        cx.listener(|_, _, _, cx| {
                                            cx.emit(SessionsPageEvent::OpenFileLocation(
                                                session_path(),
                                            ));
                                        }),
                                    ),
                            )
                            .child(
                                pill_btn("ses-reload-disk", "从磁盘重载 JSON", colors, false)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|_, _, _, cx| {
                                            cx.emit(SessionsPageEvent::ReloadFromDisk);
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
                    .child(input_box(self.add_input.clone(), None, colors))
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
                                    this.add_pinned = !this.add_pinned;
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
                                cx.listener(|this, _, _, cx| {
                                    this.submit_add(cx);
                                }),
                            )
                            .child("新增并打开"),
                    ),
            )
            .child(div().flex().flex_col().gap_1p5().children(rows))
    }
}
