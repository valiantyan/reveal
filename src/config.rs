use crate::model::{PinnedSearch, TabKind, TabState, ViewMode};
use anyhow::Result;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

fn default_true() -> bool {
    true
}

fn default_session_version() -> u32 {
    2
}

fn default_bookmark_version() -> u32 {
    1
}

fn default_bookmark_group() -> String {
    "默认分组".to_string()
}

fn now_iso8601() -> String {
    Utc::now().to_rfc3339()
}

/// 统一解析用户输入的路径：支持首尾引号、终端反斜杠转义、`~` 家目录展开与多余尾斜杠归一化
pub fn parse_user_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return PathBuf::new();
    }

    let cleaned = if (trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2)
        || (trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
    {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        let mut out = String::with_capacity(trimmed.len());
        let mut chars = trimmed.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\\'
                && let Some(&next) = chars.peek()
                && matches!(next, ' ' | '\'' | '"' | '\\')
            {
                out.push(next);
                chars.next();
            } else {
                out.push(c);
            }
        }
        out
    };

    let expanded = if let Some(rest) = cleaned.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        home.join(rest)
    } else if cleaned == "~"
        && let Some(home) = dirs::home_dir()
    {
        home
    } else {
        PathBuf::from(cleaned)
    };

    let s = expanded.to_string_lossy();
    if s.len() > 1 && s.ends_with('/') {
        let stripped = s.trim_end_matches('/');
        if stripped.is_empty() {
            PathBuf::from("/")
        } else {
            PathBuf::from(stripped)
        }
    } else {
        expanded
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub index_roots: Vec<PathBuf>,
    pub excluded_dirs: Vec<String>,
    pub theme: ThemeMode,
    pub show_hidden: bool,
    pub default_view: ViewMode,
    pub sidebar_visible: bool,
    #[serde(default = "default_true")]
    pub bookmark_bar_visible: bool,
    pub favorites: Vec<PathBuf>,
}

