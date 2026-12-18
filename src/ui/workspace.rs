use crate::config::{AppConfig, SessionState, ThemeMode, WindowSession};
use crate::fs::{
    ConflictAction, ConflictPrompt, ConflictResolution, DirWatcher, TransferEngine, TransferEvent,
    TransferOp, TransferProgress, create_unique_folder, delete_permanently, list_directory,
    move_to_trash, rename_entry,
};
use crate::macos::{
    ClipboardIntent, FileClipboard, IconCache, QuickLookController, VolumeInfo,
    list_mounted_volumes, open_in_terminal, open_path, reveal_in_finder,
};
use crate::model::{
    FileEntry, PinnedSearch, SearchScope, SortColumn, SortOrder, TabBarModel, TabId, TabKind,
    ViewMode, format_size, format_time,
};
use crate::search::{GlobalIndex, IndexStatus, SearchQuery, SearchResultSet, search_folder};
use crate::ui::actions::*;
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::theme::ThemeColors;
use gpui::{
    AnyElement, App, Context, Entity, ExternalPaths, FocusHandle, Focusable, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Render, SharedString,
    Styled, Subscription, TitlebarOptions, UniformListScrollHandle, Window, WindowBounds,
    WindowOptions, div, img, point, prelude::*, px, size, uniform_list,
};
use parking_lot::RwLock;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// 跨窗口共享的底层服务（全局搜索索引、传输引擎、目录监听、原生图标与剪贴板）
#[derive(Clone)]
pub struct AppServices {
    pub config: Arc<RwLock<AppConfig>>,
    pub index: Arc<GlobalIndex>,
    pub transfers: Arc<TransferEngine>,
    pub watcher: Arc<DirWatcher>,
    pub icons: Arc<IconCache>,
    pub clipboard: Arc<FileClipboard>,
    pub quick_look: Arc<QuickLookController>,
}

#[derive(Clone)]
struct DraggedTab {
    tab_id: TabId,
    title: SharedString,
}

#[derive(Clone)]
struct DraggedFiles {
    paths: Vec<PathBuf>,
    label: SharedString,
}

#[derive(Clone)]
struct DragPreview {
    label: SharedString,
}

impl Render for DragPreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2p5()
            .py_1()
            .rounded_md()
            .bg(gpui::rgba(0x2563ebee))
            .text_color(gpui::rgb(0xffffff))
            .text_xs()
            .child(self.label.clone())
    }
}

#[derive(Clone)]
enum ContextMenuState {
    Tab {
        tab_id: TabId,
        position: Point<Pixels>,
    },
    Entry {
        path: PathBuf,
        is_dir: bool,
        position: Point<Pixels>,
    },
}

pub struct WorkspaceView {
    services: AppServices,
    focus_handle: FocusHandle,
    tab_bar: TabBarModel,
    entries: Vec<FileEntry>,
    load_error: Option<String>,
    list_scroll: UniformListScrollHandle,
    grid_scroll: UniformListScrollHandle,
    volumes: Vec<VolumeInfo>,
    sidebar_visible: bool,
    show_hidden: bool,
    theme_mode: ThemeMode,

    // 搜索状态
    search_input: Entity<TextInput>,
    search_scope: SearchScope,
    search_results: Option<SearchResultSet>,
    search_generation: u64,
    search_cancel: Arc<AtomicBool>,

    // 地址栏直接编辑
    editing_path: bool,
    path_input: Entity<TextInput>,

    // 原地重命名
    renaming_path: Option<PathBuf>,
    rename_input: Entity<TextInput>,

    // 索引设置弹窗
    show_settings: bool,
    add_root_input: Entity<TextInput>,
    add_exclude_input: Entity<TextInput>,

    // 浮层与交互反馈
    context_menu: Option<ContextMenuState>,
    active_transfers: HashMap<u64, TransferProgress>,
    pending_conflict: Option<ConflictPrompt>,
    conflict_apply_all: bool,
    confirm_perm_delete: Option<Vec<PathBuf>>,
    toast: Option<(String, bool)>,
    index_status: IndexStatus,

    _subscriptions: Vec<Subscription>,
}

impl Focusable for WorkspaceView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl WorkspaceView {
    pub fn open_window(
        services: AppServices,
        restored: Option<WindowSession>,
        cx: &mut App,
    ) {
        let bounds = gpui::Bounds::centered(None, size(px(1160.0), px(740.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Reveal".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(12.0), px(12.0))),
            }),
            ..Default::default()
        };

        cx.open_window(options, |window, cx| {
            cx.new(|cx| WorkspaceView::new(services, restored, window, cx))
        })
        .detach();
    }

