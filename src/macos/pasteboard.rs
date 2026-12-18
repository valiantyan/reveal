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
}

/// 管理文件复制/剪切状态，并与 macOS 系统 NSPasteboard 文件 URL 双向同步
#[derive(Default)]
pub struct FileClipboard {
    internal: Mutex<Option<InternalClipboard>>,
}

impl FileClipboard {
    pub fn set(&self, intent: ClipboardIntent, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        write_files_to_system_pasteboard(&paths);
        *self.internal.lock() = Some(InternalClipboard { intent, paths });
    }

    pub fn is_cut(&self, path: &PathBuf) -> bool {
        let guard = self.internal.lock();
        matches!(
            guard.as_ref(),
            Some(c) if c.intent == ClipboardIntent::Cut && c.paths.contains(path)
        )
    }

    /// 读取待粘贴的文件列表和意图（优先核对系统剪贴板，确保外部应用复制的文件也能直接粘贴）
    pub fn read(&self, force_move: bool) -> Option<(ClipboardIntent, Vec<PathBuf>)> {
        let sys_files = read_files_from_system_pasteboard();
        let internal = self.internal.lock().clone();

        if !sys_files.is_empty() {
            let intent = if force_move {
                ClipboardIntent::Cut
            } else if let Some(ref inner) = internal
                && inner.paths == sys_files
            {
                inner.intent
            } else {
                ClipboardIntent::Copy
            };
            return Some((intent, sys_files));
        }

        internal.map(|c| {
            let intent = if force_move {
                ClipboardIntent::Cut
            } else {
                c.intent
            };
            (intent, c.paths)
        })
    }

    pub fn clear_if_cut(&self) {
        let mut guard = self.internal.lock();
        if matches!(guard.as_ref(), Some(c) if c.intent == ClipboardIntent::Cut) {
            *guard = None;
        }
    }
}

#[cfg(target_os = "macos")]
fn write_files_to_system_pasteboard(paths: &[PathBuf]) {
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
}

#[cfg(not(target_os = "macos"))]
fn write_files_to_system_pasteboard(_paths: &[PathBuf]) {}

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
            if p.exists() {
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
