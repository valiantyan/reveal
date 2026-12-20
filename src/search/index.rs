use crate::model::FileEntry;
use crate::search::query::SearchQuery;
use anyhow::Result;
use jwalk::WalkDir;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use parking_lot::RwLock;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SNAPSHOT_MAGIC: &[u8; 4] = b"RVL2";
const COMPACT_RECORD_BYTES: usize = 31;
const PARALLEL_SEARCH_THRESHOLD: usize = 24_000;
const SNAPSHOT_FRESH_TTL: Duration = Duration::from_secs(6 * 3600);
// 为增量 FSEvents 预留少量余量，避免首条文件变动触发 400MB+ 大 Vec 翻倍扩容
const ARENA_HEADROOM_BYTES: usize = 2 * 1024 * 1024;
const ENTRIES_HEADROOM: usize = 16_384;

#[inline]
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[inline]
fn compute_name_and_ext_rel(bytes: &[u8], is_dir: bool) -> (u16, u16) {
    let trimmed_len = if bytes.len() > 1 && bytes.last() == Some(&b'/') {
        bytes.len() - 1
    } else {
        bytes.len()
    };
    let slice = &bytes[..trimmed_len];
    let name_rel = slice
        .iter()
        .rposition(|&b| b == b'/')
        .map(|i| i + 1)
        .unwrap_or(0);
    let name = &slice[name_rel..];
    let ext_rel = if is_dir || name == b".." {
        u16::MAX
    } else if let Some(dot) = name.iter().rposition(|&b| b == b'.') {
        if dot > 0 {
            (name_rel + dot + 1) as u16
        } else {
            u16::MAX
        }
    } else {
        u16::MAX
    };
    (name_rel as u16, ext_rel)
}

#[derive(Debug, Clone, Copy)]
struct CompactEntry {
    path_start: u64,
    size: u64,
    modified_secs: i64,
    path_len: u16,
    name_rel: u16,
    ext_rel: u16,
    is_dir: bool,
}

impl CompactEntry {
    #[inline]
    fn name_len(&self) -> usize {
        self.path_len.saturating_sub(self.name_rel) as usize
    }

    fn write_le(&self, out: &mut [u8; COMPACT_RECORD_BYTES]) {
        out[0..8].copy_from_slice(&self.path_start.to_le_bytes());
        out[8..16].copy_from_slice(&self.size.to_le_bytes());
        out[16..24].copy_from_slice(&self.modified_secs.to_le_bytes());
        out[24..26].copy_from_slice(&self.path_len.to_le_bytes());
        out[26..28].copy_from_slice(&self.name_rel.to_le_bytes());
        out[28..30].copy_from_slice(&self.ext_rel.to_le_bytes());
        out[30] = u8::from(self.is_dir);
    }