    pub fn new(
        services: AppServices,
        restored: Option<WindowSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let cfg = services.config.read().clone();
        let default_dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        let tab_bar = restored
            .and_then(|s| {
                let idx = s.active_index;
                TabBarModel::from_restored(s.into_tab_states(), idx)
            })
            .unwrap_or_else(|| TabBarModel::new(default_dir, cfg.default_view));

        let search_input = cx.new(|cx| TextInput::new("搜索文件 (支持 ext:rs / is:dir) ⌘F", cx));
        let path_input = cx.new(|cx| TextInput::new("输入路径并回车跳转...", cx));
        let rename_input = cx.new(|cx| TextInput::new("输入新名称...", cx));
        let add_root_input = cx.new(|cx| TextInput::new("添加索引目录路径，如 /opt", cx));
        let add_exclude_input = cx.new(|cx| TextInput::new("添加排除目录名，如 .venv", cx));

        let mut subscriptions = Vec::new();

        subscriptions.push(cx.subscribe_in(
            &search_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Changed(text) => {
                    this.trigger_search(text.clone(), cx);
                }
                InputEvent::Submit(_) => {
                    window.focus(&this.focus_handle, cx);
                }
                InputEvent::SubmitCmd(_) => {
                    this.pin_current_search_as_tab(window, cx);
                }
                InputEvent::Escape => {
                    this.clear_live_search(window, cx);
                }
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &path_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Submit(raw) | InputEvent::SubmitCmd(raw) => {
                    this.commit_path_edit(raw.clone(), window, cx);
                }
                InputEvent::Escape => {
                    this.editing_path = false;
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
                InputEvent::Changed(_) => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &rename_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Submit(raw) | InputEvent::SubmitCmd(raw) => {
                    this.commit_rename(raw.clone(), window, cx);
                }
                InputEvent::Escape => {
                    this.renaming_path = None;
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
                InputEvent::Changed(_) => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &add_root_input,
            window,
            |this, input, event: &InputEvent, _window, cx| {
                if let InputEvent::Submit(raw) = event {
                    let expanded = expand_tilde(raw.trim());
                    if expanded.is_dir() {
                        let (roots, excluded) = {
                            let mut cfg = this.services.config.write();
                            if !cfg.index_roots.contains(&expanded) {
                                cfg.index_roots.push(expanded);
                            }
                            let _ = cfg.save();
                            (cfg.index_roots.clone(), cfg.excluded_dirs.clone())
                        };
                        this.services.index.update_config(roots, excluded);
                        input.update(cx, |i, cx| i.set_value("", cx));
                        this.show_toast("已添加索引目录并触发增量扫描", false, cx);
                    } else {
                        this.show_toast("目录不存在，请检查路径", true, cx);
                    }
                }
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &add_exclude_input,
            window,
            |this, input, event: &InputEvent, _window, cx| {
                if let InputEvent::Submit(raw) = event {
                    let rule = raw.trim().to_string();
                    if !rule.is_empty() {
                        let (roots, excluded) = {
                            let mut cfg = this.services.config.write();
                            if !cfg.excluded_dirs.contains(&rule) {
                                cfg.excluded_dirs.push(rule);
                            }
                            let _ = cfg.save();
                            (cfg.index_roots.clone(), cfg.excluded_dirs.clone())
                        };
                        this.services.index.update_config(roots, excluded);
                        input.update(cx, |i, cx| i.set_value("", cx));
                        this.show_toast("已更新排除规则并重建索引", false, cx);
                    }
                }
            },
        ));

        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        let mut view = Self {
            index_status: services.index.status(),
            services,
            focus_handle,
            tab_bar,
            entries: Vec::new(),
            load_error: None,
            list_scroll: UniformListScrollHandle::new(),
            grid_scroll: UniformListScrollHandle::new(),
            volumes: list_mounted_volumes(),
            sidebar_visible: cfg.sidebar_visible,
            show_hidden: cfg.show_hidden,
            theme_mode: cfg.theme,
            search_input,
            search_scope: SearchScope::Folder,
            search_results: None,
            search_generation: 0,
            search_cancel: Arc::new(AtomicBool::new(false)),
            editing_path: false,
            path_input,
            renaming_path: None,
            rename_input,
            show_settings: false,
            add_root_input,
            add_exclude_input,
            context_menu: None,
            active_transfers: HashMap::new(),
            pending_conflict: None,
            conflict_apply_all: false,
            confirm_perm_delete: None,
            toast: None,
            _subscriptions: subscriptions,
        };

        view.reload_active_tab(cx);
        view.sync_watched_dirs();
        view.start_background_pump(cx);
        view
    }

    /// 定期排空后台 FSEvents 目录刷新、文件传输进度与索引状态事件
    fn start_background_pump(&self, cx: &mut Context<Self>) {
        let watcher_rx = self.services.watcher.receiver();
        let transfer_rx = self.services.transfers.receiver();
        let index = Arc::clone(&self.services.index);

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;

                let mut dirty_dirs = HashSet::new();
                while let Ok(dir) = watcher_rx.try_recv() {
                    dirty_dirs.insert(dir);
                }

                let mut transfer_events = Vec::new();
                while let Ok(ev) = transfer_rx.try_recv() {
                    transfer_events.push(ev);
                }

                let next_status = index.status();

                let keep_going = this.update(cx, |this, cx| {
                    let mut changed = false;

                    if this.index_status != next_status {
                        this.index_status = next_status;
                        changed = true;
                    }

                    let mut need_reload = false;
                    let active_dir = this.tab_bar.active().current_dir().clone();

                    for ev in transfer_events {
                        changed = true;
                        match ev {
                            TransferEvent::Progress(prog) => {
                                this.active_transfers.insert(prog.job_id, prog);
                            }
                            TransferEvent::Conflict(prompt) => {
                                this.conflict_apply_all = false;
                                this.pending_conflict = Some(prompt);
                            }
                            TransferEvent::Finished {
                                job_id,
                                op,
                                affected_dirs,
                                canceled,
                                error,
                                ..
                            } => {
                                this.active_transfers.remove(&job_id);
                                if affected_dirs.contains(&active_dir) {
                                    need_reload = true;
                                }
                                if let Some(err) = error {
                                    this.toast = Some((format!("操作失败: {err}"), true));
                                } else if canceled {
                                    this.toast = Some(("已取消传输任务".into(), false));
                                } else {
                                    let label = match op {
                                        TransferOp::Copy => "复制完成",
                                        TransferOp::Move => "移动完成",
                                    };
                                    this.toast = Some((label.into(), false));
                                }
                            }
                        }
                    }

                    if !this.tab_bar.active().is_search_tab()
                        && this.search_results.is_none()
                        && dirty_dirs.contains(&active_dir)
                    {
                        need_reload = true;
                    }

                    if need_reload {
                        this.reload_active_tab(cx);
                    } else if changed {
                        cx.notify();
                    }
                });

                if keep_going.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn show_toast(&mut self, msg: impl Into<String>, is_error: bool, cx: &mut Context<Self>) {
        self.toast = Some((msg.into(), is_error));
        cx.notify();
    }

    fn save_session(&self) {
        let win = WindowSession::from_tabs(&self.tab_bar.tabs, self.tab_bar.active_index());
        let state = SessionState { windows: vec![win] };
        let _ = state.save();
    }

    fn sync_watched_dirs(&self) {
        let dirs: HashSet<PathBuf> = self
            .tab_bar
            .tabs
            .iter()
            .filter_map(|t| match &t.kind {
                TabKind::Directory(p) => Some(p.clone()),
                TabKind::Search(_) => None,
            })
            .collect();
        self.services.watcher.sync_dirs(dirs);
    }

    fn reload_active_tab(&mut self, cx: &mut Context<Self>) {
        self.renaming_path = None;
        self.context_menu = None;
        match self.tab_bar.active().kind.clone() {
            TabKind::Directory(dir) => {
                let sort = self.tab_bar.active().sort;
                let show_hidden = self.show_hidden;
                match list_directory(&dir, show_hidden, sort) {
                    Ok(list) => {
                        self.entries = list;
                        self.load_error = None;
                    }
                    Err(e) => {
                        self.entries.clear();
                        self.load_error = Some(e.to_string());
                    }
                }
                self.search_results = None;
                self.search_input.update(cx, |i, cx| i.set_value("", cx));
                cx.notify();
            }
            TabKind::Search(pinned) => {
                self.search_scope = pinned.scope;
                self.search_input
                    .update(cx, |i, cx| i.set_value(pinned.query.clone(), cx));
                self.execute_search(pinned.query, pinned.scope, pinned.base_dir, cx);
            }
        }
    }

    fn navigate_to(&mut self, path: PathBuf, in_new_tab: bool, cx: &mut Context<Self>) {
        if !path.is_dir() {
            open_path(&path);
            return;
        }
        if in_new_tab {
            let vm = self.tab_bar.active().view_mode;
            self.tab_bar.open_directory_tab(path, vm, true);
        } else {
            self.tab_bar.active_mut().navigate(path);
        }
        self.editing_path = false;
        self.reload_active_tab(cx);
        self.sync_watched_dirs();
        self.save_session();
    }

    fn switch_to_tab(&mut self, id: TabId, cx: &mut Context<Self>) {
        self.tab_bar.activate(id);
        self.editing_path = false;
        self.reload_active_tab(cx);
        self.save_session();
    }

    fn trigger_search(&mut self, raw: String, cx: &mut Context<Self>) {
        if raw.trim().is_empty() {
            self.search_cancel.store(true, Ordering::Relaxed);
            self.search_results = None;
            if self.tab_bar.active().is_search_tab() {
                let fallback = self.tab_bar.active().current_dir().clone();
                self.tab_bar.active_mut().navigate(fallback);
                self.reload_active_tab(cx);
            } else {
                cx.notify();
            }
            return;
        }
        let scope = self.search_scope;
        let base_dir = self.tab_bar.active().current_dir().clone();
        self.execute_search(raw, scope, base_dir, cx);
    }

    fn execute_search(
        &mut self,
        raw: String,
        scope: SearchScope,
        base_dir: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.search_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.search_cancel = Arc::clone(&cancel);
        self.search_generation += 1;
        let generation = self.search_generation;
        let query = SearchQuery::parse(&raw);
        let index = Arc::clone(&self.services.index);

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match scope {
                        SearchScope::Global => index.search(&query, 500),
                        SearchScope::Folder => search_folder(&base_dir, &query, 500, &cancel),
                    }
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                if this.search_generation == generation {
                    this.search_results = Some(result);
                    this.tab_bar.active_mut().clear_selection();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn pin_current_search_as_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let q = self.search_input.read(cx).value().trim().to_string();
        if q.is_empty() {
            return;
        }
        let base_dir = self.tab_bar.active().current_dir().clone();
        let vm = self.tab_bar.active().view_mode;
        self.tab_bar.open_search_tab(
            PinnedSearch {
                query: q,
                scope: self.search_scope,
                base_dir,
            },
            vm,
        );
        self.reload_active_tab(cx);
        self.save_session();
        window.focus(&self.focus_handle, cx);
    }

    fn clear_live_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_cancel.store(true, Ordering::Relaxed);
        self.search_results = None;
        self.search_input.update(cx, |i, cx| i.set_value("", cx));
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn visible_entries(&self) -> Vec<&FileEntry> {
        if let Some(res) = &self.search_results {
            res.hits.iter().map(|h| &h.entry).collect()
        } else {
            self.entries.iter().collect()
        }
    }

    fn selected_paths(&self) -> Vec<PathBuf> {
        let visible = self.visible_entries();
        let selected = &self.tab_bar.active().selected;
        visible
            .into_iter()
            .filter(|e| selected.contains(&e.path))
            .map(|e| e.path.clone())
            .collect()
    }

    fn select_index(
        &mut self,
        idx: usize,
        cmd_multi: bool,
        shift_range: bool,
        cx: &mut Context<Self>,
    ) {
        let paths: Vec<PathBuf> = self
            .visible_entries()
            .into_iter()
            .map(|e| e.path.clone())
            .collect();
        if idx >= paths.len() {
            return;
        }
        let tab = self.tab_bar.active_mut();
        if shift_range {
            let anchor = tab.anchor_index.unwrap_or(idx);
            let (lo, hi) = if anchor <= idx {
                (anchor, idx)
            } else {
                (idx, anchor)
            };
            tab.selected.clear();
            for p in &paths[lo..=hi] {
                tab.selected.insert(p.clone());
            }
            tab.focus_index = Some(idx);
        } else if cmd_multi {
            let target = &paths[idx];
            if !tab.selected.remove(target) {
                tab.selected.insert(target.clone());
            }
            tab.focus_index = Some(idx);
            tab.anchor_index = Some(idx);
        } else {
            tab.selected.clear();
            tab.selected.insert(paths[idx].clone());
            tab.focus_index = Some(idx);
            tab.anchor_index = Some(idx);
        }
        cx.notify();
    }

    fn start_rename(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.renaming_path = Some(path);
        self.rename_input.update(cx, |input, cx| {
            input.set_value(name, cx);
            input.select_stem(cx);
        });
        let handle = self.rename_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn commit_rename(&mut self, new_name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(from) = self.renaming_path.take() else {
            return;
        };
        match rename_entry(&from, &new_name) {
            Ok(to) => {
                self.services.index.remove_path(&from);
                self.services.index.upsert_path(&to);
                self.reload_active_tab(cx);
                self.tab_bar.active_mut().selected.insert(to);
            }
            Err(e) => {
                self.show_toast(e.to_string(), true, cx);
            }
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn commit_path_edit(&mut self, raw: String, window: &mut Window, cx: &mut Context<Self>) {
        let path = expand_tilde(raw.trim());
        self.editing_path = false;
        if path.is_dir() {
            self.navigate_to(path, false, cx);
        } else if path.exists() {
            open_path(&path);
        } else {
            self.show_toast(format!("路径不存在: {}", path.display()), true, cx);
        }
        window.focus(&self.focus_handle, cx);
    }

    fn submit_transfer(&mut self, op: TransferOp, sources: Vec<PathBuf>, dest_dir: PathBuf) {
        if sources.is_empty() || !dest_dir.is_dir() {
            return;
        }
        self.services.transfers.submit(op, sources, dest_dir);
    }

    // ---- 动作处理函数 ----

    fn on_open_selected(&mut self, _: &OpenSelected, _: &mut Window, cx: &mut Context<Self>) {
        let selected = self.selected_paths();
        if selected.is_empty() {
            return;
        }
        if selected.len() == 1 && selected[0].is_dir() {
            self.navigate_to(selected[0].clone(), false, cx);
        } else {
            for p in selected {
                open_path(&p);
            }
        }
    }

    fn on_rename_selected(&mut self, _: &RenameSelected, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(first) = self.selected_paths().into_iter().next() {
            self.start_rename(first, window, cx);
        }
    }

    fn on_quick_look(&mut self, _: &QuickLook, _: &mut Window, _cx: &mut Context<Self>) {
        let selected = self.selected_paths();
        self.services.quick_look.toggle(&selected);
    }

    fn on_go_up(&mut self, _: &GoUp, _: &mut Window, cx: &mut Context<Self>) {
        if self.search_results.is_some() {
            return;
        }
        if self.tab_bar.active_mut().go_up() {
            self.reload_active_tab(cx);
            self.sync_watched_dirs();
            self.save_session();
        }
    }

    fn on_go_back(&mut self, _: &GoBack, _: &mut Window, cx: &mut Context<Self>) {
        if self.tab_bar.active_mut().go_back() {
            self.reload_active_tab(cx);
            self.sync_watched_dirs();
            self.save_session();
        }
    }

    fn on_go_forward(&mut self, _: &GoForward, _: &mut Window, cx: &mut Context<Self>) {
        if self.tab_bar.active_mut().go_forward() {
            self.reload_active_tab(cx);
            self.sync_watched_dirs();
            self.save_session();
        }
    }

    fn on_new_tab(&mut self, _: &NewTab, _: &mut Window, cx: &mut Context<Self>) {
        let dir = self.tab_bar.active().current_dir().clone();
        let vm = self.tab_bar.active().view_mode;
        self.tab_bar.open_directory_tab(dir, vm, true);
        self.reload_active_tab(cx);
        self.sync_watched_dirs();
        self.save_session();
    }

    fn on_close_tab(&mut self, _: &CloseTab, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.tab_bar.active_id;
        if self.tab_bar.close_tab(id, false) {
            self.reload_active_tab(cx);
            self.sync_watched_dirs();
            self.save_session();
        } else if self.tab_bar.active().pinned {
            self.show_toast("固定标签页受保护，右键取消固定后可关闭", false, cx);
        }
    }

    fn on_reopen_tab(&mut self, _: &ReopenTab, _: &mut Window, cx: &mut Context<Self>) {
        if self.tab_bar.reopen_closed_tab().is_some() {
            self.reload_active_tab(cx);
            self.sync_watched_dirs();
            self.save_session();
        }
    }

    fn on_next_tab(&mut self, _: &NextTab, _: &mut Window, cx: &mut Context<Self>) {
        self.tab_bar.activate_next();
        self.reload_active_tab(cx);
        self.save_session();
    }

    fn on_prev_tab(&mut self, _: &PrevTab, _: &mut Window, cx: &mut Context<Self>) {
        self.tab_bar.activate_prev();
        self.reload_active_tab(cx);
        self.save_session();
    }

    fn select_tab_slot(&mut self, slot: usize, cx: &mut Context<Self>) {
        self.tab_bar.activate_slot(slot);
        self.reload_active_tab(cx);
        self.save_session();
    }

    fn on_new_window(&mut self, _: &NewWindow, _: &mut Window, cx: &mut Context<Self>) {
        let services = self.services.clone();
        let dir = self.tab_bar.active().current_dir().clone();
        let vm = self.tab_bar.active().view_mode;
        let session = WindowSession::from_tabs(
            &[crate::model::TabState::new_directory(1, dir, vm)],
            0,
        );
        cx.defer(move |cx| {
            WorkspaceView::open_window(services, Some(session), cx);
        });
    }

    fn on_new_folder(&mut self, _: &NewFolder, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab_bar.active().is_search_tab() || self.search_results.is_some() {
            self.show_toast("请先返回具体文件夹再新建文件夹", false, cx);
            return;
        }
        let dir = self.tab_bar.active().current_dir().clone();
        match create_unique_folder(&dir, "新建文件夹") {
            Ok(created) => {
                self.services.index.upsert_path(&created);
                self.reload_active_tab(cx);
                self.start_rename(created, window, cx);
            }
            Err(e) => self.show_toast(e.to_string(), true, cx),
        }
    }

    fn on_focus_folder_search(
        &mut self,
        _: &FocusFolderSearch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_scope = SearchScope::Folder;
        let handle = self.search_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        self.search_input.update(cx, |i, cx| i.select_all_text(cx));
        let cur = self.search_input.read(cx).value().to_string();
        if !cur.trim().is_empty() {
            self.trigger_search(cur, cx);
        }
        cx.notify();
    }

    fn on_focus_global_search(
        &mut self,
        _: &FocusGlobalSearch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_scope = SearchScope::Global;
        let handle = self.search_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        self.search_input.update(cx, |i, cx| i.select_all_text(cx));
        let cur = self.search_input.read(cx).value().to_string();
        if !cur.trim().is_empty() {
            self.trigger_search(cur, cx);
        }
        cx.notify();
    }

    fn on_focus_address_bar(
        &mut self,
        _: &FocusAddressBar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing_path = true;
        let cur = self.tab_bar.active().current_dir().display().to_string();
        self.path_input.update(cx, |i, cx| {
            i.set_value(cur, cx);
            i.select_all_text(cx);
        });
        let handle = self.path_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn on_toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_visible = !self.sidebar_visible;
        {
            let mut cfg = self.services.config.write();
            cfg.sidebar_visible = self.sidebar_visible;
            let _ = cfg.save();
        }
        cx.notify();
    }

    fn on_toggle_hidden(&mut self, _: &ToggleHidden, _: &mut Window, cx: &mut Context<Self>) {
        self.show_hidden = !self.show_hidden;
        {
            let mut cfg = self.services.config.write();
            cfg.show_hidden = self.show_hidden;
            let _ = cfg.save();
        }
        self.reload_active_tab(cx);
    }

    fn on_toggle_view_mode(&mut self, _: &ToggleViewMode, _: &mut Window, cx: &mut Context<Self>) {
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
        self.save_session();
        cx.notify();
    }

    fn on_copy_files(&mut self, _: &CopyFiles, _: &mut Window, cx: &mut Context<Self>) {
        let selected = self.selected_paths();
        if selected.is_empty() {
            return;
        }
        let n = selected.len();
        self.services.clipboard.set(ClipboardIntent::Copy, selected);
        self.show_toast(format!("已复制 {n} 个项目"), false, cx);
    }

    fn on_cut_files(&mut self, _: &CutFiles, _: &mut Window, cx: &mut Context<Self>) {
        let selected = self.selected_paths();
        if selected.is_empty() {
            return;
        }
        let n = selected.len();
        self.services.clipboard.set(ClipboardIntent::Cut, selected);
        self.show_toast(format!("已剪切 {n} 个项目（⌘V 移动）"), false, cx);
    }

    fn paste_with_mode(&mut self, force_move: bool, cx: &mut Context<Self>) {
        if self.tab_bar.active().is_search_tab() || self.search_results.is_some() {
            self.show_toast("请先切回目标文件夹再粘贴", false, cx);
            return;
        }
        let Some((intent, paths)) = self.services.clipboard.read(force_move) else {
            return;
        };
        let op = match intent {
            ClipboardIntent::Copy => TransferOp::Copy,
            ClipboardIntent::Cut => TransferOp::Move,
        };
        if op == TransferOp::Move {
            self.services.clipboard.clear_if_cut();
        }
        let dest = self.tab_bar.active().current_dir().clone();
        self.submit_transfer(op, paths, dest);
        cx.notify();
    }

    fn on_paste_files(&mut self, _: &PasteFiles, _: &mut Window, cx: &mut Context<Self>) {
        self.paste_with_mode(false, cx);
    }

    fn on_move_paste_files(&mut self, _: &MovePasteFiles, _: &mut Window, cx: &mut Context<Self>) {
        self.paste_with_mode(true, cx);
    }

    fn on_trash_selected(&mut self, _: &TrashSelected, _: &mut Window, cx: &mut Context<Self>) {
        let selected = self.selected_paths();
        if selected.is_empty() {
            return;
        }
        let n = selected.len();
        match move_to_trash(&selected) {
            Ok(()) => {
                for p in &selected {
                    self.services.index.remove_path(p);
                }
                self.reload_active_tab(cx);
                self.show_toast(format!("已移入废纸篓 ({n} 项)"), false, cx);
            }
            Err(e) => self.show_toast(e.to_string(), true, cx),
        }
    }

    fn on_permanent_delete(
        &mut self,
        _: &PermanentDeleteSelected,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selected = self.selected_paths();
        if !selected.is_empty() {
            self.confirm_perm_delete = Some(selected);
            cx.notify();
        }
    }

    fn on_select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let all: HashSet<PathBuf> = self
            .visible_entries()
            .into_iter()
            .map(|e| e.path.clone())
            .collect();
        self.tab_bar.active_mut().selected = all;
        cx.notify();
    }

    fn step_selection(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        let count = self.visible_entries().len();
        if count == 0 {
            return;
        }
        let cur = self.tab_bar.active().focus_index.unwrap_or(0) as isize;
        let next = (cur + delta).clamp(0, (count - 1) as isize) as usize;
        self.select_index(next, false, extend, cx);
        self.list_scroll
            .scroll_to_item(next, gpui::ScrollStrategy::Nearest);
    }

    fn on_move_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        self.step_selection(-1, false, cx);
    }

    fn on_move_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        self.step_selection(1, false, cx);
    }

    fn on_extend_up(&mut self, _: &ExtendUp, _: &mut Window, cx: &mut Context<Self>) {
        self.step_selection(-1, true, cx);
    }

    fn on_extend_down(&mut self, _: &ExtendDown, _: &mut Window, cx: &mut Context<Self>) {
        self.step_selection(1, true, cx);
    }

    fn on_escape(&mut self, _: &EscapeAction, window: &mut Window, cx: &mut Context<Self>) {
        if self.context_menu.is_some() {
            self.context_menu = None;
        } else if self.show_settings {
            self.show_settings = false;
        } else if self.confirm_perm_delete.is_some() {
            self.confirm_perm_delete = None;
        } else if self.search_results.is_some() && !self.tab_bar.active().is_search_tab() {
            self.clear_live_search(window, cx);
            return;
        } else {
            self.tab_bar.active_mut().clear_selection();
        }
        cx.notify();
    }

    fn on_pin_search_as_tab(
        &mut self,
        _: &PinSearchAsTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pin_current_search_as_tab(window, cx);
    }

    // ---- 渲染区块 ----

    fn render_tab_bar(&self, colors: ThemeColors, cx: &mut Context<Self>) -> impl IntoElement {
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
                let is_search = tab.is_search_tab();
                let title = SharedString::from(tab.title());
                let tab_dir = tab.current_dir().clone();

                let bg = if is_active {
                    colors.tab_active_bg
                } else {
                    colors.tabbar_bg
                };
                let text_col = if is_active {
                    colors.text_primary
                } else {
                    colors.text_muted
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
                    .h(px(28.0))
                    .px_2p5()
                    .when(is_pinned, |d| d.max_w(px(120.0)))
                    .when(!is_pinned, |d| d.min_w(px(108.0)).max_w(px(190.0)))
                    .rounded_md()
                    .bg(bg)
                    .border_1()
                    .border_color(if is_active {
                        colors.border
                    } else {
                        gpui::transparent_black()
                    })
                    .text_xs()
                    .text_color(text_col)
                    .hover(move |s| {
                        if !is_active {
                            s.bg(colors.tab_hover_bg)
                        } else {
                            s
                        }
                    })
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            this.switch_to_tab(id, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, _, cx| {
                            if this.tab_bar.close_tab(id, false) {
                                this.reload_active_tab(cx);
                                this.sync_watched_dirs();
                                this.save_session();
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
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
                        this.save_session();
                        cx.notify();
                    }))
                    .drag_over::<DraggedFiles>(move |style, _, _, _| {
                        style.border_color(colors.accent).bg(colors.tab_active_bg)
                    })
                    .on_drop(cx.listener(move |this, drag: &DraggedFiles, window, cx| {
                        let op = if window.modifiers().alt {
                            TransferOp::Copy
                        } else {
                            TransferOp::Move
                        };
                        this.submit_transfer(op, drag.paths.clone(), tab_dir.clone());
                        cx.notify();
                    }))
                    .child(if is_search {
                        "🔍"
                    } else if is_pinned {
                        "📌"
                    } else {
                        "📁"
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
                                .px_1()
                                .rounded_sm()
                                .text_color(colors.text_muted)
                                .hover(|s| s.bg(colors.row_hover_bg).text_color(colors.text_primary))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if this.tab_bar.close_tab(id, false) {
                                            this.reload_active_tab(cx);
                                            this.sync_watched_dirs();
                                            this.save_session();
                                        }
                                    }),
                                )
                                .child("×"),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        div()
            .flex()
            .items_center()
            .h(px(38.0))
            .pl(px(78.0)) // 预留 macOS 原生红绿灯区域
            .pr_2()
            .gap_1()
            .bg(colors.tabbar_bg)
            .border_b_1()
            .border_color(colors.border)
            .child(
                div()
                    .id("tab-strip-scroll")
                    .flex()
                    .items_center()
                    .gap_1()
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
                    .w(px(26.0))
                    .h(px(26.0))
                    .rounded_md()
                    .text_sm()
                    .text_color(colors.text_muted)
                    .hover(|s| s.bg(colors.tab_hover_bg).text_color(colors.text_primary))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| this.on_new_tab(&NewTab, window, cx)),
                    )
                    .child("+"),
            )
            .when(has_closed, |d| {
                d.child(
                    div()
                        .id("reopen-tab-btn")
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(26.0))
                        .h(px(26.0))
                        .rounded_md()
                        .text_xs()
                        .text_color(colors.text_muted)
                        .hover(|s| s.bg(colors.tab_hover_bg).text_color(colors.text_primary))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.on_reopen_tab(&ReopenTab, window, cx);
                            }),
                        )
                        .child("↺"),
                )
            })
    }

    fn render_toolbar(&self, colors: ThemeColors, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.tab_bar.active();
        let can_back = tab.can_go_back();
        let can_fwd = tab.can_go_forward();
        let view_mode = tab.view_mode;
        let current_dir = tab.current_dir().clone();
        let has_query = !self.search_input.read(cx).value().trim().is_empty();

        // 构建面包屑片段
        let mut crumbs: Vec<(String, PathBuf)> = Vec::new();
        let mut acc = PathBuf::new();
        for comp in current_dir.components() {
            acc.push(comp);
            let label = match comp {
                std::path::Component::RootDir => "Macintosh HD".to_string(),
                _ => comp.as_os_str().to_string_lossy().into_owned(),
            };
            crumbs.push((label, acc.clone()));
        }

        let nav_btn = |id: &'static str, label: &'static str, enabled: bool| {
            div()
                .id(id)
                .px_2()
                .py_1()
                .rounded_md()
                .text_xs()
                .text_color(if enabled {
                    colors.text_primary
                } else {
                    colors.text_muted
                })
                .when(enabled, |d| {
                    d.hover(|s| s.bg(colors.row_hover_bg)).cursor_pointer()
                })
                .child(label)
        };

        let scope_is_global = self.search_scope == SearchScope::Global;

        div()
            .flex()
            .items_center()
            .gap_2()
            .h(px(40.0))
            .px_2p5()
            .bg(colors.toolbar_bg)
            .border_b_1()
            .border_color(colors.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .child(
                        nav_btn("btn-sidebar", "◧", true).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, w, cx| {
                                this.on_toggle_sidebar(&ToggleSidebar, w, cx);
                            }),
                        ),
                    )
                    .child(nav_btn("btn-back", "←", can_back).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| this.on_go_back(&GoBack, w, cx)),
                    ))
                    .child(nav_btn("btn-fwd", "→", can_fwd).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| this.on_go_forward(&GoForward, w, cx)),
                    ))
                    .child(nav_btn("btn-up", "↑", current_dir.parent().is_some()).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| this.on_go_up(&GoUp, w, cx)),
                    )),
            )
            // 面包屑或路径输入框
            .child(if self.editing_path {
                div()
                    .flex_1()
                    .h(px(28.0))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded_md()
                    .bg(colors.surface_bg)
                    .border_1()
                    .border_color(colors.accent)
                    .text_xs()
                    .child(self.path_input.clone())
                    .into_any_element()
            } else {
                div()
                    .id("breadcrumb-bar")
                    .flex_1()
                    .h(px(28.0))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_1()
                    .rounded_md()
                    .bg(colors.surface_bg)
                    .border_1()
                    .border_color(colors.border)
                    .overflow_hidden()
                    .text_xs()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                            if ev.click_count >= 2 {
                                this.on_focus_address_bar(&FocusAddressBar, window, cx);
                            }
                        }),
                    )
                    .children(crumbs.into_iter().enumerate().map(|(idx, (label, path))| {
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .when(idx > 0, |d| {
                                d.child(div().text_color(colors.text_muted).child("/"))
                            })
                            .child(
                                div()
                                    .id(("crumb", idx))
                                    .px_1()
                                    .rounded_sm()
                                    .text_color(colors.text_primary)
                                    .hover(|s| s.bg(colors.row_hover_bg))
                                    .cursor_pointer()
                                    .whitespace_nowrap()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            this.navigate_to(
                                                path.clone(),
                                                ev.modifiers.platform,
                                                cx,
                                            );
                                        }),
                                    )
                                    .child(label),
                            )
                    }))
                    .into_any_element()
            })
            // 双模式自研搜索栏
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .w(px(300.0))
                    .h(px(28.0))
                    .px_1p5()
                    .rounded_md()
                    .bg(colors.surface_bg)
                    .border_1()
                    .border_color(colors.border)
                    .text_xs()
                    .child(
                        div()
                            .id("search-scope-pill")
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .bg(if scope_is_global {
                                colors.accent
                            } else {
                                colors.tab_active_bg
                            })
                            .text_color(if scope_is_global {
                                colors.accent_fg
                            } else {
                                colors.text_primary
                            })
                            .cursor_pointer()
                            .whitespace_nowrap()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.search_scope = match this.search_scope {
                                        SearchScope::Global => SearchScope::Folder,
                                        SearchScope::Folder => SearchScope::Global,
                                    };
                                    let q = this.search_input.read(cx).value().to_string();
                                    if !q.trim().is_empty() {
                                        this.trigger_search(q, cx);
                                    } else {
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(if scope_is_global { "全局" } else { "当前目录" }),
                    )
                    .child(div().flex_1().overflow_hidden().child(self.search_input.clone()))
                    .when(has_query, |d| {
                        d.child(
                            div()
                                .id("pin-search-btn")
                                .px_1()
                                .rounded_sm()
                                .text_color(colors.accent)
                                .hover(|s| s.bg(colors.row_hover_bg))
                                .cursor_pointer()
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
                                .px_1()
                                .rounded_sm()
                                .text_color(colors.text_muted)
                                .hover(|s| s.bg(colors.row_hover_bg))
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        this.clear_live_search(window, cx);
                                    }),
                                )
                                .child("×"),
                        )
                    }),
            )
            // 视图切换 / 隐藏文件 / 主题 / 设置
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .child(
                        div()
                            .id("view-toggle")
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(colors.border)
                            .bg(colors.surface_bg)
                            .text_color(colors.text_primary)
                            .hover(|s| s.bg(colors.row_hover_bg))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    this.on_toggle_view_mode(&ToggleViewMode, w, cx);
                                }),
                            )
                            .child(match view_mode {
                                ViewMode::List => "≡ 列表",
                                ViewMode::Grid => "⊞ 网格",
                            }),
                    )
                    .child(
                        div()
                            .id("hidden-toggle")
                            .px_1p5()
                            .py_1()
                            .rounded_md()
                            .text_color(if self.show_hidden {
                                colors.accent
                            } else {
                                colors.text_muted
                            })
                            .hover(|s| s.bg(colors.row_hover_bg))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    this.on_toggle_hidden(&ToggleHidden, w, cx);
                                }),
                            )
                            .child(".*"),
                    )
                    .child(
                        div()
                            .id("theme-toggle")
                            .px_1p5()
                            .py_1()
                            .rounded_md()
                            .text_color(colors.text_muted)
                            .hover(|s| s.bg(colors.row_hover_bg).text_color(colors.text_primary))
                            .cursor_pointer()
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
                                ThemeMode::System => "◐",
                                ThemeMode::Dark => "☾",
                                ThemeMode::Light => "☀",
                            }),
                    )
                    .child(
                        div()
                            .id("settings-btn")
                            .px_1p5()
                            .py_1()
                            .rounded_md()
                            .text_color(colors.text_muted)
                            .hover(|s| s.bg(colors.row_hover_bg).text_color(colors.text_primary))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.show_settings = !this.show_settings;
                                    cx.notify();
                                }),
                            )
                            .child("⚙"),
                    ),
            )
    }

    fn render_sidebar(&self, colors: ThemeColors, cx: &mut Context<Self>) -> impl IntoElement {
        let favorites = self.services.config.read().favorites.clone();
        let active_dir = self.tab_bar.active().current_dir().clone();
        let trash_dir = dirs::home_dir().map(|h| h.join(".Trash"));

        let render_item = |id_key: String,
                           icon: &'static str,
                           label: String,
                           path: PathBuf,
                           active: bool,
                           cx: &mut Context<Self>| {
            let drop_dir = path.clone();
            div()
                .id(SharedString::from(id_key))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1p5()
                .rounded_md()
                .text_xs()
                .bg(if active {
                    colors.tab_active_bg
                } else {
                    gpui::transparent_black()
                })
                .text_color(if active {
                    colors.text_primary
                } else {
                    colors.text_muted
                })
                .hover(|s| s.bg(colors.row_hover_bg).text_color(colors.text_primary))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.navigate_to(path.clone(), ev.modifiers.platform, cx);
                    }),
                )
                .drag_over::<DraggedFiles>(move |style, _, _, _| {
                    style.bg(colors.selection_bg).text_color(colors.selection_text)
                })
                .on_drop(cx.listener(move |this, drag: &DraggedFiles, window, cx| {
                    let op = if window.modifiers().alt {
                        TransferOp::Copy
                    } else {
                        TransferOp::Move
                    };
                    this.submit_transfer(op, drag.paths.clone(), drop_dir.clone());
                    cx.notify();
                }))
                .child(icon)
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
                render_item(format!("fav-{i}"), "📁", label, p, active, cx)
            })
            .collect();

        let vol_els: Vec<_> = self
            .volumes
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let active = v.path == active_dir;
                render_item(
                    format!("vol-{i}"),
                    "💾",
                    v.name.clone(),
                    v.path.clone(),
                    active,
                    cx,
                )
            })
            .collect();

        div()
            .w(px(200.0))
            .h_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_2()
            .bg(colors.sidebar_bg)
            .border_r_1()
            .border_color(colors.border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .px_2()
                            .pb_1()
                            .text_xs()
                            .text_color(colors.text_muted)
                            .child("常用位置"),
                    )
                    .children(fav_els),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .pt_2()
                    .border_t_1()
                    .border_color(colors.border)
                    .child(
                        div()
                            .px_2()
                            .pb_1()
                            .text_xs()
                            .text_color(colors.text_muted)
                            .child("位置与磁盘"),
                    )
                    .children(vol_els)
                    .when_some(trash_dir, |d, tpath| {
                        let active = tpath == active_dir;
                        d.child(render_item(
                            "sidebar-trash".into(),
                            "🗑",
                            "废纸篓".into(),
                            tpath,
                            active,
                            cx,
                        ))
                    }),
            )
    }

    fn render_file_icon(
        &self,
        entry: &FileEntry,
        size_px: f32,
        prefer_thumbnail: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if prefer_thumbnail && entry.is_image() {
            if let Some(thumb) = self.services.icons.get_thumbnail(&entry.path) {
                return img(thumb)
                    .w(px(size_px))
                    .h(px(size_px))
                    .rounded_md()
                    .into_any_element();
            } else if !self.services.icons.is_thumbnail_inflight(&entry.path) {
                let icons = Arc::clone(&self.services.icons);
                let path = entry.path.clone();
                cx.spawn(async move |this, cx| {
                    let loaded = cx
                        .background_executor()
                        .spawn(async move { icons.load_thumbnail_if_needed(&path) })
                        .await;
                    if loaded {
                        let _ = this.update(cx, |_, cx| cx.notify());
                    }
                })
                .detach();
            }
        }

        if let Some(icon) = self
            .services
            .icons
            .icon_for_path(&entry.path, entry.is_dir)
        {
            img(icon)
                .w(px(size_px))
                .h(px(size_px))
                .into_any_element()
        } else {
            div()
                .w(px(size_px))
                .h(px(size_px))
                .flex()
                .items_center()
                .justify_center()
                .child(if entry.is_dir { "📁" } else { "📄" })
                .into_any_element()
        }
    }

    fn render_list_view(&self, colors: ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let is_search = self.search_results.is_some();
        let sort = self.tab_bar.active().sort;
        let item_count = self.visible_entries().len();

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
            // 表头
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(28.0))
                    .px_3()
                    .gap_2()
                    .bg(colors.toolbar_bg)
                    .border_b_1()
                    .border_color(colors.border)
                    .text_xs()
                    .text_color(colors.text_muted)
                    .child(div().flex_1().child(sort_header("sort-name", "名称", SortColumn::Name)))
                    .child(
                        div()
                            .w(px(90.0))
                            .text_right()
                            .child(sort_header("sort-size", "大小", SortColumn::Size)),
                    )
                    .child(
                        div()
                            .w(px(150.0))
                            .text_right()
                            .child(if is_search {
                                div().child("所在路径").into_any_element()
                            } else {
                                sort_header("sort-mod", "修改时间", SortColumn::Modified)
                                    .into_any_element()
                            }),
                    )
                    .child(
                        div()
                            .w(px(100.0))
                            .text_right()
                            .child(sort_header("sort-kind", "类型", SortColumn::Kind)),
                    ),
            )
            // 虚拟滚动列表
            .child(if item_count == 0 {
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(colors.text_muted)
                    .child(if let Some(err) = &self.load_error {
                        err.clone()
                    } else if is_search {
                        "无匹配搜索结果".to_string()
                    } else {
                        "此文件夹为空".to_string()
                    })
                    .into_any_element()
            } else {
                uniform_list(
                    "file-list",
                    item_count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                        let entries: Vec<FileEntry> = this
                            .visible_entries()
                            .into_iter()
                            .skip(range.start)
                            .take(range.end - range.start)
                            .cloned()
                            .collect();

                        let mut rows = Vec::with_capacity(entries.len());
                        for (offset, entry) in entries.into_iter().enumerate() {
                            let idx = range.start + offset;
                            let path = entry.path.clone();
                            let is_dir = entry.is_dir;
                            let is_selected = this.tab_bar.active().selected.contains(&path);
                            let is_cut = this.services.clipboard.is_cut(&path);
                            let is_renaming = this.renaming_path.as_ref() == Some(&path);
                            let icon_el = this.render_file_icon(&entry, 18.0, false, cx);

                            let drag_paths = if is_selected {
                                this.selected_paths()
                            } else {
                                vec![path.clone()]
                            };
                            let drag_label = if drag_paths.len() > 1 {
                                format!("{} 个项目", drag_paths.len())
                            } else {
                                entry.name.clone()
                            };
                            let drag_payload = DraggedFiles {
                                paths: drag_paths,
                                label: SharedString::from(drag_label),
                            };

                            let row_bg = if is_selected {
                                colors.selection_bg
                            } else if idx % 2 == 1 {
                                colors.row_alt_bg
                            } else {
                                colors.window_bg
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

                            let mut row = div()
                                .id(("row", idx))
                                .flex()
                                .items_center()
                                .h(px(30.0))
                                .px_3()
                                .gap_2()
                                .bg(row_bg)
                                .text_xs()
                                .text_color(text_col)
                                .when(is_cut, |d| d.opacity(0.45))
                                .when(!is_selected, |d| {
                                    d.hover(|s| s.bg(colors.row_hover_bg))
                                })
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                        this.context_menu = None;
                                        window.focus(&this.focus_handle, cx);
                                        if ev.click_count >= 2 {
                                            this.navigate_to(
                                                p_click.clone(),
                                                ev.modifiers.platform,
                                                cx,
                                            );
                                        } else if ev.modifiers.platform && is_dir {
                                            this.navigate_to(p_click.clone(), true, cx);
                                        } else {
                                            this.select_index(
                                                idx,
                                                ev.modifiers.platform,
                                                ev.modifiers.shift,
                                                cx,
                                            );
                                        }
                                    }),
                                )
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                        if !this.tab_bar.active().selected.contains(&p_rclick) {
                                            this.select_index(idx, false, false, cx);
                                        }
                                        this.context_menu = Some(ContextMenuState::Entry {
                                            path: p_rclick.clone(),
                                            is_dir,
                                            position: ev.position,
                                        });
                                        cx.notify();
                                    }),
                                )
                                .on_drag(drag_payload, |drag, _, _, cx| {
                                    cx.new(|_| DragPreview {
                                        label: drag.label.clone(),
                                    })
                                });

                            if is_dir {
                                row = row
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
                                            this.submit_transfer(
                                                op,
                                                drag.paths.clone(),
                                                p_drop.clone(),
                                            );
                                            cx.notify();
                                        },
                                    ));
                            }

                            row = row
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .overflow_hidden()
                                        .child(icon_el)
                                        .child(if is_renaming {
                                            div()
                                                .flex_1()
                                                .px_1()
                                                .rounded_sm()
                                                .bg(colors.surface_bg)
                                                .border_1()
                                                .border_color(colors.accent)
                                                .child(this.rename_input.clone())
                                                .into_any_element()
                                        } else {
                                            div()
                                                .flex_1()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .whitespace_nowrap()
                                                .child(entry.name.clone())
                                                .into_any_element()
                                        }),
                                )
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
                                );

                            rows.push(row);
                        }
                        rows
                    }),
                )
                .track_scroll(&self.list_scroll)
                .flex_1()
                .into_any_element()
            })
            .into_any_element()
    }

    fn render_grid_view(
        &self,
        colors: ThemeColors,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = self.visible_entries().len();
        if count == 0 {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(colors.text_muted)
                .child("此文件夹为空")
                .into_any_element();
        }

        let content_width =
            f32::from(window.viewport_size().width) - if self.sidebar_visible { 220.0 } else { 20.0 };
        let cols = ((content_width / 128.0).floor() as usize).clamp(2, 10);
        let row_count = count.div_ceil(cols);

        uniform_list(
            "file-grid",
            row_count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let all: Vec<FileEntry> = this.visible_entries().into_iter().cloned().collect();
                let mut rows = Vec::with_capacity(range.end - range.start);

                for row_idx in range {
                    let start = row_idx * cols;
                    let end = (start + cols).min(all.len());
                    let mut cells = Vec::with_capacity(cols);

                    for (idx, entry) in all.iter().enumerate().take(end).skip(start) {
                        let path = entry.path.clone();
                        let is_dir = entry.is_dir;
                        let is_selected = this.tab_bar.active().selected.contains(&path);
                        let is_cut = this.services.clipboard.is_cut(&path);
                        let icon_el = this.render_file_icon(entry, 56.0, true, cx);

                        let p_click = path.clone();
                        let p_rclick = path.clone();

                        cells.push(
                            div()
                                .id(("grid-cell", idx))
                                .w(px(116.0))
                                .h(px(114.0))
                                .p_2()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap_1p5()
                                .rounded_lg()
                                .bg(if is_selected {
                                    colors.selection_bg
                                } else {
                                    gpui::transparent_black()
                                })
                                .text_color(if is_selected {
                                    colors.selection_text
                                } else {
                                    colors.text_primary
                                })
                                .when(is_cut, |d| d.opacity(0.45))
                                .when(!is_selected, |d| {
                                    d.hover(|s| s.bg(colors.row_hover_bg))
                                })
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                        this.context_menu = None;
                                        window.focus(&this.focus_handle, cx);
                                        if ev.click_count >= 2 {
                                            this.navigate_to(
                                                p_click.clone(),
                                                ev.modifiers.platform,
                                                cx,
                                            );
                                        } else if ev.modifiers.platform && is_dir {
                                            this.navigate_to(p_click.clone(), true, cx);
                                        } else {
                                            this.select_index(
                                                idx,
                                                ev.modifiers.platform,
                                                ev.modifiers.shift,
                                                cx,
                                            );
                                        }
                                    }),
                                )
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                        if !this.tab_bar.active().selected.contains(&p_rclick) {
                                            this.select_index(idx, false, false, cx);
                                        }
                                        this.context_menu = Some(ContextMenuState::Entry {
                                            path: p_rclick.clone(),
                                            is_dir,
                                            position: ev.position,
                                        });
                                        cx.notify();
                                    }),
                                )
                                .child(icon_el)
                                .child(
                                    div()
                                        .w_full()
                                        .text_xs()
                                        .text_center()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .whitespace_nowrap()
                                        .child(entry.name.clone()),
                                ),
                        );
                    }

                    rows.push(
                        div()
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
        .flex_1()
        .into_any_element()
    }

    fn render_status_bar(&self, colors: ThemeColors) -> impl IntoElement {
        let total = self.visible_entries().len();
        let sel = self.tab_bar.active().selected.len();
        let index_text = match &self.index_status {
            IndexStatus::Idle => "索引待机".to_string(),
            IndexStatus::LoadingCache => "正在加载索引快照...".to_string(),
            IndexStatus::Scanning { .. } => "正在后台构建索引...".to_string(),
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
            .h(px(26.0))
            .px_3()
            .bg(colors.sidebar_bg)
            .border_t_1()
            .border_color(colors.border)
            .text_xs()
            .text_color(colors.text_muted)
            .child(if let Some((msg, is_err)) = &self.toast {
                div()
                    .text_color(if *is_err {
                        colors.danger
                    } else {
                        colors.accent
                    })
                    .child(msg.clone())
            } else {
                div().child(if sel > 0 {
                    format!("共 {total} 项 · 已选 {sel} 项")
                } else {
                    format!("共 {total} 项")
                })
            })
            .child(index_text)
    }

    fn render_overlays(&self, colors: ThemeColors, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut layers = Vec::new();

        // 1. 后台传输进度条浮层
        if let Some(prog) = self.active_transfers.values().next() {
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

            layers.push(
                div()
                    .absolute()
                    .right_4()
                    .bottom(px(36.0))
                    .w(px(320.0))
                    .p_3()
                    .rounded_lg()
                    .bg(colors.surface_bg)
                    .border_1()
                    .border_color(colors.border)
                    .shadow_md()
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
            );
        }

        // 2. 右键上下文菜单
        if let Some(menu) = &self.context_menu {
            let menu_btn = |id: &'static str, label: &'static str, danger: bool| {
                div()
                    .id(id)
                    .px_3()
                    .py_1p5()
                    .rounded_sm()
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

            let (pos, items): (Point<Pixels>, Vec<AnyElement>) = match menu.clone() {
                ContextMenuState::Tab { tab_id, position } => {
                    let pinned = self
                        .tab_bar
                        .tabs
                        .iter()
                        .find(|t| t.id == tab_id)
                        .map(|t| t.pinned)
                        .unwrap_or(false);
                    (
                        position,
                        vec![
                            menu_btn("cm-pin", if pinned { "取消固定标签" } else { "固定标签页" }, false)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.tab_bar.toggle_pin(tab_id);
                                        this.context_menu = None;
                                        this.save_session();
                                        cx.notify();
                                    }),
                                )
                                .into_any_element(),
                            menu_btn("cm-dup", "复制标签页", false)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.tab_bar.duplicate_tab(tab_id);
                                        this.context_menu = None;
                                        this.reload_active_tab(cx);
                                        this.save_session();
                                    }),
                                )
                                .into_any_element(),
                            menu_btn("cm-close-other", "关闭其他标签页", false)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.tab_bar.close_other_tabs(tab_id);
                                        this.context_menu = None;
                                        this.reload_active_tab(cx);
                                        this.sync_watched_dirs();
                                        this.save_session();
                                    }),
                                )
                                .into_any_element(),
                            menu_btn("cm-close-right", "关闭右侧标签页", false)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.tab_bar.close_tabs_to_right(tab_id);
                                        this.context_menu = None;
                                        this.reload_active_tab(cx);
                                        this.sync_watched_dirs();
                                        this.save_session();
                                    }),
                                )
                                .into_any_element(),
                        ],
                    )
                }
                ContextMenuState::Entry {
                    path,
                    is_dir,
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
                    if is_dir {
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

            layers.push(
                div()
                    .absolute()
                    .left(pos.x)
                    .top(pos.y)
                    .w(px(176.0))
                    .p_1()
                    .rounded_lg()
                    .bg(colors.surface_bg)
                    .border_1()
                    .border_color(colors.border)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .children(items)
                    .into_any_element(),
            );
        }

        // 3. 文件名冲突弹窗
        if let Some(prompt) = &self.pending_conflict {
            let file_name = prompt
                .destination
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let apply_all = self.conflict_apply_all;

            let action_btn = |id: &'static str, label: &'static str, action: ConflictAction, primary: bool| {
                div()
                    .id(id)
                    .px_3()
                    .py_1p5()
                    .rounded_md()
                    .text_xs()
                    .bg(if primary {
                        colors.accent
                    } else {
                        colors.tab_active_bg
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
                            if let Some(p) = this.pending_conflict.take() {
                                let _ = p.responder.send(ConflictResolution {
                                    action,
                                    apply_to_all: this.conflict_apply_all,
                                });
                            }
                            cx.notify();
                        }),
                    )
                    .child(label)
            };

            layers.push(
                div()
                    .absolute()
                    .inset_0()
                    .bg(colors.backdrop)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .w(px(420.0))
                            .p_4()
                            .rounded_xl()
                            .bg(colors.surface_bg)
                            .border_1()
                            .border_color(colors.border)
                            .shadow_lg()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child("发现同名文件冲突"))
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
            );
        }

        // 4. 永久删除确认弹窗
        if let Some(paths) = &self.confirm_perm_delete {
            let count = paths.len();
            layers.push(
                div()
                    .absolute()
                    .inset_0()
                    .bg(colors.backdrop)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .w(px(380.0))
                            .p_4()
                            .rounded_xl()
                            .bg(colors.surface_bg)
                            .border_1()
                            .border_color(colors.border)
                            .shadow_lg()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child("确认永久删除？"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(colors.text_muted)
                                    .child(format!(
                                        "将彻底删除选中的 {count} 个项目，不经过废纸篓且无法恢复。"
                                    )),
                            )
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
                                            .rounded_md()
                                            .text_xs()
                                            .bg(colors.tab_active_bg)
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    this.confirm_perm_delete = None;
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
                                            .rounded_md()
                                            .text_xs()
                                            .bg(colors.danger)
                                            .text_color(colors.accent_fg)
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    if let Some(list) =
                                                        this.confirm_perm_delete.take()
                                                    {
                                                        match delete_permanently(&list) {
                                                            Ok(()) => {
                                                                for p in &list {
                                                                    this.services
                                                                        .index
                                                                        .remove_path(p);
                                                                }
                                                                this.reload_active_tab(cx);
                                                                this.show_toast(
                                                                    "已永久删除选中项目",
                                                                    false,
                                                                    cx,
                                                                );
                                                            }
                                                            Err(e) => this.show_toast(
                                                                e.to_string(),
                                                                true,
                                                                cx,
                                                            ),
                                                        }
                                                    }
                                                }),
                                            )
                                            .child("永久删除"),
                                    ),
                            ),
                    )
                    .into_any_element(),
            );
        }

        // 5. 自研搜索引擎索引配置弹窗
        if self.show_settings {
            let cfg = self.services.config.read().clone();
            layers.push(
                div()
                    .absolute()
                    .inset_0()
                    .bg(colors.backdrop)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .w(px(520.0))
                            .p_4()
                            .rounded_xl()
                            .bg(colors.surface_bg)
                            .border_1()
                            .border_color(colors.border)
                            .shadow_lg()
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
                                                cx.listener(|this, _, _, cx| {
                                                    this.show_settings = false;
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
                                                                let (roots, excluded) = {
                                                                    let mut c = this
                                                                        .services
                                                                        .config
                                                                        .write();
                                                                    c.index_roots
                                                                        .retain(|x| x != &r);
                                                                    let _ = c.save();
                                                                    (
                                                                        c.index_roots.clone(),
                                                                        c.excluded_dirs.clone(),
                                                                    )
                                                                };
                                                                this.services
                                                                    .index
                                                                    .update_config(roots, excluded);
                                                                cx.notify();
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
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .gap_1()
                                            .children(cfg.excluded_dirs.into_iter().enumerate().map(
                                                |(i, rule)| {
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
                                                                let (roots, excluded) = {
                                                                    let mut c = this
                                                                        .services
                                                                        .config
                                                                        .write();
                                                                    c.excluded_dirs.retain(|x| {
                                                                        x != &rule_clone
                                                                    });
                                                                    let _ = c.save();
                                                                    (
                                                                        c.index_roots.clone(),
                                                                        c.excluded_dirs.clone(),
                                                                    )
                                                                };
                                                                this.services
                                                                    .index
                                                                    .update_config(roots, excluded);
                                                                cx.notify();
                                                            }),
                                                        )
                                                        .child(format!("{rule} ×"))
                                                },
                                            )),
                                    )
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
                                            .rounded_md()
                                            .bg(colors.accent)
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
            );
        }

        layers
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = ThemeColors::resolve(self.theme_mode, window.appearance());

        // 同步所有输入框的主题文字颜色
        for input in [
            &self.search_input,
            &self.path_input,
            &self.rename_input,
            &self.add_root_input,
            &self.add_exclude_input,
        ] {
            input.update(cx, |i, _| {
                i.set_colors(
                    colors.text_primary,
                    colors.text_muted,
                    colors.selection_bg.opacity(0.4),
                    colors.accent,
                );
            });
        }

        let current_dir = self.tab_bar.active().current_dir().clone();
        let view_mode = self.tab_bar.active().view_mode;

        let search_banner = self.search_results.as_ref().map(|res| {
            let scope_name = match self.search_scope {
                SearchScope::Global => "全局内存索引",
                SearchScope::Folder => "当前目录多线程扫描",
            };
            div()
                .flex()
                .items_center()
                .justify_between()
                .px_3()
                .py_1p5()
                .bg(colors.sidebar_bg)
                .border_b_1()
                .border_color(colors.border)
                .text_xs()
                .child(format!(
                    "{scope_name} · 命中 {} 项（显示前 {} 项）· {:.1} ms",
                    res.total_matched,
                    res.hits.len(),
                    res.elapsed_ms
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .id("banner-pin-search")
                                .text_color(colors.accent)
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        this.pin_current_search_as_tab(window, cx);
                                    }),
                                )
                                .child("固定为独立 Tab (⌘↵)"),
                        )
                        .child(
                            div()
                                .id("banner-clear-search")
                                .text_color(colors.text_muted)
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        this.clear_live_search(window, cx);
                                    }),
                                )
                                .child("清空 (Esc)"),
                        ),
                )
        });

        let main_content = match view_mode {
            ViewMode::List => self.render_list_view(colors, cx),
            ViewMode::Grid => self.render_grid_view(colors, window, cx),
        };

        let overlays = self.render_overlays(colors, cx);

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.window_bg)
            .text_color(colors.text_primary)
            .key_context("Workspace")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_open_selected))
            .on_action(cx.listener(Self::on_rename_selected))
            .on_action(cx.listener(Self::on_quick_look))
            .on_action(cx.listener(Self::on_go_up))
            .on_action(cx.listener(Self::on_go_back))
            .on_action(cx.listener(Self::on_go_forward))
            .on_action(cx.listener(Self::on_new_tab))
            .on_action(cx.listener(Self::on_close_tab))
            .on_action(cx.listener(Self::on_reopen_tab))
            .on_action(cx.listener(Self::on_next_tab))
            .on_action(cx.listener(Self::on_prev_tab))
            .on_action(cx.listener(|this, _: &SelectTab1, _, cx| this.select_tab_slot(1, cx)))
            .on_action(cx.listener(|this, _: &SelectTab2, _, cx| this.select_tab_slot(2, cx)))
            .on_action(cx.listener(|this, _: &SelectTab3, _, cx| this.select_tab_slot(3, cx)))
            .on_action(cx.listener(|this, _: &SelectTab4, _, cx| this.select_tab_slot(4, cx)))
            .on_action(cx.listener(|this, _: &SelectTab5, _, cx| this.select_tab_slot(5, cx)))
            .on_action(cx.listener(|this, _: &SelectTab6, _, cx| this.select_tab_slot(6, cx)))
            .on_action(cx.listener(|this, _: &SelectTab7, _, cx| this.select_tab_slot(7, cx)))
            .on_action(cx.listener(|this, _: &SelectTab8, _, cx| this.select_tab_slot(8, cx)))
            .on_action(cx.listener(|this, _: &SelectTab9, _, cx| this.select_tab_slot(9, cx)))
            .on_action(cx.listener(Self::on_new_window))
            .on_action(cx.listener(Self::on_new_folder))
            .on_action(cx.listener(Self::on_focus_folder_search))
            .on_action(cx.listener(Self::on_focus_global_search))
            .on_action(cx.listener(Self::on_focus_address_bar))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_toggle_hidden))
            .on_action(cx.listener(Self::on_toggle_view_mode))
            .on_action(cx.listener(Self::on_copy_files))
            .on_action(cx.listener(Self::on_cut_files))
            .on_action(cx.listener(Self::on_paste_files))
            .on_action(cx.listener(Self::on_move_paste_files))
            .on_action(cx.listener(Self::on_trash_selected))
            .on_action(cx.listener(Self::on_permanent_delete))
            .on_action(cx.listener(Self::on_select_all))
            .on_action(cx.listener(Self::on_move_up))
            .on_action(cx.listener(Self::on_move_down))
            .on_action(cx.listener(Self::on_extend_up))
            .on_action(cx.listener(Self::on_extend_down))
            .on_action(cx.listener(Self::on_escape))
            .on_action(cx.listener(Self::on_pin_search_as_tab))
            // 接收外部 macOS 应用拖入文件
            .drag_over::<ExternalPaths>(move |style, _, _, _| {
                style.border_2().border_color(colors.accent)
            })
            .on_drop(cx.listener(move |this, external: &ExternalPaths, _, cx| {
                let paths = external.paths().to_vec();
                if !paths.is_empty() && !this.tab_bar.active().is_search_tab() {
                    this.submit_transfer(TransferOp::Copy, paths, current_dir.clone());
                    cx.notify();
                }
            }))
            .child(self.render_tab_bar(colors, cx))
            .child(self.render_toolbar(colors, cx))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .overflow_hidden()
                    .when(self.sidebar_visible, |d| {
                        d.child(self.render_sidebar(colors, cx))
                    })
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .when_some(search_banner, |d, b| d.child(b))
                            .child(main_content),
                    ),
            )
            .child(self.render_status_bar(colors))
            .children(overlays)
    }
}

fn expand_tilde(input: &str) -> PathBuf {
    if let Some(rest) = input.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    if input == "~"
        && let Some(home) = dirs::home_dir()
    {
        return home;
    }
    PathBuf::from(input)
}
