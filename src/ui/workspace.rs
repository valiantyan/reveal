use crate::config::{
    AppConfig, BookmarkStore, SessionState, ThemeMode, WindowSession, parse_user_path,
};
use crate::fs::{
    ConflictPrompt, DirWatcher, TransferEngine, TransferEvent, TransferOp, TransferProgress,
    create_unique_folder, list_directory, move_to_trash, rename_entry,
};
use crate::macos::{
    ClipboardIntent, FileClipboard, IconCache, IconSize, QuickLookController, VolumeInfo,
    classify_file_badge, list_mounted_volumes, open_full_disk_access_settings, open_path,
};
use crate::model::{
    FileEntry, PinnedSearch, SearchScope, SortColumn, SortOrder, TabBarModel, TabId, TabKind,
    ViewMode, format_size, format_time,
};
use crate::search::{GlobalIndex, IndexStatus, SearchQuery, SearchResultSet, search_folder};
use crate::ui::actions::*;
use crate::ui::components::{sf_icon, sync_input_colors};
use crate::ui::modals::{SettingsModal, SettingsModalEvent};
use crate::ui::pages::{
    BookmarksPage, BookmarksPageEvent, SessionPageSnapshot, SessionTabRow, SessionsPage,
    SessionsPageEvent,
};
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::theme::ThemeColors;
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, ExternalPaths, FocusHandle, Focusable,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels, Point,
    Render, SharedString, Styled, Subscription, TitlebarOptions, UniformListScrollHandle, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, div, img, point, prelude::*, px, rgb,
    size, uniform_list,
};
use parking_lot::RwLock;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// 跨窗口共享的底层服务（全局搜索索引、传输引擎、目录监听、原生图标、剪贴板、书签库与多窗口会话表）
#[derive(Clone)]
pub struct AppServices {
    pub config: Arc<RwLock<AppConfig>>,
    pub bookmarks: Arc<RwLock<BookmarkStore>>,
    pub index: Arc<GlobalIndex>,
    pub transfers: Arc<TransferEngine>,
    pub watcher: Arc<DirWatcher>,
    pub icons: Arc<IconCache>,
    pub clipboard: Arc<FileClipboard>,
    pub quick_look: Arc<QuickLookController>,
    pub next_window_id: Arc<AtomicU64>,
    pub window_sessions: Arc<RwLock<HashMap<u64, WindowSession>>>,
    pub app_quitting: Arc<AtomicBool>,
}

#[derive(Clone)]
struct DraggedTab {
    tab_id: TabId,
    title: SharedString,
}

#[derive(Clone)]
struct DraggedFiles {
    paths: Arc<Vec<PathBuf>>,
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
pub(crate) enum ContextMenuState {
    Tab {
        tab_id: TabId,
        position: Point<Pixels>,
    },
    Entry {
        path: PathBuf,
        is_browsable_dir: bool,
        position: Point<Pixels>,
    },
}

struct DirLoadError {
    message: String,
    is_permission_denied: bool,
    path: PathBuf,
}

impl DirLoadError {
    fn from_anyhow(path: PathBuf, err: &anyhow::Error) -> Self {
        let is_permission_denied = err.chain().any(|cause| {
            cause
                .downcast_ref::<std::io::Error>()
                .is_some_and(|io_err| io_err.kind() == std::io::ErrorKind::PermissionDenied)
        });
        Self {
            message: err.to_string(),
            is_permission_denied,
            path,
        }
    }
}

pub struct WorkspaceView {
    pub(crate) window_id: u64,
    pub(crate) services: AppServices,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) tab_bar: TabBarModel,
    entries: Vec<FileEntry>,
    loaded_dir: Option<PathBuf>,
    dir_load_gen: u64,
    load_error: Option<DirLoadError>,
    list_scroll: UniformListScrollHandle,
    grid_scroll: UniformListScrollHandle,
    last_grid_cols: usize,
    volumes: Vec<VolumeInfo>,
    sidebar_visible: bool,
    bookmark_bar_visible: bool,
    show_hidden: bool,
    theme_mode: ThemeMode,

    // 搜索状态
    search_input: Entity<TextInput>,
    search_scope: SearchScope,
    pub(crate) search_results: Option<SearchResultSet>,
    search_generation: u64,
    search_cancel: Arc<AtomicBool>,

    // 浏览器式常驻绝对路径地址栏
    path_input: Entity<TextInput>,
    pub(crate) pending_select_path: Option<PathBuf>,

    // 独立 GPUI Entity 子视图（自管 TextInput 与表单状态，通过 EventEmitter 向上通信）
    bookmarks_page: Entity<BookmarksPage>,
    sessions_page: Entity<SessionsPage>,
    pub(crate) settings_modal: Entity<SettingsModal>,

    // 原地重命名
    renaming_path: Option<PathBuf>,
    rename_input: Entity<TextInput>,

    // 索引设置弹窗显示开关
    pub(crate) show_settings: bool,

    // 浮层与交互反馈
    pub(crate) context_menu: Option<ContextMenuState>,
    pub(crate) active_transfers: HashMap<u64, TransferProgress>,
    pub(crate) conflict_queue: VecDeque<ConflictPrompt>,
    pub(crate) conflict_apply_all: bool,
    pub(crate) confirm_perm_delete: Option<Vec<PathBuf>>,
    toast: Option<(String, bool, Instant)>,
    index_status: IndexStatus,

    _subscriptions: Vec<Subscription>,
}

impl Drop for WorkspaceView {
    fn drop(&mut self) {
        self.services.watcher.remove_window(self.window_id);
        self.services.transfers.unsubscribe(self.window_id);
        // ⌘Q 整体退出应用时保留所有窗口会话；用户手动关窗时从内存会话表移除本窗口，
        // 仅当仍有其他窗口存活时覆盖落盘（最后一个窗口保留磁盘会话供 Dock 重开恢复）
        if self.services.app_quitting.load(Ordering::SeqCst) {
            return;
        }
        let mut sessions = self.services.window_sessions.write();
        sessions.remove(&self.window_id);
        if !sessions.is_empty() {
            let _ = persist_all_sessions(&sessions);
        }
    }
}

impl Focusable for WorkspaceView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// macOS `.app` 应用程序包在文件系统上也是目录，双击/Enter 应启动应用而非进入包目录
pub(crate) fn is_browsable_dir(path: &Path) -> bool {
    path.is_dir() && path.extension().and_then(|e| e.to_str()) != Some("app")
}

fn persist_all_sessions(map: &HashMap<u64, WindowSession>) -> anyhow::Result<()> {
    let mut keys: Vec<u64> = map.keys().copied().collect();
    keys.sort_unstable();
    let windows = keys
        .into_iter()
        .filter_map(|k| map.get(&k).cloned())
        .collect();
    SessionState {
        windows,
        ..Default::default()
    }
    .save()
}

