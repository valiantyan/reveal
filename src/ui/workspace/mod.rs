mod actions;
mod background;
mod file_ops;
mod navigation;
mod render_chrome;
mod render_files;
mod render_icons;
mod render_toolbar;
mod search;
mod selection;

use self::background::{
    MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, capture_window_bounds, resolve_window_bounds,
};
use self::search::SearchState;
use self::selection::MarqueeState;
use crate::config::{
    AppConfig, BookmarkStore, PersistedWindowBounds, PersistedWindowMode, SessionState, ThemeMode,
    WindowSession,
};
use crate::fs::{ConflictPrompt, DirWatcher, TransferEngine, TransferOp, TransferProgress};
use crate::macos::{
    FileClipboard, IconCache, QuickLookController, VolumeInfo, is_default_file_viewer,
    list_mounted_volumes, set_default_file_viewer,
};
use crate::model::{FileEntry, SearchScope, TabBarModel, TabId, ViewMode};
use crate::search::{GlobalIndex, IndexStatus};
use crate::ui::actions::*;
use crate::ui::components::sync_input_colors;
use crate::ui::modals::{SettingsModal, SettingsModalEvent};
use crate::ui::pages::{BookmarksPage, BookmarksPageEvent, SessionsPage, SessionsPageEvent};
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::theme::ThemeColors;
use gpui::{
    App, Context, Entity, ExternalDragPayload, ExternalPaths, FileDragPaths, FocusHandle,
    Focusable, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Point, Render,
    SharedString, Styled, Subscription, TitlebarOptions, UniformListScrollHandle, Window,
    WindowBackgroundAppearance, WindowOptions, div, point, prelude::*, px, size,
};
use parking_lot::RwLock;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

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
    items: Arc<Vec<(PathBuf, bool)>>,
    label: SharedString,
}

impl DraggedFiles {
    fn paths(&self) -> Vec<PathBuf> {
        self.items.iter().map(|(path, _)| path.clone()).collect()
    }

