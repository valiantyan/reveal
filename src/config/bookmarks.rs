use super::io::{
    atomic_write_json, bookmarks_path, default_true, load_json_with_backup, now_iso8601,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

fn default_bookmark_version() -> u32 {
    1
}

fn default_bookmark_group() -> String {
    "默认分组".to_string()
}

fn default_bookmark_next_id() -> u64 {
    1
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

    /// 按分组与关键词（标题/路径/分组大小写不敏感子串）筛选书签
    pub fn filter_items(&self, group: Option<&str>, query: &str) -> Vec<&BookmarkEntry> {
        let q = query.trim().to_lowercase();
        self.items
            .iter()
            .filter(|b| {
                if let Some(g) = group
                    && b.group != g
                {
                    return false;
                }
                if !q.is_empty() {
                    let t = b.title.to_lowercase();
                    let p = b.path.to_string_lossy().to_lowercase();
                    let g = b.group.to_lowercase();
                    return t.contains(&q) || p.contains(&q) || g.contains(&q);
                }
                true
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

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

    #[test]
    fn bookmark_store_filter_items_matches_group_title_path_and_case() {
        let mut store = BookmarkStore {
            version: 1,
            next_id: 1,
            items: Vec::new(),
        };
        store.add(
            "Reveal Repo".into(),
            PathBuf::from("/Users/dev/reveal"),
            "工作".into(),
            true,
        );
        store.add(
            "下载目录".into(),
            PathBuf::from("/Users/dev/Downloads"),
            "常用".into(),
            true,
        );
        store.add(
            "Rust Docs".into(),
            PathBuf::from("/Users/dev/docs/rust"),
            "工作".into(),
            false,
        );

        assert_eq!(store.filter_items(None, "").len(), 3);
        assert_eq!(store.filter_items(Some("工作"), "").len(), 2);
        let by_path = store.filter_items(None, "downloads");
        assert_eq!(by_path.len(), 1);
        assert_eq!(by_path[0].title, "下载目录");
        let combined = store.filter_items(Some("工作"), "RUST");
        assert_eq!(combined.len(), 1);
        assert_eq!(combined[0].title, "Rust Docs");
    }
}