impl Default for AppConfig {
    fn default() -> Self {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        let mut index_roots = vec![home.clone()];
        let apps = PathBuf::from("/Applications");
        if apps.exists() {
            index_roots.push(apps.clone());
        }

        let mut favorites = Vec::new();
        for sub in ["Desktop", "Downloads", "Documents"] {
            let p = home.join(sub);
            if p.exists() {
                favorites.push(p);
            }
        }
        favorites.push(home);
        if apps.exists() {
            favorites.push(apps);
        }

        Self {
            index_roots,
            excluded_dirs: vec![
                "Library/Caches".into(),
                "Library/Developer/CoreSimulator".into(),
                "Library/Android".into(),
                "Library/pnpm".into(),
                ".Trash".into(),
                "node_modules".into(),
                "target".into(),
                ".git/objects".into(),
                ".cargo/registry".into(),
                ".rustup".into(),
                ".gradle".into(),
                ".konan".into(),
                ".npm".into(),
                "go/pkg/mod".into(),
                ".cache".into(),
                "DerivedData".into(),
            ],
            theme: ThemeMode::System,
            show_hidden: false,
            default_view: ViewMode::List,
            sidebar_visible: true,
            bookmark_bar_visible: true,
            favorites,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedTab {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<TabKind>,
    #[serde(default)]
    pub view_mode: ViewMode,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowSession {
    pub tabs: Vec<PersistedTab>,
    #[serde(default)]
    pub active_index: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionState {
    #[serde(default = "default_session_version")]
    pub version: u32,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub windows: Vec<WindowSession>,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            version: default_session_version(),
            updated_at: String::new(),
            windows: Vec::new(),
        }
    }
}

impl WindowSession {
    pub fn from_tabs(tabs: &[TabState], active_index: usize) -> Self {
        let ts = now_iso8601();
        Self {
            tabs: tabs
                .iter()
                .map(|t| {
                    let (path, kind) = match &t.kind {
                        TabKind::Directory(p) => (Some(p.display().to_string()), None),
                        TabKind::Bookmarks => (Some("reveal://bookmarks".to_string()), None),
                        TabKind::Sessions => (Some("reveal://sessions".to_string()), None),
                        TabKind::Search(s) => (
                            Some(s.base_dir.display().to_string()),
                            Some(TabKind::Search(s.clone())),
                        ),
                    };
                    PersistedTab {
                        id: t.id,
                        title: t.title(),
                        path,
                        pinned: t.pinned,
                        kind,
                        view_mode: t.view_mode,
                        updated_at: ts.clone(),
                    }
                })
                .collect(),
            active_index,
        }
    }

    pub fn into_tab_states(self) -> Vec<TabState> {
        let fallback_dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        self.tabs
            .into_iter()
            .enumerate()
            .filter_map(|(i, pt)| {
                let id = (i + 1) as u64;
                let mut tab = match (pt.path.as_deref().map(str::trim), pt.kind) {
                    (Some("reveal://bookmarks"), _) => {
                        TabState::new_bookmarks(id, fallback_dir.clone(), pt.view_mode)
                    }
                    (Some("reveal://sessions"), _) => {
                        TabState::new_sessions(id, fallback_dir.clone(), pt.view_mode)
                    }
                    (Some(raw), Some(TabKind::Search(search)))
                        if parse_user_path(raw) == search.base_dir
                            && search.base_dir.is_absolute() =>
                    {
                        TabState::new_search(id, search, pt.view_mode)
                    }
                    (Some(raw), _) => {
                        let parsed = parse_user_path(raw);
                        if parsed.is_absolute() {
                            TabState::new_directory(id, parsed, pt.view_mode)
                        } else {
                            return None;
                        }
                    }
                    // 兼容旧版 session.json（仅包含 kind 字段）
                    (_, Some(TabKind::Directory(path))) if path.is_absolute() => {
                        TabState::new_directory(id, path, pt.view_mode)
                    }
                    (
                        _,
                        Some(TabKind::Search(PinnedSearch {
                            query,
                            scope,
                            base_dir,
                        })),
                    ) => TabState::new_search(
                        id,
                        PinnedSearch {
                            query,
                            scope,
                            base_dir,
                        },
                        pt.view_mode,
                    ),
                    (_, Some(TabKind::Bookmarks)) => {
                        TabState::new_bookmarks(id, fallback_dir.clone(), pt.view_mode)
                    }
                    (_, Some(TabKind::Sessions)) => {
                        TabState::new_sessions(id, fallback_dir.clone(), pt.view_mode)
                    }
                    _ => return None,
                };
                tab.pinned = pt.pinned;
                Some(tab)
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookmarkEntry {
    #[serde(default)]
    pub id: u64,
    pub title: String,
    pub path: PathBuf,
    #[serde(default = "default_bookmark_group")]
    pub group: String,
    #[serde(default = "default_true")]
    pub show_in_bar: bool,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookmarkStore {
    #[serde(default = "default_bookmark_version")]
    pub version: u32,
    #[serde(default = "default_bookmark_next_id")]
    pub next_id: u64,
    #[serde(default)]
    pub items: Vec<BookmarkEntry>,
}

fn default_bookmark_next_id() -> u64 {
    1
}

impl Default for BookmarkStore {
    fn default() -> Self {
        let mut store = Self {
            version: default_bookmark_version(),
            next_id: 1,
            items: Vec::new(),
        };
        if let Some(home) = dirs::home_dir() {
            for (title, sub) in [
                ("桌面", "Desktop"),
                ("下载", "Downloads"),
                ("文稿", "Documents"),
            ] {
                let p = home.join(sub);
                if p.exists() {
                    store.add(title.into(), p, "常用目录".into(), true);
                }
            }
        }
        store
    }
}

impl BookmarkStore {
    pub fn load() -> Self {
        Self::load_from(&bookmarks_path())
    }

    pub fn load_from(path: &Path) -> Self {
        let mut store: Self = load_json_with_backup(path).unwrap_or_default();
        store.normalize_next_id();
        store
    }

    /// 严格解析主文件（用于手动“从磁盘重载”，绝不静默回退到旧 .bak 覆盖用户手改内容）
    pub fn load_strict() -> Result<Self> {
        Self::load_strict_from(&bookmarks_path())
    }

    pub fn load_strict_from(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)?;
        let mut store: Self = serde_json::from_str(&text)?;
        store.normalize_next_id();
        Ok(store)
    }

    fn normalize_next_id(&mut self) {
        let mut max_id = self.items.iter().map(|b| b.id).max().unwrap_or(0);
        let mut seen = std::collections::HashSet::with_capacity(self.items.len());
        for item in &mut self.items {
            if item.id == 0 || !seen.insert(item.id) {
                max_id += 1;
                item.id = max_id;
                seen.insert(item.id);
            }
        }
        if self.next_id <= max_id {
            self.next_id = max_id + 1;
        }
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&bookmarks_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        atomic_write_json(path, self)
    }

    pub fn find_by_path(&self, path: &Path) -> Option<&BookmarkEntry> {
        self.items.iter().find(|b| b.path == path)
    }

    pub fn add(
        &mut self,
        title: String,
        path: PathBuf,
        group: String,
        show_in_bar: bool,
    ) -> BookmarkEntry {
        let group = if group.trim().is_empty() {
            default_bookmark_group()
        } else {
            group.trim().to_string()
        };
        let title = if title.trim().is_empty() {
            crate::model::entry::display_dir_title(&path)
        } else {
            title.trim().to_string()
        };
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        let entry = BookmarkEntry {
            id,
            title,
            path,
            group,
            show_in_bar,
            created_at: now_iso8601(),
        };
        self.items.push(entry.clone());
        entry
    }

    /// 切换指定路径的收藏状态；返回 true 表示已新增收藏，false 表示已取消收藏
    pub fn toggle_path(&mut self, path: PathBuf) -> bool {
        if let Some(pos) = self.items.iter().position(|b| b.path == path) {
            self.items.remove(pos);
            false
        } else {
            let title = crate::model::entry::display_dir_title(&path);
            self.add(title, path, default_bookmark_group(), true);
            true
        }
    }

    pub fn update(
        &mut self,
        id: u64,
        title: String,
        path: PathBuf,
        group: String,
        show_in_bar: bool,
    ) -> bool {
        let Some(item) = self.items.iter_mut().find(|b| b.id == id) else {
            return false;
        };
        item.title = if title.trim().is_empty() {
            crate::model::entry::display_dir_title(&path)
        } else {
            title.trim().to_string()
        };
        item.path = path;
        item.group = if group.trim().is_empty() {
            default_bookmark_group()
        } else {
            group.trim().to_string()
        };
        item.show_in_bar = show_in_bar;
        true
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.items.len();
        self.items.retain(|b| b.id != id);
        self.items.len() != before
    }

    pub fn swap_by_id(&mut self, a: u64, b: u64) -> bool {
        if a == b {
            return false;
        }
        let Some(idx_a) = self.items.iter().position(|item| item.id == a) else {
            return false;
        };
        let Some(idx_b) = self.items.iter().position(|item| item.id == b) else {
            return false;
        };
        self.items.swap(idx_a, idx_b);
        true
    }

    pub fn groups(&self) -> Vec<String> {
        let mut out = Vec::new();
        for item in &self.items {
            if !out.contains(&item.group) {
                out.push(item.group.clone());
            }
        }
        out
    }
}

pub fn app_support_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("Reveal")
}

pub fn app_cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("Reveal")
}

pub fn config_path() -> PathBuf {
    app_support_dir().join("config.json")
}

pub fn session_path() -> PathBuf {
    app_support_dir().join("session.json")
}

pub fn bookmarks_path() -> PathBuf {
    app_support_dir().join("bookmarks.json")
}

pub fn index_cache_path() -> PathBuf {
    app_cache_dir().join("index.bin")
}

fn backup_path_for(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| std::ffi::OsString::from("data.json"));
    name.push(".bak");
    path.with_file_name(name)
}

fn load_json_with_backup<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    if let Ok(text) = fs::read_to_string(path)
        && let Ok(parsed) = serde_json::from_str::<T>(&text)
    {
        return Some(parsed);
    }
    let bak = backup_path_for(path);
    if let Ok(text) = fs::read_to_string(&bak)
        && let Ok(parsed) = serde_json::from_str::<T>(&text)
    {
        return Some(parsed);
    }
    None
}

impl AppConfig {
    pub fn load() -> Self {
        Self::load_from(&config_path())
    }

    pub fn load_from(path: &Path) -> Self {
        load_json_with_backup(path).unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&config_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        atomic_write_json(path, self)
    }
}

impl SessionState {
    pub fn load() -> Self {
        Self::load_from(&session_path())
    }

    pub fn load_from(path: &Path) -> Self {
        load_json_with_backup(path).unwrap_or_default()
    }

    /// 严格解析主文件（用于手动“从磁盘重载”，解析失败返回具体行号错误，绝不回退旧 .bak）
    pub fn load_strict() -> Result<Self> {
        Self::load_strict_from(&session_path())
    }

    pub fn load_strict_from(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)?;
        let parsed: Self = serde_json::from_str(&text)?;
        Ok(parsed)
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&session_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        let mut to_save = self.clone();
        to_save.version = default_session_version();
        to_save.updated_at = now_iso8601();
        atomic_write_json(path, &to_save)
    }
}

/// 防断电原子写盘：写入临时文件 -> 单次 fsync 落盘 -> 保留上一版有效 .bak -> 原子替换
fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let data = serde_json::to_vec_pretty(value)?;
    let pid = std::process::id();
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "state.json".into());
    let tmp = path.with_file_name(format!(".{file_name}.tmp.{pid}"));

