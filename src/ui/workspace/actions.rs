use super::{WorkspaceView, is_browsable_dir};
use crate::config::WindowSession;
use crate::fs::create_unique_folder;
use crate::macos::open_path;
use crate::model::{SearchScope, ViewMode};
use crate::ui::actions::*;
use gpui::{Context, Focusable, Window};
use std::collections::HashSet;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct EscapeContext {
    pub has_context_menu: bool,
    pub has_conflict: bool,
    pub has_confirm_perm_delete: bool,
    pub show_settings: bool,
    pub has_inline_edit: bool,
    pub has_live_search: bool,
    pub is_pinned_search_tab: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EscapeTarget {
    ContextMenu,
    ConflictDialog,
    ConfirmPermDelete,
    SettingsModal,
    InlineEdit,
    LiveSearch,
    ClearSelection,
}

/// 按由顶到底的严格层级顺序决定 Esc 应关闭的目标（与 overlays.rs 渲染层级一致）
pub(super) fn resolve_escape_target(ctx: EscapeContext) -> EscapeTarget {
    if ctx.has_context_menu {
        EscapeTarget::ContextMenu
    } else if ctx.has_conflict {
        EscapeTarget::ConflictDialog
    } else if ctx.has_confirm_perm_delete {
        EscapeTarget::ConfirmPermDelete
    } else if ctx.show_settings {
        EscapeTarget::SettingsModal
    } else if ctx.has_inline_edit {
        EscapeTarget::InlineEdit
    } else if ctx.has_live_search && !ctx.is_pinned_search_tab {
        EscapeTarget::LiveSearch
    } else {
        EscapeTarget::ClearSelection
    }
}

impl WorkspaceView {
    pub(super) fn has_open_modal(&self) -> bool {
        self.show_settings || self.confirm_perm_delete.is_some() || !self.conflict_queue.is_empty()
    }

    pub(super) fn on_open_selected(
        &mut self,
        _: &OpenSelected,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab_bar.active().is_builtin_page() && self.search.results.is_none() {
            return;
        }
        let selected = self.selected_paths();
        if selected.is_empty() {
            return;
        }
        if selected.len() == 1 && is_browsable_dir(&selected[0]) {
            self.navigate_to(selected[0].clone(), false, cx);
        } else {
            for p in selected {
                open_path(&p);
            }
        }
    }

    pub(super) fn on_rename_selected(
        &mut self,
        _: &RenameSelected,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab_bar.active().is_builtin_page() && self.search.results.is_none() {
            return;
        }
        if let Some(first) = self.selected_paths().into_iter().next() {
            self.start_rename(first, window, cx);
        }
    }

    pub(super) fn on_quick_look(&mut self, _: &QuickLook, _: &mut Window, _cx: &mut Context<Self>) {
        if self.tab_bar.active().is_builtin_page() && self.search.results.is_none() {
            return;
        }
        let selected = self.selected_paths();
        self.services.quick_look.toggle(&selected);
    }

    pub(super) fn on_go_up(&mut self, _: &GoUp, _: &mut Window, cx: &mut Context<Self>) {
        if self.search.results.is_some() || !self.tab_bar.active().is_directory_tab() {
            return;
        }
        if self.tab_bar.active_mut().go_up() {
            self.reload_active_tab(cx);
            self.sync_watched_dirs();
            self.save_session_or_toast(cx);
        }
    }

    pub(super) fn on_go_back(&mut self, _: &GoBack, _: &mut Window, cx: &mut Context<Self>) {
        if self.tab_bar.active_mut().go_back() {
            self.reload_active_tab(cx);
            self.sync_watched_dirs();
            self.save_session_or_toast(cx);
        }
    }

    pub(super) fn on_go_forward(&mut self, _: &GoForward, _: &mut Window, cx: &mut Context<Self>) {
        if self.tab_bar.active_mut().go_forward() {
            self.reload_active_tab(cx);
            self.sync_watched_dirs();
            self.save_session_or_toast(cx);
        }
    }

    pub(super) fn on_new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.tab_bar.active().current_dir().clone();
        let vm = self.tab_bar.active().view_mode;
        self.tab_bar.open_directory_tab(dir, vm, true);
        self.reload_active_tab(cx);
        self.sync_watched_dirs();
        self.save_session_or_toast(cx);
        window.focus(&self.focus_handle, cx);
    }

    pub(super) fn on_close_tab(
        &mut self,
        _: &CloseTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.tab_bar.active_id;
        self.close_tab_by_id(id, false, None, window, cx);
    }

    pub(super) fn on_reopen_tab(
        &mut self,
        _: &ReopenTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab_bar.reopen_closed_tab().is_some() {
            self.reload_active_tab(cx);
            self.sync_watched_dirs();
            self.save_session_or_toast(cx);
            window.focus(&self.focus_handle, cx);
        }
    }

    pub(super) fn on_next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_bar.activate_next();
        self.reload_active_tab(cx);
        self.save_session_or_toast(cx);
        window.focus(&self.focus_handle, cx);
    }

    pub(super) fn on_prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_bar.activate_prev();
        self.reload_active_tab(cx);
        self.save_session_or_toast(cx);
        window.focus(&self.focus_handle, cx);
    }

    pub(super) fn select_tab_slot(
        &mut self,
        slot: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tab_bar.activate_slot(slot);
        self.reload_active_tab(cx);
        self.save_session_or_toast(cx);
        window.focus(&self.focus_handle, cx);
    }

    pub(super) fn on_new_window(&mut self, _: &NewWindow, _: &mut Window, cx: &mut Context<Self>) {
        let services = self.services.clone();
        let dir = self.tab_bar.active().current_dir().clone();
        let vm = self.tab_bar.active().view_mode;
        let session =
            WindowSession::from_tabs(&[crate::model::TabState::new_directory(1, dir, vm)], 0);
        cx.defer(move |cx| {
            WorkspaceView::open_window(services, Some(session), cx);
        });
    }

    pub(crate) fn on_new_folder(
        &mut self,
        _: &NewFolder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.tab_bar.active().is_directory_tab() || self.search.results.is_some() {
            self.show_toast("请先返回具体文件夹再新建文件夹", false, cx);
            return;
        }
        let dir = self.tab_bar.active().current_dir().clone();
        match create_unique_folder(&dir, "新建文件夹") {
            Ok(created) => {
                let index = Arc::clone(&self.services.index);
                let created_bg = created.clone();
                cx.background_executor()
                    .spawn(async move { index.upsert_path(&created_bg) })
                    .detach();
                self.reload_active_tab(cx);
                self.start_rename(created, window, cx);
            }
            Err(e) => self.show_toast(e.to_string(), true, cx),
        }
    }

    pub(super) fn on_focus_folder_search(
        &mut self,
        _: &FocusFolderSearch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_search(SearchScope::Folder, window, cx);
    }

    pub(super) fn on_focus_global_search(
        &mut self,
        _: &FocusGlobalSearch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab_bar.active().is_pinned_directory() {
            self.show_toast("当前标签已固定目录，仅支持搜索当前目录", false, cx);
            return;
        }
        self.focus_search(SearchScope::Global, window, cx);
    }

    pub(super) fn on_focus_address_bar(
        &mut self,
        _: &FocusAddressBar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab_bar.active().is_pinned_directory() {
            self.show_toast("当前标签已固定目录，地址栏已禁用", false, cx);
            window.focus(&self.focus_handle, cx);
            return;
        }
        let cur = self.tab_bar.active().address_display();
        self.path_input.update(cx, |i, cx| {
            i.set_value(cur, cx);
            i.select_all_text(cx);
        });
        let handle = self.path_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub(super) fn on_toggle_bookmark_bar(
        &mut self,
        _: &ToggleBookmarkBar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bookmark_bar_visible = !self.bookmark_bar_visible;
        {
            let mut cfg = self.services.config.write();
            cfg.bookmark_bar_visible = self.bookmark_bar_visible;
            let _ = cfg.save();
        }
        cx.notify();
    }

    pub(super) fn on_open_bookmarks(
        &mut self,
        _: &OpenBookmarks,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fallback = self.tab_bar.active().current_dir().clone();
        let vm = self.tab_bar.active().view_mode;
        self.tab_bar.open_or_activate_bookmarks(fallback, vm);
        self.reload_active_tab(cx);
        window.focus(&self.focus_handle, cx);
        self.save_session_or_toast(cx);
    }

    pub(super) fn on_toggle_bookmark_current(
        &mut self,
        _: &ToggleBookmarkCurrent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.tab_bar.active().is_directory_tab() {
            self.show_toast("仅文件夹标签页支持一键收藏", false, cx);
            return;
        }
        let dir = self.tab_bar.active().current_dir().clone();
        self.toggle_bookmark_path(dir, cx);
    }

    pub(super) fn on_open_sessions(
        &mut self,
        _: &OpenSessions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fallback = self.tab_bar.active().current_dir().clone();
        let vm = self.tab_bar.active().view_mode;
        self.tab_bar.open_or_activate_sessions(fallback, vm);
        self.reload_active_tab(cx);
        window.focus(&self.focus_handle, cx);
        self.save_session_or_toast(cx);
    }

    pub(super) fn on_toggle_sidebar(
        &mut self,
        _: &ToggleSidebar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_visible = !self.sidebar_visible;
        {
            let mut cfg = self.services.config.write();
            cfg.sidebar_visible = self.sidebar_visible;
            let _ = cfg.save();
        }
        cx.notify();
    }

    pub(super) fn on_toggle_hidden(
        &mut self,
        _: &ToggleHidden,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_hidden = !self.show_hidden;
        {
            let mut cfg = self.services.config.write();
            cfg.show_hidden = self.show_hidden;
            let _ = cfg.save();
        }
        self.reload_active_tab(cx);
    }

    pub(super) fn on_toggle_view_mode(
        &mut self,
        _: &ToggleViewMode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_marquee();
        let next = match self.tab_bar.active().view_mode {
            ViewMode::List => ViewMode::Grid,
            ViewMode::Grid => ViewMode::List,
        };
        self.tab_bar.active_mut().view_mode = next;
        {
            let mut cfg = self.services.config.write();
            cfg.default_view = next;
            let _ = cfg.save();
        }
        self.save_session_or_toast(cx);
        cx.notify();
    }

    pub(super) fn on_select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        if self.tab_bar.active().is_builtin_page() && self.search.results.is_none() {
            return;
        }
        let mut all = HashSet::with_capacity(self.visible_len());
        self.for_each_visible(|e| {
            all.insert(e.path.clone());
        });
        self.tab_bar.active_mut().selected = all;
        cx.notify();
    }

    pub(super) fn on_move_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        self.step_selection(-1, false, cx);
    }

    pub(super) fn on_move_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        self.step_selection(1, false, cx);
    }

    pub(super) fn on_extend_up(&mut self, _: &ExtendUp, _: &mut Window, cx: &mut Context<Self>) {
        self.step_selection(-1, true, cx);
    }

    pub(super) fn on_extend_down(
        &mut self,
        _: &ExtendDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_selection(1, true, cx);
    }

    /// 按由顶到底的严格层级顺序关闭浮层/编辑态：
    /// 右键菜单 > 冲突确认 > 永久删除确认 > 设置弹窗 > 重命名/路径编辑 > 实时搜索 > 清空选区
    pub(super) fn on_escape(
        &mut self,
        _: &EscapeAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_marquee();
        let sessions_edit_visible = self.tab_bar.active().is_sessions_tab()
            && self.search.results.is_none()
            && self.sessions_page.read(cx).is_editing();
        let target = resolve_escape_target(EscapeContext {
            has_context_menu: self.context_menu.is_some(),
            has_conflict: !self.conflict_queue.is_empty(),
            has_confirm_perm_delete: self.confirm_perm_delete.is_some(),
            show_settings: self.show_settings,
            has_inline_edit: self.renaming_path.is_some() || sessions_edit_visible,
            has_live_search: self.search.results.is_some(),
            is_pinned_search_tab: self.tab_bar.active().is_search_tab(),
        });
        match target {
            EscapeTarget::ContextMenu => {
                self.context_menu = None;
            }
            EscapeTarget::ConflictDialog => {
                if let Some(prompt) = self.conflict_queue.pop_front() {
                    let _ = prompt.responder.send(crate::fs::ConflictResolution {
                        action: crate::fs::ConflictAction::Skip,
                        apply_to_all: false,
                    });
                }
                self.conflict_apply_all = false;
                window.focus(&self.focus_handle, cx);
            }
            EscapeTarget::ConfirmPermDelete => {
                self.confirm_perm_delete = None;
                window.focus(&self.focus_handle, cx);
            }
            EscapeTarget::SettingsModal => {
                self.show_settings = false;
                window.focus(&self.focus_handle, cx);
            }
            EscapeTarget::InlineEdit => {
                self.renaming_path = None;
                self.sessions_page.update(cx, |p, _| p.clear_editing());
                window.focus(&self.focus_handle, cx);
            }
            EscapeTarget::LiveSearch => {
                self.clear_live_search(window, cx);
                return;
            }
            EscapeTarget::ClearSelection => {
                self.tab_bar.active_mut().clear_selection();
            }
        }
        cx.notify();
    }

    pub(super) fn on_pin_search_as_tab(
        &mut self,
        _: &PinSearchAsTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pin_current_search_as_tab(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_escape_target_enforces_strict_top_down_priority() {
        let all = EscapeContext {
            has_context_menu: true,
            has_conflict: true,
            has_confirm_perm_delete: true,
            show_settings: true,
            has_inline_edit: true,
            has_live_search: true,
            is_pinned_search_tab: false,
        };
        assert_eq!(resolve_escape_target(all), EscapeTarget::ContextMenu);
        assert_eq!(
            resolve_escape_target(EscapeContext {
                has_context_menu: false,
                ..all
            }),
            EscapeTarget::ConflictDialog
        );
        assert_eq!(
            resolve_escape_target(EscapeContext {
                has_context_menu: false,
                has_conflict: false,
                ..all
            }),
            EscapeTarget::ConfirmPermDelete
        );
        assert_eq!(
            resolve_escape_target(EscapeContext {
                has_context_menu: false,
                has_conflict: false,
                has_confirm_perm_delete: false,
                ..all
            }),
            EscapeTarget::SettingsModal
        );
        assert_eq!(
            resolve_escape_target(EscapeContext {
                has_context_menu: false,
                has_conflict: false,
                has_confirm_perm_delete: false,
                show_settings: false,
                ..all
            }),
            EscapeTarget::InlineEdit
        );
        assert_eq!(
            resolve_escape_target(EscapeContext {
                has_live_search: true,
                ..Default::default()
            }),
            EscapeTarget::LiveSearch
        );
        // 固定搜索 Tab 按 Esc 仅清空选区，不退出搜索结果页
        assert_eq!(
            resolve_escape_target(EscapeContext {
                has_live_search: true,
                is_pinned_search_tab: true,
                ..Default::default()
            }),
            EscapeTarget::ClearSelection
        );
        assert_eq!(
            resolve_escape_target(EscapeContext::default()),
            EscapeTarget::ClearSelection
        );
    }
}
