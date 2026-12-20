use anyhow::{Result, bail};
use std::path::{Path, PathBuf};

pub const REVEAL_BUNDLE_ID: &str = "com.valiantyan.reveal";
const FINDER_BUNDLE_ID: &str = "com.apple.finder";

/// 将 macOS LaunchServices 传入的 `file://` URL 解析为本地绝对路径（支持 UTF-8 百分号解码）
pub fn parse_file_url_to_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.len() < 7 || !trimmed[..7].eq_ignore_ascii_case("file://") {
        return None;
    }
    let after_scheme = &trimmed[7..];
    // 仅接受本机路径（file:///... 或 file://localhost/...），拒绝远端主机 URL
    let path_part = if after_scheme.starts_with('/') {
        after_scheme
    } else if after_scheme.len() >= 10
        && after_scheme[..9].eq_ignore_ascii_case("localhost")
        && after_scheme.as_bytes()[9] == b'/'
    {
        &after_scheme[9..]
    } else {
        return None;
    };

    let without_query = path_part.split(['?', '#']).next().unwrap_or(path_part);
    let decoded = percent_decode_utf8(without_query)?;
    if !decoded.starts_with('/') {
        return None;
    }
    let normalized = if decoded.len() > 1 {
        let stripped = decoded.trim_end_matches('/');
        if stripped.is_empty() { "/" } else { stripped }
    } else {
        decoded.as_str()
    };
    Some(PathBuf::from(normalized))
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_val(bytes[i + 1])?;
            let lo = hex_val(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 从进程命令行参数提取需要打开的本地路径（自动忽略 argv[0]、macOS `-psn_*` 与非法参数）
pub fn extract_cli_open_paths<I, S>(args: I) -> Vec<PathBuf>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out = Vec::new();
    for raw in args.into_iter().skip(1) {
        let s = raw.as_ref().trim();
        if s.is_empty() || s.starts_with('-') {
            continue;
        }
        let candidate = if let Some(url_path) = parse_file_url_to_path(s) {
            url_path
        } else {
            let p = Path::new(s);
            if p.is_absolute() {
                p.to_path_buf()
            } else if let Ok(cwd) = std::env::current_dir() {
                cwd.join(p)
            } else {
                continue;
            }
        };
        if candidate.exists() {
            out.push(candidate);
        }
    }
    out
}

