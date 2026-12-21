use crate::model::FileEntry;
use crate::search::query::SearchQuery;
use anyhow::Result;
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use jwalk::WalkDir;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SNAPSHOT_MAGIC: &[u8; 4] = b"RVL3";
const SNAPSHOT_HEADER_BYTES: usize = 20;
const PARALLEL_SEARCH_THRESHOLD: usize = 24_000;
const SNAPSHOT_FRESH_TTL: Duration = Duration::from_secs(6 * 3600);
const IDLE_EVICT_TTL: Duration = Duration::from_secs(180);
const IDLE_REAPER_POLL: Duration = Duration::from_secs(30);
const MAX_PENDING_OPS: usize = 8_192;

// 预留少量余量，避免增量 FSEvents 首条变动触发大 Vec 翻倍扩容
const NAME_ARENA_HEADROOM_BYTES: usize = 256 * 1024;
const ENTRIES_HEADROOM: usize = 4_096;
const DIRS_HEADROOM: usize = 1_024;

const NO_DIR: u32 = u32::MAX;
const NO_ENTRY: u32 = u32::MAX;
const SIZE_OVERFLOW_SENTINEL: u32 = u32::MAX;
const NO_EXT: u8 = u8::MAX;
const FLAG_IS_DIR: u8 = 1 << 0;
const FLAG_LONG_EXT: u8 = 1 << 1;

const MAX_SNAPSHOT_ENTRIES: u64 = 100_000_000;
const MAX_SNAPSHOT_DIRS: u32 = 50_000_000;
const MAX_SNAPSHOT_NAME_ARENA: u32 = 2 * 1024 * 1024 * 1024;

const FNV_OFFSET_BASIS: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

