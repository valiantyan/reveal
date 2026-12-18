use crossbeam_channel::{Receiver, Sender, unbounded};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

/// 按窗口引用计数维护的实时目录监听器（基于 macOS FSEvents），支持多窗口广播
pub struct DirWatcher {
    watcher: Mutex<Option<RecommendedWatcher>>,
    per_window: Mutex<HashMap<u64, HashSet<PathBuf>>>,
    watched: Mutex<HashSet<PathBuf>>,
    subscribers: Arc<Mutex<Vec<Sender<PathBuf>>>>,
}

impl DirWatcher {
    pub fn new() -> Arc<Self> {
        let subscribers: Arc<Mutex<Vec<Sender<PathBuf>>>> = Arc::new(Mutex::new(Vec::new()));
        let subs_cb = Arc::clone(&subscribers);

        let watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            if let Ok(event) = res {
                let mut dirs = Vec::new();
                for path in event.paths {
                    if let Some(parent) = path.parent() {
                        dirs.push(parent.to_path_buf());
                    }
                    if path.is_dir() {
                        dirs.push(path);
                    }
                }
                if dirs.is_empty() {
                    return;
                }
                let mut guard = subs_cb.lock();
                guard.retain(|tx| {
                    let mut alive = true;
                    for d in &dirs {
                        if tx.send(d.clone()).is_err() {
                            alive = false;
                            break;
                        }
                    }
                    alive
                });
            }
        })
        .ok();

        Arc::new(Self {
            watcher: Mutex::new(watcher),
            per_window: Mutex::new(HashMap::new()),
            watched: Mutex::new(HashSet::new()),
            subscribers,
        })
    }

    pub fn subscribe(&self) -> Receiver<PathBuf> {
        let (tx, rx) = unbounded();
        self.subscribers.lock().push(tx);
        rx
    }

    /// 同步单个窗口打开的目录集合，取所有窗口的并集与底层 FSEvents 差量对齐
    pub fn sync_window_dirs(&self, window_id: u64, dirs: HashSet<PathBuf>) {
        let mut per_win = self.per_window.lock();
        per_win.insert(window_id, dirs);
        self.reconcile_locked(&per_win);
    }

    pub fn remove_window(&self, window_id: u64) {
        let mut per_win = self.per_window.lock();
        if per_win.remove(&window_id).is_some() {
            self.reconcile_locked(&per_win);
        }
    }

    fn reconcile_locked(&self, per_win: &HashMap<u64, HashSet<PathBuf>>) {
        let mut desired = HashSet::new();
        for set in per_win.values() {
            desired.extend(set.iter().cloned());
        }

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
