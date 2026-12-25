use super::{WorkspaceView, is_browsable_dir};
use crate::config::{SessionState, WindowSession, parse_user_path};
use crate::macos::open_path;
use crate::model::{SearchScope, TabBarModel, TabId, TabKind};
use crate::ui::actions::{OpenBookmarks, OpenSessions};
use crate::ui::pages::{SessionPageSnapshot, SessionTabRow};
use gpui::{Context, Window};
use std::path::{Path, PathBuf};

impl WorkspaceView {
    /// 统一的关闭标签入口（⌘W / 中键 / × 按钮 / 会话管理页删除共用，避免状态清理漂移）
    pub(crate) fn close_tab_by_id(
        &mut self,
        id: TabId,
        notify_when_last: bool,
        success_toast: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self
            .tab_bar
            .tabs
            .iter()
            .find(|t| t.id == id)
            .is_some_and(|t| t.pinned)
        {
            self.show_toast(
                "固定标签页受保护，点击图钉或右键取消固定后可关闭",
                false,
                cx,
            );
            return false;
        }
        let prev_active = self.tab_bar.active_id;
        if self.tab_bar.close_tab(id, false) {
            if self.tab_bar.active_id != prev_active {
                self.reload_active_tab(cx);
            } else {
                cx.notify();
            }
            self.sync_watched_dirs();
            window.focus(&self.focus_handle, cx);
            match self.save_session() {
                Ok(()) => {
                    if let Some(msg) = success_toast {
                        self.show_toast(msg, false, cx);
                    }
                }
                Err(err) => {
                    self.show_toast(format!("写入 session.json 失败: {err}"), true, cx);
                }
            }
            true
        } else {
            if notify_when_last {
                self.show_toast("至少保留一个标签页", false, cx);
            }
            false
        }
    }

    pub(crate) fn sync_address_bar(&mut self, cx: &mut Context<Self>) {
        let addr = self.tab_bar.active().address_display();
        let disabled = self.tab_bar.active().is_pinned_directory();
        self.path_input.update(cx, |i, cx| {
            i.set_disabled(disabled);
            if i.value() != addr {
                i.set_value(addr, cx);
            } else {
                i.reset_manual_scroll(cx);
            }
        });
    }

    pub(crate) fn ensure_within_pinned_root(
        &mut self,
        target: &Path,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.tab_bar.active().allows_path(target) {
            return true;
        }
        let root_name = self
            .tab_bar
            .active()
            .pinned_root()
            .map(crate::model::entry::display_dir_title)
            .unwrap_or_else(|| "当前目录".to_string());
        self.show_toast(
            format!("当前标签已固定在「{root_name}」，禁止导航到目录外"),
            false,
            cx,
        );
        false
    }

    pub(crate) fn apply_pending_select(&mut self) {
        let Some(target) = self.pending_select_path.take() else {
            return;
        };
        if let Some(idx) = self.entries.iter().position(|e| e.path == target) {
            let tab = self.tab_bar.active_mut();
            tab.selected.clear();
            tab.selected.insert(target);
            tab.focus_index = Some(idx);
            tab.anchor_index = Some(idx);
            self.scroll_to_entry(idx, gpui::ScrollStrategy::Center);
        }
    }

    pub(crate) fn reload_active_tab(&mut self, cx: &mut Context<Self>) {
        self.renaming_path = None;
        self.context_menu = None;
        self.cancel_marquee();
        self.clear_search_results();
        if self.tab_bar.active().is_pinned_directory() && self.search.scope == SearchScope::Global {
            self.search.scope = SearchScope::Folder;
        }
        self.sync_address_bar(cx);
        match self.tab_bar.active().kind.clone() {
            TabKind::Directory(dir) => {
                self.invalidate_pending_search();
                self.search_input.update(cx, |i, cx| i.set_value("", cx));
                self.spawn_directory_load(dir, false, cx);
                cx.notify();
            }
            TabKind::Search(pinned) => {
                // 切入搜索 Tab 时先清空上一标签页条目并立刻重绘，防止扫描完成前串页误操作
                self.dir_load_gen = self.dir_load_gen.wrapping_add(1);
                self.entries.clear();
                self.loaded_dir = None;
                self.load_error = None;
                self.tab_bar.active_mut().clear_selection();
                self.search.scope = pinned.scope;
                self.search_input
                    .update(cx, |i, cx| i.set_value(pinned.query.clone(), cx));
                cx.notify();
                self.execute_search(pinned.query, pinned.scope, pinned.base_dir, cx);
            }
            TabKind::Bookmarks | TabKind::Sessions => {
                self.dir_load_gen = self.dir_load_gen.wrapping_add(1);
                self.invalidate_pending_search();
                self.entries.clear();
                self.loaded_dir = None;
                self.load_error = None;
                self.search_input.update(cx, |i, cx| i.set_value("", cx));
                self.tab_bar.active_mut().clear_selection();
                cx.notify();
            }
        }
    }

