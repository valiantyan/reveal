use crate::model::FileEntry;
use crate::search::query::SearchQuery;
use anyhow::Result;
use jwalk::WalkDir;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SNAPSHOT_MAGIC: &[u8; 4] = b"RVL1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexedEntry {
    pub path: PathBuf,
    pub name_offset: u32,
    pub is_dir: bool,
    pub size: u64,
    pub modified_secs: i64,
}

impl IndexedEntry {
    pub fn from_path_and_meta(path: PathBuf, is_dir: bool, size: u64, modified: Option<SystemTime>) -> Self {
        let full = path.to_string_lossy();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        let name_offset = full
            .len()
            .saturating_sub(name.len()) as u32;
        let modified_secs = modified
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        Self {
            path,
            name_offset,
            is_dir,
            size,
            modified_secs,
        }
    }

    pub fn name_str(&self) -> &str {
        match self.path.to_str() {
            Some(s) if (self.name_offset as usize) <= s.len() && s.is_char_boundary(self.name_offset as usize) => {
                &s[self.name_offset as usize..]
            }
            _ => self
                .path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(""),
        }
    }

    pub fn ext_str(&self) -> Option<&str> {
        if self.is_dir {
            None
        } else {
            self.path.extension().and_then(|e| e.to_str())
        }
    }

