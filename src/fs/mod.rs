pub mod transfer;
pub mod watcher;

use crate::model::{FileEntry, SortSpec};
use anyhow::{Context, Result, bail};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

pub use transfer::{
    ConflictAction, ConflictPrompt, ConflictResolution, TransferEngine, TransferEvent, TransferOp,
    TransferProgress,
};
pub use watcher::DirWatcher;

pub fn list_directory(dir: &Path, show_hidden: bool, sort: SortSpec) -> Result<Vec<FileEntry>> {
    let mut entries = Vec::new();
    let rd = std::fs::read_dir(dir).with_context(|| format!("无法读取目录: {}", dir.display()))?;

    for item in rd.flatten() {
        let path = item.path();
        if let Ok(entry) = FileEntry::from_path(path) {
            if !show_hidden && entry.is_hidden {
                continue;
            }
            entries.push(entry);
        }
    }
    sort.sort_entries(&mut entries);
    Ok(entries)
}

pub fn validate_entry_name(name: &str) -> Result<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        bail!("名称不能为空");
    }
    if trimmed == "." || trimmed == ".." {
        bail!("名称不能为 . 或 ..");
    }
    if trimmed.contains('/') || trimmed.contains('\0') {
        bail!("名称不能包含 / 或非法空字符");
    }
    Ok(trimmed.to_string())
}

pub fn create_unique_folder(parent: &Path, base_name: &str) -> Result<PathBuf> {
    let mut candidate = parent.join(base_name);
    let mut n = 2usize;
    while std::fs::symlink_metadata(&candidate).is_ok() {
        candidate = parent.join(format!("{base_name} {n}"));
        n += 1;
    }
    std::fs::create_dir(&candidate)
        .with_context(|| format!("创建文件夹失败: {}", candidate.display()))?;
    Ok(candidate)
}