    pub(crate) fn navigate_to(&mut self, path: PathBuf, in_new_tab: bool, cx: &mut Context<Self>) {
        if !is_browsable_dir(&path) {
            open_path(&path);
            return;
        }
        if in_new_tab {
            let vm = self.tab_bar.active().view_mode;
            self.tab_bar.open_directory_tab(path, vm, true);
        } else {
            if !self.ensure_within_pinned_root(&path, cx) {
                return;
            }
            if !self.tab_bar.active_mut().navigate(path) {
                return;
            }
        }
        self.reload_active_tab(cx);
        self.sync_watched_dirs();
        self.save_session_or_toast(cx);
    }

    pub(crate) fn switch_to_tab(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_bar.activate(id);
        self.reload_active_tab(cx);
        self.save_session_or_toast(cx);
        window.focus(&self.focus_handle, cx);
    }

    pub(crate) fn toggle_pin_tab(&mut self, id: TabId, cx: &mut Context<Self>) {
        let was_pinned = self
            .tab_bar
            .tabs
            .iter()
            .find(|t| t.id == id)
            .is_some_and(|t| t.pinned);
        self.tab_bar.toggle_pin(id);
        let is_active = self.tab_bar.active_id == id;
        let now_pinned_dir = self
            .tab_bar
            .tabs
            .iter()
            .find(|t| t.id == id)
            .is_some_and(|t| t.is_pinned_directory());
        if is_active {
            self.sync_address_bar(cx);
            if now_pinned_dir && self.search.scope == SearchScope::Global {
                self.search.scope = SearchScope::Folder;
                let q = self.search_input.read(cx).value().to_string();
                if !q.trim().is_empty() {
                    self.trigger_search(q, cx);
                }
            }
        }
        if let Err(err) = self.save_session() {
            self.show_toast(format!("写入 session.json 失败: {err}"), true, cx);
            return;
        }
        if was_pinned {
            self.show_toast("已取消固定，已解除目录锁定并可正常关闭", false, cx);
        } else if now_pinned_dir {
            self.show_toast(
                "已固定文件夹，锁定当前目录范围并禁止关闭（点击图钉可取消）",
                false,
                cx,
            );
        } else {
            self.show_toast(
                "已固定标签页，禁止单独关闭（点击图钉可取消固定）",
                false,
                cx,
            );
        }
    }

    pub(super) fn commit_path_edit(
        &mut self,
        raw: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab_bar.active().is_pinned_directory() {
            self.sync_address_bar(cx);
            window.focus(&self.focus_handle, cx);
            self.show_toast("当前标签已固定目录，地址栏已禁用", false, cx);
            return;
        }
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("reveal://bookmarks") {
            self.on_open_bookmarks(&OpenBookmarks, window, cx);
            window.focus(&self.focus_handle, cx);
            return;
        }
        if trimmed.eq_ignore_ascii_case("reveal://sessions") {
            self.on_open_sessions(&OpenSessions, window, cx);
            window.focus(&self.focus_handle, cx);
            return;
        }

        let path = parse_user_path(trimmed);
        if trimmed.is_empty() {
            self.sync_address_bar(cx);
            window.focus(&self.focus_handle, cx);
            return;
        }
        if !path.is_absolute() {
            self.show_toast("请输入以 / 或 ~ 开头的绝对路径", true, cx);
            return;
        }

        if is_browsable_dir(&path) {
            self.navigate_to(path, false, cx);
            window.focus(&self.focus_handle, cx);
        } else if path.exists() {
            // 输入具体文件路径时导航至其父目录并高亮选中该文件
            self.open_and_select_file(path, false, window, cx);
        } else {
            // 路径不存在时保留焦点与输入内容，方便用户直接修正拼写
            self.show_toast(format!("路径不存在: {}", path.display()), true, cx);
        }
    }

