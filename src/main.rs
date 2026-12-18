mod config;
mod fs;
mod macos;
mod model;
mod search;
mod ui;

use crate::config::{AppConfig, SessionState, index_cache_path};
use crate::fs::{DirWatcher, TransferEngine};
use crate::macos::{FileClipboard, IconCache, QuickLookController};
use crate::search::GlobalIndex;
use crate::ui::{AppServices, WorkspaceView, register_keybindings};
use gpui::App;
use gpui_platform::application;
use parking_lot::RwLock;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

fn main() {
    let config = AppConfig::load();
    let index = GlobalIndex::new(
        config.index_roots.clone(),
        config.excluded_dirs.clone(),
        index_cache_path(),
    );
    index.start();

    let services = AppServices {
        config: Arc::new(RwLock::new(config)),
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

    application().run(move |cx: &mut App| {
        register_keybindings(cx);
        let quitting_flag = Arc::clone(&services.app_quitting);
        cx.on_app_quit(move |_| {
            quitting_flag.store(true, Ordering::SeqCst);
            async {}
        })
        .detach();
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
