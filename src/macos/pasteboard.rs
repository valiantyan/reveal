use parking_lot::Mutex;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardIntent {
    Copy,
    Cut,
}

#[derive(Debug, Clone)]
struct InternalClipboard {
    intent: ClipboardIntent,
    paths: Vec<PathBuf>,
    change_count: isize,
}

/// 管理文件复制/剪切状态，并与 macOS 系统 NSPasteboard（含 changeCount 失效校验）双向同步
#[derive(Default)]
pub struct FileClipboard {
    internal: Mutex<Option<InternalClipboard>>,
}

impl FileClipboard {
    pub fn set(&self, intent: ClipboardIntent, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let change_count = write_files_to_system_pasteboard(&paths);
        *self.internal.lock() = Some(InternalClipboard {
            intent,
            paths,
            change_count,
        });
    }

    fn sync_and_get_internal(&self) -> Option<InternalClipboard> {
        let current_count = pasteboard_change_count();
        let mut guard = self.internal.lock();
        if let Some(inner) = guard.as_ref()
            && current_count != inner.change_count
        {
            *guard = None;
            return None;
        }
        guard.clone()
    }

    /// 每帧渲染前一次性拉取剪切路径集合，避免逐行触发 NSPasteboard IPC
    pub fn cut_paths_snapshot(&self) -> std::collections::HashSet<PathBuf> {
        match self.sync_and_get_internal() {
            Some(c) if c.intent == ClipboardIntent::Cut => c.paths.into_iter().collect(),
            _ => std::collections::HashSet::new(),
        }
    }

    /// 读取待粘贴的文件列表和意图（一旦系统剪贴板被其他应用覆写即失效；剪切多文件部分消失仍保持 Cut）
    pub fn read(&self, force_move: bool) -> Option<(ClipboardIntent, Vec<PathBuf>)> {
        let internal = self.sync_and_get_internal();
        let sys_files = read_files_from_system_pasteboard();

        if !sys_files.is_empty() {
            let intent = if force_move {
                ClipboardIntent::Cut
            } else if let Some(ref inner) = internal
                && sys_files.iter().all(|p| inner.paths.contains(p))
            {
                inner.intent
            } else {
                ClipboardIntent::Copy
            };
            return Some((intent, sys_files));
        }

        // macOS 上若系统剪贴板无有效文件，说明剪贴板内文件已全部失效或非文件，不回退旧记录
        #[cfg(target_os = "macos")]
        {
            None
        }
        #[cfg(not(target_os = "macos"))]
        {
            internal.map(|c| {
                let intent = if force_move {
                    ClipboardIntent::Cut
                } else {
                    c.intent
                };
                (intent, c.paths)
            })
        }
    }

    /// 执行移动粘贴（含 ⌘X→⌘V 与 ⌘C→⌘⌥V）后统一清空内部记录与系统剪贴板，防止重复粘贴并发冲突
    pub fn clear_after_move(&self) {
        *self.internal.lock() = None;
        clear_system_pasteboard();
    }
}

#[cfg(target_os = "macos")]
fn clear_system_pasteboard() {
    use objc2_app_kit::NSPasteboard;
    NSPasteboard::generalPasteboard().clearContents();
}

#[cfg(not(target_os = "macos"))]
fn clear_system_pasteboard() {}

#[cfg(target_os = "macos")]
fn pasteboard_change_count() -> isize {
    use objc2_app_kit::NSPasteboard;
    NSPasteboard::generalPasteboard().changeCount()
}

#[cfg(not(target_os = "macos"))]
fn pasteboard_change_count() -> isize {
    0
}

#[cfg(target_os = "macos")]
fn write_files_to_system_pasteboard(paths: &[PathBuf]) -> isize {
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{NSPasteboard, NSPasteboardWriting};
    use objc2_foundation::{NSArray, NSString, NSURL};

    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();

    let urls: Vec<_> = paths
        .iter()
        .filter_map(|p| p.to_str())
        .map(|s| {
            let ns = NSString::from_str(s);
            let url = NSURL::fileURLWithPath(&ns);
            ProtocolObject::<dyn NSPasteboardWriting>::from_retained(url)
        })
        .collect();

    if !urls.is_empty() {
        let refs: Vec<&ProtocolObject<dyn NSPasteboardWriting>> =
            urls.iter().map(|u| &**u).collect();
        let arr = NSArray::from_slice(&refs);
        let _ = pb.writeObjects(&arr);
    }
    pb.changeCount()
}

#[cfg(not(target_os = "macos"))]
fn write_files_to_system_pasteboard(_paths: &[PathBuf]) -> isize {
    0
}

#[cfg(target_os = "macos")]
fn read_files_from_system_pasteboard() -> Vec<PathBuf> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeFileURL};
    use objc2_foundation::NSURL;

    let pb = NSPasteboard::generalPasteboard();
    let Some(items) = pb.pasteboardItems() else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for item in items.iter() {
        let url_str_opt = unsafe { item.stringForType(NSPasteboardTypeFileURL) };
        if let Some(url_str) = url_str_opt
            && let Some(url) = NSURL::URLWithString(&url_str)
            && let Some(file_path) = url.path()
        {
            let p = PathBuf::from(file_path.to_string());
            if std::fs::symlink_metadata(&p).is_ok() {
                out.push(p);
            }
        }
    }
    out
}

#[cfg(not(target_os = "macos"))]
fn read_files_from_system_pasteboard() -> Vec<PathBuf> {
    Vec::new()
}