impl WorkspaceView {
    pub fn open_window(services: AppServices, restored: Option<WindowSession>, cx: &mut App) {
        let bounds = gpui::Bounds::centered(None, size(px(1160.0), px(740.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(860.0), px(540.0))),
            window_background: WindowBackgroundAppearance::Blurred,
            titlebar: Some(TitlebarOptions {
                title: Some("Reveal".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(14.0), px(15.0))),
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
        let window_id = services.next_window_id.fetch_add(1, Ordering::Relaxed);
        let cfg = services.config.read().clone();
        let default_dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        let tab_bar = restored
            .and_then(|s| {
                let idx = s.active_index;
                TabBarModel::from_restored(s.into_tab_states(), idx)
            })
            .unwrap_or_else(|| TabBarModel::new(default_dir, cfg.default_view));

        let search_input = cx.new(|cx| TextInput::new("搜索文件 (支持 ext:rs / is:dir) ⌘F", cx));
        let path_input = cx.new(|cx| {
            TextInput::new("输入绝对路径并按 Enter 跳转...", cx).with_select_all_on_click(true)
        });
        let rename_input = cx.new(|cx| TextInput::new("输入新名称...", cx));

        let initial_session_snapshot = Self::build_session_snapshot(&tab_bar);
        let bookmarks_page = cx.new(|cx| {
            BookmarksPage::new(
                Arc::clone(&services.bookmarks),
                Arc::clone(&services.icons),
                cfg.theme,
                window,
                cx,
            )
        });
        let sessions_page = cx.new(|cx| {
            SessionsPage::new(
                Arc::clone(&services.icons),
                cfg.theme,
                initial_session_snapshot,
                window,
                cx,
            )
        });
        let settings_modal = cx.new(|cx| {
            SettingsModal::new(
                Arc::clone(&services.config),
                Arc::clone(&services.index),
                cfg.theme,
                window,
                cx,
            )
        });

        let mut subscriptions = Vec::new();

        subscriptions.push(cx.subscribe_in(
            &bookmarks_page,
            window,
            |this, _, event: &BookmarksPageEvent, window, cx| match event {
                BookmarksPageEvent::OpenPath { path, in_new_tab } => {
                    this.open_bookmark_path(path.clone(), *in_new_tab, window, cx);
                }
                BookmarksPageEvent::OpenFileLocation(path) => {
                    this.open_and_select_file(path.clone(), true, window, cx);
                }
                BookmarksPageEvent::BookmarksChanged => cx.notify(),
                BookmarksPageEvent::Toast { message, is_error } => {
                    this.show_toast(message.clone(), *is_error, cx);
                }
                BookmarksPageEvent::RequestWorkspaceFocus => {
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &sessions_page,
            window,
            |this, _, event: &SessionsPageEvent, window, cx| match event {
                SessionsPageEvent::SwitchTab(id) => this.switch_to_tab(*id, window, cx),
                SessionsPageEvent::TogglePin(id) => this.toggle_pin_tab(*id, cx),
                SessionsPageEvent::MoveTab { id, offset } => {
                    if this.tab_bar.move_tab_by_offset(*id, *offset) {
                        this.save_session_or_toast(cx);
                        cx.notify();
                    }
                }
                SessionsPageEvent::RemoveTab(id) => {
                    this.close_tab_by_id(
                        *id,
                        true,
                        Some("已删除会话记录并更新 session.json"),
                        window,
                        cx,
                    );
                }
                SessionsPageEvent::AddTab { raw_path, pinned } => {
                    this.add_session_tab(raw_path, *pinned, window, cx);
                }
                SessionsPageEvent::CommitEditTab { id, raw_path } => {
                    this.commit_session_tab_path(*id, raw_path, window, cx);
                }
                SessionsPageEvent::ReloadFromDisk => {
                    this.reload_session_from_disk(window, cx);
                }
                SessionsPageEvent::OpenFileLocation(path) => {
                    this.open_and_select_file(path.clone(), true, window, cx);
                }
                SessionsPageEvent::RequestWorkspaceFocus => {
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &settings_modal,
            window,
            |this, _, event: &SettingsModalEvent, window, cx| match event {
                SettingsModalEvent::AddRoot(path) => {
                    let expanded = path.clone();
                    this.update_index_config(
                        |c| {
                            if !c.index_roots.contains(&expanded) {
                                c.index_roots.push(expanded.clone());
                            }
                        },
                        "已添加索引目录并触发增量扫描",
                        cx,
                    );
                }
                SettingsModalEvent::RemoveRoot(path) => {
                    let target = path.clone();
                    this.update_index_config(
                        |c| c.index_roots.retain(|x| x != &target),
                        "已移除索引目录并重建索引",
                        cx,
                    );
                }
                SettingsModalEvent::AddExclude(rule) => {
                    let r = rule.clone();
                    this.update_index_config(
                        |c| {
                            if !c.excluded_dirs.contains(&r) {
                                c.excluded_dirs.push(r.clone());
                            }
                        },
                        "已更新排除规则并重建索引",
                        cx,
                    );
                }
                SettingsModalEvent::RemoveExclude(rule) => {
                    let target = rule.clone();
                    this.update_index_config(
                        |c| c.excluded_dirs.retain(|x| x != &target),
                        "已移除排除规则并重建索引",
                        cx,
                    );
                }
                SettingsModalEvent::RebuildIndex => {
                    this.services.index.spawn_background_rebuild();
                    this.show_toast("已触发后台全量重建索引", false, cx);
                }
                SettingsModalEvent::Toast { message, is_error } => {
                    this.show_toast(message.clone(), *is_error, cx);
                }
                SettingsModalEvent::Close => {
                    this.show_settings = false;
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &search_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Changed(text) => this.trigger_search(text.clone(), cx),
                InputEvent::Submit(_) => {
                    if this.tab_bar.active().is_search_tab() {
                        this.save_session_or_toast(cx);
                    }
                    window.focus(&this.focus_handle, cx);
                }
                InputEvent::SubmitCmd(_) => this.pin_current_search_as_tab(window, cx),
                InputEvent::Escape => this.clear_live_search(window, cx),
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
                    this.sync_address_bar(cx);
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
                InputEvent::Changed(_) => {}
            },
        ));

        let path_focus_handle = path_input.read(cx).focus_handle(cx);
        subscriptions.push(cx.on_blur(&path_focus_handle, window, |this, window, cx| {
            // 仅在窗口仍处于前台（用户点击本窗口其他区域）时还原地址栏，
            // 避免临时切换其他 App 复制路径时清空未提交的输入
            if window.is_window_active() {
                this.sync_address_bar(cx);
            }
        }));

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

        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        let mut view = Self {
            window_id,
            index_status: services.index.status(),
            services,
            focus_handle,
            tab_bar,
            entries: Vec::new(),
            loaded_dir: None,
            dir_load_gen: 0,
            load_error: None,
            list_scroll: UniformListScrollHandle::new(),
            grid_scroll: UniformListScrollHandle::new(),
            last_grid_cols: 4,
            volumes: list_mounted_volumes(),
            sidebar_visible: cfg.sidebar_visible,
            bookmark_bar_visible: cfg.bookmark_bar_visible,
            show_hidden: cfg.show_hidden,
            theme_mode: cfg.theme,
            search_input,
            search_scope: SearchScope::Folder,
            search_results: None,
            search_generation: 0,
            search_cancel: Arc::new(AtomicBool::new(false)),
            path_input,
            pending_select_path: None,
            bookmarks_page,
            sessions_page,
            settings_modal,
            renaming_path: None,
            rename_input,
            show_settings: false,
            context_menu: None,
            active_transfers: HashMap::new(),
            conflict_queue: VecDeque::new(),
            conflict_apply_all: false,
            confirm_perm_delete: None,
            toast: None,
            _subscriptions: subscriptions,
        };

        view.reload_active_tab(cx);
        view.sync_watched_dirs();
        let _ = view.save_session();
        view.start_background_pump(cx);
        view
    }

    pub(crate) fn update_index_config(
        &mut self,
        mutate: impl FnOnce(&mut AppConfig),
        toast_msg: &str,
        cx: &mut Context<Self>,
    ) {
        let (roots, excluded) = {
            let mut cfg = self.services.config.write();
            mutate(&mut cfg);
            let _ = cfg.save();
            (cfg.index_roots.clone(), cfg.excluded_dirs.clone())
        };
        self.services.index.update_config(roots, excluded);
        self.show_toast(toast_msg, false, cx);
    }

    /// 定期排空本窗口订阅的 FSEvents 目录刷新、文件传输进度与索引状态事件
    fn start_background_pump(&self, cx: &mut Context<Self>) {
        let watcher_rx = self.services.watcher.subscribe();
        let transfer_rx = self.services.transfers.subscribe(self.window_id);
        let index = Arc::clone(&self.services.index);

        cx.spawn(async move |this, cx| {
            let mut tick: u32 = 0;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                tick = tick.wrapping_add(1);

                let mut dirty_dirs = HashSet::new();
                while let Ok(dir) = watcher_rx.try_recv() {
                    dirty_dirs.insert(dir);
                }

                let mut transfer_events = Vec::new();
                while let Ok(ev) = transfer_rx.try_recv() {
                    transfer_events.push(ev);
                }

                let next_status = index.status();
                // 每 ~2.4 秒后台刷新一次 /Volumes，支持外接磁盘和 .dmg 热插拔
                let next_volumes = if tick.is_multiple_of(20) {
                    Some(
                        cx.background_executor()
                            .spawn(async { list_mounted_volumes() })
                            .await,
                    )
                } else {
                    None
                };

                let keep_going = this.update(cx, |this, cx| {
                    let mut changed = false;

                    if let Some(vols) = next_volumes
                        && vols != this.volumes
                    {
                        this.volumes = vols;
                        changed = true;
                    }

                    if let Some((_, _, set_at)) = &this.toast
                        && set_at.elapsed() >= Duration::from_secs(4)
                    {
                        this.toast = None;
                        changed = true;
                    }

                    if this.index_status != next_status {
                        this.index_status = next_status;
                        changed = true;
                    }

                    let mut need_refresh = false;
                    let active_dir = this.tab_bar.active().current_dir().clone();
                    // 仅在真正收到事件时才调用 canonicalize，避免 120ms 空闲轮询触发磁盘 I/O
                    let active_dir_canon = if !dirty_dirs.is_empty() || !transfer_events.is_empty()
                    {
                        std::fs::canonicalize(&active_dir).ok()
                    } else {
                        None
                    };

                    for ev in transfer_events {
                        changed = true;
                        match ev {
                            TransferEvent::Progress(prog) => {
                                this.active_transfers.insert(prog.job_id, prog);
                            }
                            TransferEvent::Conflict(prompt) => {
                                this.renaming_path = None;
                                this.conflict_queue.push_back(prompt);
                            }
                            TransferEvent::Finished {
                                job_id,
                                op,
                                affected_dirs,
                                canceled,
                                error,
                            } => {
                                this.active_transfers.remove(&job_id);
                                this.conflict_queue.retain(|p| p.job_id != job_id);
                                if affected_dirs.iter().any(|d| {
                                    *d == active_dir
                                        || active_dir_canon.as_ref().is_some_and(|ac| {
                                            std::fs::canonicalize(d).ok().as_ref() == Some(ac)
                                        })
                                }) {
                                    need_refresh = true;
                                }
                                if let Some(err) = error {
                                    this.toast =
                                        Some((format!("操作失败: {err}"), true, Instant::now()));
                                } else if canceled {
                                    this.toast =
                                        Some(("已取消传输任务".into(), false, Instant::now()));
                                } else {
                                    let label = match op {
                                        TransferOp::Copy => "复制完成",
                                        TransferOp::Move => "移动完成",
                                    };
                                    this.toast = Some((label.into(), false, Instant::now()));
                                }
                            }
                        }
                    }

                    if this.tab_bar.active().is_directory_tab()
                        && this.search_results.is_none()
                        && (dirty_dirs.contains(&active_dir)
                            || active_dir_canon
                                .as_ref()
                                .is_some_and(|ac| dirty_dirs.contains(ac)))
                    {
                        need_refresh = true;
                    }

                    if need_refresh {
                        this.refresh_after_mutation(cx);
                    }
                    if changed {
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

    pub(crate) fn show_toast(
        &mut self,
        msg: impl Into<String>,
        is_error: bool,
        cx: &mut Context<Self>,
    ) {
        self.toast = Some((msg.into(), is_error, Instant::now()));
        cx.notify();
    }

    pub(crate) fn session_window_index(&self) -> usize {
        let map = self.services.window_sessions.read();
        let mut keys: Vec<u64> = map.keys().copied().collect();
        keys.sort_unstable();
        keys.iter().position(|&k| k == self.window_id).unwrap_or(0)
    }

    pub(crate) fn save_session(&self) -> anyhow::Result<()> {
        let win = WindowSession::from_tabs(&self.tab_bar.tabs, self.tab_bar.active_index());
        let mut map = self.services.window_sessions.write();
        map.insert(self.window_id, win);
        persist_all_sessions(&map)
    }

    pub(crate) fn save_session_or_toast(&mut self, cx: &mut Context<Self>) {
        if let Err(err) = self.save_session() {
            self.show_toast(format!("写入 session.json 失败: {err}"), true, cx);
        }
    }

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
            self.sessions_page.update(cx, |p, _| p.clear_editing_if(id));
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

    pub(crate) fn sync_watched_dirs(&self) {
        let dirs: HashSet<PathBuf> = self
            .tab_bar
            .tabs
            .iter()
            .filter_map(|t| match &t.kind {
                TabKind::Directory(p) => Some(p.clone()),
                TabKind::Search(_) | TabKind::Bookmarks | TabKind::Sessions => None,
            })
            .collect();
        self.services.watcher.sync_window_dirs(self.window_id, dirs);
    }

    fn reconcile_selection_with_entries(&mut self) {
        let valid: HashSet<&PathBuf> = self.entries.iter().map(|e| &e.path).collect();
        let len = self.entries.len();
        let tab = self.tab_bar.active_mut();
        tab.selected.retain(|p| valid.contains(p));
        if len == 0 {
            tab.focus_index = None;
            tab.anchor_index = None;
        } else {
            if let Some(f) = tab.focus_index {
                tab.focus_index = Some(f.min(len - 1));
            }
            if let Some(a) = tab.anchor_index {
                tab.anchor_index = Some(a.min(len - 1));
            }
        }
    }

    pub(crate) fn sync_address_bar(&mut self, cx: &mut Context<Self>) {
        let addr = self.tab_bar.active().address_display();
        if self.path_input.read(cx).value() != addr {
            self.path_input.update(cx, |i, cx| i.set_value(addr, cx));
        }
    }

    pub(crate) fn apply_pending_select(&mut self) {
        let Some(target) = self.pending_select_path.take() else {
            return;
        };
        if let Some(idx) = self.entries.iter().position(|e| e.path == target) {
            let view_mode = self.tab_bar.active().view_mode;
            let tab = self.tab_bar.active_mut();
            tab.selected.clear();
            tab.selected.insert(target);
            tab.focus_index = Some(idx);
            tab.anchor_index = Some(idx);
            match view_mode {
                ViewMode::List => {
                    self.list_scroll
                        .scroll_to_item(idx, gpui::ScrollStrategy::Center);
                }
                ViewMode::Grid => {
                    let row = idx / self.last_grid_cols.max(1);
                    self.grid_scroll
                        .scroll_to_item(row, gpui::ScrollStrategy::Center);
                }
            }
        }
    }

    /// 后台异步加载目录条目，带代际校验防快速切 Tab 串页，绝不阻塞 UI 主线程首帧
    fn spawn_directory_load(&mut self, dir: PathBuf, check_renaming: bool, cx: &mut Context<Self>) {
        self.dir_load_gen = self.dir_load_gen.wrapping_add(1);
        let gen_id = self.dir_load_gen;
        let show_hidden = self.show_hidden;
        let sort = self.tab_bar.active().sort;
        if self.loaded_dir.as_ref() != Some(&dir) {
            self.entries.clear();
            self.load_error = None;
        }
        let dir_for_bg = dir.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { list_directory(&dir_for_bg, show_hidden, sort) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.dir_load_gen != gen_id {
                    return;
                }
                match result {
                    Ok(list) => {
                        this.entries = list;
                        this.loaded_dir = Some(dir);
                        this.load_error = None;
                    }
                    Err(e) => {
                        this.entries.clear();
                        this.loaded_dir = None;
                        this.load_error = Some(DirLoadError::from_anyhow(dir, &e));
                    }
                }
                if let Some(renaming) = this.renaming_path.clone() {
                    if let Some(idx) = this.entries.iter().position(|e| e.path == renaming) {
                        match this.tab_bar.active().view_mode {
                            ViewMode::List => {
                                this.list_scroll
                                    .scroll_to_item(idx, gpui::ScrollStrategy::Nearest);
                            }
                            ViewMode::Grid => {
                                let row = idx / this.last_grid_cols.max(1);
                                this.grid_scroll
                                    .scroll_to_item(row, gpui::ScrollStrategy::Nearest);
                            }
                        }
                    } else if check_renaming {
                        this.renaming_path = None;
                    }
                }
                this.reconcile_selection_with_entries();
                this.apply_pending_select();
                cx.notify();
            });
        })
        .detach();
    }

    /// 轻量后台刷新：仅刷新目录条目，绝不打断正在进行的原地重命名或已打开的右键菜单
    fn refresh_directory_entries(&mut self, cx: &mut Context<Self>) {
        if let TabKind::Directory(dir) = self.tab_bar.active().kind.clone() {
            self.spawn_directory_load(dir, true, cx);
        }
    }

    fn invalidate_pending_search(&mut self) {
        self.search_cancel.store(true, Ordering::Relaxed);
        self.search_generation += 1;
    }

    fn has_open_modal(&self) -> bool {
        self.show_settings || self.confirm_perm_delete.is_some() || !self.conflict_queue.is_empty()
    }

    pub(crate) fn reload_active_tab(&mut self, cx: &mut Context<Self>) {
        self.renaming_path = None;
        self.context_menu = None;
        self.sync_address_bar(cx);
        match self.tab_bar.active().kind.clone() {
            TabKind::Directory(dir) => {
                self.invalidate_pending_search();
                self.search_results = None;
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
                self.search_results = None;
                self.tab_bar.active_mut().clear_selection();
                self.search_scope = pinned.scope;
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
                self.search_results = None;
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
            self.tab_bar.active_mut().navigate(path);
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
        if let Err(err) = self.save_session() {
            self.show_toast(format!("写入 session.json 失败: {err}"), true, cx);
            return;
        }
        if was_pinned {
            self.show_toast("已取消固定标签页，可正常关闭", false, cx);
        } else {
            self.show_toast(
                "已固定标签页，禁止单独关闭（点击图钉可取消固定）",
                false,
                cx,
            );
        }
    }

    fn exit_search_tab_to_dir(&mut self, cx: &mut Context<Self>) {
        let base = self.tab_bar.active().current_dir().clone();
        // 直接把当前搜索 Tab 原地还原为 base_dir，避免向 history 压入重复的 base_dir 记录
        self.tab_bar.active_mut().kind = TabKind::Directory(base);
        self.tab_bar.active_mut().clear_selection();
        self.reload_active_tab(cx);
        self.sync_watched_dirs();
        self.save_session_or_toast(cx);
    }

    fn trigger_search(&mut self, raw: String, cx: &mut Context<Self>) {
        if raw.trim().is_empty() {
            self.invalidate_pending_search();
            self.search_results = None;
            if self.tab_bar.active().is_search_tab() {
                self.exit_search_tab_to_dir(cx);
            } else {
                cx.notify();
            }
            return;
        }
        let scope = self.search_scope;
        let base_dir = self.tab_bar.active().current_dir().clone();
        if let TabKind::Search(pinned) = &mut self.tab_bar.active_mut().kind {
            pinned.query = raw.clone();
            pinned.scope = scope;
        }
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
                        SearchScope::Global => index.search(&query, 500, &cancel),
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

    fn focus_search(&mut self, scope: SearchScope, window: &mut Window, cx: &mut Context<Self>) {
        self.search_scope = scope;
        let handle = self.search_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        self.search_input.update(cx, |i, cx| i.select_all_text(cx));
        let cur = self.search_input.read(cx).value().to_string();
        if !cur.trim().is_empty() {
            self.trigger_search(cur, cx);
        }
        cx.notify();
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
        self.save_session_or_toast(cx);
        window.focus(&self.focus_handle, cx);
    }

    fn clear_live_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.invalidate_pending_search();
        self.search_results = None;
        self.search_input.update(cx, |i, cx| i.set_value("", cx));
        if self.tab_bar.active().is_search_tab() {
            self.exit_search_tab_to_dir(cx);
        } else {
            cx.notify();
        }
        window.focus(&self.focus_handle, cx);
    }

    /// 文件变更（重命名/删至废纸篓/永久删除）后原地刷新，保留实时搜索框内容不退回原目录
    pub(crate) fn refresh_after_mutation(&mut self, cx: &mut Context<Self>) {
        if self.tab_bar.active().is_search_tab() {
            self.reload_active_tab(cx);
        } else if self.search_results.is_some() {
            self.refresh_directory_entries(cx);
            let q = self.search_input.read(cx).value().to_string();
            if !q.trim().is_empty() {
                let base = self.tab_bar.active().current_dir().clone();
                self.execute_search(q, self.search_scope, base, cx);
            }
        } else {
            self.refresh_directory_entries(cx);
        }
    }

    fn visible_len(&self) -> usize {
        if let Some(res) = &self.search_results {
            res.hits.len()
        } else {
            self.entries.len()
        }
    }

    fn visible_slice_cloned(&self, start: usize, len: usize) -> Vec<FileEntry> {
        if let Some(res) = &self.search_results {
            res.hits
                .iter()
                .skip(start)
                .take(len)
                .map(|h| h.entry.clone())
                .collect()
        } else {
            self.entries.iter().skip(start).take(len).cloned().collect()
        }
    }

    fn for_each_visible(&self, mut f: impl FnMut(&FileEntry)) {
        if let Some(res) = &self.search_results {
            for h in &res.hits {
                f(&h.entry);
            }
        } else {
            for e in &self.entries {
                f(e);
            }
        }
    }

    fn render_empty_or_error_state(
        &self,
        colors: ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(err) = &self.load_error {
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

        let msg = if self.search_results.is_some() {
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

    fn selected_paths(&self) -> Vec<PathBuf> {
        let selected = &self.tab_bar.active().selected;
        if selected.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(selected.len());
        self.for_each_visible(|e| {
            if selected.contains(&e.path) {
                out.push(e.path.clone());
            }
        });
        out
    }

    fn visible_path_at(&self, idx: usize) -> Option<PathBuf> {
        if let Some(res) = &self.search_results {
            res.hits.get(idx).map(|h| h.entry.path.clone())
        } else {
            self.entries.get(idx).map(|e| e.path.clone())
        }
    }

    fn visible_paths_in_range(&self, lo: usize, hi: usize) -> Vec<PathBuf> {
        if let Some(res) = &self.search_results {
            res.hits
                .get(lo..=hi)
                .map(|s| s.iter().map(|h| h.entry.path.clone()).collect())
                .unwrap_or_default()
        } else {
            self.entries
                .get(lo..=hi)
                .map(|s| s.iter().map(|e| e.path.clone()).collect())
                .unwrap_or_default()
        }
    }

    fn select_index(
        &mut self,
        idx: usize,
        cmd_multi: bool,
        shift_range: bool,
        cx: &mut Context<Self>,
    ) {
        let total = self.visible_len();
        if idx >= total {
            return;
        }
        if shift_range {
            let anchor = self
                .tab_bar
                .active()
                .anchor_index
                .unwrap_or(idx)
                .min(total - 1);
            let (lo, hi) = if anchor <= idx {
                (anchor, idx)
            } else {
                (idx, anchor)
            };
            let range_paths = self.visible_paths_in_range(lo, hi);
            let tab = self.tab_bar.active_mut();
            tab.selected.clear();
            tab.selected.extend(range_paths);
            tab.focus_index = Some(idx);
        } else if let Some(target) = self.visible_path_at(idx) {
            let tab = self.tab_bar.active_mut();
            if cmd_multi {
                if !tab.selected.remove(&target) {
                    tab.selected.insert(target);
                }
            } else {
                tab.selected.clear();
                tab.selected.insert(target);
            }
            tab.focus_index = Some(idx);
            tab.anchor_index = Some(idx);
        }
        cx.notify();
    }

    fn handle_entry_click(
        &mut self,
        idx: usize,
        path: PathBuf,
        ev: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.renaming_path.as_ref() == Some(&path) {
            return;
        }
        self.context_menu = None;
        self.renaming_path = None;
        window.focus(&self.focus_handle, cx);
        let mods = ev.modifiers();
        let browsable = is_browsable_dir(&path);

        if mods.shift {
            self.select_index(idx, false, true, cx);
        } else if mods.platform {
            if browsable {
                self.navigate_to(path, true, cx);
            } else {
                self.select_index(idx, true, false, cx);
            }
        } else if browsable {
            // 文件夹单击直接进入（采用 on_click 触发，按住拖拽文件夹时不会误进入）
            self.navigate_to(path, false, cx);
        } else if ev.click_count() >= 2 {
            self.navigate_to(path, false, cx);
        } else {
            self.select_index(idx, false, false, cx);
        }
    }

    fn handle_entry_right_click(
        &mut self,
        idx: usize,
        path: PathBuf,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.renaming_path = None;
        window.focus(&self.focus_handle, cx);
        if !self.tab_bar.active().selected.contains(&path) {
            self.select_index(idx, false, false, cx);
        }
        let browsable = is_browsable_dir(&path);
        self.context_menu = Some(ContextMenuState::Entry {
            path,
            is_browsable_dir: browsable,
            position: ev.position,
        });
        cx.notify();
    }

    pub(crate) fn start_rename(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 先将目标条目滚动至虚拟列表/网格可见视口，确保 rename_input 必然挂载
        let mut target_idx = None;
        let mut i = 0;
        self.for_each_visible(|e| {
            if target_idx.is_none() && e.path == path {
                target_idx = Some(i);
            }
            i += 1;
        });
        if let Some(idx) = target_idx {
            match self.tab_bar.active().view_mode {
                ViewMode::List => {
                    self.list_scroll
                        .scroll_to_item(idx, gpui::ScrollStrategy::Nearest);
                }
                ViewMode::Grid => {
                    let row = idx / self.last_grid_cols.max(1);
                    self.grid_scroll
                        .scroll_to_item(row, gpui::ScrollStrategy::Nearest);
                }
            }
        }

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
            Ok(to) if to == from => {
                // 名称未发生变化，直接结束编辑，避免对大目录误触发全局索引删除与子树重扫
            }
            Ok(to) => {
                // 索引子树更新在后台完成后再刷新搜索结果，避免全局搜索 Tab 刷新竞态与跨 Tab 错刷
                let index = Arc::clone(&self.services.index);
                let to_bg = to.clone();
                let origin_tab_id = self.tab_bar.active_id;
                let is_search_view =
                    self.tab_bar.active().is_search_tab() || self.search_results.is_some();
                if !is_search_view {
                    self.refresh_directory_entries(cx);
                    self.tab_bar.active_mut().selected.clear();
                    self.tab_bar.active_mut().selected.insert(to);
                }
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .spawn(async move {
                            index.remove_path(&from);
                            index.upsert_path(&to_bg);
                        })
                        .await;
                    if is_search_view {
                        let _ = this.update(cx, |this, cx| {
                            if this.tab_bar.active_id == origin_tab_id {
                                this.refresh_after_mutation(cx);
                            }
                        });
                    }
                })
                .detach();
            }
            Err(e) => self.show_toast(e.to_string(), true, cx),
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn commit_path_edit(&mut self, raw: String, window: &mut Window, cx: &mut Context<Self>) {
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

    fn submit_transfer(&mut self, op: TransferOp, sources: Vec<PathBuf>, dest_dir: PathBuf) {
        if sources.is_empty() || !dest_dir.is_dir() {
            return;
        }
        self.services
            .transfers
            .submit(self.window_id, op, sources, dest_dir);
    }

    // ---- 动作处理函数 ----

    fn on_open_selected(&mut self, _: &OpenSelected, _: &mut Window, cx: &mut Context<Self>) {
        if self.tab_bar.active().is_builtin_page() && self.search_results.is_none() {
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

    fn on_rename_selected(
        &mut self,
        _: &RenameSelected,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab_bar.active().is_builtin_page() && self.search_results.is_none() {
            return;
        }
        if let Some(first) = self.selected_paths().into_iter().next() {
            self.start_rename(first, window, cx);
        }
    }

    fn on_quick_look(&mut self, _: &QuickLook, _: &mut Window, _cx: &mut Context<Self>) {
        if self.tab_bar.active().is_builtin_page() && self.search_results.is_none() {
            return;
        }
        let selected = self.selected_paths();
        self.services.quick_look.toggle(&selected);
    }

    fn on_go_up(&mut self, _: &GoUp, _: &mut Window, cx: &mut Context<Self>) {
        if self.search_results.is_some() || !self.tab_bar.active().is_directory_tab() {
            return;
        }
        if self.tab_bar.active_mut().go_up() {
            self.reload_active_tab(cx);
            self.sync_watched_dirs();
            self.save_session_or_toast(cx);
        }
    }

    fn on_go_back(&mut self, _: &GoBack, _: &mut Window, cx: &mut Context<Self>) {
        if self.tab_bar.active_mut().go_back() {
            self.reload_active_tab(cx);
            self.sync_watched_dirs();
            self.save_session_or_toast(cx);
        }
    }

    fn on_go_forward(&mut self, _: &GoForward, _: &mut Window, cx: &mut Context<Self>) {
        if self.tab_bar.active_mut().go_forward() {
            self.reload_active_tab(cx);
            self.sync_watched_dirs();
            self.save_session_or_toast(cx);
        }
    }

    fn on_new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.tab_bar.active().current_dir().clone();
        let vm = self.tab_bar.active().view_mode;
        self.tab_bar.open_directory_tab(dir, vm, true);
        self.reload_active_tab(cx);
        self.sync_watched_dirs();
        self.save_session_or_toast(cx);
        window.focus(&self.focus_handle, cx);
    }

    fn on_close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.tab_bar.active_id;
        self.close_tab_by_id(id, false, None, window, cx);
    }

    fn on_reopen_tab(&mut self, _: &ReopenTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab_bar.reopen_closed_tab().is_some() {
            self.reload_active_tab(cx);
            self.sync_watched_dirs();
            self.save_session_or_toast(cx);
            window.focus(&self.focus_handle, cx);
        }
    }

    fn on_next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_bar.activate_next();
        self.reload_active_tab(cx);
        self.save_session_or_toast(cx);
        window.focus(&self.focus_handle, cx);
    }

    fn on_prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_bar.activate_prev();
        self.reload_active_tab(cx);
        self.save_session_or_toast(cx);
        window.focus(&self.focus_handle, cx);
    }

    fn select_tab_slot(&mut self, slot: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_bar.activate_slot(slot);
        self.reload_active_tab(cx);
        self.save_session_or_toast(cx);
        window.focus(&self.focus_handle, cx);
    }

    fn on_new_window(&mut self, _: &NewWindow, _: &mut Window, cx: &mut Context<Self>) {
        let services = self.services.clone();
        let dir = self.tab_bar.active().current_dir().clone();
        let vm = self.tab_bar.active().view_mode;
        let session =
            WindowSession::from_tabs(&[crate::model::TabState::new_directory(1, dir, vm)], 0);
        cx.defer(move |cx| {
            WorkspaceView::open_window(services, Some(session), cx);
        });
    }

    fn on_new_folder(&mut self, _: &NewFolder, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tab_bar.active().is_directory_tab() || self.search_results.is_some() {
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

    fn on_focus_folder_search(
        &mut self,
        _: &FocusFolderSearch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_search(SearchScope::Folder, window, cx);
    }

    fn on_focus_global_search(
        &mut self,
        _: &FocusGlobalSearch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_search(SearchScope::Global, window, cx);
    }

    fn on_focus_address_bar(
        &mut self,
        _: &FocusAddressBar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cur = self.tab_bar.active().address_display();
        self.path_input.update(cx, |i, cx| {
            i.set_value(cur, cx);
            i.select_all_text(cx);
        });
        let handle = self.path_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn on_toggle_bookmark_bar(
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

    fn on_open_bookmarks(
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

    fn on_toggle_bookmark_current(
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

    fn on_open_sessions(&mut self, _: &OpenSessions, window: &mut Window, cx: &mut Context<Self>) {
        let fallback = self.tab_bar.active().current_dir().clone();
        let vm = self.tab_bar.active().view_mode;
        self.tab_bar.open_or_activate_sessions(fallback, vm);
        self.reload_active_tab(cx);
        window.focus(&self.focus_handle, cx);
        self.save_session_or_toast(cx);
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
        self.save_session_or_toast(cx);
        cx.notify();
    }

    pub(crate) fn on_copy_files(&mut self, _: &CopyFiles, _: &mut Window, cx: &mut Context<Self>) {
        if self.tab_bar.active().is_builtin_page() && self.search_results.is_none() {
            return;
        }
        let selected = self.selected_paths();
        if selected.is_empty() {
            return;
        }
        let n = selected.len();
        self.services.clipboard.set(ClipboardIntent::Copy, selected);
        self.show_toast(format!("已复制 {n} 个项目"), false, cx);
    }

    pub(crate) fn on_cut_files(&mut self, _: &CutFiles, _: &mut Window, cx: &mut Context<Self>) {
        if self.tab_bar.active().is_builtin_page() && self.search_results.is_none() {
            return;
        }
        let selected = self.selected_paths();
        if selected.is_empty() {
            return;
        }
        let n = selected.len();
        self.services.clipboard.set(ClipboardIntent::Cut, selected);
        self.show_toast(format!("已剪切 {n} 个项目（⌘V 移动）"), false, cx);
    }

    fn paste_with_mode(&mut self, force_move: bool, cx: &mut Context<Self>) {
        if !self.tab_bar.active().is_directory_tab() || self.search_results.is_some() {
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
            self.services.clipboard.clear_after_move();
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

    fn trash_paths_async(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        let n = paths.len();
        let index = Arc::clone(&self.services.index);
        let origin_tab_id = self.tab_bar.active_id;
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    move_to_trash(&paths)?;
                    for p in &paths {
                        index.remove_path(p);
                    }
                    Ok::<(), anyhow::Error>(())
                })
                .await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(()) => {
                    if this.tab_bar.active_id == origin_tab_id {
                        this.refresh_after_mutation(cx);
                    }
                    this.show_toast(format!("已移入废纸篓 ({n} 项)"), false, cx);
                }
                Err(e) => this.show_toast(e.to_string(), true, cx),
            });
        })
        .detach();
    }

    pub(crate) fn on_trash_selected(
        &mut self,
        _: &TrashSelected,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab_bar.active().is_builtin_page() && self.search_results.is_none() {
            return;
        }
        let selected = self.selected_paths();
        self.trash_paths_async(selected, cx);
    }

    fn on_permanent_delete(
        &mut self,
        _: &PermanentDeleteSelected,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab_bar.active().is_builtin_page() && self.search_results.is_none() {
            return;
        }
        let selected = self.selected_paths();
        if !selected.is_empty() {
            self.confirm_perm_delete = Some(selected);
            cx.notify();
        }
    }

    fn on_select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        if self.tab_bar.active().is_builtin_page() && self.search_results.is_none() {
            return;
        }
        let mut all = HashSet::with_capacity(self.visible_len());
        self.for_each_visible(|e| {
            all.insert(e.path.clone());
        });
        self.tab_bar.active_mut().selected = all;
        cx.notify();
    }

    fn step_selection(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        if self.tab_bar.active().is_builtin_page() && self.search_results.is_none() {
            return;
        }
        let count = self.visible_len();
        if count == 0 {
            return;
        }
        let next = match self.tab_bar.active().focus_index {
            None => {
                if delta > 0 {
                    0
                } else {
                    count - 1
                }
            }
            Some(cur) => (cur as isize + delta).clamp(0, (count - 1) as isize) as usize,
        };
        self.select_index(next, false, extend, cx);
        match self.tab_bar.active().view_mode {
            ViewMode::List => {
                self.list_scroll
                    .scroll_to_item(next, gpui::ScrollStrategy::Nearest);
            }
            ViewMode::Grid => {
                let row = next / self.last_grid_cols.max(1);
                self.grid_scroll
                    .scroll_to_item(row, gpui::ScrollStrategy::Nearest);
            }
        }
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

    /// 按由顶到底的严格层级顺序关闭浮层/编辑态：
    /// 右键菜单 > 冲突确认 > 永久删除确认 > 设置弹窗 > 重命名/路径编辑 > 实时搜索 > 清空选区
    fn on_escape(&mut self, _: &EscapeAction, window: &mut Window, cx: &mut Context<Self>) {
        if self.context_menu.is_some() {
            self.context_menu = None;
        } else if let Some(prompt) = self.conflict_queue.pop_front() {
            let _ = prompt.responder.send(crate::fs::ConflictResolution {
                action: crate::fs::ConflictAction::Skip,
                apply_to_all: false,
            });
            self.conflict_apply_all = false;
            window.focus(&self.focus_handle, cx);
        } else if self.confirm_perm_delete.is_some() {
            self.confirm_perm_delete = None;
            window.focus(&self.focus_handle, cx);
        } else if self.show_settings {
            self.show_settings = false;
            window.focus(&self.focus_handle, cx);
        } else if self.renaming_path.is_some() || self.sessions_page.read(cx).is_editing() {
            self.renaming_path = None;
            self.sessions_page.update(cx, |p, _| p.clear_editing());
            window.focus(&self.focus_handle, cx);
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

    pub(crate) fn render_sf_icon(
        &self,
        symbol: &str,
        tint_rgb: u32,
        size_px: f32,
        fallback: &'static str,
    ) -> AnyElement {
        sf_icon(&self.services.icons, symbol, tint_rgb, size_px, fallback)
    }

    pub(crate) fn prune_stale_session_edit(&self, cx: &mut Context<Self>) {
        if let Some(edit_id) = self.sessions_page.read(cx).editing_tab_id()
            && !self.tab_bar.tabs.iter().any(|t| t.id == edit_id)
        {
            self.sessions_page.update(cx, |p, _| p.clear_editing());
        }
    }

    fn build_session_snapshot(tab_bar: &TabBarModel) -> SessionPageSnapshot {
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

    fn add_session_tab(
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

    fn commit_session_tab_path(
        &mut self,
        id: TabId,
        raw: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    fn reload_session_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                    WindowSession::from_tabs(&self.tab_bar.tabs, self.tab_bar.active_index());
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
        self.pending_select_path = Some(file_path);
        if in_new_tab {
            let vm = self.tab_bar.active().view_mode;
            self.tab_bar.open_directory_tab(parent, vm, true);
        } else if self.search_results.is_none()
            && matches!(&self.tab_bar.active().kind, TabKind::Directory(cur) if *cur == parent)
        {
            self.apply_pending_select();
            self.sync_address_bar(cx);
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        } else {
            self.tab_bar.active_mut().navigate(parent);
        }
        self.reload_active_tab(cx);
        self.sync_watched_dirs();
        self.save_session_or_toast(cx);
        window.focus(&self.focus_handle, cx);
    }

    fn sidebar_symbol_for_path(path: &Path, colors: ThemeColors) -> (&'static str, u32) {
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
                let is_bookmarks = tab.is_bookmarks_tab();
                let is_sessions = tab.is_sessions_tab();
                let title = SharedString::from(tab.title());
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
                    .h(px(28.0))
                    .px_2p5()
                    .when(is_pinned, |d| d.max_w(px(148.0)))
                    .when(!is_pinned, |d| d.min_w(px(126.0)).max_w(px(210.0)))
                    .rounded_full()
                    .when(is_active, |d| {
                        d.bg(colors.glass_pill_gradient())
                            .border_1()
                            .border_color(colors.glass_border_strong)
                            .shadow(colors.pill_shadows())
                    })
                    .when(!is_active, |d| {
                        d.bg(gpui::transparent_black())
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .hover(move |s| {
                                s.bg(colors.control_bg).border_color(colors.glass_border)
                            })
                    })
                    .text_xs()
                    .text_color(text_col)
                    .cursor_pointer()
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
                            .w(px(16.0))
                            .h(px(16.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .when(!is_pinned, |d| d.opacity(0.42))
                            .hover(|s| s.opacity(1.0).bg(colors.control_hover_bg))
                            .cursor_pointer()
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
                                if is_pinned {
                                    colors.accent_rgb
                                } else {
                                    colors.icon_muted_rgb
                                },
                                10.5,
                                if is_pinned { "📌" } else { "📍" },
                            )),
                    )
                    .when(!is_pinned, |d| {
                        d.child(self.render_sf_icon(tab_sym, tab_tint, 12.5, "•"))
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
                                .w(px(16.0))
                                .h(px(16.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .text_color(colors.text_muted)
                                .hover(|s| {
                                    s.bg(colors.control_hover_bg)
                                        .text_color(colors.text_primary)
                                })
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
                                    9.0,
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
            .h(px(42.0))
            .pl(px(80.0))
            .pr_3()
            .gap_1p5()
            .bg(colors.tabbar_bg)
            .child(
                div()
                    .id("tab-strip-scroll")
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
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded_full()
                    .bg(colors.control_bg)
                    .border_1()
                    .border_color(colors.glass_border)
                    .hover(|s| s.bg(colors.control_hover_bg))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| this.on_new_tab(&NewTab, window, cx)),
                    )
                    .child(self.render_sf_icon("plus", colors.icon_primary_rgb, 12.0, "+")),
            )
            .when(has_closed, |d| {
                d.child(
                    div()
                        .id("reopen-tab-btn")
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(28.0))
                        .h(px(28.0))
                        .rounded_full()
                        .bg(colors.control_bg)
                        .border_1()
                        .border_color(colors.glass_border)
                        .hover(|s| s.bg(colors.control_hover_bg))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.on_reopen_tab(&ReopenTab, window, cx);
                            }),
                        )
                        .child(self.render_sf_icon(
                            "arrow.uturn.backward",
                            colors.icon_primary_rgb,
                            12.0,
                            "↺",
                        )),
                )
            })
    }

    fn render_toolbar(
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

        let nav_btn =
            |id: &'static str, symbol: &'static str, fallback: &'static str, enabled: bool| {
                let tint = if enabled {
                    colors.icon_primary_rgb
                } else {
                    colors.icon_muted_rgb
                };
                div()
                    .id(id)
                    .w(px(26.0))
                    .h(px(26.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .when(!enabled, |d| d.opacity(0.42))
                    .when(enabled, |d| {
                        d.hover(|s| s.bg(colors.control_hover_bg)).cursor_pointer()
                    })
                    .child(self.render_sf_icon(symbol, tint, 13.0, fallback))
            };

        let scope_is_global = self.search_scope == SearchScope::Global;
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
            .h(px(44.0))
            .px_3()
            .pb_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .px_1()
                    .h(px(32.0))
                    .rounded_full()
                    .bg(colors.control_bg)
                    .border_1()
                    .border_color(colors.glass_border)
                    .shadow(colors.pill_shadows())
                    .child(
                        nav_btn("btn-sidebar", "sidebar.left", "◧", true).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, w, cx| {
                                this.on_toggle_sidebar(&ToggleSidebar, w, cx);
                            }),
                        ),
                    )
                    .child(
                        nav_btn("btn-back", "chevron.left", "←", can_back).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, w, cx| this.on_go_back(&GoBack, w, cx)),
                        ),
                    )
                    .child(
                        nav_btn("btn-fwd", "chevron.right", "→", can_fwd).on_mouse_down(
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
                    .min_w(px(180.0))
                    .h(px(32.0))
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
                    .text_xs()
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
                    .child(self.render_sf_icon(addr_sym, addr_tint, 13.0, "/"))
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
                            .w(px(22.0))
                            .h(px(22.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .hover(|s| s.bg(colors.control_hover_bg))
                            .cursor_pointer()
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
                                11.5,
                                "⧉",
                            )),
                    )
                    .when(is_dir_tab, |d| {
                        d.child(
                            div()
                                .id("addr-star-btn")
                                .w(px(22.0))
                                .h(px(22.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .hover(|s| s.bg(colors.control_hover_bg))
                                .cursor_pointer()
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
                                    12.5,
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
                    .w(px(268.0))
                    .min_w(px(220.0))
                    .h(px(32.0))
                    .px_2()
                    .rounded_full()
                    .bg(colors.control_bg)
                    .border_1()
                    .border_color(colors.glass_border)
                    .shadow(colors.pill_shadows())
                    .text_xs()
                    .child(self.render_sf_icon("magnifyingglass", colors.icon_muted_rgb, 12.0, "?"))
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
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.search_scope = match this.search_scope {
                                        SearchScope::Global => SearchScope::Folder,
                                        SearchScope::Folder => SearchScope::Global,
                                    };
                                    if let TabKind::Search(pinned) =
                                        &mut this.tab_bar.active_mut().kind
                                    {
                                        pinned.scope = this.search_scope;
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
                                .w(px(18.0))
                                .h(px(18.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .hover(|s| s.bg(colors.control_hover_bg))
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        this.clear_live_search(window, cx);
                                    }),
                                )
                                .child(self.render_sf_icon(
                                    "xmark.circle.fill",
                                    colors.icon_muted_rgb,
                                    12.0,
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
                    .h(px(32.0))
                    .rounded_full()
                    .bg(colors.control_bg)
                    .border_1()
                    .border_color(colors.glass_border)
                    .shadow(colors.pill_shadows())
                    .text_xs()
                    .child(
                        div()
                            .id("view-toggle")
                            .flex()
                            .items_center()
                            .gap_1()
                            .px_2p5()
                            .h(px(24.0))
                            .rounded_full()
                            .bg(colors.glass_pill_gradient())
                            .border_1()
                            .border_color(colors.glass_border)
                            .text_color(colors.text_primary)
                            .hover(|s| s.bg(colors.control_hover_bg))
                            .cursor_pointer()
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
                                    12.0,
                                    "≡",
                                ),
                                ViewMode::Grid => self.render_sf_icon(
                                    "square.grid.2x2",
                                    colors.icon_primary_rgb,
                                    12.0,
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
                            .w(px(26.0))
                            .h(px(26.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .hover(|s| s.bg(colors.control_hover_bg))
                            .cursor_pointer()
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
                                13.0,
                                ".*",
                            )),
                    )
                    .child(
                        div()
                            .id("theme-toggle")
                            .w(px(26.0))
                            .h(px(26.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .hover(|s| s.bg(colors.control_hover_bg))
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
                                ThemeMode::System => self.render_sf_icon(
                                    "circle.lefthalf.filled",
                                    colors.icon_primary_rgb,
                                    13.0,
                                    "◐",
                                ),
                                ThemeMode::Dark => {
                                    self.render_sf_icon("moon.fill", colors.accent_rgb, 13.0, "☾")
                                }
                                ThemeMode::Light => {
                                    self.render_sf_icon("sun.max.fill", 0xf59e0b, 13.0, "☀")
                                }
                            }),
                    )
                    .child(
                        div()
                            .id("bookmarks-page-btn")
                            .w(px(26.0))
                            .h(px(26.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .when(is_bookmarks_tab, |d| d.bg(colors.control_hover_bg))
                            .hover(|s| s.bg(colors.control_hover_bg))
                            .cursor_pointer()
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
                                13.0,
                                "★",
                            )),
                    )
                    .child(
                        div()
                            .id("sessions-page-btn")
                            .w(px(26.0))
                            .h(px(26.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .when(is_sessions_tab, |d| d.bg(colors.control_hover_bg))
                            .hover(|s| s.bg(colors.control_hover_bg))
                            .cursor_pointer()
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
                                13.0,
                                "↺",
                            )),
                    )
                    .child(
                        div()
                            .id("settings-btn")
                            .w(px(26.0))
                            .h(px(26.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .hover(|s| s.bg(colors.control_hover_bg))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.show_settings = !this.show_settings;
                                    window.focus(&this.focus_handle, cx);
                                    cx.notify();
                                }),
                            )
                            .child(self.render_sf_icon(
                                "gearshape",
                                colors.icon_muted_rgb,
                                13.0,
                                "⚙",
                            )),
                    ),
            )
    }

    /// 渲染地址栏下方的横向浏览器书签栏（⌘⇧B 开关）
    fn render_bookmark_bar(&self, colors: ThemeColors, cx: &mut Context<Self>) -> impl IntoElement {
        let bar_items: Vec<_> = self
            .services
            .bookmarks
            .read()
            .items
            .iter()
            .filter(|b| b.show_in_bar)
            .cloned()
            .collect();
        let active_dir = self.tab_bar.active().current_dir().clone();
        let is_dir_tab = self.tab_bar.active().is_directory_tab();

        let chips: Vec<AnyElement> = bar_items
            .into_iter()
            .map(|bm| {
                let id = bm.id;
                let path_left = bm.path.clone();
                let path_mid = bm.path.clone();
                let active = is_dir_tab && bm.path == active_dir;
                div()
                    .id(("bm-bar-item", id))
                    .flex()
                    .items_center()
                    .gap_1()
                    .h(px(22.0))
                    .px_2()
                    .rounded_full()
                    .text_xs()
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .when(active, |d| {
                        d.bg(colors.glass_pill_gradient())
                            .border_1()
                            .border_color(colors.glass_border_strong)
                            .text_color(colors.text_primary)
                            .font_weight(gpui::FontWeight::MEDIUM)
                    })
                    .when(!active, |d| {
                        d.bg(gpui::transparent_black())
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .text_color(colors.text_muted)
                            .hover(|s| {
                                s.bg(colors.control_bg)
                                    .border_color(colors.glass_border)
                                    .text_color(colors.text_primary)
                            })
                    })
                    .on_mouse_down(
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
                    .child(self.render_sf_icon("star.fill", 0xf59e0b, 10.5, "★"))
                    .child(bm.title)
                    .into_any_element()
            })
            .collect();

        div()
            .flex()
            .items_center()
            .gap_1p5()
            .h(px(30.0))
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
                                .text_xs()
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
                    .h(px(22.0))
                    .px_2()
                    .rounded_full()
                    .bg(colors.control_bg)
                    .border_1()
                    .border_color(colors.glass_border)
                    .text_xs()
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

    fn render_sidebar(&self, colors: ThemeColors, cx: &mut Context<Self>) -> impl IntoElement {
        let favorites = self.services.config.read().favorites.clone();
        let active_dir = self.tab_bar.active().current_dir().clone();
        let trash_dir = dirs::home_dir().map(|h| h.join(".Trash"));

        let render_item = |id_key: String,
                           symbol: &'static str,
                           tint_rgb: u32,
                           label: String,
                           path: PathBuf,
                           active: bool,
                           is_trash: bool,
                           cx: &mut Context<Self>| {
            let drop_dir = path.clone();
            let icon_tint = if active { colors.accent_rgb } else { tint_rgb };
            div()
                .id(SharedString::from(id_key))
                .flex()
                .items_center()
                .gap_2p5()
                .px_2p5()
                .py_1p5()
                .rounded(px(10.0))
                .text_xs()
                .when(active, |d| {
                    d.bg(colors.glass_pill_gradient())
                        .border_1()
                        .border_color(colors.glass_border_strong)
                        .shadow(colors.pill_shadows())
                        .text_color(colors.text_primary)
                        .font_weight(gpui::FontWeight::MEDIUM)
                })
                .when(!active, |d| {
                    d.bg(gpui::transparent_black())
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .text_color(colors.text_muted)
                        .hover(|s| s.bg(colors.row_hover_bg).text_color(colors.text_primary))
                })
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.navigate_to(path.clone(), ev.modifiers.platform, cx);
                    }),
                )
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
                .child(self.render_sf_icon(symbol, icon_tint, 15.0, "•"))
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
                let (sym, tint) = Self::sidebar_symbol_for_path(&p, colors);
                render_item(format!("fav-{i}"), sym, tint, label, p, active, false, cx)
            })
            .collect();

        let vol_els: Vec<_> = self
            .volumes
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let active = v.path == active_dir;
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
                        d.child(render_item(
                            "sidebar-trash".into(),
                            "trash.fill",
                            0xf87171,
                            "废纸篓".into(),
                            tpath,
                            active,
                            true,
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
        colors: ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let icon_tier = if size_px >= 36.0 {
            IconSize::Large
        } else {
            IconSize::Small
        };

        let wrap_symlink = |base: AnyElement| -> AnyElement {
            if !entry.is_symlink {
                return base;
            }
            let badge_sz = if size_px >= 36.0 { 16.0 } else { 10.0 };
            let arrow_sz = if size_px >= 36.0 { 9.0 } else { 6.0 };
            div()
                .relative()
                .w(px(size_px))
                .h(px(size_px))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .child(base)
                .child(
                    div()
                        .absolute()
                        .right_0()
                        .bottom_0()
                        .w(px(badge_sz))
                        .h(px(badge_sz))
                        .rounded_full()
                        .bg(colors.surface_bg)
                        .border_1()
                        .border_color(colors.glass_border_strong)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(self.render_sf_icon(
                            "arrow.up.forward",
                            colors.icon_primary_rgb,
                            arrow_sz,
                            "↗",
                        )),
                )
                .into_any_element()
        };

        if prefer_thumbnail && entry.is_image() {
            match self.services.icons.lookup_thumbnail(&entry.path) {
                Some(Some(thumb)) => {
                    return wrap_symlink(
                        div()
                            .w(px(size_px))
                            .h(px(size_px))
                            .rounded(px(10.0))
                            .overflow_hidden()
                            .border_1()
                            .border_color(colors.glass_border_strong)
                            .shadow(colors.pill_shadows())
                            .child(img(thumb).w(px(size_px)).h(px(size_px)))
                            .into_any_element(),
                    );
                }
                Some(None) => {
                    // 失败负缓存命中：不再重复读盘解码，回落类型徽章图标
                }
                None if self.services.icons.begin_thumbnail_load(&entry.path) => {
                    let icons = Arc::clone(&self.services.icons);
                    let path = entry.path.clone();
                    cx.spawn(async move |this, cx| {
                        let loaded = cx
                            .background_executor()
                            .spawn(async move { icons.finish_thumbnail_load(&path) })
                            .await;
                        if loaded {
                            let _ = this.update(cx, |_, cx| cx.notify());
                        }
                    })
                    .detach();
                }
                None => {}
            }
        }

        // `.app` 图标按路径独立缓存，走后台异步加载（原子去重 + 失败负缓存）避免浏览 `/Applications` 时阻塞主线程
        if IconCache::is_app_bundle(&entry.path, entry.is_dir) {
            match self
                .services
                .icons
                .lookup_icon(&entry.path, entry.is_dir, icon_tier)
            {
                Some(Some(icon)) => {
                    return wrap_symlink(
                        img(icon)
                            .w(px(size_px))
                            .h(px(size_px))
                            .flex_shrink_0()
                            .into_any_element(),
                    );
                }
                Some(None) => {}
                None if self.services.icons.begin_icon_load(
                    &entry.path,
                    entry.is_dir,
                    icon_tier,
                ) =>
                {
                    let icons = Arc::clone(&self.services.icons);
                    let path = entry.path.clone();
                    let is_dir = entry.is_dir;
                    cx.spawn(async move |this, cx| {
                        let loaded = cx
                            .background_executor()
                            .spawn(async move { icons.finish_icon_load(&path, is_dir, icon_tier) })
                            .await;
                        if loaded {
                            let _ = this.update(cx, |_, cx| cx.notify());
                        }
                    })
                    .detach();
                }
                None => {}
            }
            return wrap_symlink(
                div()
                    .w(px(size_px))
                    .h(px(size_px))
                    .rounded(px(size_px * 0.22))
                    .bg(colors.file_card_bg)
                    .border_1()
                    .border_color(colors.file_card_border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(self.render_sf_icon("app.fill", colors.accent_rgb, size_px * 0.56, "⌘"))
                    .into_any_element(),
            );
        }

        // 常见文件类型使用液态玻璃分类卡片 + 彩色 SF Symbol / 扩展名微徽章，彻底解决白纸撞脸问题
        if !entry.is_dir
            && let Some(ext) = entry.path.extension().and_then(|e| e.to_str())
            && let Some(badge) = classify_file_badge(ext)
        {
            let accent = rgb(badge.accent_rgb);
            let card = if size_px >= 36.0 {
                // 网格大卡片：液态玻璃折角文档造型 + 居中彩色 SF Symbol + 底部高对比扩展名胶囊
                div()
                    .w(px(size_px * 0.88))
                    .h(px(size_px))
                    .rounded(px(11.0))
                    .bg(colors.file_card_bg)
                    .border_1()
                    .border_color(colors.file_card_border)
                    .shadow(colors.pill_shadows())
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_between()
                    .py_1p5()
                    .px_1()
                    .child(
                        div()
                            .w(px(22.0))
                            .h(px(3.0))
                            .rounded_full()
                            .bg(accent.opacity(0.85)),
                    )
                    .child(self.render_sf_icon(badge.symbol, badge.accent_rgb, 24.0, "•"))
                    .child(
                        div()
                            .px_1p5()
                            .py(px(1.0))
                            .rounded_full()
                            .bg(accent)
                            .text_color(rgb(0xffffff))
                            .text_size(px(9.0))
                            .font_weight(gpui::FontWeight::BOLD)
                            .child(badge.tag),
                    )
                    .into_any_element()
            } else {
                // 列表紧凑徽章：通透彩色玻璃方盾 + 锐利 SF Symbol（避免小尺寸文字挤压）
                div()
                    .w(px(size_px))
                    .h(px(size_px))
                    .flex_shrink_0()
                    .rounded(px(6.0))
                    .bg(accent.opacity(if colors.is_dark { 0.22 } else { 0.14 }))
                    .border_1()
                    .border_color(accent.opacity(0.45))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(self.render_sf_icon(badge.symbol, badge.accent_rgb, size_px * 0.62, "•"))
                    .into_any_element()
            };
            return wrap_symlink(card);
        }

        // 目录（含系统特殊目录徽章）与专有格式回退至 macOS 原生高清双档图标
        if let Some(icon) =
            self.services
                .icons
                .icon_for_path_sync(&entry.path, entry.is_dir, icon_tier)
        {
            wrap_symlink(
                img(icon)
                    .w(px(size_px))
                    .h(px(size_px))
                    .flex_shrink_0()
                    .into_any_element(),
            )
        } else {
            let sym = if entry.is_dir {
                "folder.fill"
            } else {
                "doc.fill"
            };
            let tint = if entry.is_dir {
                colors.accent_rgb
            } else {
                colors.icon_muted_rgb
            };
            wrap_symlink(
                div()
                    .w(px(size_px))
                    .h(px(size_px))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(self.render_sf_icon(sym, tint, size_px * 0.72, "•"))
                    .into_any_element(),
            )
        }
    }

    fn render_list_view(&self, colors: ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let is_search = self.search_results.is_some();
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
                        if let Some(res) = &mut this.search_results {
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
                uniform_list(
                    "file-list",
                    item_count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                        let entries =
                            this.visible_slice_cloned(range.start, range.end - range.start);
                        // 整批仅计算一次多选拖拽列表，用 Arc 共享避免大目录全选时逐行克隆 Vec<PathBuf>
                        let shared_selected = Arc::new(this.selected_paths());

                        let mut rows = Vec::with_capacity(entries.len());
                        for (offset, entry) in entries.into_iter().enumerate() {
                            let idx = range.start + offset;
                            let path = entry.path.clone();
                            let browsable = entry.is_browsable_dir();
                            let is_selected = this.tab_bar.active().selected.contains(&path);
                            let is_cut = cut_paths.contains(&path);
                            let is_renaming = this.renaming_path.as_ref() == Some(&path);
                            let icon_el = this.render_file_icon(&entry, 22.0, false, colors, cx);

                            let drag_paths = if is_selected {
                                Arc::clone(&shared_selected)
                            } else {
                                Arc::new(vec![path.clone()])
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
                                        .child(
                                            div()
                                                .flex_1()
                                                .flex()
                                                .items_center()
                                                .gap_2p5()
                                                .overflow_hidden()
                                                .child(icon_el)
                                                .child(if is_renaming {
                                                    div()
                                                        .flex_1()
                                                        .px_1p5()
                                                        .py_0p5()
                                                        .rounded_md()
                                                        .bg(colors.surface_bg)
                                                        .border_1()
                                                        .border_color(colors.accent)
                                                        .on_mouse_down(
                                                            MouseButton::Left,
                                                            |_, _, cx| cx.stop_propagation(),
                                                        )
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
                                        ),
                                )
                                .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                                    this.handle_entry_click(idx, p_click.clone(), ev, window, cx);
                                }))
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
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
                                });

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
                                            this.submit_transfer(
                                                op,
                                                drag.paths.as_ref().clone(),
                                                p_drop.clone(),
                                            );
                                            cx.notify();
                                        },
                                    ));
                            }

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
        uniform_list(
            "file-grid",
            row_count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                // 仅按当前可见行范围切片克隆，确保大目录下网格视图保持 O(可见项) 虚拟滚动
                let slice_start = range.start * cols;
                let slice_len = (range.end - range.start) * cols;
                let visible_slice = this.visible_slice_cloned(slice_start, slice_len);
                let shared_selected = Arc::new(this.selected_paths());
                let mut rows = Vec::with_capacity(range.end - range.start);

                for (rel_row, row_idx) in range.enumerate() {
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

                        let drag_paths = if is_selected {
                            Arc::clone(&shared_selected)
                        } else {
                            Arc::new(vec![path.clone()])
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
                            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                                this.handle_entry_click(idx, p_click.clone(), ev, window, cx);
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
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
                                        this.submit_transfer(
                                            op,
                                            drag.paths.as_ref().clone(),
                                            p_drop.clone(),
                                        );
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
        .flex_1()
        .into_any_element()
    }

    fn render_status_bar(&self, colors: ThemeColors) -> impl IntoElement {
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
            } else if self.search_results.is_some() {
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

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 右键菜单、弹窗打开，或已卸载的内置页/设置弹窗输入框仍持焦时，统一收回焦点防止快捷键失效
        let stale_bm_focus = !self.tab_bar.active().is_bookmarks_tab()
            && self.bookmarks_page.read(cx).has_focused_input(window, cx);
        let stale_ses_focus = !self.tab_bar.active().is_sessions_tab()
            && self.sessions_page.read(cx).has_focused_input(window, cx);
        let stale_settings_focus =
            !self.show_settings && self.settings_modal.read(cx).has_focused_input(window, cx);
        if (self.context_menu.is_some()
            || !self.conflict_queue.is_empty()
            || self.confirm_perm_delete.is_some()
            || stale_bm_focus
            || stale_ses_focus
            || stale_settings_focus)
            && !self.focus_handle.is_focused(window)
        {
            window.focus(&self.focus_handle, cx);
        }
        let colors = ThemeColors::resolve(self.theme_mode, window.appearance());
        sync_input_colors(
            &[&self.search_input, &self.path_input, &self.rename_input],
            colors,
            cx,
        );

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
                .bg(colors.control_bg)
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

        let main_content = if self.search_results.is_some() {
            match view_mode {
                ViewMode::List => self.render_list_view(colors, cx),
                ViewMode::Grid => self.render_grid_view(colors, window, cx),
            }
        } else if self.tab_bar.active().is_bookmarks_tab() {
            let mode = self.theme_mode;
            self.bookmarks_page
                .update(cx, |p, _| p.set_theme_mode(mode));
            self.bookmarks_page.clone().into_any_element()
        } else if self.tab_bar.active().is_sessions_tab() {
            let mode = self.theme_mode;
            let snapshot = Self::build_session_snapshot(&self.tab_bar);
            self.sessions_page.update(cx, |p, _| {
                p.set_theme_mode(mode);
                p.sync_snapshot(snapshot);
            });
            self.sessions_page.clone().into_any_element()
        } else {
            match view_mode {
                ViewMode::List => self.render_list_view(colors, cx),
                ViewMode::Grid => self.render_grid_view(colors, window, cx),
            }
        };

        if self.show_settings {
            let mode = self.theme_mode;
            self.settings_modal
                .update(cx, |m, _| m.set_theme_mode(mode));
        }
        let overlays = self.render_overlays(colors, window, cx);

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.window_bg)
            .text_color(colors.text_primary)
            .key_context(if self.has_open_modal() {
                "ModalOpen"
            } else {
                "Workspace"
            })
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
            .on_action(cx.listener(|this, _: &SelectTab1, w, cx| this.select_tab_slot(1, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab2, w, cx| this.select_tab_slot(2, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab3, w, cx| this.select_tab_slot(3, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab4, w, cx| this.select_tab_slot(4, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab5, w, cx| this.select_tab_slot(5, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab6, w, cx| this.select_tab_slot(6, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab7, w, cx| this.select_tab_slot(7, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab8, w, cx| this.select_tab_slot(8, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab9, w, cx| this.select_tab_slot(9, w, cx)))
            .on_action(cx.listener(Self::on_new_window))
            .on_action(cx.listener(Self::on_new_folder))
            .on_action(cx.listener(Self::on_focus_folder_search))
            .on_action(cx.listener(Self::on_focus_global_search))
            .on_action(cx.listener(Self::on_focus_address_bar))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_toggle_bookmark_bar))
            .on_action(cx.listener(Self::on_open_bookmarks))
            .on_action(cx.listener(Self::on_toggle_bookmark_current))
            .on_action(cx.listener(Self::on_open_sessions))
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
            .drag_over::<ExternalPaths>(move |style, _, _, _| {
                style.border_2().border_color(colors.accent)
            })
            .on_drop(cx.listener(move |this, external: &ExternalPaths, _, cx| {
                let paths = external.paths().to_vec();
                if !paths.is_empty() && this.tab_bar.active().is_directory_tab() {
                    this.submit_transfer(TransferOp::Copy, paths, current_dir.clone());
                    cx.notify();
                }
            }))
            .child(self.render_tab_bar(colors, cx))
            .child(self.render_toolbar(colors, window, cx))
            .when(self.bookmark_bar_visible, |d| {
                d.child(self.render_bookmark_bar(colors, cx))
            })
            .child(
                div()
                    .flex_1()
                    .flex()
                    .gap_2p5()
                    .px_2p5()
                    .pb_1()
                    .overflow_hidden()
                    .when(self.sidebar_visible, |d| {
                        d.child(self.render_sidebar(colors, cx))
                    })
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .rounded(px(14.0))
                            .bg(colors.content_bg)
                            .border_1()
                            .border_color(colors.glass_border)
                            .shadow(colors.panel_shadows())
                            .overflow_hidden()
                            .when_some(search_banner, |d, b| d.child(b))
                            .child(main_content),
                    ),
            )
            .child(self.render_status_bar(colors))
            .children(overlays)
    }
}
