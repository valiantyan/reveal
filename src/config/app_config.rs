use super::io::{atomic_write_json, config_path, default_true, load_json_with_backup};
use crate::model::ViewMode;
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

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn app_config_roundtrip() {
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
    }
}
