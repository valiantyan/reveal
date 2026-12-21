use super::{ContextMenuState, DragPreview, DraggedFiles, DraggedTab, WorkspaceView};
use crate::fs::TransferOp;
use crate::search::IndexStatus;
use crate::ui::actions::{NewTab, OpenBookmarks, ReopenTab};
use crate::ui::components::{TOOLTIP_DELAY, full_text_tooltip, icon_tooltip, sf_icon};
use crate::ui::theme::ThemeColors;
use gpui::{
    AnyElement, BoxShadow, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, SharedString, Styled, div, point, prelude::*, px,
};
use std::path::{Path, PathBuf};

impl WorkspaceView {
    pub(crate) fn render_sf_icon(
        &self,
        symbol: &str,
        tint_rgb: u32,
        size_px: f32,
        fallback: &'static str,
    ) -> AnyElement {
        sf_icon(&self.services.icons, symbol, tint_rgb, size_px, fallback)
    }

    pub(super) fn sidebar_symbol_for_path(path: &Path, colors: ThemeColors) -> (&'static str, u32) {
        if let Some(home) = dirs::home_dir() {
            if path == home {
                return ("house.fill", colors.accent_rgb);
            }
            if path.parent() == Some(home.as_path())
                && let Some(name) = path.file_name().and_then(|n| n.to_str())
            {
                return match name {
                    "Desktop" => ("macwindow", 0x38bdf8),
                    "Downloads" => ("arrow.down.circle.fill", 0x34d399),
                    "Documents" => ("doc.text.fill", 0x60a5fa),
                    "Pictures" => ("photo.fill", 0xf472b6),
                    "Music" => ("music.note", 0xfb7185),
                    "Movies" => ("film.fill", 0xfbbf24),
                    "Applications" => ("square.grid.2x2.fill", 0xa78bfa),
                    _ => ("folder.fill", colors.accent_rgb),
                };
            }
        }
        if path == Path::new("/Applications") {
            return ("square.grid.2x2.fill", 0xa78bfa);
        }
        ("folder.fill", colors.accent_rgb)
    }