    pub fn to_file_entry(&self) -> FileEntry {
        let name = self.name_str().to_string();
        let is_hidden = name.starts_with('.');
        let extension = self.ext_str().map(|s| s.to_lowercase());
        let modified = if self.modified_secs > 0 {
            Some(UNIX_EPOCH + Duration::from_secs(self.modified_secs as u64))
        } else {
            None
        };
        FileEntry {
            path: self.path.clone(),
            name,
            is_dir: self.is_dir,
            is_symlink: false,
            is_hidden,
            size: self.size,
            modified,
            extension,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SearchHit {
    pub entry: FileEntry,
    pub score: u32,
}

#[derive(Debug, Clone)]
pub struct SearchResultSet {
    pub hits: Vec<SearchHit>,
    pub total_matched: usize,
    pub elapsed_ms: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexStatus {
    Idle,
    LoadingCache,
    Scanning { indexed: usize },
    Ready { count: usize, elapsed_ms: u64 },
}

#[derive(Default)]
struct IndexData {
    entries: Vec<IndexedEntry>,
    path_to_idx: HashMap<PathBuf, usize>,
}

impl IndexData {
    fn from_entries(entries: Vec<IndexedEntry>) -> Self {
        let mut path_to_idx = HashMap::with_capacity(entries.len());
        for (i, e) in entries.iter().enumerate() {
            path_to_idx.insert(e.path.clone(), i);
        }
        Self {
            entries,
            path_to_idx,
        }
    }

    fn upsert(&mut self, entry: IndexedEntry) {
        if let Some(&idx) = self.path_to_idx.get(&entry.path) {
            self.entries[idx] = entry;
        } else {
            let idx = self.entries.len();
            self.path_to_idx.insert(entry.path.clone(), idx);
            self.entries.push(entry);
        }
    }

    fn remove(&mut self, path: &Path) {
        if let Some(idx) = self.path_to_idx.remove(path) {
            self.entries.swap_remove(idx);
            if idx < self.entries.len() {
                let moved_path = self.entries[idx].path.clone();
                self.path_to_idx.insert(moved_path, idx);
            }
        }
    }

    fn remove_prefix(&mut self, dir: &Path) {
        let to_remove: Vec<PathBuf> = self
            .entries
            .iter()
            .filter(|e| e.path == dir || e.path.starts_with(dir))
            .map(|e| e.path.clone())
            .collect();
        for p in to_remove {
            self.remove(&p);
        }
    }
}

pub struct GlobalIndex {
    data: Arc<RwLock<IndexData>>,
    status: Arc<RwLock<IndexStatus>>,
    roots: Arc<RwLock<Vec<PathBuf>>>,
    excluded: Arc<RwLock<Vec<String>>>,
    cache_path: PathBuf,
    stop_watcher: Arc<AtomicBool>,
    _watcher_guard: parking_lot::Mutex<Option<RecommendedWatcher>>,
}

impl GlobalIndex {
    pub fn new(roots: Vec<PathBuf>, excluded: Vec<String>, cache_path: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            data: Arc::new(RwLock::new(IndexData::default())),
            status: Arc::new(RwLock::new(IndexStatus::Idle)),
            roots: Arc::new(RwLock::new(roots)),
            excluded: Arc::new(RwLock::new(excluded)),
            cache_path,
            stop_watcher: Arc::new(AtomicBool::new(false)),
            _watcher_guard: parking_lot::Mutex::new(None),
        })
    }

    pub fn status(&self) -> IndexStatus {
        self.status.read().clone()
    }

    pub fn entry_count(&self) -> usize {
        self.data.read().entries.len()
    }

    pub fn update_config(self: &Arc<Self>, roots: Vec<PathBuf>, excluded: Vec<String>) {
        *self.roots.write() = roots;
        *self.excluded.write() = excluded;
        self.spawn_background_rebuild();
        self.start_fs_watcher();
    }

    /// 启动加载缓存快照，随后后台并行校对并开启 macOS FSEvents 实时增量监听
    pub fn start(self: &Arc<Self>) {
        let this = Arc::clone(self);
        std::thread::Builder::new()
            .name("reveal-index-boot".into())
            .spawn(move || {
                *this.status.write() = IndexStatus::LoadingCache;
                if let Ok(entries) = load_snapshot(&this.cache_path)
                    && !entries.is_empty()
                {
                    let count = entries.len();
                    *this.data.write() = IndexData::from_entries(entries);
                    *this.status.write() = IndexStatus::Ready {
                        count,
                        elapsed_ms: 0,
                    };
                }
                this.start_fs_watcher();
                this.rebuild_blocking();
            })
            .ok();
    }

    pub fn spawn_background_rebuild(self: &Arc<Self>) {
        let this = Arc::clone(self);
        std::thread::Builder::new()
            .name("reveal-index-scan".into())
            .spawn(move || {
                this.rebuild_blocking();
            })
            .ok();
    }

    pub fn rebuild_blocking(&self) {
        let started = Instant::now();
        let roots = self.roots.read().clone();
        let excluded = self.excluded.read().clone();

        *self.status.write() = IndexStatus::Scanning { indexed: 0 };
        let entries = scan_roots(&roots, &excluded);
        let count = entries.len();

        let _ = save_snapshot(&self.cache_path, &entries);
        *self.data.write() = IndexData::from_entries(entries);
        *self.status.write() = IndexStatus::Ready {
            count,
            elapsed_ms: started.elapsed().as_millis() as u64,
        };
    }

    pub fn upsert_path(&self, path: &Path) {
        let excluded = self.excluded.read().clone();
        if is_excluded(path, &excluded) {
            return;
        }
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            let is_dir = meta.is_dir();
            let size = if is_dir { 0 } else { meta.len() };
            let entry = IndexedEntry::from_path_and_meta(
                path.to_path_buf(),
                is_dir,
                size,
                meta.modified().ok(),
            );
            let mut guard = self.data.write();
            guard.upsert(entry);
            let count = guard.entries.len();
            drop(guard);
            self.update_ready_count(count);
        }
    }

    pub fn remove_path(&self, path: &Path) {
        let mut guard = self.data.write();
        guard.remove_prefix(path);
        let count = guard.entries.len();
        drop(guard);
        self.update_ready_count(count);
    }

    fn update_ready_count(&self, new_count: usize) {
        let mut status = self.status.write();
        if let IndexStatus::Ready { count, .. } = &mut *status {
            *count = new_count;
        }
    }

    fn start_fs_watcher(self: &Arc<Self>) {
        let roots = self.roots.read().clone();
        let this = Arc::clone(self);
        let stop = Arc::clone(&self.stop_watcher);

        let watcher_res = notify::recommended_watcher(move |res: notify::Result<Event>| {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            if let Ok(event) = res {
                this.handle_fs_event(event);
            }
        });

        if let Ok(mut watcher) = watcher_res {
            for root in roots {
                if root.exists() {
                    let _ = watcher.watch(&root, RecursiveMode::Recursive);
                }
            }
            *self._watcher_guard.lock() = Some(watcher);
        }
    }

    fn handle_fs_event(&self, event: Event) {
        let excluded = self.excluded.read().clone();
        match event.kind {
            EventKind::Remove(_) => {
                for path in event.paths {
                    self.remove_path(&path);
                }
            }
            EventKind::Create(_) | EventKind::Modify(_) => {
                for path in event.paths {
                    if is_excluded(&path, &excluded) {
                        continue;
                    }
                    if path.exists() {
                        self.upsert_path(&path);
                    } else {
                        self.remove_path(&path);
                    }
                }
            }
            _ => {}
        }
    }

    /// 内存毫秒级模糊匹配查询（零 Spotlight）
    pub fn search(&self, query: &SearchQuery, limit: usize) -> SearchResultSet {
        let started = Instant::now();
        if query.is_empty() {
            return SearchResultSet {
                hits: Vec::new(),
                total_matched: 0,
                elapsed_ms: 0.0,
            };
        }

        let guard = self.data.read();
        let pattern = if query.terms.is_empty() {
            None
        } else {
            Some(Pattern::new(
                &query.terms,
                CaseMatching::Smart,
                Normalization::Smart,
                AtomKind::Fuzzy,
            ))
        };
        let match_full_path = query.terms.contains('/');

        let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
        let mut utf32_buf = Vec::with_capacity(256);
        let mut scored: Vec<(u32, usize)> = Vec::with_capacity(limit.min(512));
        let mut total_matched = 0usize;

        for (i, entry) in guard.entries.iter().enumerate() {
            if !query.matches_filters(entry.is_dir, entry.ext_str(), entry.size) {
                continue;
            }

            if let Some(pat) = &pattern {
                let name = entry.name_str();
                utf32_buf.clear();
                let hay = Utf32Str::new(name, &mut utf32_buf);

                let score_opt = if !match_full_path {
                    pat.score(hay, &mut matcher).map(|s| s.saturating_add(100))
                } else {
                    None
                };

                let final_score = score_opt.or_else(|| {
                    let path_str = entry.path.to_str()?;
                    utf32_buf.clear();
                    let full_hay = Utf32Str::new(path_str, &mut utf32_buf);
                    pat.score(full_hay, &mut matcher)
                });

                if let Some(score) = final_score {
                    total_matched += 1;
                    scored.push((score, i));
                }
            } else {
                total_matched += 1;
                if scored.len() < limit {
                    scored.push((1, i));
                }
            }
        }

        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| guard.entries[b.1].is_dir.cmp(&guard.entries[a.1].is_dir))
                .then_with(|| {
                    guard.entries[a.1]
                        .name_str()
                        .len()
                        .cmp(&guard.entries[b.1].name_str().len())
                })
        });
        scored.truncate(limit);

        let hits = scored
            .into_iter()
            .map(|(score, idx)| SearchHit {
                entry: guard.entries[idx].to_file_entry(),
                score,
            })
            .collect();

        SearchResultSet {
            hits,
            total_matched,
            elapsed_ms: started.elapsed().as_secs_f32() * 1000.0,
        }
    }
}