pub fn rename_entry(from: &Path, new_name: &str) -> Result<PathBuf> {
    let clean = validate_entry_name(new_name)?;
    let Some(parent) = from.parent() else {
        bail!("无法重命名根目录");
    };
    let to = parent.join(&clean);
    if from == to {
        return Ok(to);
    }

    if std::fs::symlink_metadata(&to).is_ok() {
        // 允许 APFS 大小写不敏感卷上仅修改大小写的重命名（同一 inode）
        let same_inode = match (
            std::fs::symlink_metadata(from),
            std::fs::symlink_metadata(&to),
        ) {
            (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
            _ => false,
        };
        if !same_inode {
            bail!("同名文件或文件夹已存在: {clean}");
        }
    }

    std::fs::rename(from, &to)
        .with_context(|| format!("重命名失败: {} -> {}", from.display(), to.display()))?;
    Ok(to)
}

pub fn move_to_trash(paths: &[PathBuf]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    trash::delete_all(paths).context("移入废纸篓失败")?;
    Ok(())
}

pub fn delete_permanently(paths: &[PathBuf]) -> Result<()> {
    for path in paths {
        let meta = std::fs::symlink_metadata(path)
            .with_context(|| format!("无法访问: {}", path.display()))?;
        if meta.file_type().is_dir() {
            std::fs::remove_dir_all(path)
                .with_context(|| format!("永久删除目录失败: {}", path.display()))?;
        } else {
            std::fs::remove_file(path)
                .with_context(|| format!("永久删除文件失败: {}", path.display()))?;
        }
    }
    Ok(())
}

/// 生成不冲突的 `.zip` 目标路径（使用 `symlink_metadata` 避免覆盖失效软链接）
pub fn unique_zip_path(dest_dir: &Path, base_name: &str) -> PathBuf {
    let mut candidate = dest_dir.join(format!("{base_name}.zip"));
    let mut n = 2usize;
    while std::fs::symlink_metadata(&candidate).is_ok() {
        candidate = dest_dir.join(format!("{base_name} {n}.zip"));
        n += 1;
    }
    candidate
}

fn default_archive_base_name(paths: &[PathBuf]) -> String {
    if paths.len() == 1 {
        let p = &paths[0];
        let is_dir = std::fs::symlink_metadata(p)
            .map(|m| m.file_type().is_dir())
            .unwrap_or(false);
        let name = if is_dir {
            p.file_name()
        } else {
            p.file_stem()
                .filter(|s| !s.is_empty())
                .or_else(|| p.file_name())
        };
        if let Some(n) = name.and_then(|s| s.to_str()).filter(|s| !s.is_empty()) {
            return n.to_string();
        }
    }
    "归档".to_string()
}

/// 将单个或多个文件/文件夹压缩为 `.zip`（保留软链接，主线程禁止直接调用，须在后台线程执行）
pub fn compress_paths(paths: &[PathBuf], dest_dir: &Path) -> Result<PathBuf> {
    if paths.is_empty() {
        bail!("没有可压缩的项目");
    }
    let base_name = default_archive_base_name(paths);
    let archive_path = unique_zip_path(dest_dir, &base_name);

    // 校验所有条目存在且能定位父目录与名称
    let mut entries: Vec<(&Path, std::ffi::OsString)> = Vec::with_capacity(paths.len());
    for p in paths {
        if std::fs::symlink_metadata(p).is_err() {
            bail!("无法访问: {}", p.display());
        }
        let Some(parent) = p.parent() else {
            bail!("无法压缩根目录: {}", p.display());
        };
        let Some(name) = p.file_name() else {
            bail!("无效路径: {}", p.display());
        };
        entries.push((parent, name.to_os_string()));
    }

    let first_parent = entries[0].0;
    let same_parent = entries.iter().all(|(parent, _)| *parent == first_parent);

    let run_zip = |cwd: &Path, names: &[std::ffi::OsString]| -> Result<()> {
        let output = std::process::Command::new("/usr/bin/zip")
            .args(["-r", "-y", "-q"])
            .arg(&archive_path)
            .arg("--")
            .args(names)
            .current_dir(cwd)
            .output()
            .with_context(|| format!("调用系统 zip 失败: {}", archive_path.display()))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            bail!(
                "压缩失败{}",
                if stderr.is_empty() {
                    String::new()
                } else {
                    format!(": {stderr}")
                }
            );
        }
        Ok(())
    };

    let result = if same_parent {
        let names: Vec<std::ffi::OsString> = entries.into_iter().map(|(_, n)| n).collect();
        run_zip(first_parent, &names)
    } else {
        entries
            .into_iter()
            .try_for_each(|(parent, name)| run_zip(parent, &[name]))
    };

    if let Err(err) = result {
        let _ = std::fs::remove_file(&archive_path);
        return Err(err);
    }

    Ok(archive_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn crud_folder_rename_and_delete() {
        let dir = tempdir().unwrap();
        let created = create_unique_folder(dir.path(), "项目文档").unwrap();
        assert!(created.is_dir());
        let created2 = create_unique_folder(dir.path(), "项目文档").unwrap();
        assert_eq!(created2.file_name().unwrap(), "项目文档 2");

        assert!(validate_entry_name("bad/name").is_err());
        assert!(validate_entry_name("..").is_err());
        assert!(validate_entry_name("   ").is_err());

        let renamed = rename_entry(&created, "归档文档").unwrap();
        assert!(renamed.is_dir());
        assert!(!created.exists());

        // 测试大小写重命名兼容 APFS
        let f = dir.path().join("demo.txt");
        std::fs::write(&f, "ok").unwrap();
        let f_upper = rename_entry(&f, "Demo.txt").unwrap();
        assert!(f_upper.exists());

        let listed = list_directory(dir.path(), false, SortSpec::default()).unwrap();
        assert_eq!(listed.len(), 3);
        assert_eq!(listed[0].name, "归档文档");

        delete_permanently(&[renamed.clone(), created2, f_upper]).unwrap();
        assert!(!renamed.exists());

        // 失效软链接不得被静默覆盖，也不应导致 create_unique_folder 报错
        let broken = dir.path().join("新建文件夹");
        std::os::unix::fs::symlink(dir.path().join("nonexistent-target"), &broken).unwrap();
        let unique = create_unique_folder(dir.path(), "新建文件夹").unwrap();
        assert_eq!(unique.file_name().unwrap(), "新建文件夹 2");
        assert!(rename_entry(&unique, "新建文件夹").is_err());
    }

    #[test]
    fn compress_single_folder_file_multi_and_symlinks() {
        let dir = tempdir().unwrap();

        // 1. 单文件夹（含中文与空格）压缩与重名递增
        let folder = dir.path().join("项目 文档");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("说明.txt"), "hello").unwrap();

        let z1 = compress_paths(std::slice::from_ref(&folder), dir.path()).unwrap();
        assert_eq!(z1.file_name().unwrap(), "项目 文档.zip");
        assert!(z1.is_file());

        let z2 = compress_paths(std::slice::from_ref(&folder), dir.path()).unwrap();
        assert_eq!(z2.file_name().unwrap(), "项目 文档 2.zip");

        // 2. 单文件压缩（去后缀命名）
        let file = dir.path().join("report.txt");
        std::fs::write(&file, "data").unwrap();
        let zf = compress_paths(std::slice::from_ref(&file), dir.path()).unwrap();
        assert_eq!(zf.file_name().unwrap(), "report.zip");

        // 3. 多选压缩（含软链接保真）与目标失效软链接避让
        let link = dir.path().join("link_report");
        std::os::unix::fs::symlink("report.txt", &link).unwrap();
        let broken_zip = dir.path().join("归档.zip");
        std::os::unix::fs::symlink(dir.path().join("missing.zip"), &broken_zip).unwrap();

        let zm = compress_paths(&[folder.clone(), file.clone(), link], dir.path()).unwrap();
        assert_eq!(zm.file_name().unwrap(), "归档 2.zip");

        // 校验解压内容与软链接保真
        let out_dir = tempdir().unwrap();
        let status = std::process::Command::new("/usr/bin/unzip")
            .args(["-q"])
            .arg(&zm)
            .arg("-d")
            .arg(out_dir.path())
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(
            std::fs::read_to_string(out_dir.path().join("项目 文档/说明.txt")).unwrap(),
            "hello"
        );
        assert_eq!(
            std::fs::read_to_string(out_dir.path().join("report.txt")).unwrap(),
            "data"
        );
        assert!(
            std::fs::symlink_metadata(out_dir.path().join("link_report"))
                .unwrap()
                .file_type()
                .is_symlink()
        );

        // 4. 空输入拒绝
        assert!(compress_paths(&[], dir.path()).is_err());
    }
}
