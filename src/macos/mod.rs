pub mod default_viewer;
pub mod icons;
pub mod pasteboard;

use parking_lot::Mutex;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

pub use default_viewer::{
    extract_cli_open_paths, is_default_file_viewer, parse_file_url_to_path, set_default_file_viewer,
};
pub use icons::{IconCache, IconSize, classify_file_badge};
pub use pasteboard::{ClipboardIntent, FileClipboard};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeInfo {
    pub name: String,
    pub path: PathBuf,
}

/// 通过 macOS 原生方式打开文件或应用程序
pub fn open_path(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::NSWorkspace;
        use objc2_foundation::{NSString, NSURL};

        let Some(path_str) = path.to_str() else {
            let _ = Command::new("open").arg(path).spawn();
            return;
        };
        let ns_path = NSString::from_str(path_str);
        let url = NSURL::fileURLWithPath(&ns_path);
        let workspace = NSWorkspace::sharedWorkspace();
        let _ = workspace.openURL(&url);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
    }
}

pub fn open_in_terminal(dir: &Path) {
    let target = if dir.is_dir() {
        dir
    } else {
        dir.parent().unwrap_or(dir)
    };
    let _ = Command::new("open")
        .args(["-a", "Terminal"])
        .arg(target)
        .spawn();
}

pub fn reveal_in_finder(path: &Path) {
    if default_viewer::is_ns_file_viewer_reveal() {
        // 当 Reveal 接管 NSFileViewer 时，`open -R` 会回调到自身，改为显式调用系统 Finder 打开所在目录
        let target = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        let _ = Command::new("open")
            .args(["-b", "com.apple.finder"])
            .arg(target)
            .spawn();
    } else {
        let _ = Command::new("open").arg("-R").arg(path).spawn();
    }
}

/// 打开 macOS「系统设置 -> 隐私与安全性 -> 完全磁盘访问权限」面板
pub fn open_full_disk_access_settings() {
    let _ = Command::new("open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
        .spawn();
}

pub fn list_mounted_volumes() -> Vec<VolumeInfo> {
    let mut volumes = Vec::new();
    let root = Path::new("/Volumes");
    if let Ok(rd) = std::fs::read_dir(root) {
        for entry in rd.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let name = entry.file_name().to_string_lossy().into_owned();
                volumes.push(VolumeInfo { name, path });
            }
        }
    }
    volumes.sort_by_key(|a| a.name.to_lowercase());
    volumes
}

/// 管理原生 Quick Look 预览进程（按 Space 打开，再按 Space 关闭）
#[derive(Default)]
pub struct QuickLookController {
    child: Mutex<Option<Child>>,
}

impl QuickLookController {
    pub fn toggle(&self, paths: &[PathBuf]) {
        let mut guard = self.child.lock();
        if let Some(mut existing) = guard.take() {
            // 若仍在运行，则关闭预览；若已退出，则打开新的预览
            if existing.try_wait().ok().flatten().is_none() {
                let _ = existing.kill();
                let _ = existing.wait();
                return;
            }
        }
        if paths.is_empty() {
            return;
        }
        if let Ok(child) = Command::new("qlmanage")
            .arg("-p")
            .args(paths)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            *guard = Some(child);
        }
    }

    pub fn close(&self) {
        if let Some(mut existing) = self.child.lock().take() {
            let _ = existing.kill();
            let _ = existing.wait();
        }
    }
}

impl Drop for QuickLookController {
    fn drop(&mut self) {
        self.close();
    }
}
