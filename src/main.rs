mod config;
mod fs;
mod macos;
mod model;
mod search;
mod ui;

use crate::config::{AppConfig, BookmarkStore, SessionState, index_cache_path};
use crate::fs::{DirWatcher, TransferEngine};
use crate::macos::{FileClipboard, IconCache, QuickLookController};
use crate::search::GlobalIndex;
use crate::ui::actions::{
    CloseTab, NewTab, NewWindow, OpenBookmarks, OpenSessions, QuitApp, ReopenTab,
    ToggleBookmarkBar, ToggleBookmarkCurrent,
};
use crate::ui::{AppServices, WorkspaceView, register_keybindings};
use gpui::{App, Menu, MenuItem};
use gpui_platform::application;
use parking_lot::RwLock;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

fn main() {
    let config = AppConfig::load();
    let bookmarks = BookmarkStore::load();
    let index = GlobalIndex::new(
        config.index_roots.clone(),
        config.excluded_dirs.clone(),
        index_cache_path(),
    );
    index.start();

    let services = AppServices {
        config: Arc::new(RwLock::new(config)),
        bookmarks: Arc::new(RwLock::new(bookmarks)),
        index,
        transfers: TransferEngine::new(),
        watcher: DirWatcher::new(),
        icons: IconCache::new(),
        clipboard: Arc::new(FileClipboard::default()),
        quick_look: Arc::new(QuickLookController::default()),
        next_window_id: Arc::new(AtomicU64::new(1)),
        window_sessions: Arc::new(RwLock::new(HashMap::new())),
        app_quitting: Arc::new(AtomicBool::new(false)),
    };

    let session = SessionState::load();
    let services_reopen = services.clone();
    let app = application();

    // 关闭所有窗口后，点击 Dock 图标时重新打开主窗口
    app.on_reopen(move |cx: &mut App| {
        if cx.windows().is_empty() {
            let latest = SessionState::load();
            if let Some(first) = latest.windows.into_iter().next() {
                WorkspaceView::open_window(services_reopen.clone(), Some(first), cx);
            } else {
                WorkspaceView::open_window(services_reopen.clone(), None, cx);
            }
        }
        cx.activate(true);
    });

    app.run(move |cx: &mut App| {
        register_keybindings(cx);

        let quitting_flag = Arc::clone(&services.app_quitting);
        cx.on_app_quit(move |_| {
            quitting_flag.store(true, Ordering::SeqCst);
            async {}
        })
        .detach();

        cx.on_action(|_: &QuitApp, cx| {
            cx.quit();
        });

        let services_new_win = services.clone();
        cx.on_action(move |_: &NewWindow, cx| {
            WorkspaceView::open_window(services_new_win.clone(), None, cx);
        });

        cx.set_menus(vec![
            Menu::new("Reveal").items(vec![MenuItem::action("退出 Reveal", QuitApp)]),
            Menu::new("文件").items(vec![
                MenuItem::action("新建窗口", NewWindow),
                MenuItem::action("新建标签页", NewTab),
                MenuItem::action("关闭标签页", CloseTab),
                MenuItem::action("恢复已关闭的标签页", ReopenTab),
            ]),
            Menu::new("书签与会话").items(vec![
                MenuItem::action("收藏当前文件夹", ToggleBookmarkCurrent),
                MenuItem::action("显示/隐藏书签栏", ToggleBookmarkBar),
                MenuItem::action("打开收藏夹书签页", OpenBookmarks),
                MenuItem::action("打开会话记录管理", OpenSessions),
            ]),
        ]);

        cx.activate(true);

        if session.windows.is_empty() {
            WorkspaceView::open_window(services.clone(), None, cx);
        } else {
            for win in session.windows.clone() {
                WorkspaceView::open_window(services.clone(), Some(win), cx);
            }
        }
    });
}
