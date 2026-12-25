use super::{DragPreview, DraggedFiles, WorkspaceView};
use crate::fs::TransferOp;
use crate::macos::{open_full_disk_access_settings, open_path};
use crate::model::{SortColumn, SortOrder, format_size, format_time};
use crate::ui::theme::ThemeColors;
use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, SharedString, Styled, Window, div, prelude::*, px, uniform_list,
};
use std::sync::Arc;

impl WorkspaceView {
    pub(super) fn render_empty_or_error_state(
        &self,
        colors: ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.search.results.is_none()
            && let Some(err) = &self.load_error
        {
            if err.is_permission_denied {
                let is_trash = err.path.file_name().and_then(|n| n.to_str()) == Some(".Trash");
                let target_path = err.path.clone();
                let title = if is_trash {
                    "需要「完全磁盘访问权限」以查看废纸篓"
                } else {
                    "无权限读取此目录"
                };
                let detail = if is_trash {
                    "macOS 系统安全机制（TCC）限制第三方应用直接读取 ~/.Trash。请在「系统设置 → 隐私与安全性 → 完全磁盘访问权限」中勾选 Reveal 并重启应用；若更新重新编译后仍无权限，请先在列表中点击「−」移除旧条目再重新添加。"
                } else {
                    "macOS 限制了当前应用访问该路径，可在系统设置授权或在 Finder 中打开查看。"
                };
                return div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_6()
                    .child(
                        div()
                            .w(px(440.0))
                            .p_5()
                            .rounded(px(16.0))
                            .bg(colors.surface_bg)
                            .border_1()
                            .border_color(colors.glass_border_strong)
                            .shadow(colors.panel_shadows())
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_3()
                            .child(self.render_sf_icon(
                                if is_trash {
                                    "trash.slash.fill"
                                } else {
                                    "lock.shield.fill"
                                },
                                colors.accent_rgb,
                                32.0,
                                "🔒",
                            ))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(colors.text_primary)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_center()
                                    .text_color(colors.text_muted)
                                    .child(detail),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .pt_1()
                                    .child(
                                        div()
                                            .id("btn-open-fda-settings")
                                            .px_3()
                                            .py_1p5()
                                            .rounded_full()
                                            .bg(colors.selection_gradient())
                                            .border_1()
                                            .border_color(colors.glass_border_strong)
                                            .text_xs()
                                            .text_color(colors.accent_fg)
                                            .cursor_pointer()
                                            .on_mouse_down(MouseButton::Left, |_, _, _| {
                                                open_full_disk_access_settings();
                                            })
                                            .child("前往系统设置授权"),
                                    )
                                    .child(
                                        div()
                                            .id("btn-open-in-finder")
                                            .px_3()
                                            .py_1p5()
                                            .rounded_full()
                                            .bg(colors.control_bg)
                                            .border_1()
                                            .border_color(colors.glass_border)
                                            .text_xs()
                                            .text_color(colors.text_primary)
                                            .hover(|s| s.bg(colors.control_hover_bg))
                                            .cursor_pointer()
                                            .on_mouse_down(MouseButton::Left, move |_, _, _| {
                                                open_path(&target_path);
                                            })
                                            .child("在 Finder 中打开"),
                                    )
                                    .child(
                                        div()
                                            .id("btn-retry-load-dir")
                                            .px_3()
                                            .py_1p5()
                                            .rounded_full()
                                            .bg(colors.control_bg)
                                            .border_1()
                                            .border_color(colors.glass_border)
                                            .text_xs()
                                            .text_color(colors.text_primary)
                                            .hover(|s| s.bg(colors.control_hover_bg))
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    this.reload_active_tab(cx);
                                                }),
                                            )
                                            .child("重新读取"),
                                    ),
                            ),
                    )
                    .into_any_element();
            }
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(colors.text_muted)
                .child(err.message.clone())
                .into_any_element();
        }

        let msg = if self.search.results.is_some() {
            "无匹配搜索结果"
        } else {
            "此文件夹为空"
        };
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(colors.text_muted)
            .child(msg)
            .into_any_element()
    }

    pub(super) fn render_list_view(
        &self,
        colors: ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_search = self.search.results.is_some();
        let sort = self.tab_bar.active().sort;
        let item_count = self.visible_len();

        let sort_header = |id: &'static str, label: &'static str, col: SortColumn| {
            let arrow = if sort.column == col {
                match sort.order {
                    SortOrder::Asc => " ↑",
                    SortOrder::Desc => " ↓",
                }
            } else {
                ""
            };
            div()
                .id(id)
                .cursor_pointer()
                .hover(|s| s.text_color(colors.text_primary))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.tab_bar.active_mut().sort.toggle_column(col);
                        let s = this.tab_bar.active().sort;
                        s.sort_entries(&mut this.entries);
                        if let Some(res) = &mut this.search.results {
                            res.hits.sort_by(|a, b| s.compare(&a.entry, &b.entry));
                        }
                        cx.notify();
                    }),
                )
                .child(format!("{label}{arrow}"))
        };

        div()
            .flex_1()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(32.0))
                    .px_4()
                    .gap_2()
                    .border_b_1()
                    .border_color(colors.border)
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(colors.text_muted)
                    .child(
                        div()
                            .flex_1()
                            .child(sort_header("sort-name", "名称", SortColumn::Name)),
                    )
                    .child(div().w(px(90.0)).text_right().child(sort_header(
                        "sort-size",
                        "大小",
                        SortColumn::Size,
                    )))
                    .child(div().w(px(150.0)).text_right().child(if is_search {
                        div().child("所在路径").into_any_element()
                    } else {
                        sort_header("sort-mod", "修改时间", SortColumn::Modified).into_any_element()
                    }))
                    .child(div().w(px(100.0)).text_right().child(sort_header(
                        "sort-kind",
                        "类型",
                        SortColumn::Kind,
                    ))),
            )
            .child(if item_count == 0 {
                self.render_empty_or_error_state(colors, cx)
            } else {
                let cut_paths = Arc::new(self.services.clipboard.cut_paths_snapshot());
                let has_trailing_space = self.can_open_directory_context_menu();
                let list_rows = item_count + usize::from(has_trailing_space);
                let list_el = uniform_list(
                    "file-list",
                    list_rows,
                    cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                        let entry_end = range.end.min(item_count);
                        let entries = if range.start < entry_end {
                            this.visible_slice_cloned(range.start, entry_end - range.start)
                        } else {
                            Vec::new()
                        };
                        // 整批仅计算一次多选拖拽列表，用 Arc 共享避免大目录全选时逐行克隆 Vec
                        let shared_selected = Arc::new(this.selected_drag_items());

                        let mut rows = Vec::with_capacity(range.end - range.start);
                        for (offset, entry) in entries.into_iter().enumerate() {
                            let idx = range.start + offset;
                            let path = entry.path.clone();
                            let browsable = entry.is_browsable_dir();
                            let is_selected = this.tab_bar.active().selected.contains(&path);
                            let is_cut = cut_paths.contains(&path);
                            let is_renaming = this.renaming_path.as_ref() == Some(&path);
                            let icon_el = this.render_file_icon(&entry, 22.0, false, colors, cx);

                            let drag_items = if is_selected && !shared_selected.is_empty() {
                                Arc::clone(&shared_selected)
                            } else {
                                Arc::new(vec![(path.clone(), entry.is_dir)])
                            };
                            let drag_label = if drag_items.len() > 1 {
                                format!("{} 个项目", drag_items.len())
                            } else {
                                entry.name.clone()
                            };
                            let drag_payload = DraggedFiles {
                                items: drag_items,
                                label: SharedString::from(drag_label),
                            };

                            let text_col = if is_selected {
                                colors.selection_text
                            } else {
                                colors.text_primary
                            };
                            let muted_col = if is_selected {
                                colors.selection_text
                            } else {
                                colors.text_muted
                            };

                            let parent_label = path
                                .parent()
                                .map(|p| p.display().to_string())
                                .unwrap_or_default();

                            let p_click = path.clone();
                            let p_rclick = path.clone();
                            let p_drop = path.clone();

                            let name_content = if is_renaming {
                                div()
                                    .flex_1()
                                    .flex()
                                    .items_center()
                                    .gap_2p5()
                                    .overflow_hidden()
                                    .child(icon_el)
                                    .child(
                                        div()
                                            .flex_1()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_md()
                                            .bg(colors.surface_bg)
                                            .border_1()
                                            .border_color(colors.accent)
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .child(this.rename_input.clone()),
                                    )
                                    .into_any_element()
                            } else {
                                let mut handle = div()
                                    .id(("row-drag-handle", idx))
                                    .flex()
                                    .items_center()
                                    .gap_2p5()
                                    .max_w_full()
                                    .overflow_hidden()
                                    .child(icon_el)
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .whitespace_nowrap()
                                            .child(entry.name.clone()),
                                    );
                                if !is_selected {
                                    handle = handle
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, _| {
                                                this.pointer_on_drag_handle = true;
                                            }),
                                        )
                                        .on_drag(drag_payload.clone(), |drag, _, _, cx| {
                                            cx.new(|_| DragPreview {
                                                label: drag.label.clone(),
                                            })
                                        })
                                        .external_drag_payload(|drag: &DraggedFiles, _, _| {
                                            drag.to_external_payload()
                                        });
                                }
                                div()
                                    .flex_1()
                                    .flex()
                                    .items_center()
                                    .overflow_hidden()
                                    .child(handle)
                                    .into_any_element()
                            };

                            let mut row = div()
                                .id(("row", idx))
                                .w_full()
                                .px_1p5()
                                .py(px(1.5))
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .h(px(31.0))
                                        .px_2p5()
                                        .gap_2p5()
                                        .rounded(px(8.0))
                                        .when(is_selected, |d| {
                                            d.bg(colors.selection_gradient())
                                                .shadow(colors.pill_shadows())
                                        })
                                        .when(!is_selected, |d| {
                                            d.bg(if idx % 2 == 1 {
                                                colors.row_alt_bg
                                            } else {
                                                gpui::transparent_black()
                                            })
                                            .hover(|s| s.bg(colors.row_hover_bg))
                                        })
                                        .text_xs()
                                        .text_color(text_col)
                                        .when(is_cut, |d| d.opacity(0.45))
                                        .cursor_pointer()
                                        .child(name_content)
                                        .child(
                                            div()
                                                .w(px(90.0))
                                                .text_right()
                                                .text_color(muted_col)
                                                .child(format_size(entry.size, entry.is_dir)),
                                        )
                                        .child(
                                            div()
                                                .w(px(150.0))
                                                .text_right()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .whitespace_nowrap()
                                                .text_color(muted_col)
                                                .child(if is_search {
                                                    parent_label
                                                } else {
                                                    format_time(entry.modified)
                                                }),
                                        )
                                        .child(
                                            div()
                                                .w(px(100.0))
                                                .text_right()
                                                .text_color(muted_col)
                                                .child(entry.kind_label()),
                                        ),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, _| {
                                        this.pointer_on_entry = true;
                                        if is_selected {
                                            this.pointer_on_drag_handle = true;
                                        }
                                    }),
                                )
                                .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                                    this.handle_entry_click(idx, p_click.clone(), ev, window, cx);
                                }))
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        this.handle_entry_right_click(
                                            idx,
                                            p_rclick.clone(),
                                            ev,
                                            window,
                                            cx,
                                        );
                                    }),
                                );

                            if is_selected {
                                row = row
                                    .on_drag(drag_payload, |drag, _, _, cx| {
                                        cx.new(|_| DragPreview {
                                            label: drag.label.clone(),
                                        })
                                    })
                                    .external_drag_payload(|drag: &DraggedFiles, _, _| {
                                        drag.to_external_payload()
                                    });
                            }

                            if browsable {
                                row = row
                                    .drag_over::<DraggedFiles>(move |style, _, _, _| {
                                        style.rounded(px(8.0)).bg(colors.accent.opacity(0.28))
                                    })
                                    .on_drop(cx.listener(
                                        move |this, drag: &DraggedFiles, window, cx| {
                                            let op = if window.modifiers().alt {
                                                TransferOp::Copy
                                            } else {
                                                TransferOp::Move
                                            };
                                            this.submit_transfer(op, drag.paths(), p_drop.clone());
                                            cx.notify();
                                        },
                                    ));
                            }

                            rows.push(row);
                        }
                        if has_trailing_space && range.end > item_count {
                            rows.push(div().id("list-trailing-space").w_full().h(px(64.0)));
                        }
                        rows
                    }),
                )
                .track_scroll(&self.list_scroll)
                .flex_1();

                let marquee_box = self.active_marquee_overlay_rect().map(|(x, y, w, h)| {
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(w))
                        .h(px(h))
                        .rounded(px(4.0))
                        .bg(colors.accent.opacity(0.16))
                        .border_1()
                        .border_color(colors.accent.opacity(0.85))
                });

                div()
                    .relative()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                            this.handle_file_area_mouse_down(ev, window, cx);
                        }),
                    )
                    .child(list_el)
                    .when_some(marquee_box, |d, box_el| d.child(box_el))
                    .into_any_element()
            })
            .into_any_element()
    }

    pub(super) fn render_grid_view(
        &mut self,
        colors: ThemeColors,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = self.visible_len();
        if count == 0 {
            return self.render_empty_or_error_state(colors, cx);
        }

        let content_width = f32::from(window.viewport_size().width)
            - if self.sidebar_visible { 220.0 } else { 20.0 };
        let cols = ((content_width / 128.0).floor() as usize).clamp(2, 10);
        self.last_grid_cols = cols;
        let row_count = count.div_ceil(cols);

        let cut_paths = Arc::new(self.services.clipboard.cut_paths_snapshot());
        let has_trailing_space = self.can_open_directory_context_menu();
        let grid_rows = row_count + usize::from(has_trailing_space);
        let grid_el = uniform_list(
            "file-grid",
            grid_rows,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                // 仅按当前可见行范围切片克隆，确保大目录下网格视图保持 O(可见项) 虚拟滚动
                let data_end = range.end.min(row_count);
                let visible_slice = if range.start < data_end {
                    let slice_start = range.start * cols;
                    let slice_len = (data_end - range.start) * cols;
                    this.visible_slice_cloned(slice_start, slice_len)
                } else {
                    Vec::new()
                };
                let shared_selected = Arc::new(this.selected_drag_items());
                let mut rows = Vec::with_capacity(range.end - range.start);

                for (rel_row, row_idx) in range.enumerate() {
                    if row_idx >= row_count {
                        if has_trailing_space {
                            rows.push(div().w_full().h(px(128.0)));
                        }
                        continue;
                    }
                    let local_start = rel_row * cols;
                    if local_start >= visible_slice.len() {
                        break;
                    }
                    let local_end = (local_start + cols).min(visible_slice.len());
                    let mut cells = Vec::with_capacity(cols);

                    for (offset, entry) in visible_slice[local_start..local_end].iter().enumerate()
                    {
                        let idx = row_idx * cols + offset;
                        let path = entry.path.clone();
                        let browsable = entry.is_browsable_dir();
                        let is_selected = this.tab_bar.active().selected.contains(&path);
                        let is_cut = cut_paths.contains(&path);
                        let is_renaming = this.renaming_path.as_ref() == Some(&path);
                        let icon_el = this.render_file_icon(entry, 58.0, true, colors, cx);

                        let drag_items = if is_selected && !shared_selected.is_empty() {
                            Arc::clone(&shared_selected)
                        } else {
                            Arc::new(vec![(path.clone(), entry.is_dir)])
                        };
                        let drag_label = if drag_items.len() > 1 {
                            format!("{} 个项目", drag_items.len())
                        } else {
                            entry.name.clone()
                        };
                        let drag_payload = DraggedFiles {
                            items: drag_items,
                            label: SharedString::from(drag_label),
                        };

                        let p_click = path.clone();
                        let p_rclick = path.clone();
                        let p_drop = path.clone();

                        let mut cell = div()
                            .id(("grid-cell", idx))
                            .w(px(118.0))
                            .h(px(116.0))
                            .p_2()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .rounded(px(12.0))
                            .when(is_selected, |d| {
                                d.bg(colors.selection_gradient())
                                    .shadow(colors.pill_shadows())
                                    .text_color(colors.selection_text)
                            })
                            .when(!is_selected, |d| {
                                d.bg(gpui::transparent_black())
                                    .text_color(colors.text_primary)
                                    .hover(|s| s.bg(colors.row_hover_bg))
                            })
                            .when(is_cut, |d| d.opacity(0.45))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, _| {
                                    this.pointer_on_entry = true;
                                    this.pointer_on_drag_handle = true;
                                }),
                            )
                            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                                this.handle_entry_click(idx, p_click.clone(), ev, window, cx);
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.handle_entry_right_click(
                                        idx,
                                        p_rclick.clone(),
                                        ev,
                                        window,
                                        cx,
                                    );
                                }),
                            )
                            .on_drag(drag_payload, |drag, _, _, cx| {
                                cx.new(|_| DragPreview {
                                    label: drag.label.clone(),
                                })
                            })
                            .external_drag_payload(|drag: &DraggedFiles, _, _| {
                                drag.to_external_payload()
                            });

                        if browsable {
                            cell = cell
                                .drag_over::<DraggedFiles>(move |style, _, _, _| {
                                    style.bg(colors.accent).text_color(colors.accent_fg)
                                })
                                .on_drop(cx.listener(
                                    move |this, drag: &DraggedFiles, window, cx| {
                                        let op = if window.modifiers().alt {
                                            TransferOp::Copy
                                        } else {
                                            TransferOp::Move
                                        };
                                        this.submit_transfer(op, drag.paths(), p_drop.clone());
                                        cx.notify();
                                    },
                                ));
                        }

                        cells.push(cell.child(icon_el).child(if is_renaming {
                            div()
                                .w_full()
                                .px_1()
                                .rounded_md()
                                .bg(colors.surface_bg)
                                .border_1()
                                .border_color(colors.accent)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .text_xs()
                                .child(this.rename_input.clone())
                                .into_any_element()
                        } else {
                            div()
                                .w_full()
                                .text_xs()
                                .text_center()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(entry.name.clone())
                                .into_any_element()
                        }));
                    }

                    rows.push(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_1p5()
                            .children(cells),
                    );
                }
                rows
            }),
        )
        .track_scroll(&self.grid_scroll)
        .flex_1();

        let marquee_box = self.active_marquee_overlay_rect().map(|(x, y, w, h)| {
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w))
                .h(px(h))
                .rounded(px(4.0))
                .bg(colors.accent.opacity(0.16))
                .border_1()
                .border_color(colors.accent.opacity(0.85))
        });

        div()
            .relative()
            .flex_1()
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    this.handle_file_area_mouse_down(ev, window, cx);
                }),
            )
            .child(grid_el)
            .when_some(marquee_box, |d, box_el| d.child(box_el))
            .into_any_element()
    }
}