    pub(super) fn render_tab_bar(
        &self,
        colors: ThemeColors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active_id = self.tab_bar.active_id;
        let has_closed = !self.tab_bar.closed_stack.is_empty();

        let tabs_els: Vec<AnyElement> = self
            .tab_bar
            .tabs
            .iter()
            .map(|tab| {
                let id = tab.id;
                let is_active = id == active_id;
                let is_pinned = tab.pinned;
                let is_pinned_dir = tab.is_pinned_directory();
                let is_search = tab.is_search_tab();
                let is_bookmarks = tab.is_bookmarks_tab();
                let is_sessions = tab.is_sessions_tab();
                let title = SharedString::from(tab.title());
                let tab_addr = tab.address_display();
                let tab_dir = tab.current_dir().clone();

                let text_col = if is_active {
                    colors.text_primary
                } else {
                    colors.text_muted
                };

                let (tab_sym, tab_tint) = if is_search {
                    ("magnifyingglass", colors.accent_rgb)
                } else if is_bookmarks {
                    ("star.fill", 0xf59e0b)
                } else if is_sessions {
                    ("clock.arrow.circlepath", colors.accent_rgb)
                } else if is_active {
                    Self::sidebar_symbol_for_path(&tab_dir, colors)
                } else {
                    ("folder.fill", colors.icon_muted_rgb)
                };

                let drag_payload = DraggedTab {
                    tab_id: id,
                    title: title.clone(),
                };

                div()
                    .id(("tab", id))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .h(px(34.0))
                    .px_2p5()
                    .when(is_pinned, |d| d.max_w(px(176.0)))
                    .when(!is_pinned, |d| d.min_w(px(156.0)).max_w(px(248.0)))
                    .rounded_full()
                    .when(is_active, |d| {
                        // 紧凑投影避免在横向滚动容器内被裁切出矩形边缘
                        d.bg(colors.glass_pill_gradient())
                            .border_1()
                            .border_color(colors.glass_border_strong)
                            .shadow(vec![BoxShadow {
                                color: colors.shadow_color,
                                offset: point(px(0.0), px(1.0)),
                                blur_radius: px(4.0),
                                spread_radius: px(0.0),
                                inset: false,
                            }])
                    })
                    .when(!is_active, |d| {
                        d.bg(gpui::transparent_black())
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .hover(move |s| {
                                s.bg(colors.control_bg).border_color(colors.glass_border)
                            })
                    })
                    .text_size(px(15.0))
                    .line_height(px(20.0))
                    .text_color(text_col)
                    .cursor_pointer()
                    .when(is_pinned_dir, |d| {
                        let tip_title = format!("已固定目录「{}」", title.clone());
                        d.tooltip_show_delay(TOOLTIP_DELAY)
                            .tooltip(full_text_tooltip(tip_title, tab_addr.clone(), colors))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.context_menu = None;
                            this.switch_to_tab(id, window, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            this.close_tab_by_id(id, false, None, window, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            window.focus(&this.focus_handle, cx);
                            this.context_menu = Some(ContextMenuState::Tab {
                                tab_id: id,
                                position: ev.position,
                            });
                            cx.notify();
                        }),
                    )
                    .on_drag(drag_payload, |drag, _, _, cx| {
                        cx.new(|_| DragPreview {
                            label: drag.title.clone(),
                        })
                    })
                    .drag_over::<DraggedTab>(move |style, _, _, _| {
                        style.border_color(colors.accent)
                    })
                    .on_drop(cx.listener(move |this, drag: &DraggedTab, _, cx| {
                        this.tab_bar.move_tab(drag.tab_id, id);
                        this.save_session_or_toast(cx);
                        cx.notify();
                    }))
                    .when(tab.is_directory_tab(), |d| {
                        d.drag_over::<DraggedFiles>(move |style, _, _, _| {
                            style
                                .border_color(colors.accent)
                                .bg(colors.control_hover_bg)
                        })
                        .on_drop(cx.listener(
                            move |this, drag: &DraggedFiles, window, cx| {
                                let op = if window.modifiers().alt {
                                    TransferOp::Copy
                                } else {
                                    TransferOp::Move
                                };
                                this.submit_transfer(
                                    op,
                                    drag.paths.as_ref().clone(),
                                    tab_dir.clone(),
                                );
                                cx.notify();
                            },
                        ))
                    })
                    .child(
                        // 一键固定 / 取消固定图钉按钮（固定后禁止单独关闭）
                        div()
                            .id(("tab-pin", id))
                            .w(px(26.0))
                            .h(px(26.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .when(!is_pinned, |d| d.opacity(0.48))
                            .hover(|s| s.opacity(1.0).bg(colors.control_hover_bg))
                            .cursor_pointer()
                            .tooltip_show_delay(TOOLTIP_DELAY)
                            .tooltip(icon_tooltip(
                                if is_pinned {
                                    "取消固定标签"
                                } else {
                                    "固定标签"
                                },
                                None,
                                colors,
                            ))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.context_menu = None;
                                    this.toggle_pin_tab(id, cx);
                                }),
                            )
                            .child(self.render_sf_icon(
                                if is_pinned { "pin.fill" } else { "pin" },
                                colors.danger_rgb,
                                16.0,
                                if is_pinned { "📌" } else { "📍" },
                            )),
                    )
                    .when(!is_pinned, |d| {
                        d.child(self.render_sf_icon(tab_sym, tab_tint, 18.5, "•"))
                    })
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(title),
                    )
                    .when(!is_pinned, |d| {
                        d.child(
                            div()
                                .id(("tab-close", id))
                                .w(px(24.0))
                                .h(px(24.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .text_color(colors.text_muted)
                                .hover(|s| {
                                    s.bg(colors.control_hover_bg)
                                        .text_color(colors.text_primary)
                                })
                                .tooltip_show_delay(TOOLTIP_DELAY)
                                .tooltip(icon_tooltip("关闭标签", Some("⌘W"), colors))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.close_tab_by_id(id, false, None, window, cx);
                                    }),
                                )
                                .child(self.render_sf_icon(
                                    "xmark",
                                    colors.icon_muted_rgb,
                                    13.5,
                                    "×",
                                )),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        div()
            .flex()
            .items_center()
            .h(px(48.0))
            .pl(px(80.0))
            .pr_3()
            .gap_1p5()
            .bg(colors.tabbar_bg)
            .child(
                div()
                    .id("tab-strip-scroll")
                    .h_full()
                    .px_1p5()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .flex_1()
                    .overflow_x_scroll()
                    .children(tabs_els),
            )
            .child(
                div()
                    .id("new-tab-btn")
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(34.0))
                    .h(px(34.0))
                    .rounded_full()
                    .bg(colors.control_bg)
                    .border_1()
                    .border_color(colors.glass_border)
                    .hover(|s| s.bg(colors.control_hover_bg))
                    .cursor_pointer()
                    .tooltip_show_delay(TOOLTIP_DELAY)
                    .tooltip(icon_tooltip("新建标签页", Some("⌘T"), colors))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| this.on_new_tab(&NewTab, window, cx)),
                    )
                    .child(self.render_sf_icon("plus", colors.icon_primary_rgb, 18.0, "+")),
            )
            .when(has_closed, |d| {
                d.child(
                    div()
                        .id("reopen-tab-btn")
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(34.0))
                        .h(px(34.0))
                        .rounded_full()
                        .bg(colors.control_bg)
                        .border_1()
                        .border_color(colors.glass_border)
                        .hover(|s| s.bg(colors.control_hover_bg))
                        .cursor_pointer()
                        .tooltip_show_delay(TOOLTIP_DELAY)
                        .tooltip(icon_tooltip("恢复关闭的标签", Some("⌘⇧T"), colors))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.on_reopen_tab(&ReopenTab, window, cx);
                            }),
                        )
                        .child(self.render_sf_icon(
                            "arrow.uturn.backward",
                            colors.icon_primary_rgb,
                            18.0,
                            "↺",
                        )),
                )
            })
    }

    /// 渲染地址栏下方的横向浏览器书签栏（⌘⇧B 开关）
    pub(super) fn render_bookmark_bar(
        &self,
        colors: ThemeColors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let bar_items: Vec<_> = self
            .services
            .bookmarks
            .read()
            .items
            .iter()
            .filter(|b| b.show_in_bar)
            .cloned()
            .collect();
        let active_tab = self.tab_bar.active();
        let active_dir = active_tab.current_dir().clone();
        let is_dir_tab = active_tab.is_directory_tab();
        let pinned_root_name = active_tab
            .pinned_root()
            .map(crate::model::entry::display_dir_title);

        let chips: Vec<AnyElement> = bar_items
            .into_iter()
            .map(|bm| {
                let id = bm.id;
                let path_left = bm.path.clone();
                let path_mid = bm.path.clone();
                let active = is_dir_tab && bm.path == active_dir;
                let allowed = active_tab.allows_path(&bm.path);
                let lock_tip = pinned_root_name
                    .as_ref()
                    .map(|root| format!("当前标签已固定在「{root}」，禁止跳转到目录外"));
                div()
                    .id(("bm-bar-item", id))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .h(px(28.0))
                    .px_2p5()
                    .rounded_full()
                    .text_size(px(15.0))
                    .line_height(px(20.0))
                    .whitespace_nowrap()
                    .when(!allowed, |d| {
                        d.bg(gpui::transparent_black())
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .text_color(colors.text_muted)
                            .opacity(0.42)
                            .when_some(lock_tip, |d, tip| {
                                d.tooltip_show_delay(TOOLTIP_DELAY)
                                    .tooltip(icon_tooltip(tip, None, colors))
                            })
                    })
                    .when(allowed && active, |d| {
                        d.cursor_pointer()
                            .bg(colors.glass_pill_gradient())
                            .border_1()
                            .border_color(colors.glass_border_strong)
                            .text_color(colors.text_primary)
                            .font_weight(gpui::FontWeight::MEDIUM)
                    })
                    .when(allowed && !active, |d| {
                        d.cursor_pointer()
                            .bg(gpui::transparent_black())
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .text_color(colors.text_muted)
                            .hover(|s| {
                                s.bg(colors.control_bg)
                                    .border_color(colors.glass_border)
                                    .text_color(colors.text_primary)
                            })
                    })
                    .when(allowed, |d| {
                        d.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                this.open_bookmark_path(
                                    path_left.clone(),
                                    ev.modifiers.platform,
                                    window,
                                    cx,
                                );
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Middle,
                            cx.listener(move |this, _, window, cx| {
                                this.open_bookmark_path(path_mid.clone(), true, window, cx);
                            }),
                        )
                    })
                    .child(self.render_sf_icon("star.fill", 0xf59e0b, 16.0, "★"))
                    .child(bm.title)
                    .into_any_element()
            })
            .collect();

        div()
            .flex()
            .items_center()
            .gap_1p5()
            .h(px(36.0))
            .px_3()
            .pb_1()
            .child(
                div()
                    .id("bookmark-bar-scroll")
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap_1()
                    .overflow_x_scroll()
                    .when(chips.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(15.0))
                                .line_height(px(20.0))
                                .text_color(colors.text_muted)
                                .px_1()
                                .child("书签栏为空 · 点击地址栏右侧 ☆ 或按 ⌘D 一键收藏当前目录"),
                        )
                    })
                    .children(chips),
            )
            .child(
                div()
                    .id("bm-bar-manage-btn")
                    .flex()
                    .items_center()
                    .gap_1()
                    .h(px(28.0))
                    .px_2p5()
                    .rounded_full()
                    .bg(colors.control_bg)
                    .border_1()
                    .border_color(colors.glass_border)
                    .text_size(px(15.0))
                    .line_height(px(20.0))
                    .text_color(colors.text_muted)
                    .hover(|s| {
                        s.bg(colors.control_hover_bg)
                            .text_color(colors.text_primary)
                    })
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| {
                            this.on_open_bookmarks(&OpenBookmarks, w, cx);
                        }),
                    )
                    .child("管理收藏夹"),
            )
    }

    pub(super) fn render_sidebar(
        &self,
        colors: ThemeColors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let favorites = self.services.config.read().favorites.clone();
        let active_tab = self.tab_bar.active();
        let active_dir = active_tab.current_dir().clone();
        let pinned_root_name = active_tab
            .pinned_root()
            .map(crate::model::entry::display_dir_title);
        let trash_dir = dirs::home_dir().map(|h| h.join(".Trash"));

        let render_item = |id_key: String,
                           symbol: &'static str,
                           tint_rgb: u32,
                           label: String,
                           path: PathBuf,
                           active: bool,
                           allowed: bool,
                           is_trash: bool,
                           cx: &mut Context<Self>| {
            let drop_dir = path.clone();
            let icon_tint = if !allowed {
                colors.icon_muted_rgb
            } else if active {
                colors.accent_rgb
            } else {
                tint_rgb
            };
            let lock_tip = pinned_root_name
                .as_ref()
                .map(|root| format!("当前标签已固定在「{root}」，禁止跳转（仍支持拖入文件）"));
            div()
                .id(SharedString::from(id_key))
                .flex()
                .items_center()
                .gap_2p5()
                .px_2p5()
                .py_1p5()
                .rounded(px(10.0))
                .text_xs()
                .when(!allowed, |d| {
                    d.bg(gpui::transparent_black())
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .text_color(colors.text_muted)
                        .opacity(0.42)
                        .when_some(lock_tip, |d, tip| {
                            d.tooltip_show_delay(TOOLTIP_DELAY)
                                .tooltip(icon_tooltip(tip, None, colors))
                        })
                })
                .when(allowed && active, |d| {
                    d.bg(colors.glass_pill_gradient())
                        .border_1()
                        .border_color(colors.glass_border_strong)
                        .shadow(colors.pill_shadows())
                        .text_color(colors.text_primary)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .cursor_pointer()
                })
                .when(allowed && !active, |d| {
                    d.bg(gpui::transparent_black())
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .text_color(colors.text_muted)
                        .hover(|s| s.bg(colors.row_hover_bg).text_color(colors.text_primary))
                        .cursor_pointer()
                })
                .when(allowed, |d| {
                    d.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.navigate_to(path.clone(), ev.modifiers.platform, cx);
                        }),
                    )
                })
                .drag_over::<DraggedFiles>(move |style, _, _, _| {
                    style
                        .bg(colors.selection_bg)
                        .text_color(colors.selection_text)
                })
                .on_drop(cx.listener(move |this, drag: &DraggedFiles, window, cx| {
                    if is_trash {
                        // 拖放到废纸篓走 macOS 原生 Trash API，支持放回原处与外接卷
                        this.trash_paths_async(drag.paths.as_ref().clone(), cx);
                    } else {
                        let op = if window.modifiers().alt {
                            TransferOp::Copy
                        } else {
                            TransferOp::Move
                        };
                        this.submit_transfer(op, drag.paths.as_ref().clone(), drop_dir.clone());
                    }
                    cx.notify();
                }))
                .child(self.render_sf_icon(symbol, icon_tint, 30.0, "•"))
                .child(
                    div()
                        .flex_1()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(label),
                )
        };

        let fav_els: Vec<_> = favorites
            .into_iter()
            .enumerate()
            .map(|(i, p)| {
                let label = crate::model::entry::display_dir_title(&p);
                let active = p == active_dir;
                let allowed = active_tab.allows_path(&p);
                let (sym, tint) = Self::sidebar_symbol_for_path(&p, colors);
                render_item(
                    format!("fav-{i}"),
                    sym,
                    tint,
                    label,
                    p,
                    active,
                    allowed,
                    false,
                    cx,
                )
            })
            .collect();

        let vol_els: Vec<_> = self
            .volumes
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let active = v.path == active_dir;
                let allowed = active_tab.allows_path(&v.path);
                let sym = if v.name == "Macintosh HD" {
                    "internaldrive.fill"
                } else {
                    "externaldrive.fill"
                };
                render_item(
                    format!("vol-{i}"),
                    sym,
                    colors.icon_muted_rgb,
                    v.name.clone(),
                    v.path.clone(),
                    active,
                    allowed,
                    false,
                    cx,
                )
            })
            .collect();

        div()
            .w(px(208.0))
            .h_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_2p5()
            .rounded(px(14.0))
            .bg(colors.sidebar_bg)
            .border_1()
            .border_color(colors.glass_border)
            .shadow(colors.panel_shadows())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .px_2p5()
                            .pb_0p5()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(colors.text_muted)
                            .child("常用位置"),
                    )
                    .children(fav_els),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .pt_2p5()
                    .border_t_1()
                    .border_color(colors.border)
                    .child(
                        div()
                            .px_2p5()
                            .pb_0p5()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(colors.text_muted)
                            .child("位置与磁盘"),
                    )
                    .children(vol_els)
                    .when_some(trash_dir, |d, tpath| {
                        let active = tpath == active_dir;
                        let allowed = active_tab.allows_path(&tpath);
                        d.child(render_item(
                            "sidebar-trash".into(),
                            "trash.fill",
                            0xf87171,
                            "废纸篓".into(),
                            tpath,
                            active,
                            allowed,
                            true,
                            cx,
                        ))
                    }),
            )
    }

    pub(super) fn render_status_bar(&self, colors: ThemeColors) -> impl IntoElement {
        let total = self.visible_len();
        let sel = self.tab_bar.active().selected.len();
        let index_text = match &self.index_status {
            IndexStatus::Idle => "索引待机".to_string(),
            IndexStatus::LoadingCache => "正在加载索引快照...".to_string(),
            IndexStatus::Scanning => "正在后台构建索引...".to_string(),
            IndexStatus::Ready { count, elapsed_ms } => {
                if *elapsed_ms > 0 {
                    format!("自研索引就绪 · {count} 项 ({elapsed_ms}ms)")
                } else {
                    format!("自研索引就绪 · {count} 项")
                }
            }
        };

        div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(28.0))
            .px_4()
            .text_xs()
            .text_color(colors.text_muted)
            .child(if let Some((msg, is_err, _)) = &self.toast {
                div()
                    .text_color(if *is_err {
                        colors.danger
                    } else {
                        colors.accent
                    })
                    .child(msg.clone())
            } else if self.search.results.is_some() {
                div().child(if sel > 0 {
                    format!("搜索结果 · 共 {total} 项 · 已选 {sel} 项")
                } else {
                    format!("搜索结果 · 共 {total} 项")
                })
            } else if self.tab_bar.active().is_bookmarks_tab() {
                div().child(format!(
                    "收藏夹 · 共 {} 条书签",
                    self.services.bookmarks.read().items.len()
                ))
            } else if self.tab_bar.active().is_sessions_tab() {
                div().child(format!(
                    "会话记录 · 共 {} 个标签（{} 个固定）",
                    self.tab_bar.tabs.len(),
                    self.tab_bar.pinned_count()
                ))
            } else {
                div().child(if sel > 0 {
                    format!("共 {total} 项 · 已选 {sel} 项")
                } else {
                    format!("共 {total} 项")
                })
            })
            .child(index_text)
    }
}