    fn read_le(buf: &[u8; COMPACT_RECORD_BYTES]) -> Self {
        Self {
            path_start: u64::from_le_bytes(buf[0..8].try_into().unwrap()),
            size: u64::from_le_bytes(buf[8..16].try_into().unwrap()),
            modified_secs: i64::from_le_bytes(buf[16..24].try_into().unwrap()),
            path_len: u16::from_le_bytes(buf[24..26].try_into().unwrap()),
            name_rel: u16::from_le_bytes(buf[26..28].try_into().unwrap()),
            ext_rel: u16::from_le_bytes(buf[28..30].try_into().unwrap()),
            is_dir: buf[30] != 0,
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

/// 连续字节竞技场索引：所有路径共享单一 Vec<u8>，消除百万级独立 PathBuf 堆分配与重复键开销
#[derive(Default)]
struct IndexData {
    path_arena: Vec<u8>,
    entries: Vec<CompactEntry>,
    path_hash_to_idx: HashMap<u64, u32>,
    hash_collisions: Vec<(u64, u32)>,
}

impl IndexData {
    fn shrink_to_fit(&mut self) {
        self.path_arena
            .shrink_to(self.path_arena.len().saturating_add(ARENA_HEADROOM_BYTES));
        self.entries
            .shrink_to(self.entries.len().saturating_add(ENTRIES_HEADROOM));
        self.path_hash_to_idx
            .shrink_to(self.entries.len().saturating_add(ENTRIES_HEADROOM));
        self.hash_collisions.shrink_to_fit();
    }

    fn with_capacity(entry_cap: usize, arena_cap: usize) -> Self {
        Self {
            path_arena: Vec::with_capacity(arena_cap),
            entries: Vec::with_capacity(entry_cap),
            path_hash_to_idx: HashMap::with_capacity(entry_cap),
            hash_collisions: Vec::new(),
        }
    }

    #[inline]
    fn path_bytes(&self, entry: &CompactEntry) -> &[u8] {
        let start = entry.path_start as usize;
        let end = start + entry.path_len as usize;
        &self.path_arena[start..end]
    }

    #[inline]
    fn path_str(&self, entry: &CompactEntry) -> Option<&str> {
        std::str::from_utf8(self.path_bytes(entry)).ok()
    }

    #[inline]
    fn name_bytes(&self, entry: &CompactEntry) -> &[u8] {
        let bytes = self.path_bytes(entry);
        &bytes[entry.name_rel as usize..]
    }

    #[inline]
    fn name_str(&self, entry: &CompactEntry) -> Option<&str> {
        std::str::from_utf8(self.name_bytes(entry)).ok()
    }

    #[inline]
    fn ext_str(&self, entry: &CompactEntry) -> Option<&str> {
        if entry.is_dir || entry.ext_rel == u16::MAX {
            return None;
        }
        let bytes = self.path_bytes(entry);
        std::str::from_utf8(&bytes[entry.ext_rel as usize..]).ok()
    }

    fn to_file_entry(&self, entry: &CompactEntry) -> FileEntry {
        let path_bytes = self.path_bytes(entry);
        let path = PathBuf::from(OsStr::from_bytes(path_bytes));
        let name = String::from_utf8_lossy(self.name_bytes(entry)).into_owned();
        let is_hidden = name.starts_with('.');
        let extension = self.ext_str(entry).map(|s| s.to_lowercase());
        let modified = if entry.modified_secs > 0 {
            Some(UNIX_EPOCH + Duration::from_secs(entry.modified_secs as u64))
        } else {
            None
        };
        FileEntry {
            path,
            name,
            is_dir: entry.is_dir,
            is_symlink: false,
            is_hidden,
            size: entry.size,
            modified,
            extension,
        }
    }

    fn find_idx(&self, path_bytes: &[u8]) -> Option<usize> {
        let h = fnv1a_64(path_bytes);
        if let Some(&idx) = self.path_hash_to_idx.get(&h)
            && self.path_bytes(&self.entries[idx as usize]) == path_bytes
        {
            return Some(idx as usize);
        }
        for &(ch, cidx) in &self.hash_collisions {
            if ch == h && self.path_bytes(&self.entries[cidx as usize]) == path_bytes {
                return Some(cidx as usize);
            }
        }
        None
    }

    fn insert_hash(&mut self, h: u64, idx: u32) {
        if let std::collections::hash_map::Entry::Vacant(slot) = self.path_hash_to_idx.entry(h) {
            slot.insert(idx);
        } else {
            self.hash_collisions.push((h, idx));
        }
    }

    fn remove_hash(&mut self, h: u64, idx: u32) {
        if self.path_hash_to_idx.get(&h).copied() == Some(idx) {
            self.path_hash_to_idx.remove(&h);
            if let Some(pos) = self.hash_collisions.iter().position(|&(ch, _)| ch == h) {
                let (_, promoted) = self.hash_collisions.swap_remove(pos);
                self.path_hash_to_idx.insert(h, promoted);
            }
        } else if let Some(pos) = self
            .hash_collisions
            .iter()
            .position(|&(ch, cidx)| ch == h && cidx == idx)
        {
            self.hash_collisions.swap_remove(pos);
        }
    }

    fn remap_hash(&mut self, h: u64, old_idx: u32, new_idx: u32) {
        if let Some(slot) = self.path_hash_to_idx.get_mut(&h)
            && *slot == old_idx
        {
            *slot = new_idx;
            return;
        }
        if let Some((_, cidx)) = self
            .hash_collisions
            .iter_mut()
            .find(|(ch, cidx)| *ch == h && *cidx == old_idx)
        {
            *cidx = new_idx;
        }
    }

    fn upsert_raw(&mut self, path_bytes: &[u8], is_dir: bool, size: u64, modified_secs: i64) {
        if path_bytes.is_empty() || path_bytes.len() > u16::MAX as usize {
            return;
        }
        let (name_rel, ext_rel) = compute_name_and_ext_rel(path_bytes, is_dir);
        if let Some(idx) = self.find_idx(path_bytes) {
            let entry = &mut self.entries[idx];
            entry.is_dir = is_dir;
            entry.size = size;
            entry.modified_secs = modified_secs;
            entry.name_rel = name_rel;
            entry.ext_rel = ext_rel;
            return;
        }
        let Ok(idx) = u32::try_from(self.entries.len()) else {
            return;
        };
        let path_start = self.path_arena.len() as u64;
        self.path_arena.extend_from_slice(path_bytes);
        self.entries.push(CompactEntry {
            path_start,
            size,
            modified_secs,
            path_len: path_bytes.len() as u16,
            name_rel,
            ext_rel,
            is_dir,
        });
        self.insert_hash(fnv1a_64(path_bytes), idx);
    }

    fn upsert(&mut self, path: &Path, is_dir: bool, size: u64, modified: Option<SystemTime>) {
        let modified_secs = modified
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        self.upsert_raw(path.as_os_str().as_bytes(), is_dir, size, modified_secs);
    }

    fn remove_bytes(&mut self, path_bytes: &[u8]) {
        let Some(idx) = self.find_idx(path_bytes) else {
            return;
        };
        let h = fnv1a_64(path_bytes);
        self.remove_hash(h, idx as u32);
        let last = self.entries.len() - 1;
        self.entries.swap_remove(idx);
        if idx < self.entries.len() {
            let moved_hash = fnv1a_64(self.path_bytes(&self.entries[idx]));
            self.remap_hash(moved_hash, last as u32, idx as u32);
        }
    }

    fn remove(&mut self, path: &Path) {
        self.remove_bytes(path.as_os_str().as_bytes());
    }

    fn remove_prefix(&mut self, dir: &Path) {
        let dir_bytes = dir.as_os_str().as_bytes();
        let to_remove: Vec<Vec<u8>> = self
            .entries
            .iter()
            .filter_map(|e| {
                let pb = self.path_bytes(e);
                let matched = pb == dir_bytes
                    || (pb.len() > dir_bytes.len()
                        && pb.starts_with(dir_bytes)
                        && (dir_bytes.ends_with(b"/") || pb[dir_bytes.len()] == b'/'));
                if matched { Some(pb.to_vec()) } else { None }
            })
            .collect();
        for pb in to_remove {
            self.remove_bytes(&pb);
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

    /// 启动加载缓存快照：若快照有效则立刻挂载 FSEvents；6 小时内新鲜快照跳过冗余冷启全盘重扫，避免双份峰值内存
    pub fn start(self: &Arc<Self>) {
        let this = Arc::clone(self);
        std::thread::Builder::new()
            .name("reveal-index-boot".into())
            .spawn(move || {
                *this.status.write() = IndexStatus::LoadingCache;
                let snapshot_fresh = snapshot_is_fresh(&this.cache_path, SNAPSHOT_FRESH_TTL);
                let mut loaded_ok = false;
                if let Ok(loaded) = load_snapshot_data(&this.cache_path)
                    && !loaded.entries.is_empty()
                {
                    let count = loaded.entries.len();
                    *this.data.write() = loaded;
                    *this.status.write() = IndexStatus::Ready {
                        count,
                        elapsed_ms: 0,
                    };
                    loaded_ok = true;
                    // 缓存就绪后立刻挂载 FSEvents，确保启动窗口期内的文件变动不丢失
                    this.start_fs_watcher();
                }
                if loaded_ok && snapshot_fresh {
                    return;
                }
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

        let had_entries = !self.data.read().entries.is_empty();
        if !had_entries {
            *self.status.write() = IndexStatus::Scanning;
        }
        let Some(new_data) = scan_roots_cancellable(&roots, &excluded, &self.rebuild_gen, gen_id)
        else {
            return false;
        };
        if self.rebuild_gen.load(Ordering::SeqCst) != gen_id {
            return false;
        }
        let count = new_data.entries.len();
        let _ = save_snapshot_data(&self.cache_path, &new_data, gen_id);
        if self.rebuild_gen.load(Ordering::SeqCst) != gen_id {
            return false;
        }
        *self.data.write() = new_data;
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
            let modified = meta.modified().ok();

            // 若为新增或改名后的非空目录，同时扫描补录其子树文件，避免整个子树从全局搜索消失
            let is_new_dir = is_dir
                && self
                    .data
                    .read()
                    .find_idx(canonical.as_os_str().as_bytes())
                    .is_none();
            let subtree = if is_new_dir {
                scan_roots_cancellable(
                    std::slice::from_ref(&canonical),
                    &excluded,
                    &AtomicU64::new(1),
                    1,
                )
            } else {
                None
            };

            let mut guard = self.data.write();
            guard.upsert(&canonical, is_dir, size, modified);
            if let Some(sub) = subtree {
                for child in &sub.entries {
                    let pb = sub.path_bytes(child);
                    guard.upsert_raw(pb, child.is_dir, child.size, child.modified_secs);
                }
            }
            let count = guard.entries.len();
            drop(guard);
            self.update_ready_count(count);
        }
    }

    pub fn remove_path(&self, path: &Path) {
        let canonical = canonicalize_parent_preserve_leaf(path);
        let mut guard = self.data.write();
        let key = if guard.find_idx(canonical.as_os_str().as_bytes()).is_some() {
            canonical
        } else if guard.find_idx(path.as_os_str().as_bytes()).is_some() {
            path.to_path_buf()
        } else {
            return;
        };
        let Some(idx) = guard.find_idx(key.as_os_str().as_bytes()) else {
            return;
        };
        let is_dir = guard.entries[idx].is_dir;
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

    /// 内存毫秒级模糊匹配查询（连续竞技场缓存友好 + 大索引自动多核并行分片 + Top-K 部分排序）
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
        let total_entries = guard.entries.len();
        if total_entries == 0 {
            return SearchResultSet {
                hits: Vec::new(),
                total_matched: 0,
                elapsed_ms: started.elapsed().as_secs_f32() * 1000.0,
            };
        }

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

        let (mut scored, total_matched) = if total_entries < PARALLEL_SEARCH_THRESHOLD {
            search_range(
                &guard,
                0..total_entries,
                query,
                pattern.as_ref(),
                match_full_path,
                limit,
                cancel,
            )
        } else {
            let threads = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .min(8);
            let chunk = total_entries.div_ceil(threads);
            let data_ref: &IndexData = &guard;
            let pat_ref = pattern.as_ref();

            std::thread::scope(|s| {
                let mut handles = Vec::with_capacity(threads);
                for t in 0..threads {
                    let start = t * chunk;
                    if start >= total_entries {
                        break;
                    }
                    let end = (start + chunk).min(total_entries);
                    handles.push(s.spawn(move || {
                        search_range(
                            data_ref,
                            start..end,
                            query,
                            pat_ref,
                            match_full_path,
                            limit,
                            cancel,
                        )
                    }));
                }

                let mut merged = Vec::with_capacity(limit.saturating_mul(2));
                let mut matched_sum = 0usize;
                for h in handles {
                    if let Ok((part, part_matched)) = h.join() {
                        matched_sum += part_matched;
                        merged.extend(part);
                    }
                }
                (merged, matched_sum)
            })
        };

        let cmp = |a: &(u32, usize), b: &(u32, usize)| {
            b.0.cmp(&a.0)
                .then_with(|| guard.entries[b.1].is_dir.cmp(&guard.entries[a.1].is_dir))
                .then_with(|| {
                    guard.entries[a.1]
                        .name_len()
                        .cmp(&guard.entries[b.1].name_len())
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
                entry: guard.to_file_entry(&guard.entries[idx]),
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

fn search_range(
    data: &IndexData,
    range: std::ops::Range<usize>,
    query: &SearchQuery,
    pattern: Option<&Pattern>,
    match_full_path: bool,
    limit: usize,
    cancel: &AtomicBool,
) -> (Vec<(u32, usize)>, usize) {
    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let mut utf32_buf = Vec::with_capacity(256);
    let trim_cap = limit.saturating_mul(4).max(256);
    let mut scored: Vec<(u32, usize)> = Vec::with_capacity(limit.min(512));
    let mut total_matched = 0usize;

    let cmp = |a: &(u32, usize), b: &(u32, usize)| {
        b.0.cmp(&a.0)
            .then_with(|| data.entries[b.1].is_dir.cmp(&data.entries[a.1].is_dir))
            .then_with(|| {
                data.entries[a.1]
                    .name_len()
                    .cmp(&data.entries[b.1].name_len())
            })
    };

    for (local_i, i) in range.enumerate() {
        if (local_i & 4095) == 0 && cancel.load(Ordering::Relaxed) {
            break;
        }
        let entry = &data.entries[i];
        if !query.matches_filters(entry.is_dir, data.ext_str(entry), entry.size) {
            continue;
        }

        if let Some(pat) = pattern {
            let final_score = if match_full_path {
                data.path_str(entry).and_then(|path_str| {
                    utf32_buf.clear();
                    let full_hay = Utf32Str::new(path_str, &mut utf32_buf);
                    pat.score(full_hay, &mut matcher)
                })
            } else if let Some(name) = data.name_str(entry) {
                // 无 `/` 时仅匹配文件名，避免命中 `/Users/<用户名>` 或临时目录父路径产生大量噪声
                utf32_buf.clear();
                let hay = Utf32Str::new(name, &mut utf32_buf);
                pat.score(hay, &mut matcher).map(|s| s.saturating_add(100))
            } else {
                None
            };

            if let Some(score) = final_score {
                total_matched += 1;
                scored.push((score, i));
                if scored.len() >= trim_cap {
                    scored.select_nth_unstable_by(limit, cmp);
                    scored.truncate(limit);
                }
            }
        } else {
            total_matched += 1;
            if scored.len() < limit {
                scored.push((1, i));
            }
        }
    }

    if scored.len() > limit {
        scored.select_nth_unstable_by(limit, cmp);
        scored.truncate(limit);
    }

    (scored, total_matched)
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
) -> Option<IndexData> {
    let mut data = IndexData::with_capacity(16_384, 16_384 * 64);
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
            data.upsert(&path, is_dir, size, modified);
        }
    }
    data.shrink_to_fit();
    Some(data)
}

fn snapshot_is_fresh(path: &Path, ttl: Duration) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|mtime| mtime.elapsed().ok())
        .is_some_and(|age| age <= ttl)
}

#[cfg(test)]
pub fn is_excluded(path: &Path, excluded: &[String]) -> bool {
    ExcludedMatcher::new(excluded).is_excluded(path)
}

/// 流式写入 RVL2 紧凑快照，仅占 64 KB 写缓冲，零额外大内存拷贝
fn save_snapshot_data(path: &Path, data: &IndexData, gen_id: u64) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("bin.{gen_id}.tmp"));
    let file = File::create(&tmp)?;
    let mut w = BufWriter::with_capacity(64 * 1024, file);
    w.write_all(SNAPSHOT_MAGIC)?;
    w.write_all(&(data.path_arena.len() as u64).to_le_bytes())?;
    w.write_all(&(data.entries.len() as u64).to_le_bytes())?;
    w.write_all(&data.path_arena)?;
    let mut rec = [0u8; COMPACT_RECORD_BYTES];
    for entry in &data.entries {
        entry.write_le(&mut rec);
        w.write_all(&rec)?;
    }
    w.flush()?;
    drop(w);
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// 流式加载 RVL2 快照：仅需 3 次大块分配，零逐条 PathBuf 反序列化
fn load_snapshot_data(path: &Path) -> Result<IndexData> {
    let file = File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len < 20 {
        anyhow::bail!("快照文件过短");
    }
    let mut r = BufReader::with_capacity(64 * 1024, file);
    let mut header = [0u8; 20];
    r.read_exact(&mut header)?;
    if &header[0..4] != SNAPSHOT_MAGIC {
        anyhow::bail!("快照版本不匹配");
    }
    let arena_len = u64::from_le_bytes(header[4..12].try_into().unwrap());
    let entry_count = u64::from_le_bytes(header[12..20].try_into().unwrap());
    let expected_len = entry_count
        .checked_mul(COMPACT_RECORD_BYTES as u64)
        .and_then(|n| n.checked_add(arena_len))
        .and_then(|n| n.checked_add(20))
        .ok_or_else(|| anyhow::anyhow!("快照头长度溢出"))?;
    if expected_len != file_len || arena_len > 4 * 1024 * 1024 * 1024 || entry_count > 100_000_000 {
        anyhow::bail!("快照文件完整性校验失败");
    }

    let mut path_arena =
        Vec::with_capacity((arena_len as usize).saturating_add(ARENA_HEADROOM_BYTES));
    path_arena.resize(arena_len as usize, 0);
    r.read_exact(&mut path_arena)?;

    let count = entry_count as usize;
    let mut entries = Vec::with_capacity(count.saturating_add(ENTRIES_HEADROOM));
    let mut path_hash_to_idx = HashMap::with_capacity(count.saturating_add(ENTRIES_HEADROOM));
    let mut hash_collisions = Vec::new();

    let mut rec = [0u8; COMPACT_RECORD_BYTES];
    for idx in 0..count {
        r.read_exact(&mut rec)?;
        let entry = CompactEntry::read_le(&rec);
        let end = entry
            .path_start
            .checked_add(entry.path_len as u64)
            .ok_or_else(|| anyhow::anyhow!("快照路径偏移溢出"))?;
        if end > arena_len
            || entry.name_rel > entry.path_len
            || (entry.ext_rel != u16::MAX && entry.ext_rel > entry.path_len)
        {
            anyhow::bail!("快照记录越界");
        }
        let pb = &path_arena[entry.path_start as usize..end as usize];
        let h = fnv1a_64(pb);
        entries.push(entry);
        if let std::collections::hash_map::Entry::Vacant(slot) = path_hash_to_idx.entry(h) {
            slot.insert(idx as u32);
        } else {
            hash_collisions.push((h, idx as u32));
        }
    }

    Ok(IndexData {
        path_arena,
        entries,
        path_hash_to_idx,
        hash_collisions,
    })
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
        assert!(
            index
                .search(&SearchQuery::parse("ignored"), 50, &cancel)
                .hits
                .is_empty()
        );

        // 模糊匹配 + 扩展名过滤命中
        let res = index.search(&SearchQuery::parse("tab ext:rs"), 50, &cancel);
        assert_eq!(res.hits.len(), 1);
        assert_eq!(res.hits[0].entry.name, "tab_bar.rs");

        // 快照持久化可正确恢复
        let loaded = load_snapshot_data(&cache_file).unwrap();
        assert!(
            loaded
                .entries
                .iter()
                .any(|e| loaded.name_str(e) == Some("main.rs"))
        );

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
        assert_eq!(
            index
                .search(&SearchQuery::parse("views_link"), 10, &cancel)
                .hits
                .len(),
            1
        );
        index.remove_path(&link);
        assert!(
            index
                .search(&SearchQuery::parse("views_link"), 10, &cancel)
                .hits
                .is_empty()
        );
        assert_eq!(
            index
                .search(&SearchQuery::parse("tab_bar"), 10, &cancel)
                .hits
                .len(),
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
            overlap_index
                .search(&SearchQuery::parse("main.rs"), 10, &cancel)
                .hits
                .len(),
            1
        );
        overlap_index.remove_path(&root.join("src/main.rs"));
        assert!(
            overlap_index
                .search(&SearchQuery::parse("main.rs"), 10, &cancel)
                .hits
                .is_empty()
        );
    }

    #[test]
    fn search_performance_over_10k_entries() {
        let dir = tempdir().unwrap();
        let cache_file = dir.path().join("perf.bin");
        let index = GlobalIndex::new(Vec::new(), Vec::new(), cache_file);
        let mut data = IndexData::with_capacity(10_001, 10_001 * 64);
        for i in 0..10_000 {
            let p = PathBuf::from(format!("/Users/demo/project_{}/src/module_{i}.rs", i % 50));
            data.upsert(&p, false, 1024, None);
        }
        data.upsert(
            Path::new("/Users/demo/reveal/src/browser_tab_manager.rs"),
            false,
            4096,
            None,
        );
        *index.data.write() = data;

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

    #[test]
    fn fresh_snapshot_skips_redundant_cold_start_rebuild() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("workspace");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("alpha.rs"), "fn a() {}").unwrap();

        let cache_file = dir.path().join("cache/index.bin");
        let idx1 = GlobalIndex::new(vec![root.clone()], Vec::new(), cache_file.clone());
        assert!(idx1.rebuild_blocking());
        assert_eq!(idx1.entry_count(), 1);
        assert!(snapshot_is_fresh(&cache_file, SNAPSHOT_FRESH_TTL));

        // 启动前额外写入一个文件；若冷启动复用新鲜快照，应直接加载快照并跳过全盘重扫
        // 注意：FSEvents 可能在挂载后数毫秒内回放刚写入文件的增量事件，因此通过 rebuild_gen == 0 直接断言未触发重扫
        std::fs::write(root.join("beta_after_snapshot.rs"), "fn b() {}").unwrap();
        let idx2 = GlobalIndex::new(vec![root], Vec::new(), cache_file);
        idx2.start();
        for _ in 0..50 {
            if matches!(idx2.status(), IndexStatus::Ready { .. }) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        // 给后台启动线程留出窗口，确认就绪后没有继续进入 rebuild_blocking()
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(idx2.rebuild_gen.load(Ordering::SeqCst), 0);
        assert!(matches!(
            idx2.status(),
            IndexStatus::Ready {
                count,
                elapsed_ms: 0
            } if count >= 1
        ));
        assert!(idx2.entry_count() >= 1);
    }

    #[cfg(target_os = "macos")]
    fn current_phys_footprint_mb() -> f64 {
        unsafe extern "C" {
            fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u8) -> i32;
        }
        // RUSAGE_INFO_V4 = 4, ri_phys_footprint 位于偏移 72 字节
        let mut buf = [0u8; 512];
        let pid = std::process::id() as i32;
        let rc = unsafe { proc_pid_rusage(pid, 4, buf.as_mut_ptr()) };
        if rc == 0 {
            let bytes = u64::from_ne_bytes(buf[72..80].try_into().unwrap());
            bytes as f64 / (1024.0 * 1024.0)
        } else {
            -1.0
        }
    }

    fn build_synthetic_data(count: usize) -> IndexData {
        let exts = [
            "rs", "ts", "tsx", "md", "json", "png", "pdf", "toml", "swift", "zip",
        ];
        let modules = [
            "workspace",
            "browser_tabs",
            "search_engine",
            "liquid_glass",
            "transfer_queue",
            "icon_cache",
            "fs_watcher",
            "quick_look",
            "config_store",
            "keybindings",
        ];
        let mut data = IndexData::with_capacity(count, count * 72);
        for i in 0..count {
            let ext = exts[i % exts.len()];
            let module = modules[(i / 17) % modules.len()];
            let is_dir = i % 15 == 0;
            let p = if is_dir {
                format!(
                    "/Users/bench/Projects/org_{}/repo_{}/src/{}/sub_{}",
                    i % 12,
                    (i / 12) % 40,
                    module,
                    i
                )
            } else {
                format!(
                    "/Users/bench/Projects/org_{}/repo_{}/src/{}/component_{}.{ext}",
                    i % 12,
                    (i / 12) % 40,
                    module,
                    i
                )
            };
            let size = if is_dir {
                0
            } else {
                ((i as u64 % 500) + 1) * 1024
            };
            data.upsert_raw(p.as_bytes(), is_dir, size, 1_700_000_000);
        }
        if count > 0 {
            data.upsert_raw(
                b"/Users/bench/Projects/reveal/src/ui/browser_tab_manager.rs",
                false,
                24_576,
                1_700_000_000,
            );
        }
        data
    }

    fn percentile(sorted: &[f64], p: f64) -> f64 {
        if sorted.is_empty() {
            return 0.0;
        }
        let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
        sorted[idx.min(sorted.len() - 1)]
    }

    #[test]
    #[ignore]
    fn stress_benchmark_suite() {
        let cancel = AtomicBool::new(false);
        let queries = [
            ("fuzzy_name", SearchQuery::parse("btab")),
            ("fuzzy_ext", SearchQuery::parse("btab ext:rs")),
            (
                "filter_size",
                SearchQuery::parse("is:file ext:png size:>100kb"),
            ),
            ("full_path", SearchQuery::parse("reveal/ui/tab")),
        ];

        println!("=== GLOBAL INDEX BENCHMARK (OPTIMIZED RVL2 + PARALLEL) ===");
        for &n in &[10_000usize, 100_000, 500_000, 1_000_000] {
            let dir = tempdir().unwrap();
            let cache_file = dir.path().join("bench_index.bin");
            let raw = build_synthetic_data(n);

            let t_save = Instant::now();
            save_snapshot_data(&cache_file, &raw, 1).unwrap();
            let save_ms = t_save.elapsed().as_secs_f64() * 1000.0;
            let file_mb = std::fs::metadata(&cache_file).unwrap().len() as f64 / (1024.0 * 1024.0);
            drop(raw);

            let mem_before = current_phys_footprint_mb();
            let t_load = Instant::now();
            let loaded = load_snapshot_data(&cache_file).unwrap();
            let index = GlobalIndex::new(Vec::new(), Vec::new(), cache_file.clone());
            *index.data.write() = loaded;
            let load_ms = t_load.elapsed().as_secs_f64() * 1000.0;
            let mem_after = current_phys_footprint_mb();

            println!(
                "SCALE={n} snapshot_mb={file_mb:.2} save_ms={save_ms:.1} load_ms={load_ms:.1} mem_before_mb={mem_before:.1} mem_after_mb={mem_after:.1} mem_delta_mb={:.1}",
                (mem_after - mem_before).max(0.0)
            );

            for (label, q) in &queries {
                let _ = index.search(q, 500, &cancel);
                let mut times = Vec::with_capacity(20);
                let mut matched = 0usize;
                for _ in 0..20 {
                    let t = Instant::now();
                    let res = index.search(q, 500, &cancel);
                    times.push(t.elapsed().as_secs_f64() * 1000.0);
                    matched = res.total_matched;
                }
                times.sort_by(|a, b| a.total_cmp(b));
                let mean = times.iter().sum::<f64>() / times.len() as f64;
                let p50 = percentile(&times, 0.50);
                let p95 = percentile(&times, 0.95);
                let p99 = percentile(&times, 0.99);
                let qps = if mean > 0.0 { 1000.0 / mean } else { 0.0 };
                println!(
                    "  QUERY={label:<12} matched={matched:<8} p50_ms={p50:.2} p95_ms={p95:.2} p99_ms={p99:.2} mean_ms={mean:.2} qps={qps:.1}"
                );
            }
            drop(index);
        }

        println!("=== SCOPED FOLDER BENCHMARK ===");
        for &n in &[1_000usize, 10_000, 30_000] {
            let dir = tempdir().unwrap();
            let root = dir.path().join("scoped_tree");
            let dirs_count = (n / 50).max(1);
            for d in 0..dirs_count {
                std::fs::create_dir_all(root.join(format!("pkg_{}/src/mod_{}", d % 20, d)))
                    .unwrap();
            }
            for i in 0..n {
                let d = i % dirs_count;
                let ext = if i % 10 == 0 {
                    "rs"
                } else if i % 5 == 0 {
                    "ts"
                } else {
                    "txt"
                };
                let p = root.join(format!("pkg_{}/src/mod_{}/file_{i}.{ext}", d % 20, d));
                std::fs::write(p, b"reveal bench").unwrap();
            }
            std::fs::write(
                root.join("pkg_0/src/mod_0/browser_tab_target.rs"),
                b"target",
            )
            .unwrap();

            let q_scoped = SearchQuery::parse("btab ext:rs");
            let _ = crate::search::scoped::search_folder(&root, &q_scoped, 500, &cancel);

            let mut times = Vec::with_capacity(10);
            let mut hits = 0usize;
            for _ in 0..10 {
                let t = Instant::now();
                let res = crate::search::scoped::search_folder(&root, &q_scoped, 500, &cancel);
                times.push(t.elapsed().as_secs_f64() * 1000.0);
                hits = res.total_matched;
            }
            times.sort_by(|a, b| a.total_cmp(b));
            let p50 = percentile(&times, 0.50);
            let p95 = percentile(&times, 0.95);
            println!("SCOPED_FILES={n} hits={hits} p50_ms={p50:.2} p95_ms={p95:.2}");
        }
    }
}
