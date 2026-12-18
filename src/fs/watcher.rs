use crossbeam_channel::{Receiver, Sender, unbounded};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::Mutex;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

/// 实时监听当前已打开标签页对应的目录（基于 macOS FSEvents）
pub struct DirWatcher {
    watcher: Mutex<Option<RecommendedWatcher>>,
    watched: Mutex<HashSet<PathBuf>>,
    rx: Receiver<PathBuf>,
}

impl DirWatcher {
    pub fn new() -> Arc<Self> {
        let (tx, rx): (Sender<PathBuf>, Receiver<PathBuf>) = unbounded();
        let watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            if let Ok(event) = res {
                for path in event.paths {
                    if let Some(parent) = path.parent() {
                        let _ = tx.send(parent.to_path_buf());
                    }
                    if path.is_dir() {
                        let _ = tx.send(path);
                    }
                }
            }
        })
        .ok();

        Arc::new(Self {
            watcher: Mutex::new(watcher),
            watched: Mutex::new(HashSet::new()),
            rx,
        })
    }

    pub fn receiver(&self) -> Receiver<PathBuf> {
        self.rx.clone()
    }

    /// 按当前打开的所有目录集合差量同步监听列表
    pub fn sync_dirs(&self, desired: HashSet<PathBuf>) {
        let mut watcher_guard = self.watcher.lock();
        let Some(watcher) = watcher_guard.as_mut() else {
            return;
        };
        let mut watched = self.watched.lock();

        for old in watched.difference(&desired) {
            let _ = watcher.unwatch(old);
        }
        for new_dir in desired.difference(&watched) {
            if new_dir.is_dir() {
                let _ = watcher.watch(new_dir, RecursiveMode::NonRecursive);
            }
        }
        *watched = desired;
    }
}
