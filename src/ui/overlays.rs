use crate::fs::{ConflictAction, ConflictResolution, TransferOp, delete_permanently};
use crate::macos::{open_in_terminal, reveal_in_finder};
use crate::ui::actions::{CopyFiles, CutFiles, TrashSelected};
use crate::ui::theme::ThemeColors;
use crate::ui::workspace::{ContextMenuState, WorkspaceView};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels,
    Point, Styled, Window, div, px,
};

impl WorkspaceView {
    /// 渲染顺序严格由底到顶：传输浮层 < 设置弹窗 < 永久删除确认 < 冲突确认 < 右键菜单，
    /// 与 `on_escape` 及焦点回收优先级保持完全一致
    pub(crate) fn render_overlays(
        &self,
        colors: ThemeColors,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut layers = Vec::new();
        if let Some(el) = self.render_transfer_pill(colors, cx) {
            layers.push(el);
        }
        if let Some(el) = self.render_settings_modal(colors, cx) {
            layers.push(el);
        }
        if let Some(el) = self.render_perm_delete_dialog(colors, cx) {
            layers.push(el);
        }
        if let Some(el) = self.render_conflict_dialog(colors, cx) {
            layers.push(el);
        }
        if let Some(el) = self.render_context_menu(colors, window, cx) {
            layers.push(el);
        }
        layers
    }