    {
        let mut f = File::create(&tmp)?;
        f.write_all(&data)?;
        f.sync_all()?;
    }

    // 上一版主文件此前已落盘，直接轻量保存为 .bak，避免主线程重复触发多余硬件刷盘屏障
    if let Ok(prev) = fs::read(path)
        && serde_json::from_slice::<serde_json::Value>(&prev).is_ok()
    {
        let bak = backup_path_for(path);
        let bak_tmp = path.with_file_name(format!(".{file_name}.bak.tmp.{pid}"));
        if fs::write(&bak_tmp, &prev).is_ok() {
            let _ = fs::rename(&bak_tmp, &bak);
        }
    }

    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn parse_user_path_handles_quotes_escapes_tilde_and_trailing_slash() {
        assert_eq!(
            parse_user_path("  '/Users/test/My Folder/'  "),
            PathBuf::from("/Users/test/My Folder")
        );
        assert_eq!(
            parse_user_path(r#""/tmp/hello world""#),
            PathBuf::from("/tmp/hello world")
        );
        assert_eq!(
            parse_user_path(r"/Users/test/My\ Folder/sub/"),
            PathBuf::from("/Users/test/My Folder/sub")
        );
        assert_eq!(parse_user_path("/"), PathBuf::from("/"));
        if let Some(home) = dirs::home_dir() {
            assert_eq!(parse_user_path("~"), home);
            assert_eq!(parse_user_path("~/Desktop/"), home.join("Desktop"));
        }
    }

    #[test]
    fn config_and_session_roundtrip_and_backup_recovery() {
        let dir = tempdir().unwrap();
        let cfg_file = dir.path().join("config.json");
        let cfg = AppConfig {
            show_hidden: true,
            theme: ThemeMode::Dark,
            bookmark_bar_visible: false,
            ..Default::default()
        };
        cfg.save_to(&cfg_file).unwrap();

        let loaded = AppConfig::load_from(&cfg_file);
        assert!(loaded.show_hidden);
        assert_eq!(loaded.theme, ThemeMode::Dark);
        assert!(!loaded.bookmark_bar_visible);

        let ses_file = dir.path().join("session.json");
        let existing_dir = dir.path().to_path_buf();
        let mut t1 = TabState::new_directory(1, existing_dir.clone(), ViewMode::Grid);
        t1.pinned = true;
        let t2 = TabState::new_bookmarks(2, existing_dir.clone(), ViewMode::List);
        let session = SessionState {
            windows: vec![WindowSession::from_tabs(&[t1, t2], 0)],
            ..Default::default()
        };
        session.save_to(&ses_file).unwrap();

        // 二次写入以生成 .bak，再故意破坏主文件验证防断电兜底恢复
        session.save_to(&ses_file).unwrap();
        assert!(backup_path_for(&ses_file).exists());
        fs::write(&ses_file, "{ corrupted json").unwrap();

        let loaded_ses = SessionState::load_from(&ses_file);
        assert_eq!(loaded_ses.windows.len(), 1);
        let restored = loaded_ses.windows[0].clone().into_tab_states();
        assert_eq!(restored.len(), 2);
        assert!(restored[0].pinned);
        assert_eq!(restored[0].view_mode, ViewMode::Grid);
        assert_eq!(restored[0].current_dir(), &existing_dir);
        assert!(restored[1].is_bookmarks_tab());
    }

    #[test]
    fn session_supports_legacy_and_hand_edited_json() {
        let dir = tempdir().unwrap();
        let ses_file = dir.path().join("session.json");

        // 手工精简编写的 JSON（只需 path 与 pinned；相对路径与空引号串会被安全跳过）
        let hand_edited = r#"{
            "windows": [{
                "active_index": 1,
                "tabs": [
                    { "path": "/tmp", "pinned": true },
                    { "path": "relative/path" },
                    { "path": "\"\"" },
                    { "path": "reveal://sessions" }
                ]
            }]
        }"#;
        fs::write(&ses_file, hand_edited).unwrap();
        let loaded = SessionState::load_strict_from(&ses_file).unwrap();
        let tabs = loaded.windows[0].clone().into_tab_states();
        assert_eq!(tabs.len(), 2);
        assert!(tabs[0].pinned);
        assert_eq!(tabs[0].current_dir(), &PathBuf::from("/tmp"));
        assert!(tabs[1].is_sessions_tab());

        // 严格加载遇到语法错误必须返回 Err，绝不静默回退 .bak
        fs::write(&ses_file, "{ invalid").unwrap();
        assert!(SessionState::load_strict_from(&ses_file).is_err());

        // 旧版 v1 session.json（无 path，仅 kind）
        let legacy = r#"{
            "windows": [{
                "active_index": 0,
                "tabs": [
                    { "pinned": false, "kind": { "Directory": "/var" }, "view_mode": "List" }
                ]
            }]
        }"#;
        fs::write(&ses_file, legacy).unwrap();
        let loaded_legacy = SessionState::load_from(&ses_file);
        let legacy_tabs = loaded_legacy.windows[0].clone().into_tab_states();
        assert_eq!(legacy_tabs.len(), 1);
        assert_eq!(legacy_tabs[0].current_dir(), &PathBuf::from("/var"));
    }

    #[test]
    fn bookmark_store_crud_and_persistence() {
        let dir = tempdir().unwrap();
        let bm_file = dir.path().join("bookmarks.json");
        let mut store = BookmarkStore {
            version: 1,
            next_id: 1,
            items: Vec::new(),
        };

        let b1 = store.add("项目A".into(), PathBuf::from("/tmp/a"), "工作".into(), true);
        let b2 = store.add(
            "项目B".into(),
            PathBuf::from("/tmp/b"),
            "归档".into(),
            false,
        );
        assert_eq!(store.groups(), vec!["工作".to_string(), "归档".to_string()]);

        assert!(store.update(
            b1.id,
            "核心项目".into(),
            PathBuf::from("/tmp/core"),
            "核心".into(),
            true
        ));
        assert!(store.swap_by_id(b2.id, b1.id));
        assert_eq!(store.items[0].id, b2.id);

        assert!(!store.toggle_path(PathBuf::from("/tmp/core")));
        assert!(store.find_by_path(Path::new("/tmp/core")).is_none());
        assert!(store.toggle_path(PathBuf::from("/tmp/new")));
        assert!(store.remove(b2.id));

        store.save_to(&bm_file).unwrap();
        let reloaded = BookmarkStore::load_from(&bm_file);
        assert_eq!(reloaded.items.len(), 1);
        assert_eq!(reloaded.items[0].path, PathBuf::from("/tmp/new"));

        // 手改 JSON 存在重复/0/缺省 id 时自动重编号为唯一 id，避免误删多条或排序失效
        let dup_json = r#"{
            "version": 1,
            "items": [
                { "id": 2, "title": "A", "path": "/tmp/a" },
                { "id": 2, "title": "B", "path": "/tmp/b" },
                { "id": 0, "title": "C", "path": "/tmp/c" },
                { "title": "D", "path": "/tmp/d" }
            ]
        }"#;
        fs::write(&bm_file, dup_json).unwrap();
        let mut deduped = BookmarkStore::load_strict_from(&bm_file).unwrap();
        let ids: std::collections::HashSet<u64> = deduped.items.iter().map(|b| b.id).collect();
        assert_eq!(ids.len(), 4);
        assert!(!ids.contains(&0));
        let first_id = deduped.items[0].id;
        let second_id = deduped.items[1].id;
        assert!(deduped.swap_by_id(first_id, second_id));
        assert!(deduped.remove(first_id));
        assert_eq!(deduped.items.len(), 3);
    }
}
