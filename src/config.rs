use crate::model::{PinnedSearch, TabKind, TabState, ViewMode};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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
            favorites,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedTab {
    pub pinned: bool,
    pub kind: TabKind,
    pub view_mode: ViewMode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowSession {
    pub tabs: Vec<PersistedTab>,
    pub active_index: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionState {
    pub windows: Vec<WindowSession>,
}

impl WindowSession {
    pub fn from_tabs(tabs: &[TabState], active_index: usize) -> Self {
        Self {
            tabs: tabs
                .iter()
                .map(|t| PersistedTab {
                    pinned: t.pinned,
                    kind: t.kind.clone(),
                    view_mode: t.view_mode,
                })
                .collect(),
            active_index,
        }
    }

    pub fn into_tab_states(self) -> Vec<TabState> {
        self.tabs
            .into_iter()
            .enumerate()
            .map(|(i, pt)| {
                let mut tab = match pt.kind {
                    TabKind::Directory(path) => {
                        TabState::new_directory((i + 1) as u64, path, pt.view_mode)
                    }
                    TabKind::Search(PinnedSearch {
                        query,
                        scope,
                        base_dir,
                    }) => TabState::new_search(
                        (i + 1) as u64,
                        PinnedSearch {
                            query,
                            scope,
                            base_dir,
                        },
                        pt.view_mode,
                    ),
                };
                tab.pinned = pt.pinned;
                tab
            })
            .collect()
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

pub fn index_cache_path() -> PathBuf {
    app_cache_dir().join("index.bin")
}

impl AppConfig {
    pub fn load() -> Self {
        Self::load_from(&config_path())
    }

    pub fn load_from(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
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
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&session_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        atomic_write_json(path, self)
    }
}

fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let data = serde_json::to_vec_pretty(value)?;
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn config_and_session_roundtrip() {
        let dir = tempdir().unwrap();
        let cfg_file = dir.path().join("config.json");
        let cfg = AppConfig {
            show_hidden: true,
            theme: ThemeMode::Dark,
            ..Default::default()
        };
        cfg.save_to(&cfg_file).unwrap();

        let loaded = AppConfig::load_from(&cfg_file);
        assert!(loaded.show_hidden);
        assert_eq!(loaded.theme, ThemeMode::Dark);

        let ses_file = dir.path().join("session.json");
        let existing_dir = dir.path().to_path_buf();
        let mut t1 = TabState::new_directory(1, existing_dir.clone(), ViewMode::Grid);
        t1.pinned = true;
        let session = SessionState {
            windows: vec![WindowSession::from_tabs(&[t1], 0)],
        };
        session.save_to(&ses_file).unwrap();

        let loaded_ses = SessionState::load_from(&ses_file);
        assert_eq!(loaded_ses.windows.len(), 1);
        let restored = loaded_ses.windows[0].clone().into_tab_states();
        assert_eq!(restored.len(), 1);
        assert!(restored[0].pinned);
        assert_eq!(restored[0].view_mode, ViewMode::Grid);
        assert_eq!(restored[0].current_dir(), &existing_dir);
    }
}