pub fn scan_roots(roots: &[PathBuf], excluded: &[String]) -> Vec<IndexedEntry> {
    let mut results = Vec::with_capacity(32_768);
    let excluded_arc = Arc::new(excluded.to_vec());

    for root in roots {
        if !root.exists() {
            continue;
        }
        let ex = Arc::clone(&excluded_arc);
        let walker = WalkDir::new(root)
            .skip_hidden(false)
            .follow_links(false)
            .process_read_dir(move |_depth, _path, _state, children| {
                for child in children.iter_mut().flatten() {
                    let p = child.path();
                    if is_excluded(&p, &ex) {
                        child.read_children = None;
                    }
                }
            });

        for entry in walker.into_iter().flatten() {
            let path = entry.path();
            if path == *root || is_excluded(&path, &excluded_arc) {
                continue;
            }
            let is_dir = entry.file_type().is_dir();
            let (size, modified) = match entry.metadata() {
                Ok(m) => (if is_dir { 0 } else { m.len() }, m.modified().ok()),
                Err(_) => (0, None),
            };
            results.push(IndexedEntry::from_path_and_meta(path, is_dir, size, modified));
        }
    }
    results
}

pub fn is_excluded(path: &Path, excluded: &[String]) -> bool {
    let path_str = path.to_string_lossy();
    for rule in excluded {
        let rule = rule.trim().trim_matches('/');
        if rule.is_empty() {
            continue;
        }
        if rule.contains('/') {
            if path_str.contains(rule) {
                return true;
            }
        } else if path
            .components()
            .any(|c| c.as_os_str().to_string_lossy() == rule)
        {
            return true;
        }
    }
    false
}

