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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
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
    pub fn from_path_and_meta(
        path: PathBuf,
        is_dir: bool,
        size: u64,
        modified: Option<SystemTime>,
    ) -> Self {
        let full = path.to_string_lossy();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        let name_offset = full.len().saturating_sub(name.len()) as u32;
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
            Some(s)
                if (self.name_offset as usize) <= s.len()
                    && s.is_char_boundary(self.name_offset as usize) =>
            {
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
    Scanning,
    Ready { count: usize, elapsed_ms: u64 },
}

#[derive(Default)]
struct IndexData {
    entries: Vec<IndexedEntry>,
    path_to_idx: HashMap<PathBuf, usize>,
}

impl IndexData {
    fn from_entries(raw: Vec<IndexedEntry>) -> Self {
        let mut entries = Vec::with_capacity(raw.len());
        let mut path_to_idx = HashMap::with_capacity(raw.len());
        for e in raw {
            if let Some(&idx) = path_to_idx.get(&e.path) {
                entries[idx] = e;
            } else {
                let idx = entries.len();
                path_to_idx.insert(e.path.clone(), idx);
                entries.push(e);
            }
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
    rebuild_gen: AtomicU64,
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
            rebuild_gen: AtomicU64::new(0),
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
        // 与 start() 保持一致：先停旧监听、完成新配置重建后再启动新 FSEvents 监听
        *self._watcher_guard.lock() = None;
        let this = Arc::clone(self);
        std::thread::Builder::new()
            .name("reveal-index-reconfig".into())
            .spawn(move || {
                if this.rebuild_blocking() {
                    this.start_fs_watcher();
                }
            })
            .ok();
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
                // 先完成全量扫描再开启 FSEvents；若被新配置重建取代则由新任务负责启动监听
                if this.rebuild_blocking() {
                    this.start_fs_watcher();
                }
            })
            .ok();
    }

    pub fn spawn_background_rebuild(self: &Arc<Self>) {
        let this = Arc::clone(self);
        std::thread::Builder::new()
            .name("reveal-index-scan".into())
            .spawn(move || {
                if this.rebuild_blocking() {
                    this.start_fs_watcher();
                }
            })
            .ok();
    }

    /// 返回 true 表示本次扫描未被更新的代际任务取代并成功提交
    pub fn rebuild_blocking(&self) -> bool {
        let gen_id = self.rebuild_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let started = Instant::now();
        let roots = self.roots.read().clone();
        let excluded = self.excluded.read().clone();

        *self.status.write() = IndexStatus::Scanning;
        let Some(entries) = scan_roots_cancellable(&roots, &excluded, &self.rebuild_gen, gen_id)
        else {
            return false;
        };
        if self.rebuild_gen.load(Ordering::SeqCst) != gen_id {
            return false;
        }
        let count = entries.len();
        let _ = save_snapshot(&self.cache_path, &entries, gen_id);
        if self.rebuild_gen.load(Ordering::SeqCst) != gen_id {
            return false;
        }
        *self.data.write() = IndexData::from_entries(entries);
        *self.status.write() = IndexStatus::Ready {
            count,
            elapsed_ms: started.elapsed().as_millis() as u64,
        };
        true
    }

    pub fn upsert_path(&self, path: &Path) {
        let canonical = canonicalize_parent_preserve_leaf(path);
        // 统一规范化根路径与事件路径，避免 /tmp 与 /private/tmp 产生重复条目，且绝不跟随末级软链接
        let norm_roots = normalize_roots(&self.roots.read());
        if !norm_roots
            .iter()
            .any(|r| canonical != *r && canonical.starts_with(r))
        {
            return;
        }
        let excluded = self.excluded.read().clone();
        let matcher = ExcludedMatcher::new(&excluded);
        if matcher.is_excluded(&canonical) {
            return;
        }
        if let Ok(meta) = std::fs::symlink_metadata(&canonical) {
            let is_dir = meta.file_type().is_dir();
            let size = if is_dir { 0 } else { meta.len() };
            let entry = IndexedEntry::from_path_and_meta(
                canonical.clone(),
                is_dir,
                size,
                meta.modified().ok(),
            );

            // 若为新增或改名后的非空目录，同时扫描补录其子树文件，避免整个子树从全局搜索消失
            let is_new_dir = is_dir && !self.data.read().path_to_idx.contains_key(&canonical);
            let subtree = if is_new_dir {
                scan_roots(std::slice::from_ref(&canonical), &excluded)
            } else {
                Vec::new()
            };

            let mut guard = self.data.write();
            guard.upsert(entry);
            for child in subtree {
                guard.upsert(child);
            }
            let count = guard.entries.len();
            drop(guard);
            self.update_ready_count(count);
        }
    }

    pub fn remove_path(&self, path: &Path) {
        let canonical = canonicalize_parent_preserve_leaf(path);
        let mut guard = self.data.write();
        let key = if guard.path_to_idx.contains_key(&canonical) {
            canonical
        } else if guard.path_to_idx.contains_key(path) {
            path.to_path_buf()
        } else {
            return;
        };
        let is_dir = guard.entries[guard.path_to_idx[&key]].is_dir;
        if is_dir {
            guard.remove_prefix(&key);
        } else {
            guard.remove(&key);
        }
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
        // 使用 Weak 避免 watcher -> closure -> Arc<GlobalIndex> -> _watcher_guard 强引用环
        let weak: Weak<GlobalIndex> = Arc::downgrade(self);

        let watcher_res = notify::recommended_watcher(move |res: notify::Result<Event>| {
            let Some(this) = weak.upgrade() else {
                return;
            };
            if let Ok(event) = res {
                this.handle_fs_event(event);
            }
        });

        if let Ok(mut watcher) = watcher_res {
            for root in normalize_roots(&roots) {
                if root.exists() {
                    let _ = watcher.watch(&root, RecursiveMode::Recursive);
                }
            }
            *self._watcher_guard.lock() = Some(watcher);
        }
    }

    fn handle_fs_event(&self, event: Event) {
        let excluded = self.excluded.read().clone();
        let matcher = ExcludedMatcher::new(&excluded);
        match event.kind {
            EventKind::Remove(_) => {
                for path in event.paths {
                    if matcher.is_excluded(&path) {
                        continue;
                    }
                    self.remove_path(&path);
                }
            }
            EventKind::Create(_) | EventKind::Modify(_) => {
                for path in event.paths {
                    if matcher.is_excluded(&path) {
                        continue;
                    }
                    if std::fs::symlink_metadata(&path).is_ok() {
                        self.upsert_path(&path);
                    } else {
                        self.remove_path(&path);
                    }
                }
            }
            _ => {}
        }
    }

    /// 内存毫秒级模糊匹配查询（支持取消与 Top-K 部分排序）
    pub fn search(
        &self,
        query: &SearchQuery,
        limit: usize,
        cancel: &AtomicBool,
    ) -> SearchResultSet {
        let started = Instant::now();
        if query.is_empty() || limit == 0 {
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
            if (i & 4095) == 0 && cancel.load(Ordering::Relaxed) {
                break;
            }
            if !query.matches_filters(entry.is_dir, entry.ext_str(), entry.size) {
                continue;
            }

            if let Some(pat) = &pattern {
                let final_score = if match_full_path {
                    entry.path.to_str().and_then(|path_str| {
                        utf32_buf.clear();
                        let full_hay = Utf32Str::new(path_str, &mut utf32_buf);
                        pat.score(full_hay, &mut matcher)
                    })
                } else {
                    // 无 `/` 时仅匹配文件名，避免命中 `/Users/<用户名>` 或临时目录父路径产生大量噪声
                    let name = entry.name_str();
                    utf32_buf.clear();
                    let hay = Utf32Str::new(name, &mut utf32_buf);
                    pat.score(hay, &mut matcher).map(|s| s.saturating_add(100))
                };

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

        let cmp = |a: &(u32, usize), b: &(u32, usize)| {
            b.0.cmp(&a.0)
                .then_with(|| guard.entries[b.1].is_dir.cmp(&guard.entries[a.1].is_dir))
                .then_with(|| {
                    guard.entries[a.1]
                        .name_str()
                        .len()
                        .cmp(&guard.entries[b.1].name_str().len())
                })
        };

        if scored.len() > limit {
            scored.select_nth_unstable_by(limit, cmp);
            scored.truncate(limit);
        }
        scored.sort_unstable_by(cmp);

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
    let dummy_gen = AtomicU64::new(1);
    scan_roots_cancellable(roots, excluded, &dummy_gen, 1).unwrap_or_default()
}

/// 仅规范化父目录并保留末级文件名，绝不跟随末级符号链接（避免把软链接误解析为其指向目标）
fn canonicalize_parent_preserve_leaf(path: &Path) -> PathBuf {
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && let Ok(pc) = std::fs::canonicalize(parent)
    {
        return pc.join(name);
    }
    path.to_path_buf()
}

fn normalize_roots(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut sorted: Vec<PathBuf> = roots
        .iter()
        .map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()))
        .collect();
    sorted.sort_by_key(|p| p.components().count());
    let mut deduped: Vec<PathBuf> = Vec::with_capacity(sorted.len());
    for root in sorted {
        if !deduped
            .iter()
            .any(|existing| root == *existing || root.starts_with(existing))
        {
            deduped.push(root);
        }
    }
    deduped
}

/// 预编译排除规则，遍历热路径零堆分配比较 OsStr 路径段
struct ExcludedMatcher {
    rules: Vec<Vec<std::ffi::OsString>>,
}

impl ExcludedMatcher {
    fn new(excluded: &[String]) -> Self {
        let rules = excluded
            .iter()
            .filter_map(|r| {
                let parts: Vec<std::ffi::OsString> = r
                    .trim()
                    .trim_matches('/')
                    .split('/')
                    .filter(|p| !p.is_empty())
                    .map(std::ffi::OsString::from)
                    .collect();
                if parts.is_empty() { None } else { Some(parts) }
            })
            .collect();
        Self { rules }
    }

    fn is_excluded(&self, path: &Path) -> bool {
        if self.rules.is_empty() {
            return false;
        }
        let comps: smallvec::SmallVec<[&std::ffi::OsStr; 16]> =
            path.components().map(|c| c.as_os_str()).collect();
        for rule in &self.rules {
            if comps.len() >= rule.len()
                && comps
                    .windows(rule.len())
                    .any(|w| w.iter().zip(rule).all(|(a, b)| *a == b.as_os_str()))
            {
                return true;
            }
        }
        false
    }
}

fn scan_roots_cancellable(
    roots: &[PathBuf],
    excluded: &[String],
    gen_counter: &AtomicU64,
    expected_gen: u64,
) -> Option<Vec<IndexedEntry>> {
    let mut results = Vec::with_capacity(16_384);
    let matcher = Arc::new(ExcludedMatcher::new(excluded));

    for root in normalize_roots(roots) {
        if !root.exists() {
            continue;
        }
        let m = Arc::clone(&matcher);
        let walker = WalkDir::new(&root)
            .skip_hidden(false)
            .follow_links(false)
            .process_read_dir(move |_depth, _path, _state, children| {
                // 在读取目录项阶段直接剔除匹配排除规则的子项（既不下降也不产出），避免二次校验
                children.retain(|child_res| match child_res {
                    Ok(child) => !m.is_excluded(&child.path()),
                    Err(_) => false,
                });
            });

        for (step, entry) in walker.into_iter().flatten().enumerate() {
            if (step & 2047) == 0 && gen_counter.load(Ordering::SeqCst) != expected_gen {
                return None;
            }
            let path = entry.path();
            if path == root {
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
    Some(results)
}

#[cfg(test)]
pub fn is_excluded(path: &Path, excluded: &[String]) -> bool {
    ExcludedMatcher::new(excluded).is_excluded(path)
}

pub fn save_snapshot(path: &Path, entries: &[IndexedEntry], gen_id: u64) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("bin.{gen_id}.tmp"));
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
    fn global_index_scan_snapshot_incremental_and_folder_rename() {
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
        let cancel = AtomicBool::new(false);

        // 排除规则生效：node_modules 不会被收录
        assert!(index.search(&SearchQuery::parse("ignored"), 50, &cancel).hits.is_empty());

        // 模糊匹配 + 扩展名过滤命中
        let res = index.search(&SearchQuery::parse("tab ext:rs"), 50, &cancel);
        assert_eq!(res.hits.len(), 1);
        assert_eq!(res.hits[0].entry.name, "tab_bar.rs");

        // 快照持久化可正确恢复
        let loaded = load_snapshot(&cache_file).unwrap();
        assert!(loaded.iter().any(|e| e.name_str() == "main.rs"));

        // 重命名非空文件夹后，内部子文件依然可被全局搜索命中，且父目录名不会误匹配内部不相关文件
        let old_dir = root.join("src/ui");
        let new_dir = root.join("src/views");
        std::fs::rename(&old_dir, &new_dir).unwrap();
        index.remove_path(&old_dir);
        index.upsert_path(&new_dir);
        let after_rename = index.search(&SearchQuery::parse("tab_bar"), 10, &cancel);
        assert_eq!(after_rename.hits.len(), 1);
        assert_eq!(
            after_rename.hits[0].entry.path,
            canonicalize_parent_preserve_leaf(&new_dir.join("tab_bar.rs"))
        );

        // 指向目录的符号链接增删不得跟随目标目录或误删目标子树
        let link = root.join("views_link");
        std::os::unix::fs::symlink(&new_dir, &link).unwrap();
        index.upsert_path(&link);
        assert_eq!(index.search(&SearchQuery::parse("views_link"), 10, &cancel).hits.len(), 1);
        index.remove_path(&link);
        assert!(index.search(&SearchQuery::parse("views_link"), 10, &cancel).hits.is_empty());
        assert_eq!(
            index.search(&SearchQuery::parse("tab_bar"), 10, &cancel).hits.len(),
            1,
            "删除目录软链接后原目标目录内子文件必须完好保留在索引中"
        );

        // 无 `/` 时不匹配父路径名 "workspace"，显式含 `/` 时才按路径匹配
        let by_name_only = index.search(&SearchQuery::parse("workspace"), 10, &cancel);
        assert!(by_name_only.hits.is_empty());
        let by_path = index.search(&SearchQuery::parse("views/tab"), 10, &cancel);
        assert_eq!(by_path.hits.len(), 1);

        // 根目录本身及未索引外部路径触发 upsert_path 均不应污染全局索引
        let before = index.entry_count();
        index.upsert_path(&root);
        let outside = dir.path().join("outside_unindexed.txt");
        std::fs::write(&outside, "outside").unwrap();
        index.upsert_path(&outside);
        assert_eq!(index.entry_count(), before);

        // 连续路径段排除校验：Library/Caches 命中真实段，不误伤 MyLibrary/CachesDemo
        assert!(is_excluded(
            Path::new("/Users/a/Library/Caches/foo"),
            &["Library/Caches".into()]
        ));
        assert!(!is_excluded(
            Path::new("/Users/a/MyLibrary/CachesDemo/foo"),
            &["Library/Caches".into()]
        ));

        // 父子重叠根路径去重：不会写入重复条目，删除后无幽灵残留
        let overlap_index = GlobalIndex::new(
            vec![root.clone(), root.join("src")],
            vec!["node_modules".into()],
            dir.path().join("cache/overlap.bin"),
        );
        overlap_index.rebuild_blocking();
        assert_eq!(
            overlap_index.search(&SearchQuery::parse("main.rs"), 10, &cancel).hits.len(),
            1
        );
        overlap_index.remove_path(&root.join("src/main.rs"));
        assert!(
            overlap_index.search(&SearchQuery::parse("main.rs"), 10, &cancel).hits.is_empty()
        );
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

        let cancel = AtomicBool::new(false);
        let res = index.search(&SearchQuery::parse("btab ext:rs"), 50, &cancel);
        assert!(!res.hits.is_empty());
        assert_eq!(res.hits[0].entry.name, "browser_tab_manager.rs");
        assert!(
            res.elapsed_ms < 200.0,
            "1 万条索引搜索耗时过长: {:.2}ms",
            res.elapsed_ms
        );
    }
}