/// 当前系统是否已将 Reveal 设为默认文件浏览器（`NSFileViewer` 与 `public.folder` 同时生效）
pub fn is_default_file_viewer() -> bool {
    #[cfg(target_os = "macos")]
    {
        is_ns_file_viewer_reveal()
            && macos_impl::copy_folder_handler()
                .is_some_and(|id| id.eq_ignore_ascii_case(REVEAL_BUNDLE_ID))
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// 全局 `NSFileViewer` 是否指向 Reveal（用于阻止「在 Finder 中显示」自我回调）
pub fn is_ns_file_viewer_reveal() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos_impl::read_ns_file_viewer()
            .is_some_and(|id| id.eq_ignore_ascii_case(REVEAL_BUNDLE_ID))
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// 切换 macOS 默认文件浏览器：`enable = true` 设为 Reveal，`false` 恢复系统访达
pub fn set_default_file_viewer(enable: bool) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        if enable {
            let status = macos_impl::set_folder_handler(REVEAL_BUNDLE_ID);
            if status != 0 {
                bail!(
                    "注册默认文件夹处理程序失败 (OSStatus={status})，请先将 Reveal.app 安装到 /Applications 后重试"
                );
            }
            macos_impl::write_ns_file_viewer(Some(REVEAL_BUNDLE_ID))?;
            Ok(())
        } else {
            macos_impl::write_ns_file_viewer(None)?;
            let status = macos_impl::set_folder_handler(FINDER_BUNDLE_ID);
            if status != 0 {
                bail!("恢复系统访达为默认文件夹处理程序失败 (OSStatus={status})");
            }
            Ok(())
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (enable, FINDER_BUNDLE_ID);
        bail!("仅支持在 macOS 上切换默认文件管理器")
    }
}

#[cfg(target_os = "macos")]
mod macos_impl {
    use anyhow::{Result, bail};
    use std::ffi::{CStr, c_void};
    use std::ptr;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_LS_ROLES_ALL: u32 = 0xFFFF_FFFF;
    const FOLDER_UTI: &str = "public.folder";
    const NS_FILE_VIEWER_KEY: &str = "NSFileViewer";

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFPreferencesAnyApplication: *const c_void;
        fn CFStringCreateWithBytes(
            alloc: *const c_void,
            bytes: *const u8,
            num_bytes: isize,
            encoding: u32,
            is_external_representation: u8,
        ) -> *const c_void;
        fn CFStringGetTypeID() -> usize;
        fn CFGetTypeID(cf: *const c_void) -> usize;
        fn CFStringGetLength(the_string: *const c_void) -> isize;
        fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
        fn CFStringGetCString(
            the_string: *const c_void,
            buffer: *mut u8,
            buffer_size: isize,
            encoding: u32,
        ) -> u8;
        fn CFPreferencesCopyAppValue(
            key: *const c_void,
            application_id: *const c_void,
        ) -> *const c_void;
        fn CFPreferencesSetAppValue(
            key: *const c_void,
            value: *const c_void,
            application_id: *const c_void,
        );
        fn CFPreferencesAppSynchronize(application_id: *const c_void) -> u8;
        fn CFRelease(cf: *const c_void);
    }

    #[link(name = "CoreServices", kind = "framework")]
    unsafe extern "C" {
        fn LSSetDefaultRoleHandlerForContentType(
            in_content_type: *const c_void,
            in_role: u32,
            in_handler_bundle_id: *const c_void,
        ) -> i32;
        fn LSCopyDefaultRoleHandlerForContentType(
            in_content_type: *const c_void,
            in_role: u32,
        ) -> *const c_void;
    }

    struct CfRef(*const c_void);

    impl CfRef {
        fn from_str(s: &str) -> Option<Self> {
            let ptr = unsafe {
                CFStringCreateWithBytes(
                    ptr::null(),
                    s.as_ptr(),
                    s.len() as isize,
                    K_CF_STRING_ENCODING_UTF8,
                    0,
                )
            };
            if ptr.is_null() { None } else { Some(Self(ptr)) }
        }

        fn to_rust_string(&self) -> Option<String> {
            unsafe {
                if self.0.is_null() || CFGetTypeID(self.0) != CFStringGetTypeID() {
                    return None;
                }
                let len = CFStringGetLength(self.0);
                let max_size =
                    CFStringGetMaximumSizeForEncoding(len, K_CF_STRING_ENCODING_UTF8) + 1;
                if max_size <= 0 {
                    return None;
                }
                let mut buf = vec![0u8; max_size as usize];
                if CFStringGetCString(
                    self.0,
                    buf.as_mut_ptr(),
                    max_size,
                    K_CF_STRING_ENCODING_UTF8,
                ) == 0
                {
                    return None;
                }
                let cstr = CStr::from_ptr(buf.as_ptr().cast());
                Some(cstr.to_string_lossy().into_owned())
            }
        }
    }

    impl Drop for CfRef {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    pub(super) fn read_ns_file_viewer() -> Option<String> {
        let key = CfRef::from_str(NS_FILE_VIEWER_KEY)?;
        let raw = unsafe { CFPreferencesCopyAppValue(key.0, kCFPreferencesAnyApplication) };
        if raw.is_null() {
            return None;
        }
        CfRef(raw).to_rust_string()
    }

    pub(super) fn write_ns_file_viewer(bundle_id: Option<&str>) -> Result<()> {
        let Some(key) = CfRef::from_str(NS_FILE_VIEWER_KEY) else {
            bail!("无法构造 NSFileViewer CFString");
        };
        let value_ref = match bundle_id {
            Some(id) => {
                Some(CfRef::from_str(id).ok_or_else(|| anyhow::anyhow!("无法构造 Bundle ID"))?)
            }
            None => None,
        };
        let value_ptr = value_ref.as_ref().map_or(ptr::null(), |r| r.0);
        unsafe {
            CFPreferencesSetAppValue(key.0, value_ptr, kCFPreferencesAnyApplication);
            if CFPreferencesAppSynchronize(kCFPreferencesAnyApplication) == 0 {
                bail!("同步全局 NSFileViewer 偏好设置失败");
            }
        }
        Ok(())
    }

    pub(super) fn copy_folder_handler() -> Option<String> {
        let uti = CfRef::from_str(FOLDER_UTI)?;
        let raw = unsafe { LSCopyDefaultRoleHandlerForContentType(uti.0, K_LS_ROLES_ALL) };
        if raw.is_null() {
            return None;
        }
        CfRef(raw).to_rust_string()
    }

    pub(super) fn set_folder_handler(bundle_id: &str) -> i32 {
        let Some(uti) = CfRef::from_str(FOLDER_UTI) else {
            return -50;
        };
        let Some(id) = CfRef::from_str(bundle_id) else {
            return -50;
        };
        unsafe { LSSetDefaultRoleHandlerForContentType(uti.0, K_LS_ROLES_ALL, id.0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn parse_file_url_handles_utf8_spaces_localhost_and_rejects_non_local() {
        assert_eq!(
            parse_file_url_to_path("file:///Users/test/My%20Folder/"),
            Some(PathBuf::from("/Users/test/My Folder"))
        );
        assert_eq!(
            parse_file_url_to_path("FILE://localhost/Users/%E6%96%87%E6%A1%A3/a%23b.txt?x=1"),
            Some(PathBuf::from("/Users/文档/a#b.txt"))
        );
        assert_eq!(parse_file_url_to_path("file:///"), Some(PathBuf::from("/")));
        assert_eq!(parse_file_url_to_path("https://example.com/a"), None);
        assert_eq!(parse_file_url_to_path("reveal://bookmarks"), None);
        assert_eq!(parse_file_url_to_path("file://remote-host/share"), None);
        assert_eq!(parse_file_url_to_path("file:///bad%ZZpath"), None);
    }

    #[test]
    fn extract_cli_open_paths_filters_flags_and_missing_paths() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("note.txt");
        std::fs::write(&file, "hi").unwrap();
        let file_url = format!("file://{}", file.display());

        let args = vec![
            "reveal".to_string(),
            "-psn_0_123456".to_string(),
            dir.path().display().to_string(),
            file_url,
            "/nonexistent/reveal_missing_path_xyz".to_string(),
        ];
        let parsed = extract_cli_open_paths(args);
        assert_eq!(parsed, vec![dir.path().to_path_buf(), file]);
    }
}