    fn render_transfer_pill(
        &self,
        colors: ThemeColors,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let prog = self.active_transfers.values().next()?;
        let job_id = prog.job_id;
        let pct = if prog.total_bytes > 0 {
            ((prog.completed_bytes as f32 / prog.total_bytes as f32) * 100.0).clamp(0.0, 100.0)
        } else {
            100.0
        };
        let op_label = match prog.op {
            TransferOp::Copy => "正在复制",
            TransferOp::Move => "正在移动",
        };

        Some(
            div()
                .absolute()
                .right_4()
                .bottom(px(36.0))
                .w(px(330.0))
                .p_3()
                .rounded(px(14.0))
                .bg(colors.surface_bg)
                .border_1()
                .border_color(colors.glass_border_strong)
                .shadow(colors.panel_shadows())
                .occlude()
                .flex()
                .flex_col()
                .gap_2()
                .text_xs()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(format!(
                            "{op_label} ({}/{})：{}",
                            prog.done_items + 1,
                            prog.total_items,
                            prog.current_item
                        ))
                        .child(
                            div()
                                .id("cancel-transfer")
                                .text_color(colors.danger)
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, _| {
                                        this.services.transfers.cancel_job(job_id);
                                    }),
                                )
                                .child("取消"),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(6.0))
                        .rounded_full()
                        .bg(colors.border)
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(pct / 100.0))
                                .rounded_full()
                                .bg(colors.accent),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_context_menu(
        &self,
        colors: ThemeColors,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.context_menu.clone()?;
        let menu_btn = |id: &'static str, label: &'static str, danger: bool| {
            div()
                .id(id)
                .px_3()
                .py_1p5()
                .rounded_md()
                .text_xs()
                .text_color(if danger {
                    colors.danger
                } else {
                    colors.text_primary
                })
                .hover(|s| s.bg(colors.row_hover_bg))
                .cursor_pointer()
                .child(label)
        };

        let (pos, items): (Point<Pixels>, Vec<AnyElement>) = match menu {
            ContextMenuState::Tab { tab_id, position } => {
                let tab_snapshot = self.tab_bar.tabs.iter().find(|t| t.id == tab_id);
                let pinned = tab_snapshot.map(|t| t.pinned).unwrap_or(false);
                let is_dir = tab_snapshot.is_some_and(|t| t.is_directory_tab());
                let tab_addr = tab_snapshot
                    .map(|t| t.address_display())
                    .unwrap_or_default();
                let tab_dir = tab_snapshot.map(|t| t.current_dir().clone());
                let is_bookmarked = is_dir
                    && tab_dir
                        .as_ref()
                        .is_some_and(|d| self.services.bookmarks.read().find_by_path(d).is_some());

                let mut tab_items = vec![
                    menu_btn(
                        "cm-pin",
                        if pinned {
                            "取消固定标签"
                        } else {
                            "固定标签页"
                        },
                        false,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            this.toggle_pin_tab(tab_id, cx);
                        }),
                    )
                    .into_any_element(),
                    menu_btn("cm-copy-addr", "复制绝对路径", false)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.context_menu = None;
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    tab_addr.clone(),
                                ));
                                this.show_toast("已复制标签页路径", false, cx);
                            }),
                        )
                        .into_any_element(),
                ];

                if is_dir && let Some(dir) = tab_dir {
                    tab_items.push(
                        menu_btn(
                            "cm-bookmark",
                            if is_bookmarked {
                                "从收藏夹移除"
                            } else {
                                "添加到收藏夹"
                            },
                            false,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.context_menu = None;
                                this.toggle_bookmark_path(dir.clone(), cx);
                            }),
                        )
                        .into_any_element(),
                    );
                }

                tab_items.extend([
                    menu_btn("cm-dup", "复制标签页", false)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.tab_bar.duplicate_tab(tab_id);
                                this.context_menu = None;
                                this.reload_active_tab(cx);
                                this.save_session_or_toast(cx);
                            }),
                        )
                        .into_any_element(),
                    menu_btn("cm-close-other", "关闭其他标签页", false)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                let prev_active = this.tab_bar.active_id;
                                this.tab_bar.close_other_tabs(tab_id);
                                this.context_menu = None;
                                if let Some(edit_id) = this.session_editing_tab_id
                                    && !this.tab_bar.tabs.iter().any(|t| t.id == edit_id)
                                {
                                    this.session_editing_tab_id = None;
                                }
                                if this.tab_bar.active_id != prev_active {
                                    this.reload_active_tab(cx);
                                } else {
                                    cx.notify();
                                }
                                this.sync_watched_dirs();
                                this.save_session_or_toast(cx);
                            }),
                        )
                        .into_any_element(),
                    menu_btn("cm-close-right", "关闭右侧标签页", false)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                let prev_active = this.tab_bar.active_id;
                                this.tab_bar.close_tabs_to_right(tab_id);
                                this.context_menu = None;
                                if let Some(edit_id) = this.session_editing_tab_id
                                    && !this.tab_bar.tabs.iter().any(|t| t.id == edit_id)
                                {
                                    this.session_editing_tab_id = None;
                                }
                                if this.tab_bar.active_id != prev_active {
                                    this.reload_active_tab(cx);
                                } else {
                                    cx.notify();
                                }
                                this.sync_watched_dirs();
                                this.save_session_or_toast(cx);
                            }),
                        )
                        .into_any_element(),
                ]);
                (position, tab_items)
            }
            ContextMenuState::Entry {
                path,
                is_browsable_dir,
                position,
            } => {
                let mut list = Vec::new();
                let p1 = path.clone();
                list.push(
                    menu_btn("em-open", "打开 (Enter)", false)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.context_menu = None;
                                this.navigate_to(p1.clone(), false, cx);
                            }),
                        )
                        .into_any_element(),
                );
                if is_browsable_dir {
                    let p2 = path.clone();
                    list.push(
                        menu_btn("em-newtab", "在新标签页打开", false)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.context_menu = None;
                                    this.navigate_to(p2.clone(), true, cx);
                                }),
                            )
                            .into_any_element(),
                    );
                    let p_bm = path.clone();
                    let is_bm = self.services.bookmarks.read().find_by_path(&path).is_some();
                    list.push(
                        menu_btn(
                            "em-bookmark",
                            if is_bm {
                                "从收藏夹移除"
                            } else {
                                "添加到收藏夹"
                            },
                            false,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.context_menu = None;
                                this.toggle_bookmark_path(p_bm.clone(), cx);
                            }),
                        )
                        .into_any_element(),
                    );
                }
                let p3 = path.clone();
                list.push(
                    menu_btn("em-rename", "重命名 (F2)", false)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                this.context_menu = None;
                                this.start_rename(p3.clone(), window, cx);
                            }),
                        )
                        .into_any_element(),
                );
                list.push(
                    menu_btn("em-copy", "复制 (⌘C)", false)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, w, cx| {
                                this.context_menu = None;
                                this.on_copy_files(&CopyFiles, w, cx);
                            }),
                        )
                        .into_any_element(),
                );
                list.push(
                    menu_btn("em-cut", "剪切 (⌘X)", false)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, w, cx| {
                                this.context_menu = None;
                                this.on_cut_files(&CutFiles, w, cx);
                            }),
                        )
                        .into_any_element(),
                );
                let p4 = path.clone();
                list.push(
                    menu_btn("em-copypath", "复制完整路径", false)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.context_menu = None;
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    p4.display().to_string(),
                                ));
                                this.show_toast("已复制完整路径", false, cx);
                            }),
                        )
                        .into_any_element(),
                );
                let p5 = path.clone();
                list.push(
                    menu_btn("em-term", "在终端中打开", false)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.context_menu = None;
                                open_in_terminal(&p5);
                                cx.notify();
                            }),
                        )
                        .into_any_element(),
                );
                let p6 = path.clone();
                list.push(
                    menu_btn("em-finder", "在 Finder 中显示", false)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.context_menu = None;
                                reveal_in_finder(&p6);
                                cx.notify();
                            }),
                        )
                        .into_any_element(),
                );
                list.push(
                    menu_btn("em-trash", "移入废纸篓 (⌘⌫)", true)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, w, cx| {
                                this.context_menu = None;
                                this.on_trash_selected(&TrashSelected, w, cx);
                            }),
                        )
                        .into_any_element(),
                );
                (position, list)
            }
        };

        let menu_w = 180.0_f32;
        let menu_h = (items.len() as f32) * 30.0 + 12.0;
        let vp = window.viewport_size();
        let max_x = (f32::from(vp.width) - menu_w - 8.0).max(8.0);
        let max_y = (f32::from(vp.height) - menu_h - 8.0).max(8.0);
        let clamped_x = f32::from(pos.x).clamp(8.0, max_x);
        let clamped_y = f32::from(pos.y).clamp(8.0, max_y);

        // 全屏透明遮罩拦截外部点击关闭菜单，菜单本体用 .occlude() 阻断事件穿透到底层文件行
        Some(
            div()
                .id("context-menu-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id("context-menu-panel")
                        .absolute()
                        .left(px(clamped_x))
                        .top(px(clamped_y))
                        .w(px(menu_w))
                        .p_1p5()
                        .rounded(px(12.0))
                        .bg(colors.surface_bg)
                        .border_1()
                        .border_color(colors.glass_border_strong)
                        .shadow(colors.panel_shadows())
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .flex()
                        .flex_col()
                        .children(items),
                )
                .into_any_element(),
        )
    }

    fn render_conflict_dialog(
        &self,
        colors: ThemeColors,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let prompt = self.conflict_queue.front()?;
        let file_name = prompt
            .destination
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let apply_all = self.conflict_apply_all;

        let action_btn =
            |id: &'static str, label: &'static str, action: ConflictAction, primary: bool| {
                div()
                    .id(id)
                    .px_3()
                    .py_1p5()
                    .rounded_full()
                    .text_xs()
                    .bg(if primary {
                        colors.selection_gradient()
                    } else {
                        colors.control_bg.into()
                    })
                    .border_1()
                    .border_color(if primary {
                        colors.glass_border_strong
                    } else {
                        colors.border
                    })
                    .text_color(if primary {
                        colors.accent_fg
                    } else {
                        colors.text_primary
                    })
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            if let Some(p) = this.conflict_queue.pop_front() {
                                let _ = p.responder.send(ConflictResolution {
                                    action,
                                    apply_to_all: this.conflict_apply_all,
                                });
                            }
                            this.conflict_apply_all = false;
                            cx.notify();
                        }),
                    )
                    .child(label)
            };

        Some(
            div()
                .absolute()
                .inset_0()
                .bg(colors.backdrop)
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(420.0))
                        .p_5()
                        .rounded(px(16.0))
                        .bg(colors.surface_bg)
                        .border_1()
                        .border_color(colors.glass_border_strong)
                        .shadow(colors.panel_shadows())
                        .occlude()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child("发现同名文件冲突"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(colors.text_muted)
                                .child(format!("目标位置已存在「{file_name}」，请选择处理方式：")),
                        )
                        .child(
                            div()
                                .id("conflict-apply-all")
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_xs()
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.conflict_apply_all = !this.conflict_apply_all;
                                        cx.notify();
                                    }),
                                )
                                .child(if apply_all { "☑" } else { "☐" })
                                .child("对本次任务剩余冲突全部应用"),
                        )
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .child(action_btn("cf-skip", "跳过", ConflictAction::Skip, false))
                                .child(action_btn(
                                    "cf-keep",
                                    "保留两者",
                                    ConflictAction::KeepBoth,
                                    true,
                                ))
                                .child(action_btn(
                                    "cf-overwrite",
                                    "覆盖",
                                    ConflictAction::Overwrite,
                                    false,
                                )),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_perm_delete_dialog(
        &self,
        colors: ThemeColors,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let paths = self.confirm_perm_delete.as_ref()?;
        let count = paths.len();
        Some(
            div()
                .absolute()
                .inset_0()
                .bg(colors.backdrop)
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(380.0))
                        .p_5()
                        .rounded(px(16.0))
                        .bg(colors.surface_bg)
                        .border_1()
                        .border_color(colors.glass_border_strong)
                        .shadow(colors.panel_shadows())
                        .occlude()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child("确认永久删除？"),
                        )
                        .child(div().text_xs().text_color(colors.text_muted).child(format!(
                            "将彻底删除选中的 {count} 个项目，不经过废纸篓且无法恢复。"
                        )))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .child(
                                    div()
                                        .id("perm-cancel")
                                        .px_3()
                                        .py_1p5()
                                        .rounded_full()
                                        .text_xs()
                                        .bg(colors.control_bg)
                                        .border_1()
                                        .border_color(colors.border)
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, window, cx| {
                                                this.confirm_perm_delete = None;
                                                window.focus(&this.focus_handle, cx);
                                                cx.notify();
                                            }),
                                        )
                                        .child("取消"),
                                )
                                .child(
                                    div()
                                        .id("perm-confirm")
                                        .px_3()
                                        .py_1p5()
                                        .rounded_full()
                                        .text_xs()
                                        .bg(colors.danger)
                                        .text_color(colors.accent_fg)
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                if let Some(list) = this.confirm_perm_delete.take()
                                                {
                                                    let index =
                                                        std::sync::Arc::clone(&this.services.index);
                                                    let origin_tab_id = this.tab_bar.active_id;
                                                    this.show_toast(
                                                        "正在后台永久删除...",
                                                        false,
                                                        cx,
                                                    );
                                                    // 递归删除与索引移除均在后台顺序执行，完成后仅在仍停留于原标签页时刷新
                                                    cx.spawn(async move |this, cx| {
                                                        let res = cx
                                                            .background_executor()
                                                            .spawn(async move {
                                                                delete_permanently(&list)?;
                                                                for p in &list {
                                                                    index.remove_path(p);
                                                                }
                                                                Ok::<(), anyhow::Error>(())
                                                            })
                                                            .await;
                                                        let _ = this.update(cx, |this, cx| {
                                                            if this.tab_bar.active_id
                                                                == origin_tab_id
                                                            {
                                                                this.refresh_after_mutation(cx);
                                                            }
                                                            match res {
                                                                Ok(()) => {
                                                                    this.show_toast(
                                                                        "已永久删除选中项目",
                                                                        false,
                                                                        cx,
                                                                    );
                                                                }
                                                                Err(e) => {
                                                                    this.show_toast(
                                                                        e.to_string(),
                                                                        true,
                                                                        cx,
                                                                    );
                                                                }
                                                            }
                                                        });
                                                    })
                                                    .detach();
                                                }
                                            }),
                                        )
                                        .child("永久删除"),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_settings_modal(
        &self,
        colors: ThemeColors,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.show_settings {
            return None;
        }
        let cfg = self.services.config.read().clone();
        Some(
            div()
                .absolute()
                .inset_0()
                .bg(colors.backdrop)
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(520.0))
                        .p_5()
                        .rounded(px(16.0))
                        .bg(colors.surface_bg)
                        .border_1()
                        .border_color(colors.glass_border_strong)
                        .shadow(colors.panel_shadows())
                        .occlude()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .text_xs()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .child("自研全局搜索引擎设置（零 Spotlight）"),
                                )
                                .child(
                                    div()
                                        .id("close-settings")
                                        .px_2()
                                        .py_0p5()
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(colors.row_hover_bg))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, window, cx| {
                                                this.show_settings = false;
                                                window.focus(&this.focus_handle, cx);
                                                cx.notify();
                                            }),
                                        )
                                        .child("关闭"),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_color(colors.text_muted).child("索引根路径"))
                                .children(cfg.index_roots.into_iter().enumerate().map(
                                    |(i, root)| {
                                        let r = root.clone();
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .px_2()
                                            .py_1()
                                            .rounded_sm()
                                            .bg(colors.sidebar_bg)
                                            .child(root.display().to_string())
                                            .child(
                                                div()
                                                    .id(("rm-root", i))
                                                    .text_color(colors.danger)
                                                    .cursor_pointer()
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(move |this, _, _, cx| {
                                                            let target = r.clone();
                                                            this.update_index_config(
                                                                |c| {
                                                                    c.index_roots
                                                                        .retain(|x| x != &target)
                                                                },
                                                                "已移除索引目录并重建索引",
                                                                cx,
                                                            );
                                                        }),
                                                    )
                                                    .child("移除"),
                                            )
                                    },
                                ))
                                .child(
                                    div()
                                        .px_2()
                                        .py_1()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(colors.border)
                                        .child(self.add_root_input.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_color(colors.text_muted).child("排除目录规则"))
                                .child(div().flex().flex_wrap().gap_1().children(
                                    cfg.excluded_dirs.into_iter().enumerate().map(|(i, rule)| {
                                        let rule_clone = rule.clone();
                                        div()
                                            .id(("rm-ex", i))
                                            .px_2()
                                            .py_0p5()
                                            .rounded_md()
                                            .bg(colors.sidebar_bg)
                                            .border_1()
                                            .border_color(colors.border)
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _, cx| {
                                                    let target = rule_clone.clone();
                                                    this.update_index_config(
                                                        |c| {
                                                            c.excluded_dirs.retain(|x| x != &target)
                                                        },
                                                        "已移除排除规则并重建索引",
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .child(format!("{rule} ×"))
                                    }),
                                ))
                                .child(
                                    div()
                                        .px_2()
                                        .py_1()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(colors.border)
                                        .child(self.add_exclude_input.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .pt_2()
                                .border_t_1()
                                .border_color(colors.border)
                                .child(format!(
                                    "当前已索引 {} 条路径",
                                    self.services.index.entry_count()
                                ))
                                .child(
                                    div()
                                        .id("rebuild-index-btn")
                                        .px_3()
                                        .py_1p5()
                                        .rounded_full()
                                        .bg(colors.selection_gradient())
                                        .border_1()
                                        .border_color(colors.glass_border_strong)
                                        .text_color(colors.accent_fg)
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.services.index.spawn_background_rebuild();
                                                this.show_toast(
                                                    "已触发后台全量重建索引",
                                                    false,
                                                    cx,
                                                );
                                            }),
                                        )
                                        .child("立即重建索引"),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}
