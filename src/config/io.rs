use anyhow::Result;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

pub(super) fn default_true() -> bool {
    true
}

pub(super) fn now_iso8601() -> String {
    Utc::now().to_rfc3339()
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

pub(super) fn backup_path_for(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| std::ffi::OsString::from("data.json"));
    name.push(".bak");
    path.with_file_name(name)
}

pub(super) fn load_json_with_backup<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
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

/// 防断电原子写盘：写入临时文件 -> 单次 fsync 落盘 -> 保留上一版有效 .bak -> 原子替换
pub(super) fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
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

    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct Sample {
        value: u32,
    }

    #[test]
    fn atomic_write_creates_backup_and_falls_back_on_corruption() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("state.json");
        atomic_write_json(&file, &Sample { value: 1 }).unwrap();
        atomic_write_json(&file, &Sample { value: 2 }).unwrap();

        let bak = backup_path_for(&file);
        assert!(bak.exists());
        assert_eq!(
            load_json_with_backup::<Sample>(&file),
            Some(Sample { value: 2 })
        );

        fs::write(&file, "{ corrupted").unwrap();
        assert_eq!(
            load_json_with_backup::<Sample>(&file),
            Some(Sample { value: 1 })
        );
    }
}