    pub(super) fn build_session_snapshot(tab_bar: &TabBarModel) -> SessionPageSnapshot {
        let active_id = tab_bar.active_id;
        SessionPageSnapshot {
            rows: tab_bar
                .tabs
                .iter()
                .map(|tab| SessionTabRow {
                    id: tab.id,
                    title: tab.title(),
                    address: tab.address_display(),
                    pinned: tab.pinned,
                    is_active: tab.id == active_id,
                    is_directory: tab.is_directory_tab(),
                })
                .collect(),
            pinned_count: tab_bar.pinned_count(),
        }
    }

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

    pub(super) fn add_session_tab(
        &mut self,
        raw: &str,
        pinned: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = parse_user_path(raw);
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
        if pinned {
            self.tab_bar.toggle_pin(new_id);
        }
        self.sessions_page.update(cx, |p, cx| p.clear_add_input(cx));
        self.sync_watched_dirs();
        window.focus(&self.focus_handle, cx);
        match self.save_session() {
            Ok(()) => self.show_toast("已新增会话文件夹记录并落盘 session.json", false, cx),
            Err(err) => self.show_toast(format!("写入 session.json 失败: {err}"), true, cx),
        }
    }

    pub(super) fn commit_session_tab_path(
        &mut self,
        id: TabId,
        raw: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .tab_bar
            .tabs
            .iter()
            .find(|t| t.id == id)
            .is_some_and(|t| t.pinned)
        {
            self.sessions_page.update(cx, |p, _| p.clear_editing());
            self.show_toast("固定标签页受保护，取消固定后可修改路径", false, cx);
            return;
        }
        let path = parse_user_path(raw);
        if raw.is_empty() || !path.is_absolute() {
            self.show_toast("请输入以 / 或 ~ 开头的绝对路径", true, cx);
            return;
        }
        if !is_browsable_dir(&path) {
            self.show_toast(format!("目录不存在: {}", path.display()), true, cx);
            return;
        }
        if self.tab_bar.update_tab_path(id, path) {
            self.sessions_page.update(cx, |p, _| p.clear_editing());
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

    pub(super) fn reload_session_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        match TabBarModel::from_restored(win_session.into_tab_states(), active_idx) {
            Some(new_bar) => {
                self.tab_bar = new_bar;
                self.sessions_page.update(cx, |p, _| p.clear_editing());
                self.reload_active_tab(cx);
                self.sync_watched_dirs();
                // 仅更新内存会话映射，绝不立刻回写覆盖用户刚手工编辑的磁盘文件
                let snapshot =
                    WindowSession::from_tabs(&self.tab_bar.tabs, self.tab_bar.active_index())
                        .with_bounds(self.window_bounds.clone());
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
        if !in_new_tab && !self.ensure_within_pinned_root(&parent, cx) {
            return;
        }
        self.pending_select_path = Some(file_path);
        if in_new_tab {
            let vm = self.tab_bar.active().view_mode;
            self.tab_bar.open_directory_tab(parent, vm, true);
        } else if self.search.results.is_none()
            && matches!(&self.tab_bar.active().kind, TabKind::Directory(cur) if *cur == parent)
        {
            self.apply_pending_select();
            self.sync_address_bar(cx);
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        } else if !self.tab_bar.active_mut().navigate(parent) {
            self.pending_select_path = None;
            return;
        }
        self.reload_active_tab(cx);
        self.sync_watched_dirs();
        self.save_session_or_toast(cx);
        window.focus(&self.focus_handle, cx);
    }

    /// 处理由 macOS LaunchServices / 命令行外部传入的目录或文件路径
    pub(crate) fn open_external_paths(
        &mut self,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for path in paths {
            if is_browsable_dir(path) {
                let already_active = self.search.results.is_none()
                    && matches!(&self.tab_bar.active().kind, TabKind::Directory(cur) if cur == path);
                if !already_active {
                    self.navigate_to(path.clone(), true, cx);
                }
                window.focus(&self.focus_handle, cx);
            } else if path.exists() {
                let same_parent = self.search.results.is_none()
                    && path.parent().is_some_and(|parent| {
                        matches!(&self.tab_bar.active().kind, TabKind::Directory(cur) if cur == parent)
                    });
                self.open_and_select_file(path.clone(), !same_parent, window, cx);
            }
        }
    }
}
