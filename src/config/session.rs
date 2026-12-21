use super::io::{atomic_write_json, load_json_with_backup, now_iso8601, session_path};
use super::path::parse_user_path;
use crate::model::{PinnedSearch, TabKind, TabState, ViewMode};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

fn default_session_version() -> u32 {
    2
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
    pub pinned_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<TabKind>,
    #[serde(default)]
    pub view_mode: ViewMode,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersistedWindowMode {
    #[default]
    Windowed,
    Maximized,
    Fullscreen,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PersistedWindowBounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub mode: PersistedWindowMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_uuid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowSession {
    pub tabs: Vec<PersistedTab>,
    #[serde(default)]
    pub active_index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<PersistedWindowBounds>,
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
                        pinned_root: t.pinned_root().map(|p| p.display().to_string()),
                        kind,
                        view_mode: t.view_mode,
                        updated_at: ts.clone(),
                    }
                })
                .collect(),
            active_index,
            bounds: None,
        }
    }

    pub fn with_bounds(mut self, bounds: Option<PersistedWindowBounds>) -> Self {
        self.bounds = bounds;
        self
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
                let saved_root = pt.pinned_root.as_deref().map(parse_user_path);
                tab.restore_pinned(pt.pinned, saved_root);
                Some(tab)
            })
            .collect()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::io::backup_path_for;
    use tempfile::tempdir;

    #[test]
    fn session_roundtrip_and_backup_recovery() {
        let dir = tempdir().unwrap();
        let ses_file = dir.path().join("session.json");
        let existing_dir = dir.path().to_path_buf();
        let mut t1 = TabState::new_directory(1, existing_dir.clone(), ViewMode::Grid);
        t1.pin_at_current_dir();
        let sub_dir = existing_dir.join("sub");
        assert!(t1.navigate(sub_dir.clone()));
        let t2 = TabState::new_bookmarks(2, existing_dir.clone(), ViewMode::List);
        let saved_bounds = PersistedWindowBounds {
            x: 120.0,
            y: 80.0,
            width: 1440.0,
            height: 900.0,
            mode: PersistedWindowMode::Fullscreen,
            display_uuid: Some("display-uuid-1".to_string()),
        };
        let session = SessionState {
            windows: vec![
                WindowSession::from_tabs(&[t1, t2], 0).with_bounds(Some(saved_bounds.clone())),
            ],
            ..Default::default()
        };
        session.save_to(&ses_file).unwrap();

        // 二次写入以生成 .bak，再故意破坏主文件验证防断电兜底恢复
        session.save_to(&ses_file).unwrap();
        assert!(backup_path_for(&ses_file).exists());
        fs::write(&ses_file, "{ corrupted json").unwrap();

        let loaded_ses = SessionState::load_from(&ses_file);
        assert_eq!(loaded_ses.windows.len(), 1);
        assert_eq!(loaded_ses.windows[0].bounds, Some(saved_bounds));
        let restored = loaded_ses.windows[0].clone().into_tab_states();
        assert_eq!(restored.len(), 2);
        assert!(restored[0].is_pinned_directory());
        assert_eq!(restored[0].view_mode, ViewMode::Grid);
        assert_eq!(restored[0].current_dir(), &sub_dir);
        assert_eq!(restored[0].pinned_root(), Some(existing_dir.as_path()));
        assert_eq!(
            restored[0].title(),
            crate::model::entry::display_dir_title(&existing_dir)
        );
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
        assert!(tabs[0].is_pinned_directory());
        assert_eq!(tabs[0].current_dir(), &PathBuf::from("/tmp"));
        assert_eq!(tabs[0].pinned_root(), Some(Path::new("/tmp")));
        assert!(tabs[1].is_sessions_tab());

        // 手改 session.json 使 path 越出 pinned_root 时安全回退以 path 为根目录
        let mismatched = r#"{
            "windows": [{
                "active_index": 0,
                "tabs": [
                    { "path": "/var", "pinned": true, "pinned_root": "/tmp" }
                ]
            }]
        }"#;
        fs::write(&ses_file, mismatched).unwrap();
        let loaded_mm = SessionState::load_strict_from(&ses_file).unwrap();
        let mm_tabs = loaded_mm.windows[0].clone().into_tab_states();
        assert_eq!(mm_tabs.len(), 1);
        assert!(mm_tabs[0].is_pinned_directory());
        assert_eq!(mm_tabs[0].pinned_root(), Some(Path::new("/var")));

        // 严格加载遇到语法错误必须返回 Err，绝不静默回退 .bak
        fs::write(&ses_file, "{ invalid").unwrap();
        assert!(SessionState::load_strict_from(&ses_file).is_err());

        // 旧版 v1 session.json（无 path、无 bounds，仅 kind）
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
        assert_eq!(loaded_legacy.windows[0].bounds, None);
        let legacy_tabs = loaded_legacy.windows[0].clone().into_tab_states();
        assert_eq!(legacy_tabs.len(), 1);
        assert_eq!(legacy_tabs[0].current_dir(), &PathBuf::from("/var"));

        // 手工编写的精简 bounds（省略 mode 与 display_uuid 时默认 Windowed + None）
        let minimal_bounds = r#"{
            "windows": [{
                "active_index": 0,
                "bounds": { "x": 40, "y": 50, "width": 1280, "height": 800 },
                "tabs": [
                    { "path": "/tmp" }
                ]
            }]
        }"#;
        fs::write(&ses_file, minimal_bounds).unwrap();
        let loaded_min = SessionState::load_strict_from(&ses_file).unwrap();
        assert_eq!(
            loaded_min.windows[0].bounds,
            Some(PersistedWindowBounds {
                x: 40.0,
                y: 50.0,
                width: 1280.0,
                height: 800.0,
                mode: PersistedWindowMode::Windowed,
                display_uuid: None,
            })
        );
    }
}