#[inline]
fn fnv1a_continue(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

#[inline]
fn fnv1a_64(bytes: &[u8]) -> u64 {
    fnv1a_continue(FNV_OFFSET_BASIS, bytes)
}

#[inline]
fn trim_trailing_slash(bytes: &[u8]) -> &[u8] {
    if bytes.len() > 1 && bytes.last() == Some(&b'/') {
        &bytes[..bytes.len() - 1]
    } else {
        bytes
    }
}

#[inline]
fn split_parent_and_name(path_bytes: &[u8]) -> (&[u8], &[u8]) {
    let trimmed = trim_trailing_slash(path_bytes);
    match trimmed.iter().rposition(|&b| b == b'/') {
        Some(0) => (b"/", &trimmed[1..]),
        Some(pos) => (&trimmed[..pos], &trimmed[pos + 1..]),
        None => (b"", trimmed),
    }
}

#[inline]
fn compute_ext_rel_and_flags(name_bytes: &[u8], is_dir: bool) -> (u8, u8) {
    if is_dir {
        return (NO_EXT, FLAG_IS_DIR);
    }
    if name_bytes == b".." {
        return (NO_EXT, 0);
    }
    if let Some(dot) = name_bytes.iter().rposition(|&b| b == b'.')
        && dot > 0
    {
        let rel = dot + 1;
        if rel < NO_EXT as usize {
            return (rel as u8, 0);
        }
        return (NO_EXT, FLAG_LONG_EXT);
    }
    (NO_EXT, 0)
}

#[inline]
fn clamp_mtime_u32(modified_secs: i64) -> u32 {
    if modified_secs <= 0 {
        0
    } else {
        u32::try_from(modified_secs).unwrap_or(u32::MAX)
    }
}

#[derive(Debug, Clone, Copy)]
struct DirNode {
    parent: u32,
    name_start: u32,
    first_child: u32,
    name_len: u16,
    _pad: u16,
}

#[derive(Debug, Clone, Copy)]
struct CompactEntry {
    parent_id: u32,
    name_start: u32,
    size_or_ovf: u32,
    name_len: u16,
    ext_rel: u8,
    flags: u8,
}

const _: () = assert!(std::mem::size_of::<DirNode>() == 16);
const _: () = assert!(std::mem::size_of::<CompactEntry>() == 16);

impl CompactEntry {
    #[inline]
    fn is_dir(&self) -> bool {
        (self.flags & FLAG_IS_DIR) != 0
    }

    #[inline]
    fn has_long_ext(&self) -> bool {
        (self.flags & FLAG_LONG_EXT) != 0
    }

    #[inline]
    fn name_len(&self) -> usize {
        self.name_len as usize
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

/// 仅在全盘扫描构建期使用的临时名称去重池，构建完毕即释放，零常驻开销
#[derive(Default)]
struct NameInterner {
    hash_to_span: HashMap<u64, (u32, u16)>,
    collisions: Vec<(u64, u32, u16)>,
}

impl NameInterner {
    fn with_capacity(cap: usize) -> Self {
        Self {
            hash_to_span: HashMap::with_capacity(cap),
            collisions: Vec::new(),
        }
    }

    fn intern(&mut self, arena: &mut Vec<u8>, bytes: &[u8]) -> Option<(u32, u16)> {
        let len = u16::try_from(bytes.len()).ok()?;
        let h = fnv1a_64(bytes);
        if let Some(&(s, l)) = self.hash_to_span.get(&h)
            && l == len
            && &arena[s as usize..s as usize + l as usize] == bytes
        {
            return Some((s, l));
        }
        for &(ch, s, l) in &self.collisions {
            if ch == h && l == len && &arena[s as usize..s as usize + l as usize] == bytes {
                return Some((s, l));
            }
        }
        let start = u32::try_from(arena.len()).ok()?;
        arena.extend_from_slice(bytes);
        if let std::collections::hash_map::Entry::Vacant(slot) = self.hash_to_span.entry(h) {
            slot.insert((start, len));
        } else {
            self.collisions.push((h, start, len));
        }
        Some((start, len))
    }
}

/// 目录树 + 去重名称池 + 16B 条目 + 目录子链表紧凑索引（消除重复父路径与百万级全局哈希表）
#[derive(Default)]
struct IndexData {
    name_arena: Vec<u8>,
    dirs: Vec<DirNode>,
    dir_hash_to_id: HashMap<u64, u32>,
    dir_hash_collisions: Vec<(u64, u32)>,
    entries: Vec<CompactEntry>,
    next_sibling: Vec<u32>,
    modified_secs: Vec<u32>,
    large_sizes: HashMap<u32, u64>,
}

impl IndexData {
    fn with_capacity(entry_cap: usize, dir_cap: usize, name_arena_cap: usize) -> Self {
        Self {
            name_arena: Vec::with_capacity(name_arena_cap),
            dirs: Vec::with_capacity(dir_cap),
            dir_hash_to_id: HashMap::with_capacity(dir_cap),
            dir_hash_collisions: Vec::new(),
            entries: Vec::with_capacity(entry_cap),
            next_sibling: Vec::with_capacity(entry_cap),
            modified_secs: Vec::with_capacity(entry_cap),
            large_sizes: HashMap::new(),
        }
    }

    fn shrink_to_fit(&mut self) {
        self.name_arena.shrink_to(
            self.name_arena
                .len()
                .saturating_add(NAME_ARENA_HEADROOM_BYTES),
        );
        self.dirs
            .shrink_to(self.dirs.len().saturating_add(DIRS_HEADROOM));
        self.dir_hash_to_id
            .shrink_to(self.dirs.len().saturating_add(DIRS_HEADROOM));
        self.dir_hash_collisions.shrink_to_fit();
        self.entries
            .shrink_to(self.entries.len().saturating_add(ENTRIES_HEADROOM));
        self.next_sibling
            .shrink_to(self.next_sibling.len().saturating_add(ENTRIES_HEADROOM));
        self.modified_secs
            .shrink_to(self.modified_secs.len().saturating_add(ENTRIES_HEADROOM));
        self.large_sizes.shrink_to_fit();
    }

    #[inline]
    fn arena_slice(&self, start: u32, len: u16) -> &[u8] {
        let s = start as usize;
        &self.name_arena[s..s + len as usize]
    }

    #[inline]
    fn name_bytes(&self, entry: &CompactEntry) -> &[u8] {
        self.arena_slice(entry.name_start, entry.name_len)
    }

    #[inline]
    fn name_str(&self, entry: &CompactEntry) -> Option<&str> {
        std::str::from_utf8(self.name_bytes(entry)).ok()
    }

    #[inline]
    fn ext_str(&self, entry: &CompactEntry) -> Option<&str> {
        if entry.is_dir() {
            return None;
        }
        let name = self.name_bytes(entry);
        if entry.ext_rel != NO_EXT {
            return std::str::from_utf8(&name[entry.ext_rel as usize..]).ok();
        }
        if entry.has_long_ext()
            && let Some(dot) = name.iter().rposition(|&b| b == b'.')
            && dot > 0
        {
            return std::str::from_utf8(&name[dot + 1..]).ok();
        }
        None
    }

    #[inline]
    fn entry_size(&self, idx: usize) -> u64 {
        let raw = self.entries[idx].size_or_ovf;
        if raw == SIZE_OVERFLOW_SENTINEL {
            self.large_sizes
                .get(&(idx as u32))
                .copied()
                .unwrap_or(u32::MAX as u64)
        } else {
            raw as u64
        }
    }

    fn alloc_name(
        &mut self,
        bytes: &[u8],
        interner: Option<&mut NameInterner>,
    ) -> Option<(u32, u16)> {
        if let Some(pool) = interner {
            return pool.intern(&mut self.name_arena, bytes);
        }
        let len = u16::try_from(bytes.len()).ok()?;
        let start = u32::try_from(self.name_arena.len()).ok()?;
        self.name_arena.extend_from_slice(bytes);
        Some((start, len))
    }

    /// 零分配从后向前校验目录节点完整路径是否等于 target
    fn dir_path_equals(&self, mut did: u32, mut target: &[u8]) -> bool {
        while did != NO_DIR {
            let node = &self.dirs[did as usize];
            let seg = self.arena_slice(node.name_start, node.name_len);
            if node.parent == NO_DIR {
                return target == seg;
            }
            if !target.ends_with(seg) {
                return false;
            }
            let rem = target.len() - seg.len();
            if rem == 0 || target[rem - 1] != b'/' {
                return false;
            }
            target = if rem == 1 { b"/" } else { &target[..rem - 1] };
            did = node.parent;
        }
        target.is_empty()
    }

    fn find_dir_id(&self, dir_bytes: &[u8]) -> Option<u32> {
        let trimmed = trim_trailing_slash(dir_bytes);
        if trimmed.is_empty() {
            return None;
        }
        let h = fnv1a_64(trimmed);
        if let Some(&did) = self.dir_hash_to_id.get(&h)
            && self.dir_path_equals(did, trimmed)
        {
            return Some(did);
        }
        for &(ch, did) in &self.dir_hash_collisions {
            if ch == h && self.dir_path_equals(did, trimmed) {
                return Some(did);
            }
        }
        None
    }

    fn insert_dir_hash(&mut self, h: u64, did: u32) {
        if let std::collections::hash_map::Entry::Vacant(slot) = self.dir_hash_to_id.entry(h) {
            slot.insert(did);
        } else {
            self.dir_hash_collisions.push((h, did));
        }
    }

    fn intern_dir(&mut self, dir_bytes: &[u8], mut interner: Option<&mut NameInterner>) -> u32 {
        let trimmed = trim_trailing_slash(dir_bytes);
        if trimmed.is_empty() {
            return NO_DIR;
        }
        if let Some(did) = self.find_dir_id(trimmed) {
            return did;
        }
        let (parent_id, seg) = if trimmed == b"/" {
            (NO_DIR, trimmed)
        } else {
            match trimmed.iter().rposition(|&b| b == b'/') {
                Some(0) => (
                    self.intern_dir(b"/", interner.as_deref_mut()),
                    &trimmed[1..],
                ),
                Some(pos) => (
                    self.intern_dir(&trimmed[..pos], interner.as_deref_mut()),
                    &trimmed[pos + 1..],
                ),
                None => (NO_DIR, trimmed),
            }
        };
        let Some((name_start, name_len)) = self.alloc_name(seg, interner) else {
            return NO_DIR;
        };
        let Ok(did) = u32::try_from(self.dirs.len()) else {
            return NO_DIR;
        };
        self.dirs.push(DirNode {
            parent: parent_id,
            name_start,
            first_child: NO_ENTRY,
            name_len,
            _pad: 0,
        });
        self.insert_dir_hash(fnv1a_64(trimmed), did);
        did
    }

    fn write_dir_path(&self, dir_id: u32, out: &mut Vec<u8>) {
        out.clear();
        if dir_id == NO_DIR {
            return;
        }
        let mut chain: smallvec::SmallVec<[u32; 32]> = smallvec::SmallVec::new();
        let mut cur = dir_id;
        while cur != NO_DIR {
            chain.push(cur);
            cur = self.dirs[cur as usize].parent;
        }
        for &id in chain.iter().rev() {
            let node = &self.dirs[id as usize];
            let seg = self.arena_slice(node.name_start, node.name_len);
            if !out.is_empty() && !out.ends_with(b"/") {
                out.push(b'/');
            }
            out.extend_from_slice(seg);
        }
    }

    fn write_entry_path(&self, entry: &CompactEntry, out: &mut Vec<u8>) {
        self.write_dir_path(entry.parent_id, out);
        if !out.is_empty() && !out.ends_with(b"/") {
            out.push(b'/');
        }
        out.extend_from_slice(self.name_bytes(entry));
    }

    fn to_file_entry(&self, idx: usize, path_buf: &mut Vec<u8>) -> FileEntry {
        let entry = &self.entries[idx];
        self.write_entry_path(entry, path_buf);
        let path = PathBuf::from(OsStr::from_bytes(path_buf));
        let name = String::from_utf8_lossy(self.name_bytes(entry)).into_owned();
        let is_hidden = name.starts_with('.');
        let extension = self.ext_str(entry).map(|s| s.to_lowercase());
        let mtime = self.modified_secs[idx];
        let modified = if mtime > 0 {
            Some(UNIX_EPOCH + Duration::from_secs(mtime as u64))
        } else {
            None
        };
        FileEntry {
            path,
            name,
            is_dir: entry.is_dir(),
            is_symlink: false,
            is_hidden,
            size: self.entry_size(idx),
            modified,
            extension,
        }
    }

    fn find_idx(&self, path_bytes: &[u8]) -> Option<usize> {
        let (parent_bytes, name_bytes) = split_parent_and_name(path_bytes);
        if name_bytes.is_empty() {
            return None;
        }
        if parent_bytes.is_empty() {
            return self
                .entries
                .iter()
                .position(|e| e.parent_id == NO_DIR && self.name_bytes(e) == name_bytes);
        }
        let parent_id = self.find_dir_id(parent_bytes)?;
        let mut cur = self.dirs[parent_id as usize].first_child;
        while cur != NO_ENTRY {
            let idx = cur as usize;
            if self.name_bytes(&self.entries[idx]) == name_bytes {
                return Some(idx);
            }
            cur = self.next_sibling[idx];
        }
        None
    }

    fn set_entry_size(&mut self, idx: usize, size: u64) {
        if size >= SIZE_OVERFLOW_SENTINEL as u64 {
            self.entries[idx].size_or_ovf = SIZE_OVERFLOW_SENTINEL;
            self.large_sizes.insert(idx as u32, size);
        } else {
            if self.entries[idx].size_or_ovf == SIZE_OVERFLOW_SENTINEL {
                self.large_sizes.remove(&(idx as u32));
            }
            self.entries[idx].size_or_ovf = size as u32;
        }
    }

    fn upsert_raw_with_interner(
        &mut self,
        path_bytes: &[u8],
        is_dir: bool,
        size: u64,
        modified_secs: i64,
        mut interner: Option<&mut NameInterner>,
    ) {
        if path_bytes.is_empty() || path_bytes.len() > u16::MAX as usize {
            return;
        }
        let (parent_bytes, name_bytes) = split_parent_and_name(path_bytes);
        if name_bytes.is_empty() {
            return;
        }
        let (ext_rel, flags) = compute_ext_rel_and_flags(name_bytes, is_dir);
        let mtime = clamp_mtime_u32(modified_secs);

        let parent_id = if parent_bytes.is_empty() {
            NO_DIR
        } else {
            let did = self.intern_dir(parent_bytes, interner.as_deref_mut());
            if did == NO_DIR {
                return;
            }
            did
        };

        // 在当前父目录子链中查重（平均仅个位数子项），存在则原地更新
        if parent_id != NO_DIR {
            let mut cur = self.dirs[parent_id as usize].first_child;
            while cur != NO_ENTRY {
                let idx = cur as usize;
                if self.name_bytes(&self.entries[idx]) == name_bytes {
                    self.entries[idx].ext_rel = ext_rel;
                    self.entries[idx].flags = flags;
                    self.modified_secs[idx] = mtime;
                    self.set_entry_size(idx, size);
                    return;
                }
                cur = self.next_sibling[idx];
            }
        } else if let Some(idx) = self
            .entries
            .iter()
            .position(|e| e.parent_id == NO_DIR && self.name_bytes(e) == name_bytes)
        {
            self.entries[idx].ext_rel = ext_rel;
            self.entries[idx].flags = flags;
            self.modified_secs[idx] = mtime;
            self.set_entry_size(idx, size);
            return;
        }

        let Ok(idx) = u32::try_from(self.entries.len()) else {
            return;
        };
        let Some((name_start, name_len)) = self.alloc_name(name_bytes, interner) else {
            return;
        };
        let size_or_ovf = if size >= SIZE_OVERFLOW_SENTINEL as u64 {
            self.large_sizes.insert(idx, size);
            SIZE_OVERFLOW_SENTINEL
        } else {
            size as u32
        };

        let next = if parent_id != NO_DIR {
            let prev = self.dirs[parent_id as usize].first_child;
            self.dirs[parent_id as usize].first_child = idx;
            prev
        } else {
            NO_ENTRY
        };

        self.entries.push(CompactEntry {
            parent_id,
            name_start,
            size_or_ovf,
            name_len,
            ext_rel,
            flags,
        });
        self.next_sibling.push(next);
        self.modified_secs.push(mtime);
    }

    fn upsert_raw(&mut self, path_bytes: &[u8], is_dir: bool, size: u64, modified_secs: i64) {
        self.upsert_raw_with_interner(path_bytes, is_dir, size, modified_secs, None);
    }

    fn upsert(
        &mut self,
        path: &Path,
        is_dir: bool,
        size: u64,
        modified: Option<SystemTime>,
        interner: Option<&mut NameInterner>,
    ) {
        let modified_secs = modified
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        self.upsert_raw_with_interner(
            path.as_os_str().as_bytes(),
            is_dir,
            size,
            modified_secs,
            interner,
        );
    }

    fn unlink_sibling(&mut self, parent_id: u32, target: u32) {
        if parent_id == NO_DIR {
            return;
        }
        let head = self.dirs[parent_id as usize].first_child;
        if head == target {
            self.dirs[parent_id as usize].first_child = self.next_sibling[target as usize];
            return;
        }
        let mut prev = head;
        while prev != NO_ENTRY {
            let next = self.next_sibling[prev as usize];
            if next == target {
                self.next_sibling[prev as usize] = self.next_sibling[target as usize];
                return;
            }
            prev = next;
        }
    }

    fn remap_sibling(&mut self, parent_id: u32, old_idx: u32, new_idx: u32) {
        if parent_id == NO_DIR {
            return;
        }
        if self.dirs[parent_id as usize].first_child == old_idx {
            self.dirs[parent_id as usize].first_child = new_idx;
            return;
        }
        let mut cur = self.dirs[parent_id as usize].first_child;
        while cur != NO_ENTRY {
            let next = self.next_sibling[cur as usize];
            if next == old_idx {
                self.next_sibling[cur as usize] = new_idx;
                return;
            }
            cur = next;
        }
    }

    fn remove_entry_at(&mut self, idx: usize) {
        let parent_id = self.entries[idx].parent_id;
        let had_ovf = self.entries[idx].size_or_ovf == SIZE_OVERFLOW_SENTINEL;
        self.unlink_sibling(parent_id, idx as u32);
        if had_ovf {
            self.large_sizes.remove(&(idx as u32));
        }

        let last = self.entries.len() - 1;
        self.entries.swap_remove(idx);
        self.next_sibling.swap_remove(idx);
        self.modified_secs.swap_remove(idx);

        if idx < self.entries.len() {
            let moved_parent = self.entries[idx].parent_id;
            self.remap_sibling(moved_parent, last as u32, idx as u32);
            if self.entries[idx].size_or_ovf == SIZE_OVERFLOW_SENTINEL
                && let Some(sz) = self.large_sizes.remove(&(last as u32))
            {
                self.large_sizes.insert(idx as u32, sz);
            }
        }
    }

    fn remove_bytes(&mut self, path_bytes: &[u8]) {
        if let Some(idx) = self.find_idx(path_bytes) {
            self.remove_entry_at(idx);
        }
    }

    fn remove(&mut self, path: &Path) {
        self.remove_bytes(path.as_os_str().as_bytes());
    }

    fn remove_prefix(&mut self, dir: &Path) {
        let dir_bytes = trim_trailing_slash(dir.as_os_str().as_bytes());
        if let Some(root_did) = self.find_dir_id(dir_bytes) {
            // dirs 严格按父先子后拓扑追加（parent < did），一次线性遍历即可标记整个子树
            let mut in_subtree = vec![false; self.dirs.len()];
            in_subtree[root_did as usize] = true;
            for d in (root_did as usize + 1)..self.dirs.len() {
                let p = self.dirs[d].parent;
                if p != NO_DIR && in_subtree[p as usize] {
                    in_subtree[d] = true;
                }
            }
            for (d, &matched) in in_subtree.iter().enumerate() {
                if !matched {
                    continue;
                }
                while self.dirs[d].first_child != NO_ENTRY {
                    let eidx = self.dirs[d].first_child as usize;
                    self.remove_entry_at(eidx);
                }
            }
        }
        self.remove_bytes(dir_bytes);
    }
}

#[derive(Debug, Clone)]
enum PendingOp {
    Upsert(PathBuf),
    Remove(PathBuf),
}

#[derive(Default)]
struct IndexState {
    data: Option<IndexData>,
    dirty: bool,
    dirty_gen: u64,
    pending_ops: Vec<PendingOp>,
    pending_overflow: bool,
}

pub struct GlobalIndex {
    state: Arc<RwLock<IndexState>>,
    io_lock: Mutex<()>,
    status: Arc<RwLock<IndexStatus>>,
    roots: Arc<RwLock<Vec<PathBuf>>>,
    excluded: Arc<RwLock<Vec<String>>>,
    cache_path: PathBuf,
    known_count: AtomicUsize,
    rebuild_gen: AtomicU64,
    boot_instant: Instant,
    last_activity_secs: AtomicU64,
    has_searched: AtomicBool,
    prewarming: AtomicBool,
    reaper_started: AtomicBool,
    self_weak: Weak<Self>,
    _watcher_guard: Mutex<Option<RecommendedWatcher>>,
}

impl GlobalIndex {
    pub fn new(roots: Vec<PathBuf>, excluded: Vec<String>, cache_path: PathBuf) -> Arc<Self> {
        Arc::new_cyclic(|weak| Self {
            state: Arc::new(RwLock::new(IndexState::default())),
            io_lock: Mutex::new(()),
            status: Arc::new(RwLock::new(IndexStatus::Idle)),
            roots: Arc::new(RwLock::new(roots)),
            excluded: Arc::new(RwLock::new(excluded)),
            cache_path,
            known_count: AtomicUsize::new(0),
            rebuild_gen: AtomicU64::new(0),
            boot_instant: Instant::now(),
            last_activity_secs: AtomicU64::new(0),
            has_searched: AtomicBool::new(false),
            prewarming: AtomicBool::new(false),
            reaper_started: AtomicBool::new(false),
            self_weak: weak.clone(),
            _watcher_guard: Mutex::new(None),
        })
    }

    pub fn status(&self) -> IndexStatus {
        self.status.read().clone()
    }

    pub fn entry_count(&self) -> usize {
        self.known_count.load(Ordering::Relaxed)
    }

    #[inline]
    fn now_rel_secs(&self) -> u64 {
        Instant::now()
            .saturating_duration_since(self.boot_instant)
            .as_secs()
    }

    #[inline]
    fn touch_activity(&self) {
        self.last_activity_secs
            .store(self.now_rel_secs(), Ordering::Relaxed);
        self.has_searched.store(true, Ordering::Relaxed);
    }

    #[inline]
    fn idle_duration(&self) -> Duration {
        let last = self.last_activity_secs.load(Ordering::Relaxed);
        Duration::from_secs(self.now_rel_secs().saturating_sub(last))
    }

    /// 聚焦全局搜索框或切换至全局范围时后台提前预热，在首个击键前完成解压加载
    pub fn prewarm_async(self: &Arc<Self>) {
        self.touch_activity();
        if self.state.read().data.is_some() {
            return;
        }
        if self
            .prewarming
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::Relaxed)
            .is_err()
        {
            return;
        }
        let this = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("reveal-index-prewarm".into())
            .spawn(move || {
                this.ensure_loaded();
                this.prewarming.store(false, Ordering::SeqCst);
            });
        if spawned.is_err() {
            self.prewarming.store(false, Ordering::SeqCst);
        }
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
                if this.rebuild_blocking_inner(false) {
                    this.start_fs_watcher();
                }
            })
            .ok();
    }

    /// 冷启动仅读取 20B 未压缩文件头获取条目数并挂载 FSEvents，不加载索引正文（待机内存 0 MiB）；
    /// 遇到缺失、损坏或旧版非 RVL3 快照时自动后台重建为 RVL3 后释放内存
    pub fn start(self: &Arc<Self>) {
        self.start_idle_reaper();
        let this = Arc::clone(self);
        std::thread::Builder::new()
            .name("reveal-index-boot".into())
            .spawn(move || {
                *this.status.write() = IndexStatus::LoadingCache;
                let snapshot_fresh = snapshot_is_fresh(&this.cache_path, SNAPSHOT_FRESH_TTL);
                let mut header_ok = false;
                if let Ok(header) = read_snapshot_header(&this.cache_path)
                    && header.entry_count > 0
                {
                    let count = header.entry_count as usize;
                    this.known_count.store(count, Ordering::Relaxed);
                    *this.status.write() = IndexStatus::Ready {
                        count,
                        elapsed_ms: 0,
                    };
                    header_ok = true;
                    this.start_fs_watcher();
                }
                if header_ok && snapshot_fresh {
                    return;
                }
                if this.rebuild_blocking_inner(false) {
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
                if this.rebuild_blocking_inner(false) {
                    this.start_fs_watcher();
                }
            })
            .ok();
    }

    /// 返回 true 表示本次扫描未被更新的代际任务取代并成功提交
    #[cfg(test)]
    pub fn rebuild_blocking(&self) -> bool {
        self.rebuild_blocking_inner(true)
    }

    fn rebuild_blocking_inner(&self, keep_loaded_if_idle: bool) -> bool {
        let gen_id = self.rebuild_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let started = Instant::now();
        let roots = self.roots.read().clone();
        let excluded = self.excluded.read().clone();

        let had_entries = self.known_count.load(Ordering::Relaxed) > 0;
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
        let saved_ok = save_snapshot_data(&self.cache_path, &new_data).is_ok();
        if self.rebuild_gen.load(Ordering::SeqCst) != gen_id {
            return false;
        }

        let dropped_data = {
            let _io = self.io_lock.lock();
            let mut guard = self.state.write();
            guard.pending_ops.clear();
            guard.pending_overflow = false;
            guard.dirty = false;
            let keep_loaded = !saved_ok
                || keep_loaded_if_idle
                || guard.data.is_some()
                || (self.has_searched.load(Ordering::Relaxed)
                    && self.idle_duration() < IDLE_EVICT_TTL);
            if keep_loaded {
                guard.data.replace(new_data)
            } else {
                drop(new_data);
                guard.data.take()
            }
        };
        drop(dropped_data);

        self.known_count.store(count, Ordering::Relaxed);
        *self.status.write() = IndexStatus::Ready {
            count,
            elapsed_ms: started.elapsed().as_millis() as u64,
        };
        true
    }

    fn ensure_loaded(&self) {
        self.touch_activity();
        {
            let guard = self.state.read();
            if guard.data.is_some() && guard.pending_ops.is_empty() && !guard.pending_overflow {
                return;
            }
        }

        let (pending, overflow) = {
            let _io = self.io_lock.lock();
            let need_load = self.state.read().data.is_none();
            let loaded = if need_load {
                load_snapshot_data(&self.cache_path).ok()
            } else {
                None
            };
            let mut guard = self.state.write();
            if guard.data.is_none()
                && let Some(data) = loaded
            {
                let count = data.entries.len();
                self.known_count.store(count, Ordering::Relaxed);
                guard.data = Some(data);
            }
            let pending = std::mem::take(&mut guard.pending_ops);
            let overflow = std::mem::replace(&mut guard.pending_overflow, false);
            (pending, overflow)
        };

        for op in pending {
            match op {
                PendingOp::Upsert(p) => self.apply_upsert_loaded(&p),
                PendingOp::Remove(p) => self.apply_remove_loaded(&p),
            }
        }

        if overflow && let Some(this) = self.self_weak.upgrade() {
            this.spawn_background_rebuild();
        }
    }

    fn evict_if_idle(&self, ttl: Duration) -> bool {
        if self.idle_duration() < ttl {
            return false;
        }
        if self.state.read().data.is_none() {
            return false;
        }

        let _io = self.io_lock.lock();
        if self.idle_duration() < ttl {
            return false;
        }

        let (is_dirty, snap_dirty_gen) = {
            let guard = self.state.read();
            if guard.data.is_none() {
                return false;
            }
            (guard.dirty, guard.dirty_gen)
        };

        if is_dirty {
            let guard = self.state.read();
            let Some(data) = guard.data.as_ref() else {
                return false;
            };
            if save_snapshot_data(&self.cache_path, data).is_err() {
                // 回写失败时放弃释放，避免丢弃热态增量改动
                return false;
            }
        }

        let dropped = {
            let mut guard = self.state.write();
            if self.idle_duration() < ttl {
                return false;
            }
            if is_dirty && guard.dirty_gen == snap_dirty_gen {
                guard.dirty = false;
            }
            if guard.dirty {
                return false;
            }
            guard.data.take()
        };
        let evicted = dropped.is_some();
        drop(dropped);
        evicted
    }

    /// 应用退出前若热态索引存在未落盘的增量变动，快速原子回写 RVL3（未加载或干净时零开销直接返回）
    pub fn flush_if_dirty(&self) -> bool {
        {
            let guard = self.state.read();
            if guard.data.is_none() || !guard.dirty {
                return false;
            }
        }
        let _io = self.io_lock.lock();
        let snap_dirty_gen = {
            let guard = self.state.read();
            let Some(data) = guard.data.as_ref() else {
                return false;
            };
            if !guard.dirty {
                return false;
            }
            if save_snapshot_data(&self.cache_path, data).is_err() {
                return false;
            }
            guard.dirty_gen
        };
        let mut guard = self.state.write();
        if guard.dirty_gen == snap_dirty_gen {
            guard.dirty = false;
        }
        true
    }

    fn start_idle_reaper(self: &Arc<Self>) {
        if self
            .reaper_started
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::Relaxed)
            .is_err()
        {
            return;
        }
        let weak: Weak<GlobalIndex> = Arc::downgrade(self);
        let spawned = std::thread::Builder::new()
            .name("reveal-index-reaper".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(IDLE_REAPER_POLL);
                    let Some(this) = weak.upgrade() else {
                        break;
                    };
                    this.evict_if_idle(IDLE_EVICT_TTL);
                }
            });
        if spawned.is_err() {
            self.reaper_started.store(false, Ordering::SeqCst);
        }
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

        // 未加载状态下仅记录待合并队列，绝不因后台磁盘变动唤醒整份索引
        {
            let mut guard = self.state.write();
            if guard.data.is_none() {
                if guard.pending_ops.len() >= MAX_PENDING_OPS {
                    guard.pending_ops.clear();
                    guard.pending_overflow = true;
                } else if !guard.pending_overflow {
                    guard.pending_ops.push(PendingOp::Upsert(canonical));
                }
                return;
            }
        }

        self.apply_upsert_loaded(&canonical);
    }

    fn apply_upsert_loaded(&self, canonical: &Path) {
        let excluded = self.excluded.read().clone();
        let Ok(meta) = std::fs::symlink_metadata(canonical) else {
            return;
        };
        let is_dir = meta.file_type().is_dir();
        let size = if is_dir { 0 } else { meta.len() };
        let modified = meta.modified().ok();

        // 若为新增或改名后的非空目录，同时扫描补录其子树文件，避免整个子树从全局搜索消失
        let is_new_dir = is_dir
            && self
                .state
                .read()
                .data
                .as_ref()
                .is_some_and(|d| d.find_idx(canonical.as_os_str().as_bytes()).is_none());
        let subtree = if is_new_dir {
            scan_roots_cancellable(
                std::slice::from_ref(&canonical.to_path_buf()),
                &excluded,
                &AtomicU64::new(1),
                1,
            )
        } else {
            None
        };

        let count = {
            let mut guard = self.state.write();
            let Some(data) = guard.data.as_mut() else {
                if guard.pending_ops.len() >= MAX_PENDING_OPS {
                    guard.pending_ops.clear();
                    guard.pending_overflow = true;
                } else if !guard.pending_overflow {
                    guard
                        .pending_ops
                        .push(PendingOp::Upsert(canonical.to_path_buf()));
                }
                return;
            };
            data.upsert(canonical, is_dir, size, modified, None);
            if let Some(sub) = subtree {
                let mut path_buf = Vec::with_capacity(256);
                for (i, child) in sub.entries.iter().enumerate() {
                    sub.write_entry_path(child, &mut path_buf);
                    data.upsert_raw(
                        &path_buf,
                        child.is_dir(),
                        sub.entry_size(i),
                        sub.modified_secs[i] as i64,
                    );
                }
            }
            let count = data.entries.len();
            guard.dirty = true;
            guard.dirty_gen = guard.dirty_gen.wrapping_add(1);
            count
        };
        self.known_count.store(count, Ordering::Relaxed);
        self.update_ready_count(count);
    }

    pub fn remove_path(&self, path: &Path) {
        {
            let mut guard = self.state.write();
            if guard.data.is_none() {
                if guard.pending_ops.len() >= MAX_PENDING_OPS {
                    guard.pending_ops.clear();
                    guard.pending_overflow = true;
                } else if !guard.pending_overflow {
                    guard
                        .pending_ops
                        .push(PendingOp::Remove(path.to_path_buf()));
                }
                return;
            }
        }
        self.apply_remove_loaded(path);
    }

    fn apply_remove_loaded(&self, path: &Path) {
        let canonical = canonicalize_parent_preserve_leaf(path);
        let count = {
            let mut guard = self.state.write();
            let Some(data) = guard.data.as_mut() else {
                return;
            };
            let key = if data.find_idx(canonical.as_os_str().as_bytes()).is_some() {
                canonical
            } else if data.find_idx(path.as_os_str().as_bytes()).is_some() {
                path.to_path_buf()
            } else {
                return;
            };
            let Some(idx) = data.find_idx(key.as_os_str().as_bytes()) else {
                return;
            };
            let is_dir = data.entries[idx].is_dir();
            if is_dir {
                data.remove_prefix(&key);
            } else {
                data.remove(&key);
            }
            let count = data.entries.len();
            guard.dirty = true;
            guard.dirty_gen = guard.dirty_gen.wrapping_add(1);
            count
        };
        self.known_count.store(count, Ordering::Relaxed);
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

    /// 内存毫秒级模糊匹配查询（按需唤醒 + 紧凑名称池缓存友好 + 多核并行分片 + Top-K 部分排序）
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

        self.ensure_loaded();
        let state_guard = self.state.read();
        let Some(data) = state_guard.data.as_ref() else {
            return SearchResultSet {
                hits: Vec::new(),
                total_matched: 0,
                elapsed_ms: started.elapsed().as_secs_f32() * 1000.0,
            };
        };

        let total_entries = data.entries.len();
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
                data,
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
                            data,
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
                .then_with(|| data.entries[b.1].is_dir().cmp(&data.entries[a.1].is_dir()))
                .then_with(|| {
                    data.entries[a.1]
                        .name_len()
                        .cmp(&data.entries[b.1].name_len())
                })
        };

        if scored.len() > limit {
            scored.select_nth_unstable_by(limit, cmp);
            scored.truncate(limit);
        }
        scored.sort_unstable_by(cmp);

        let mut path_buf = Vec::with_capacity(256);
        let hits = scored
            .into_iter()
            .map(|(score, idx)| SearchHit {
                entry: data.to_file_entry(idx, &mut path_buf),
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
    let mut cached_parent_id = NO_DIR;
    let mut parent_buf = Vec::with_capacity(if match_full_path { 256 } else { 0 });
    let mut full_path_buf = Vec::with_capacity(if match_full_path { 320 } else { 0 });
    let trim_cap = limit.saturating_mul(4).max(256);
    let mut scored: Vec<(u32, usize)> = Vec::with_capacity(limit.min(512));
    let mut total_matched = 0usize;

    let cmp = |a: &(u32, usize), b: &(u32, usize)| {
        b.0.cmp(&a.0)
            .then_with(|| data.entries[b.1].is_dir().cmp(&data.entries[a.1].is_dir()))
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
        if !query.matches_filters(entry.is_dir(), data.ext_str(entry), data.entry_size(i)) {
            continue;
        }

        if let Some(pat) = pattern {
            let final_score = if match_full_path {
                if entry.parent_id != cached_parent_id {
                    cached_parent_id = entry.parent_id;
                    data.write_dir_path(cached_parent_id, &mut parent_buf);
                }
                full_path_buf.clear();
                full_path_buf.extend_from_slice(&parent_buf);
                if !full_path_buf.is_empty() && !full_path_buf.ends_with(b"/") {
                    full_path_buf.push(b'/');
                }
                full_path_buf.extend_from_slice(data.name_bytes(entry));
                std::str::from_utf8(&full_path_buf)
                    .ok()
                    .and_then(|path_str| {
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
    let mut data = IndexData::with_capacity(16_384, 2_048, 256 * 1024);
    let mut interner = NameInterner::with_capacity(8_192);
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
            data.upsert(&path, is_dir, size, modified, Some(&mut interner));
        }
    }
    drop(interner);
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

#[derive(Debug, Clone, Copy)]
struct SnapshotHeader {
    entry_count: u64,
    dir_count: u32,
    name_arena_len: u32,
}

fn read_snapshot_header_from<R: Read>(r: &mut R) -> Result<SnapshotHeader> {
    let mut header = [0u8; SNAPSHOT_HEADER_BYTES];
    r.read_exact(&mut header)?;
    if &header[0..4] != SNAPSHOT_MAGIC {
        anyhow::bail!("快照版本不匹配");
    }
    let entry_count = u64::from_le_bytes(header[4..12].try_into().unwrap());
    let dir_count = u32::from_le_bytes(header[12..16].try_into().unwrap());
    let name_arena_len = u32::from_le_bytes(header[16..20].try_into().unwrap());
    if entry_count > MAX_SNAPSHOT_ENTRIES
        || dir_count > MAX_SNAPSHOT_DIRS
        || name_arena_len > MAX_SNAPSHOT_NAME_ARENA
    {
        anyhow::bail!("快照头参数越界");
    }
    Ok(SnapshotHeader {
        entry_count,
        dir_count,
        name_arena_len,
    })
}

/// 仅读 20B 未压缩文件头，零解压零堆分配，用于冷启动瞬间就绪
fn read_snapshot_header(path: &Path) -> Result<SnapshotHeader> {
    let mut file = File::open(path)?;
    read_snapshot_header_from(&mut file)
}

fn read_u32_le<R: Read>(r: &mut R) -> Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn read_u16_le<R: Read>(r: &mut R) -> Result<u16> {
    let mut b = [0u8; 2];
    r.read_exact(&mut b)?;
    Ok(u16::from_le_bytes(b))
}

fn read_u64_le<R: Read>(r: &mut R) -> Result<u64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

static SNAPSHOT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// 流式列式写入 RVL3 压缩快照：20B 未压缩头 + fast deflate 流，磁盘占用缩减 95%
fn save_snapshot_data(path: &Path, data: &IndexData) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let dir_count =
        u32::try_from(data.dirs.len()).map_err(|_| anyhow::anyhow!("目录数量超出 RVL3 上限"))?;
    let name_arena_len = u32::try_from(data.name_arena.len())
        .map_err(|_| anyhow::anyhow!("名称池体积超出 RVL3 上限"))?;

    let seq = SNAPSHOT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("bin.{}.{seq}.tmp", std::process::id()));
    let file = File::create(&tmp)?;
    let mut raw_w = BufWriter::with_capacity(64 * 1024, file);
    raw_w.write_all(SNAPSHOT_MAGIC)?;
    raw_w.write_all(&(data.entries.len() as u64).to_le_bytes())?;
    raw_w.write_all(&dir_count.to_le_bytes())?;
    raw_w.write_all(&name_arena_len.to_le_bytes())?;

    let mut w =
        BufWriter::with_capacity(64 * 1024, DeflateEncoder::new(raw_w, Compression::fast()));
    w.write_all(&data.name_arena)?;

    for d in &data.dirs {
        w.write_all(&d.parent.to_le_bytes())?;
    }
    for d in &data.dirs {
        w.write_all(&d.name_start.to_le_bytes())?;
    }
    for d in &data.dirs {
        w.write_all(&d.name_len.to_le_bytes())?;
    }

    for e in &data.entries {
        w.write_all(&e.parent_id.to_le_bytes())?;
    }
    for e in &data.entries {
        w.write_all(&e.name_start.to_le_bytes())?;
    }
    for e in &data.entries {
        w.write_all(&e.size_or_ovf.to_le_bytes())?;
    }
    for &mtime in &data.modified_secs {
        w.write_all(&mtime.to_le_bytes())?;
    }
    for e in &data.entries {
        w.write_all(&e.name_len.to_le_bytes())?;
    }
    for e in &data.entries {
        w.write_all(&[e.ext_rel])?;
    }
    for e in &data.entries {
        w.write_all(&[e.flags])?;
    }

    let large_count =
        u32::try_from(data.large_sizes.len()).map_err(|_| anyhow::anyhow!("超大文件数量溢出"))?;
    w.write_all(&large_count.to_le_bytes())?;
    for (&idx, &size) in &data.large_sizes {
        w.write_all(&idx.to_le_bytes())?;
        w.write_all(&size.to_le_bytes())?;
    }

    let encoder = w
        .into_inner()
        .map_err(|e| anyhow::anyhow!("刷新压缩缓冲失败: {}", e.error()))?;
    let mut raw_w = encoder.finish()?;
    raw_w.flush()?;
    drop(raw_w);
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// 流式加载 RVL3 压缩快照：无需名称去重表，增量 FNV-1a 在 ~4ms 内重建目录哈希
fn load_snapshot_data(path: &Path) -> Result<IndexData> {
    let file = File::open(path)?;
    let mut raw_r = BufReader::with_capacity(64 * 1024, file);
    let header = read_snapshot_header_from(&mut raw_r)?;

    let mut r = BufReader::with_capacity(64 * 1024, DeflateDecoder::new(raw_r));
    let name_len = header.name_arena_len as usize;
    let dir_count = header.dir_count as usize;
    let entry_count = header.entry_count as usize;

    let mut name_arena = Vec::with_capacity(name_len.saturating_add(NAME_ARENA_HEADROOM_BYTES));
    name_arena.resize(name_len, 0);
    r.read_exact(&mut name_arena)?;

    let mut dir_parents = Vec::with_capacity(dir_count);
    for _ in 0..dir_count {
        dir_parents.push(read_u32_le(&mut r)?);
    }
    let mut dir_name_starts = Vec::with_capacity(dir_count);
    for _ in 0..dir_count {
        dir_name_starts.push(read_u32_le(&mut r)?);
    }
    let mut dir_name_lens = Vec::with_capacity(dir_count);
    for _ in 0..dir_count {
        dir_name_lens.push(read_u16_le(&mut r)?);
    }

    let mut dirs: Vec<DirNode> = Vec::with_capacity(dir_count.saturating_add(DIRS_HEADROOM));
    let mut dir_hash_to_id = HashMap::with_capacity(dir_count.saturating_add(DIRS_HEADROOM));
    let mut dir_hash_collisions = Vec::new();
    let mut dir_hashes = Vec::with_capacity(dir_count);

    for i in 0..dir_count {
        let parent = dir_parents[i];
        let name_start = dir_name_starts[i];
        let seg_len = dir_name_lens[i];
        // 严格拓扑校验（parent < i），O(1) 杜绝目录环
        if parent != NO_DIR && parent as usize >= i {
            anyhow::bail!("快照目录拓扑非法");
        }
        let end = (name_start as u64)
            .checked_add(seg_len as u64)
            .ok_or_else(|| anyhow::anyhow!("快照目录名称偏移溢出"))?;
        if end > name_len as u64 {
            anyhow::bail!("快照目录名称越界");
        }
        let seg = &name_arena[name_start as usize..end as usize];
        let h = if parent == NO_DIR {
            fnv1a_64(seg)
        } else {
            let pnode = &dirs[parent as usize];
            let p_is_root_slash = pnode.parent == NO_DIR
                && &name_arena[pnode.name_start as usize
                    ..pnode.name_start as usize + pnode.name_len as usize]
                    == b"/";
            let ph = dir_hashes[parent as usize];
            if p_is_root_slash {
                fnv1a_continue(ph, seg)
            } else {
                fnv1a_continue(fnv1a_continue(ph, b"/"), seg)
            }
        };
        dirs.push(DirNode {
            parent,
            name_start,
            first_child: NO_ENTRY,
            name_len: seg_len,
            _pad: 0,
        });
        dir_hashes.push(h);
        if let std::collections::hash_map::Entry::Vacant(slot) = dir_hash_to_id.entry(h) {
            slot.insert(i as u32);
        } else {
            dir_hash_collisions.push((h, i as u32));
        }
    }
    drop(dir_parents);
    drop(dir_name_starts);
    drop(dir_name_lens);
    drop(dir_hashes);

    let mut entries = Vec::with_capacity(entry_count.saturating_add(ENTRIES_HEADROOM));
    let mut next_sibling = Vec::with_capacity(entry_count.saturating_add(ENTRIES_HEADROOM));
    let mut modified_secs = Vec::with_capacity(entry_count.saturating_add(ENTRIES_HEADROOM));

    for _ in 0..entry_count {
        let parent_id = read_u32_le(&mut r)?;
        if parent_id != NO_DIR && parent_id as usize >= dir_count {
            anyhow::bail!("快照条目父目录越界");
        }
        entries.push(CompactEntry {
            parent_id,
            name_start: 0,
            size_or_ovf: 0,
            name_len: 0,
            ext_rel: NO_EXT,
            flags: 0,
        });
    }
    for e in &mut entries {
        e.name_start = read_u32_le(&mut r)?;
    }
    for e in &mut entries {
        e.size_or_ovf = read_u32_le(&mut r)?;
    }
    for _ in 0..entry_count {
        modified_secs.push(read_u32_le(&mut r)?);
    }
    for e in &mut entries {
        e.name_len = read_u16_le(&mut r)?;
        let end = (e.name_start as u64)
            .checked_add(e.name_len as u64)
            .ok_or_else(|| anyhow::anyhow!("快照条目名称偏移溢出"))?;
        if end > name_len as u64 {
            anyhow::bail!("快照条目名称越界");
        }
    }
    let mut byte_col = vec![0u8; entry_count];
    r.read_exact(&mut byte_col)?;
    for (e, &ext_rel) in entries.iter_mut().zip(&byte_col) {
        if ext_rel != NO_EXT && ext_rel as u16 > e.name_len {
            anyhow::bail!("快照扩展名偏移越界");
        }
        e.ext_rel = ext_rel;
    }
    r.read_exact(&mut byte_col)?;
    for (e, &flags) in entries.iter_mut().zip(&byte_col) {
        e.flags = flags;
    }
    drop(byte_col);

    // 反向链接构建目录子链表（单次线性遍历）
    for (idx, e) in entries.iter().enumerate() {
        if e.parent_id != NO_DIR {
            let prev = dirs[e.parent_id as usize].first_child;
            dirs[e.parent_id as usize].first_child = idx as u32;
            next_sibling.push(prev);
        } else {
            next_sibling.push(NO_ENTRY);
        }
    }

    let large_count = read_u32_le(&mut r)? as usize;
    if large_count > entry_count {
        anyhow::bail!("快照超大文件表越界");
    }
    let mut large_sizes = HashMap::with_capacity(large_count);
    for _ in 0..large_count {
        let idx = read_u32_le(&mut r)?;
        let size = read_u64_le(&mut r)?;
        if idx as usize >= entry_count {
            anyhow::bail!("快照超大文件索引越界");
        }
        large_sizes.insert(idx, size);
    }

    Ok(IndexData {
        name_arena,
        dirs,
        dir_hash_to_id,
        dir_hash_collisions,
        entries,
        next_sibling,
        modified_secs,
        large_sizes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    impl GlobalIndex {
        fn is_loaded(&self) -> bool {
            self.state.read().data.is_some()
        }

        fn replace_data_for_test(&self, data: IndexData) {
            let count = data.entries.len();
            let mut guard = self.state.write();
            guard.data = Some(data);
            guard.dirty = false;
            guard.pending_ops.clear();
            self.known_count.store(count, Ordering::Relaxed);
        }
    }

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
        assert!(res.hits[0].entry.modified.is_some());

        // RVL3 快照持久化可正确恢复且文件头校验通过
        let hdr = read_snapshot_header(&cache_file).unwrap();
        assert_eq!(hdr.entry_count as usize, index.entry_count());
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
    fn rvl3_roundtrip_preserves_large_sizes_and_exact_paths() {
        let dir = tempdir().unwrap();
        let cache_file = dir.path().join("rvl3_large.bin");
        let mut data = IndexData::with_capacity(8, 8, 512);
        let mut interner = NameInterner::default();
        let huge_size = 500u64 * 1024 * 1024 * 1024; // 500 GiB (> u32::MAX)
        data.upsert_raw_with_interner(
            b"/Applications/Reveal.app",
            true,
            0,
            1_700_000_000,
            Some(&mut interner),
        );
        data.upsert_raw_with_interner(
            b"/Users/demo/archive.tar",
            false,
            huge_size,
            1_710_000_000,
            Some(&mut interner),
        );
        data.upsert_raw_with_interner(
            b"/Users/demo/sub/archive.tar",
            false,
            4096,
            1_710_000_123,
            Some(&mut interner),
        );
        drop(interner);

        save_snapshot_data(&cache_file, &data).unwrap();
        let loaded = load_snapshot_data(&cache_file).unwrap();
        assert_eq!(loaded.entries.len(), 3);
        let idx = loaded.find_idx(b"/Users/demo/archive.tar").unwrap();
        assert_eq!(loaded.entry_size(idx), huge_size);
        assert_eq!(loaded.modified_secs[idx], 1_710_000_000);

        // 删除第一条触发 swap_remove，确保超大文件映射正确跟随迁移
        let mut loaded = loaded;
        loaded.remove_bytes(b"/Applications/Reveal.app");
        let idx_after = loaded.find_idx(b"/Users/demo/archive.tar").unwrap();
        assert_eq!(loaded.entry_size(idx_after), huge_size);

        // 完整路径重建精确无误
        let mut buf = Vec::new();
        let entry = loaded.to_file_entry(idx_after, &mut buf);
        assert_eq!(entry.path, PathBuf::from("/Users/demo/archive.tar"));
        assert_eq!(entry.size, huge_size);
    }

    #[test]
    fn lazy_boot_pending_replay_idle_eviction_and_legacy_magic_rebuild() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("workspace");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("alpha.rs"), "fn a() {}").unwrap();

        let cache_file = dir.path().join("cache/index.bin");
        let idx1 = GlobalIndex::new(vec![root.clone()], Vec::new(), cache_file.clone());
        assert!(idx1.rebuild_blocking());

        // 1) 新实例冷启动只读头、不加载正文
        let idx2 = GlobalIndex::new(vec![root.clone()], Vec::new(), cache_file.clone());
        idx2.start();
        for _ in 0..50 {
            if matches!(idx2.status(), IndexStatus::Ready { .. }) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !idx2.is_loaded(),
            "冷启动命中新鲜 RVL3 快照后应保持未加载状态（0 MiB 待机）"
        );
        assert_eq!(idx2.entry_count(), 1);

        // 2) 未加载期间新增文件仅入 pending 队列，不唤醒索引；搜索唤醒时自动回放合并
        let beta = root.join("beta_pending.rs");
        std::fs::write(&beta, "fn b() {}").unwrap();
        idx2.upsert_path(&beta);
        assert!(!idx2.is_loaded(), "待机期 upsert 不应唤醒整份索引");

        let cancel = AtomicBool::new(false);
        let res = idx2.search(&SearchQuery::parse("beta_pending"), 10, &cancel);
        assert!(idx2.is_loaded());
        assert_eq!(res.hits.len(), 1);

        // 3) 退出前主动 flush_if_dirty 应持久化热态脏变动但不卸载内存，再次调用返回 false
        assert!(idx2.flush_if_dirty());
        assert!(!idx2.flush_if_dirty());
        assert!(idx2.is_loaded());
        let after_flush = load_snapshot_data(&cache_file).unwrap();
        assert_eq!(after_flush.entries.len(), 2);

        // 4) 闲置回收前若存在新脏变动应自动持久化 RVL3 并释放堆内存
        let gamma = root.join("gamma_evict.rs");
        std::fs::write(&gamma, "fn g() {}").unwrap();
        idx2.upsert_path(&gamma);
        assert!(idx2.evict_if_idle(Duration::ZERO));
        assert!(!idx2.is_loaded());
        assert!(
            !idx2.flush_if_dirty(),
            "未加载状态下 flush 应零开销直接跳过"
        );
        let reloaded = load_snapshot_data(&cache_file).unwrap();
        assert_eq!(reloaded.entries.len(), 3);

        // 5) 遇到旧版 RVL2 魔数文件时自动触发重建覆盖为 RVL3
        std::fs::write(&cache_file, b"RVL2_legacy_payload_0000").unwrap();
        let idx3 = GlobalIndex::new(vec![root], Vec::new(), cache_file.clone());
        idx3.start();
        for _ in 0..100 {
            if matches!(idx3.status(), IndexStatus::Ready { .. })
                && read_snapshot_header(&cache_file).is_ok()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(read_snapshot_header(&cache_file).is_ok());
        assert!(
            !idx3.is_loaded(),
            "后台自动重建落盘后若仍闲置应直接释放内存"
        );
        assert_eq!(idx3.entry_count(), 3);
    }

    #[test]
    fn search_performance_over_10k_entries() {
        let dir = tempdir().unwrap();
        let cache_file = dir.path().join("perf.bin");
        let index = GlobalIndex::new(Vec::new(), Vec::new(), cache_file);
        let mut data = IndexData::with_capacity(10_001, 512, 256 * 1024);
        let mut interner = NameInterner::with_capacity(10_001);
        for i in 0..10_000 {
            let p = PathBuf::from(format!("/Users/demo/project_{}/src/module_{i}.rs", i % 50));
            data.upsert(&p, false, 1024, None, Some(&mut interner));
        }
        data.upsert(
            Path::new("/Users/demo/reveal/src/browser_tab_manager.rs"),
            false,
            4096,
            None,
            Some(&mut interner),
        );
        drop(interner);
        index.replace_data_for_test(data);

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

        // 启动前额外写入一个文件；若冷启动复用新鲜快照，应直接读头就绪并跳过全盘重扫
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
        assert!(!idx2.is_loaded());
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
        let mut data = IndexData::with_capacity(count, count / 10 + 16, count * 20);
        let mut interner = NameInterner::with_capacity(count / 2 + 16);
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
            data.upsert_raw_with_interner(
                p.as_bytes(),
                is_dir,
                size,
                1_700_000_000,
                Some(&mut interner),
            );
        }
        if count > 0 {
            data.upsert_raw_with_interner(
                b"/Users/bench/Projects/reveal/src/ui/browser_tab_manager.rs",
                false,
                24_576,
                1_700_000_000,
                Some(&mut interner),
            );
        }
        drop(interner);
        data.shrink_to_fit();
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

        println!("=== GLOBAL INDEX BENCHMARK (RVL3 TREE + DEFLATE + LAZY) ===");
        for &n in &[10_000usize, 100_000, 500_000, 1_000_000] {
            let dir = tempdir().unwrap();
            let cache_file = dir.path().join("bench_index.bin");
            let raw = build_synthetic_data(n);

            let t_save = Instant::now();
            save_snapshot_data(&cache_file, &raw).unwrap();
            let save_ms = t_save.elapsed().as_secs_f64() * 1000.0;
            let file_mb = std::fs::metadata(&cache_file).unwrap().len() as f64 / (1024.0 * 1024.0);
            drop(raw);

            let mem_before = current_phys_footprint_mb();
            let t_load = Instant::now();
            let loaded = load_snapshot_data(&cache_file).unwrap();
            let index = GlobalIndex::new(Vec::new(), Vec::new(), cache_file.clone());
            index.replace_data_for_test(loaded);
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