pub fn save_snapshot(path: &Path, entries: &[IndexedEntry]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("bin.tmp");
    let mut bytes = Vec::with_capacity(entries.len() * 48);
    bytes.extend_from_slice(SNAPSHOT_MAGIC);
    let body = postcard::to_stdvec(entries)?;
    bytes.extend_from_slice(&body);
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub fn load_snapshot(path: &Path) -> Result<Vec<IndexedEntry>> {
    let bytes = std::fs::read(path)?;
    if bytes.len() < SNAPSHOT_MAGIC.len() || &bytes[..4] != SNAPSHOT_MAGIC {
        anyhow::bail!("快照版本不匹配");
    }
    let entries: Vec<IndexedEntry> = postcard::from_bytes(&bytes[4..])?;
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn global_index_scan_snapshot_incremental_and_fuzzy_search() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("workspace");
        std::fs::create_dir_all(root.join("src/ui")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(root.join("src/ui/tab_bar.rs"), "// tab").unwrap();
        std::fs::write(root.join("node_modules/pkg/ignored.rs"), "// ignored").unwrap();

        let cache_file = dir.path().join("cache/index.bin");
        let index = GlobalIndex::new(
            vec![root.clone()],
            vec!["node_modules".into()],
            cache_file.clone(),
        );
        index.rebuild_blocking();

        // 排除规则生效：node_modules 不会被收录
        let res = index.search(&SearchQuery::parse("ignored"), 50);
        assert!(res.hits.is_empty());

        // 模糊匹配 + 扩展名过滤命中
        let res = index.search(&SearchQuery::parse("tab ext:rs"), 50);
        assert_eq!(res.hits.len(), 1);
        assert_eq!(res.hits[0].entry.name, "tab_bar.rs");

        // 快照持久化可正确恢复
        let loaded = load_snapshot(&cache_file).unwrap();
        assert!(loaded.iter().any(|e| e.name_str() == "main.rs"));

        // 增量更新：新增并删除文件
        let dynamic = root.join("src/quick_search.rs");
        std::fs::write(&dynamic, "// new").unwrap();
        index.upsert_path(&dynamic);
        assert_eq!(index.search(&SearchQuery::parse("quick_search"), 10).hits.len(), 1);

        std::fs::remove_file(&dynamic).unwrap();
        index.remove_path(&dynamic);
        assert!(index.search(&SearchQuery::parse("quick_search"), 10).hits.is_empty());
    }

    #[test]
    fn search_performance_over_10k_entries() {
        let dir = tempdir().unwrap();
        let cache_file = dir.path().join("perf.bin");
        let index = GlobalIndex::new(Vec::new(), Vec::new(), cache_file);
        let mut entries = Vec::with_capacity(10_000);
        for i in 0..10_000 {
            let p = PathBuf::from(format!("/Users/demo/project_{}/src/module_{i}.rs", i % 50));
            entries.push(IndexedEntry::from_path_and_meta(p, false, 1024, None));
        }
        entries.push(IndexedEntry::from_path_and_meta(
            PathBuf::from("/Users/demo/reveal/src/browser_tab_manager.rs"),
            false,
            4096,
            None,
        ));
        *index.data.write() = IndexData::from_entries(entries);

        let res = index.search(&SearchQuery::parse("btab ext:rs"), 50);
        assert!(!res.hits.is_empty());
        assert_eq!(res.hits[0].entry.name, "browser_tab_manager.rs");
        assert!(
            res.elapsed_ms < 200.0,
            "1 万条索引搜索耗时过长: {:.2}ms",
            res.elapsed_ms
        );
    }
}