    fn to_external_payload(&self) -> Option<ExternalDragPayload> {
        if self.items.is_empty() {
            return None;
        }
        Some(ExternalDragPayload::Files(FileDragPaths::new(
            self.items.iter().cloned(),
        )))
    }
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
    Directory {
        dir: PathBuf,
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
    search: SearchState,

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
    marquee: Option<MarqueeState>,
    marquee_scroll_gen: u64,
    marquee_autoscroll_running: bool,
    pointer_on_drag_handle: bool,
    pointer_on_entry: bool,
    suppress_next_click: bool,
    pub(crate) active_transfers: HashMap<u64, TransferProgress>,
    pub(crate) conflict_queue: VecDeque<ConflictPrompt>,
    pub(crate) conflict_apply_all: bool,
    pub(crate) confirm_perm_delete: Option<Vec<PathBuf>>,
    toast: Option<(String, bool, Instant)>,
    index_status: IndexStatus,
    pub(super) window_bounds: Option<PersistedWindowBounds>,
    pub(super) bounds_save_gen: u64,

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
        if sessions.len() == 1 && sessions.contains_key(&self.window_id) {
            // 最后一个窗口关闭前落盘最新会话与窗口边界（防止刚拖拽完尚未触发防抖写入即关窗）
            let _ = persist_all_sessions(&sessions);
            sessions.remove(&self.window_id);
        } else {
            sessions.remove(&self.window_id);
            if !sessions.is_empty() {
                let _ = persist_all_sessions(&sessions);
            }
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
    /// 应用退出前强制落盘全部存活窗口的最新会话与窗口边界（保证刚缩放完立即 ⌘Q 不丢失）
    pub fn flush_sessions(services: &AppServices) {
        let sessions = services.window_sessions.write();
        if !sessions.is_empty() {
            let _ = persist_all_sessions(&sessions);
        }
    }

    fn window_options_for_session(restored: Option<&WindowSession>, cx: &mut App) -> WindowOptions {
        let (window_bounds, display_id) = resolve_window_bounds(restored, cx);
        WindowOptions {
            window_bounds: Some(window_bounds),
            display_id,
            window_min_size: Some(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT))),
            window_background: WindowBackgroundAppearance::Blurred,
            titlebar: Some(TitlebarOptions {
                title: Some("Reveal".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(14.0), px(18.0))),
            }),
            ..Default::default()
        }
    }

    pub fn open_window(services: AppServices, restored: Option<WindowSession>, cx: &mut App) {
        let options = Self::window_options_for_session(restored.as_ref(), cx);
        cx.open_window(options, |window, cx| {
            cx.new(|cx| WorkspaceView::new(services, restored, window, cx))
        })
        .detach();
    }

    /// 响应系统外部唤起（`application:openURLs:` / CLI 路径）：复用活动窗口或新建窗口打开目标路径并置前
    pub fn open_external_in_app(services: AppServices, paths: Vec<PathBuf>, cx: &mut App) {
        let valid: Vec<PathBuf> = paths.into_iter().filter(|p| p.exists()).collect();
        if valid.is_empty() {
            return;
        }
        let target = cx
            .active_window()
            .and_then(|w| w.downcast::<WorkspaceView>())
            .or_else(|| {
                cx.windows()
                    .into_iter()
                    .rev()
                    .find_map(|w| w.downcast::<WorkspaceView>())
            });
        if let Some(handle) = target {
            let _ = handle.update(cx, |view, window, cx| {
                view.open_external_paths(&valid, window, cx);
                window.activate_window();
            });
        } else {
            let restored = SessionState::load().windows.into_iter().next();
            let options = Self::window_options_for_session(restored.as_ref(), cx);
            cx.open_window(options, move |window, cx| {
                cx.new(|cx| {
                    let mut view = WorkspaceView::new(services, restored, window, cx);
                    view.open_external_paths(&valid, window, cx);
                    view
                })
            })
            .detach();
        }
        cx.activate(true);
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
        let restored_bounds = restored.as_ref().and_then(|s| s.bounds.clone());
        let tab_bar = restored
            .and_then(|s| {
                let idx = s.active_index;
                TabBarModel::from_restored(s.into_tab_states(), idx)
            })
            .unwrap_or_else(|| TabBarModel::new(default_dir, cfg.default_view));

        let search_input = cx.new(|cx| TextInput::new("搜索文件 (⌘F)", cx));
        let path_input = cx.new(|cx| {
            TextInput::new("输入绝对路径并按 Enter 跳转...", cx)
                .with_select_all_on_click(true)
                .with_scroll_to_end_on_blur(true)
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
                SettingsModalEvent::SetDefaultFileViewer(enable) => {
                    let enable = *enable;
                    cx.spawn(async move |this, cx| {
                        let res = cx
                            .background_executor()
                            .spawn(async move {
                                set_default_file_viewer(enable)?;
                                Ok::<bool, anyhow::Error>(is_default_file_viewer())
                            })
                            .await;
                        let _ = this.update(cx, |this, cx| match res {
                            Ok(active) => {
                                this.settings_modal
                                    .update(cx, |m, _| m.set_default_viewer(active));
                                let ok = active == enable;
                                let msg = if !ok {
                                    "系统默认设置未生效，请先将 Reveal.app 安装到 /Applications 后重试"
                                } else if active {
                                    "已将 Reveal 设为默认文件管理器（已运行的其他 App 需重启生效）"
                                } else {
                                    "已恢复系统访达为默认文件管理器"
                                };
                                this.show_toast(msg, !ok, cx);
                            }
                            Err(err) => {
                                this.show_toast(err.to_string(), true, cx);
                            }
                        });
                    })
                    .detach();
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
            // 仅在窗口仍处于前台（用户点击本窗口其他区域）时还原地址栏并回滚至路径末尾，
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

        subscriptions.push(cx.observe_window_bounds(window, |this, window, cx| {
            this.on_window_bounds_changed(window, cx);
        }));

        let initial_bounds = match restored_bounds {
            Some(rb) if rb.mode == PersistedWindowMode::Fullscreen && !window.is_fullscreen() => {
                Some(rb)
            }
            rb => capture_window_bounds(window, cx, rb.as_ref()).or(rb),
        };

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
            search: SearchState::default(),
            path_input,
            pending_select_path: None,
            bookmarks_page,
            sessions_page,
            settings_modal,
            renaming_path: None,
            rename_input,
            show_settings: false,
            context_menu: None,
            marquee: None,
            marquee_scroll_gen: 0,
            marquee_autoscroll_running: false,
            pointer_on_drag_handle: false,
            pointer_on_entry: false,
            suppress_next_click: false,
            active_transfers: HashMap::new(),
            conflict_queue: VecDeque::new(),
            conflict_apply_all: false,
            confirm_perm_delete: None,
            toast: None,
            window_bounds: initial_bounds,
            bounds_save_gen: 0,
            _subscriptions: subscriptions,
        };

        view.reload_active_tab(cx);
        view.sync_watched_dirs();
        let _ = view.save_session();
        view.start_background_pump(cx);
        view
    }

    pub(super) fn refresh_default_viewer_async(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let active = cx
                .background_executor()
                .spawn(async move { is_default_file_viewer() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.settings_modal
                    .update(cx, |m, _| m.set_default_viewer(active));
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 右键菜单、弹窗打开，或已卸载的内置页/设置弹窗/重命名输入框仍持焦时，统一收回焦点防止快捷键失效
        let has_search_results = self.search.results.is_some();
        let stale_bm_focus = (!self.tab_bar.active().is_bookmarks_tab() || has_search_results)
            && self.bookmarks_page.read(cx).has_focused_input(window, cx);
        let stale_ses_focus = (!self.tab_bar.active().is_sessions_tab() || has_search_results)
            && self.sessions_page.read(cx).has_focused_input(window, cx);
        let stale_settings_focus =
            !self.show_settings && self.settings_modal.read(cx).has_focused_input(window, cx);
        let stale_rename_focus = self.renaming_path.is_none()
            && self
                .rename_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
        let stale_path_focus = self.tab_bar.active().is_pinned_directory()
            && self.path_input.read(cx).focus_handle(cx).is_focused(window);
        if (self.context_menu.is_some()
            || !self.conflict_queue.is_empty()
            || self.confirm_perm_delete.is_some()
            || stale_bm_focus
            || stale_ses_focus
            || stale_settings_focus
            || stale_rename_focus
            || stale_path_focus)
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

        let search_banner = self.search.results.as_ref().map(|res| {
            let scope_name = match self.search.scope {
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

        let main_content = if self.search.results.is_some() {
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
        let marquee_entity = cx.entity().clone();
        let marquee_listener = gpui::canvas(
            |_, _, _| {},
            move |_, _, window, _cx| {
                let for_move = marquee_entity.clone();
                window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, _, cx| {
                    if phase == gpui::DispatchPhase::Capture && for_move.read(cx).marquee.is_some()
                    {
                        for_move.update(cx, |this, cx| {
                            this.handle_marquee_mouse_move(ev, cx);
                        });
                    }
                });
                let for_up = marquee_entity.clone();
                window.on_mouse_event(move |ev: &gpui::MouseUpEvent, phase, _, cx| {
                    if phase == gpui::DispatchPhase::Capture
                        && ev.button == MouseButton::Left
                        && for_up.read(cx).marquee.is_some()
                    {
                        for_up.update(cx, |this, cx| {
                            this.finish_marquee(cx);
                        });
                    }
                });
            },
        )
        .absolute()
        .size_0();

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
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|this, ev, window, cx| {
                                    this.handle_directory_right_click(ev, window, cx);
                                }),
                            )
                            .when_some(search_banner, |d, b| d.child(b))
                            .child(main_content),
                    ),
            )
            .child(self.render_status_bar(colors))
            .child(marquee_listener)
            .children(overlays)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragged_files_empty_returns_none_for_external_payload() {
        let drag = DraggedFiles {
            items: Arc::new(Vec::new()),
            label: SharedString::from(""),
        };
        assert!(drag.paths().is_empty());
        assert_eq!(drag.to_external_payload(), None);
    }

    #[test]
    fn dragged_files_preserves_paths_and_directory_flags_for_external_drag() {
        let entries = vec![
            (PathBuf::from("/tmp/project/build.gradle"), false),
            (PathBuf::from("/tmp/project/src"), true),
        ];
        let drag = DraggedFiles {
            items: Arc::new(entries.clone()),
            label: SharedString::from("2 个项目"),
        };

        assert_eq!(
            drag.paths(),
            vec![
                PathBuf::from("/tmp/project/build.gradle"),
                PathBuf::from("/tmp/project/src"),
            ]
        );
        assert_eq!(
            drag.to_external_payload(),
            Some(ExternalDragPayload::Files(FileDragPaths::new(entries)))
        );
    }
}
