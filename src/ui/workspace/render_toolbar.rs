use super::WorkspaceView;
use crate::config::ThemeMode;
use crate::model::{SearchScope, TabKind, ViewMode};
use crate::ui::actions::{
    GoBack, GoForward, GoUp, OpenBookmarks, OpenSessions, ToggleBookmarkBar, ToggleHidden,
    ToggleSidebar, ToggleViewMode,
};
use crate::ui::components::{TOOLTIP_DELAY, icon_tooltip};
use crate::ui::theme::ThemeColors;
use gpui::{
    Context, Focusable, InteractiveElement, IntoElement, MouseButton, ParentElement, Styled,
    Window, div, prelude::*, px,
};

impl WorkspaceView {
    pub(super) fn render_toolbar(
        &self,
        colors: ThemeColors,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tab = self.tab_bar.active();
        let can_back = tab.can_go_back();
        let can_fwd = tab.can_go_forward();
        let view_mode = tab.view_mode;
        let is_dir_tab = tab.is_directory_tab();
        let is_bookmarks_tab = tab.is_bookmarks_tab();
        let is_sessions_tab = tab.is_sessions_tab();
        let current_dir = tab.current_dir().clone();
        let current_addr = tab.address_display();
        let has_query = !self.search_input.read(cx).value().trim().is_empty();
        let path_focused = self.path_input.read(cx).focus_handle(cx).is_focused(window);
        let is_bookmarked = is_dir_tab
            && self
                .services
                .bookmarks
                .read()
                .find_by_path(&current_dir)
                .is_some();

        let nav_btn = |id: &'static str,
                       symbol: &'static str,
                       fallback: &'static str,
                       enabled: bool,
                       tip: &'static str,
                       shortcut: &'static str| {
            let tint = if enabled {
                colors.icon_primary_rgb
            } else {
                colors.icon_muted_rgb
            };
            div()
                .id(id)
                .w(px(32.0))
                .h(px(32.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .when(!enabled, |d| d.opacity(0.42))
                .when(enabled, |d| {
                    d.hover(|s| s.bg(colors.control_hover_bg)).cursor_pointer()
                })
                .tooltip_show_delay(TOOLTIP_DELAY)
                .tooltip(icon_tooltip(tip, Some(shortcut), colors))
                .child(self.render_sf_icon(symbol, tint, 19.5, fallback))
        };

        let scope_is_global = self.search.scope == SearchScope::Global;
        let (addr_sym, addr_tint) = if is_bookmarks_tab {
            ("star.fill", 0xf59e0b)
        } else if is_sessions_tab {
            ("clock.arrow.circlepath", colors.accent_rgb)
        } else {
            Self::sidebar_symbol_for_path(&current_dir, colors)
        };
        let addr_to_copy = current_addr.clone();
        let dir_to_bookmark = current_dir.clone();

        div()
            .flex()
            .items_center()
            .gap_2()
            .h(px(50.0))
            .px_3()
            .pb_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .px_1()
                    .h(px(38.0))
                    .rounded_full()
                    .bg(colors.control_bg)
                    .border_1()
                    .border_color(colors.glass_border)
                    .shadow(colors.pill_shadows())
                    .child(
                        nav_btn(
                            "btn-sidebar",
                            "sidebar.left",
                            "◧",
                            true,
                            if self.sidebar_visible {
                                "隐藏侧边栏"
                            } else {
                                "显示侧边栏"
                            },
                            "⌘\\",
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, w, cx| {
                                this.on_toggle_sidebar(&ToggleSidebar, w, cx);
                            }),
                        ),
                    )
                    .child(
                        nav_btn("btn-back", "chevron.left", "←", can_back, "后退", "⌘[")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| this.on_go_back(&GoBack, w, cx)),
                            ),
                    )
                    .child(
                        nav_btn("btn-fwd", "chevron.right", "→", can_fwd, "前进", "⌘]")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| this.on_go_forward(&GoForward, w, cx)),
                            ),
                    )
                    .child(
                        nav_btn(
                            "btn-up",
                            "chevron.up",
                            "↑",
                            is_dir_tab && current_dir.parent().is_some(),
                            "上级目录",
                            "⌫",
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, w, cx| this.on_go_up(&GoUp, w, cx)),
                        ),
                    ),
            )
            .child(
                // 浏览器式常驻绝对路径地址输入框（单击全选，回车直达，右侧内嵌复制与收藏星标）
                div()
                    .id("address-bar")
                    .flex_1()
                    .min_w(px(160.0))
                    .h(px(38.0))
                    .pl_2p5()
                    .pr_1p5()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .rounded_full()
                    .bg(if path_focused {
                        colors.surface_bg
                    } else {
                        colors.control_bg
                    })
                    .border_1()
                    .border_color(if path_focused {
                        colors.accent
                    } else {
                        colors.glass_border
                    })
                    .shadow(colors.pill_shadows())
                    .text_size(px(15.0))
                    .line_height(px(20.0))
                    .cursor_text()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            let handle = this.path_input.read(cx).focus_handle(cx);
                            if !handle.is_focused(window) {
                                window.focus(&handle, cx);
                                this.path_input.update(cx, |i, cx| i.select_all_text(cx));
                                cx.notify();
                            }
                        }),
                    )
                    .child(self.render_sf_icon(addr_sym, addr_tint, 19.5, "/"))
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .min_w_0()
                            .overflow_hidden()
                            .child(self.path_input.clone()),
                    )
                    .child(
                        div()
                            .id("addr-copy-btn")
                            .w(px(30.0))
                            .h(px(30.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .hover(|s| s.bg(colors.control_hover_bg))
                            .cursor_pointer()
                            .tooltip_show_delay(TOOLTIP_DELAY)
                            .tooltip(icon_tooltip("复制当前路径", None, colors))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                        addr_to_copy.clone(),
                                    ));
                                    this.show_toast("已复制当前绝对路径", false, cx);
                                }),
                            )
                            .child(self.render_sf_icon(
                                "doc.on.doc",
                                colors.icon_muted_rgb,
                                17.5,
                                "⧉",
                            )),
                    )
                    .when(is_dir_tab, |d| {
                        d.child(
                            div()
                                .id("addr-star-btn")
                                .w(px(30.0))
                                .h(px(30.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .hover(|s| s.bg(colors.control_hover_bg))
                                .cursor_pointer()
                                .tooltip_show_delay(TOOLTIP_DELAY)
                                .tooltip(icon_tooltip(
                                    if is_bookmarked {
                                        "取消收藏当前目录"
                                    } else {
                                        "收藏当前目录"
                                    },
                                    Some("⌘D"),
                                    colors,
                                ))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_bookmark_path(dir_to_bookmark.clone(), cx);
                                    }),
                                )
                                .child(self.render_sf_icon(
                                    if is_bookmarked { "star.fill" } else { "star" },
                                    if is_bookmarked {
                                        0xf59e0b
                                    } else {
                                        colors.icon_muted_rgb
                                    },
                                    19.0,
                                    if is_bookmarked { "★" } else { "☆" },
                                )),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .w(px(290.0))
                    .min_w(px(210.0))
                    .h(px(38.0))
                    .px_2p5()
                    .rounded_full()
                    .bg(colors.control_bg)
                    .border_1()
                    .border_color(colors.glass_border)
                    .shadow(colors.pill_shadows())
                    .text_size(px(15.0))
                    .line_height(px(20.0))
                    .child(self.render_sf_icon("magnifyingglass", colors.icon_muted_rgb, 18.0, "?"))
                    .child(
                        div()
                            .id("search-scope-pill")
                            .px_2()
                            .py_0p5()
                            .rounded_full()
                            .when(scope_is_global, |d| {
                                d.bg(colors.selection_gradient())
                                    .text_color(colors.accent_fg)
                            })
                            .when(!scope_is_global, |d| {
                                d.bg(colors.glass_pill_gradient())
                                    .border_1()
                                    .border_color(colors.glass_border)
                                    .text_color(colors.text_primary)
                            })
                            .cursor_pointer()
                            .whitespace_nowrap()
                            .tooltip_show_delay(TOOLTIP_DELAY)
                            .tooltip(icon_tooltip(
                                if scope_is_global {
                                    "切换为搜索当前目录"
                                } else {
                                    "切换为全局搜索"
                                },
                                Some(if scope_is_global { "⌘F" } else { "⌘⇧F" }),
                                colors,
                            ))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.search.scope = match this.search.scope {
                                        SearchScope::Global => SearchScope::Folder,
                                        SearchScope::Folder => SearchScope::Global,
                                    };
                                    if this.search.scope == SearchScope::Global {
                                        this.services.index.prewarm_async();
                                    }
                                    if let TabKind::Search(pinned) =
                                        &mut this.tab_bar.active_mut().kind
                                    {
                                        pinned.scope = this.search.scope;
                                        this.save_session_or_toast(cx);
                                    }
                                    let q = this.search_input.read(cx).value().to_string();
                                    if !q.trim().is_empty() {
                                        this.trigger_search(q, cx);
                                    } else {
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(if scope_is_global {
                                "全局"
                            } else {
                                "当前目录"
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .min_w_0()
                            .overflow_hidden()
                            .child(self.search_input.clone()),
                    )
                    .when(has_query, |d| {
                        d.child(
                            div()
                                .id("pin-search-btn")
                                .px_1()
                                .rounded_full()
                                .text_color(colors.accent)
                                .hover(|s| s.bg(colors.control_hover_bg))
                                .cursor_pointer()
                                .tooltip_show_delay(TOOLTIP_DELAY)
                                .tooltip(icon_tooltip("将搜索结果固定为标签页", Some("⌘↵"), colors))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        this.pin_current_search_as_tab(window, cx);
                                    }),
                                )
                                .child("⌘↵"),
                        )
                        .child(
                            div()
                                .id("clear-search-btn")
                                .w(px(26.0))
                                .h(px(26.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .hover(|s| s.bg(colors.control_hover_bg))
                                .cursor_pointer()
                                .tooltip_show_delay(TOOLTIP_DELAY)
                                .tooltip(icon_tooltip("清空搜索", Some("Esc"), colors))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        this.clear_live_search(window, cx);
                                    }),
                                )
                                .child(self.render_sf_icon(
                                    "xmark.circle.fill",
                                    colors.icon_muted_rgb,
                                    18.0,
                                    "×",
                                )),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_1()
                    .h(px(38.0))
                    .rounded_full()
                    .bg(colors.control_bg)
                    .border_1()
                    .border_color(colors.glass_border)
                    .shadow(colors.pill_shadows())
                    .text_size(px(15.0))
                    .line_height(px(20.0))
                    .child(
                        div()
                            .id("view-toggle")
                            .flex()
                            .items_center()
                            .gap_1()
                            .px_2p5()
                            .h(px(30.0))
                            .rounded_full()
                            .bg(colors.glass_pill_gradient())
                            .border_1()
                            .border_color(colors.glass_border)
                            .text_color(colors.text_primary)
                            .hover(|s| s.bg(colors.control_hover_bg))
                            .cursor_pointer()
                            .tooltip_show_delay(TOOLTIP_DELAY)
                            .tooltip(icon_tooltip(
                                match view_mode {
                                    ViewMode::List => "切换为网格视图",
                                    ViewMode::Grid => "切换为列表视图",
                                },
                                Some("⌘⇧V"),
                                colors,
                            ))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    this.on_toggle_view_mode(&ToggleViewMode, w, cx);
                                }),
                            )
                            .child(match view_mode {
                                ViewMode::List => self.render_sf_icon(
                                    "list.bullet",
                                    colors.icon_primary_rgb,
                                    18.0,
                                    "≡",
                                ),
                                ViewMode::Grid => self.render_sf_icon(
                                    "square.grid.2x2",
                                    colors.icon_primary_rgb,
                                    18.0,
                                    "⊞",
                                ),
                            })
                            .child(match view_mode {
                                ViewMode::List => "列表",
                                ViewMode::Grid => "网格",
                            }),
                    )
                    .child(
                        div()
                            .id("hidden-toggle")
                            .w(px(32.0))
                            .h(px(32.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .hover(|s| s.bg(colors.control_hover_bg))
                            .cursor_pointer()
                            .tooltip_show_delay(TOOLTIP_DELAY)
                            .tooltip(icon_tooltip(
                                if self.show_hidden {
                                    "隐藏隐藏文件"
                                } else {
                                    "显示隐藏文件"
                                },
                                Some("⌘⇧."),
                                colors,
                            ))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    this.on_toggle_hidden(&ToggleHidden, w, cx);
                                }),
                            )
                            .child(self.render_sf_icon(
                                if self.show_hidden {
                                    "eye.fill"
                                } else {
                                    "eye.slash"
                                },
                                if self.show_hidden {
                                    colors.accent_rgb
                                } else {
                                    colors.icon_muted_rgb
                                },
                                19.5,
                                ".*",
                            )),
                    )
                    .child(
                        div()
                            .id("theme-toggle")
                            .w(px(32.0))
                            .h(px(32.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .hover(|s| s.bg(colors.control_hover_bg))
                            .cursor_pointer()
                            .tooltip_show_delay(TOOLTIP_DELAY)
                            .tooltip(icon_tooltip(
                                match self.theme_mode {
                                    ThemeMode::System => "主题：跟随系统（点击切深色）",
                                    ThemeMode::Dark => "主题：深色（点击切浅色）",
                                    ThemeMode::Light => "主题：浅色（点击跟随系统）",
                                },
                                None,
                                colors,
                            ))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.theme_mode = match this.theme_mode {
                                        ThemeMode::System => ThemeMode::Dark,
                                        ThemeMode::Dark => ThemeMode::Light,
                                        ThemeMode::Light => ThemeMode::System,
                                    };
                                    {
                                        let mut cfg = this.services.config.write();
                                        cfg.theme = this.theme_mode;
                                        let _ = cfg.save();
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(match self.theme_mode {
                                ThemeMode::System => self.render_sf_icon(
                                    "circle.lefthalf.filled",
                                    colors.icon_primary_rgb,
                                    19.5,
                                    "◐",
                                ),
                                ThemeMode::Dark => {
                                    self.render_sf_icon("moon.fill", colors.accent_rgb, 19.5, "☾")
                                }
                                ThemeMode::Light => {
                                    self.render_sf_icon("sun.max.fill", 0xf59e0b, 19.5, "☀")
                                }
                            }),
                    )
                    .child(
                        div()
                            .id("bookmarks-page-btn")
                            .w(px(32.0))
                            .h(px(32.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .when(is_bookmarks_tab, |d| d.bg(colors.control_hover_bg))
                            .hover(|s| s.bg(colors.control_hover_bg))
                            .cursor_pointer()
                            .tooltip_show_delay(TOOLTIP_DELAY)
                            .tooltip(icon_tooltip(
                                "收藏夹（右键显隐书签栏）",
                                Some("⌘⌥B"),
                                colors,
                            ))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    this.on_open_bookmarks(&OpenBookmarks, w, cx);
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|this, _, w, cx| {
                                    this.on_toggle_bookmark_bar(&ToggleBookmarkBar, w, cx);
                                }),
                            )
                            .child(self.render_sf_icon(
                                "book.fill",
                                if is_bookmarks_tab {
                                    0xf59e0b
                                } else {
                                    colors.icon_muted_rgb
                                },
                                19.5,
                                "★",
                            )),
                    )
                    .child(
                        div()
                            .id("sessions-page-btn")
                            .w(px(32.0))
                            .h(px(32.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .when(is_sessions_tab, |d| d.bg(colors.control_hover_bg))
                            .hover(|s| s.bg(colors.control_hover_bg))
                            .cursor_pointer()
                            .tooltip_show_delay(TOOLTIP_DELAY)
                            .tooltip(icon_tooltip("会话与标签记录", Some("⌘⌥S"), colors))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    this.on_open_sessions(&OpenSessions, w, cx);
                                }),
                            )
                            .child(self.render_sf_icon(
                                "clock.arrow.circlepath",
                                if is_sessions_tab {
                                    colors.accent_rgb
                                } else {
                                    colors.icon_muted_rgb
                                },
                                19.5,
                                "↺",
                            )),
                    )
                    .child(
                        div()
                            .id("settings-btn")
                            .w(px(32.0))
                            .h(px(32.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .hover(|s| s.bg(colors.control_hover_bg))
                            .cursor_pointer()
                            .tooltip_show_delay(TOOLTIP_DELAY)
                            .tooltip(icon_tooltip("设置", None, colors))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.show_settings = !this.show_settings;
                                    if this.show_settings {
                                        this.refresh_default_viewer_async(cx);
                                    }
                                    window.focus(&this.focus_handle, cx);
                                    cx.notify();
                                }),
                            )
                            .child(self.render_sf_icon(
                                "gearshape",
                                colors.icon_muted_rgb,
                                19.5,
                                "⚙",
                            )),
                    ),
            )
    }
}
