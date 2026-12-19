use gpui::RenderImage;
use image::{Frame, RgbaImage};
use parking_lot::Mutex;
use smallvec::smallvec;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// 图标采样档位（Retina 2x 高清采样：列表 48px、网格 128px）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconSize {
    Small,
    Large,
}

impl IconSize {
    pub fn pixels(self) -> u32 {
        match self {
            IconSize::Small => 48,
            IconSize::Large => 128,
        }
    }

    fn tag(self) -> &'static str {
        match self {
            IconSize::Small => "s",
            IconSize::Large => "l",
        }
    }
}

/// 常见文件类型的视觉分类与彩色微徽章配置
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileTypeBadge {
    pub tag: &'static str,
    pub symbol: &'static str,
    pub accent_rgb: u32,
}

/// 为常见未关联或易撞脸白纸图标的文件扩展名分配高辨识度类型徽章；
/// 返回 `None` 时回退到 macOS 原生 `NSWorkspace` 高清图标（适用于目录、`.app` 与专有设计软件格式）
pub fn classify_file_badge(ext: &str) -> Option<FileTypeBadge> {
    let lower = ext.to_ascii_lowercase();
    let badge = match lower.as_str() {
        // 编程语言源码
        "rs" => FileTypeBadge {
            tag: "RS",
            symbol: "chevron.left.forwardslash.chevron.right",
            accent_rgb: 0xe85d35,
        },
        "swift" => FileTypeBadge {
            tag: "SWF",
            symbol: "swift",
            accent_rgb: 0xf05138,
        },
        "ts" | "mts" | "cts" => FileTypeBadge {
            tag: "TS",
            symbol: "chevron.left.forwardslash.chevron.right",
            accent_rgb: 0x3178c6,
        },
        "tsx" => FileTypeBadge {
            tag: "TSX",
            symbol: "chevron.left.forwardslash.chevron.right",
            accent_rgb: 0x2f81f7,
        },
        "js" | "mjs" | "cjs" => FileTypeBadge {
            tag: "JS",
            symbol: "chevron.left.forwardslash.chevron.right",
            accent_rgb: 0xd99b00,
        },
        "jsx" => FileTypeBadge {
            tag: "JSX",
            symbol: "chevron.left.forwardslash.chevron.right",
            accent_rgb: 0x0ea5e9,
        },
        "py" | "pyi" => FileTypeBadge {
            tag: "PY",
            symbol: "chevron.left.forwardslash.chevron.right",
            accent_rgb: 0x3776ab,
        },
        "go" => FileTypeBadge {
            tag: "GO",
            symbol: "chevron.left.forwardslash.chevron.right",
            accent_rgb: 0x00add8,
        },
        "java" | "kt" | "kts" => FileTypeBadge {
            tag: if lower == "java" { "JAV" } else { "KT" },
            symbol: "chevron.left.forwardslash.chevron.right",
            accent_rgb: 0x7c5cff,
        },
        "c" | "h" => FileTypeBadge {
            tag: if lower == "c" { "C" } else { "H" },
            symbol: "chevron.left.forwardslash.chevron.right",
            accent_rgb: 0x5c6bc0,
        },
        "cc" | "cpp" | "cxx" | "hpp" | "mm" | "m" => FileTypeBadge {
            tag: "C++",
            symbol: "chevron.left.forwardslash.chevron.right",
            accent_rgb: 0x4f6bed,
        },
        "html" | "htm" => FileTypeBadge {
            tag: "HTM",
            symbol: "globe",
            accent_rgb: 0xe34f26,
        },
        "css" | "scss" | "sass" | "less" => FileTypeBadge {
            tag: "CSS",
            symbol: "paintbrush.fill",
            accent_rgb: 0x2684ff,
        },
        "vue" | "svelte" => FileTypeBadge {
            tag: if lower == "vue" { "VUE" } else { "SVL" },
            symbol: "chevron.left.forwardslash.chevron.right",
            accent_rgb: 0x3fb984,
        },
        "sh" | "zsh" | "bash" | "fish" | "command" => FileTypeBadge {
            tag: "SH",
            symbol: "terminal.fill",
            accent_rgb: 0x22a565,
        },

        // 配置、数据与数据库
        "json" | "jsonc" | "jsonl" => FileTypeBadge {
            tag: "JSN",
            symbol: "curlybraces",
            accent_rgb: 0x9b6bff,
        },
        "yaml" | "yml" => FileTypeBadge {
            tag: "YML",
            symbol: "slider.horizontal.3",
            accent_rgb: 0x8b5cf6,
        },
        "toml" | "ini" | "conf" | "cfg" | "env" => FileTypeBadge {
            tag: match lower.as_str() {
                "toml" => "TML",
                "env" => "ENV",
                _ => "CFG",
            },
            symbol: "gearshape.fill",
            accent_rgb: 0x7c6cf0,
        },
        "xml" | "plist" => FileTypeBadge {
            tag: if lower == "plist" { "PLS" } else { "XML" },
            symbol: "doc.badge.gearshape.fill",
            accent_rgb: 0x6366f1,
        },
        "sql" | "db" | "sqlite" | "sqlite3" => FileTypeBadge {
            tag: "SQL",
            symbol: "cylinder.split.1x2.fill",
            accent_rgb: 0x14b8a6,
        },

        // 文档与办公
        "pdf" => FileTypeBadge {
            tag: "PDF",
            symbol: "doc.richtext.fill",
            accent_rgb: 0xef4444,
        },
        "md" | "markdown" | "mdx" => FileTypeBadge {
            tag: "MD",
            symbol: "doc.text.fill",
            accent_rgb: 0x3b82f6,
        },
        "txt" | "log" | "rtf" => FileTypeBadge {
            tag: if lower == "log" { "LOG" } else { "TXT" },
            symbol: "doc.plaintext.fill",
            accent_rgb: 0x64748b,
        },
        "doc" | "docx" => FileTypeBadge {
            tag: "DOC",
            symbol: "doc.text.fill",
            accent_rgb: 0x2563eb,
        },
        "xls" | "xlsx" | "csv" | "tsv" => FileTypeBadge {
            tag: if lower == "csv" { "CSV" } else { "XLS" },
            symbol: "tablecells.fill",
            accent_rgb: 0x16a34a,
        },
        "ppt" | "pptx" => FileTypeBadge {
            tag: "PPT",
            symbol: "rectangle.on.rectangle.angled",
            accent_rgb: 0xea580c,
        },

        // 媒体（图片/视频/音频）
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "heic" | "tiff" | "tif" | "ico"
        | "svg" => FileTypeBadge {
            tag: match lower.as_str() {
                "png" => "PNG",
                "jpg" | "jpeg" => "JPG",
                "svg" => "SVG",
                "gif" => "GIF",
                "webp" => "WBP",
                "heic" => "HIC",
                _ => "IMG",
            },
            symbol: "photo.fill",
            accent_rgb: 0xec4899,
        },
        "mp4" | "mov" | "mkv" | "avi" | "webm" | "m4v" => FileTypeBadge {
            tag: match lower.as_str() {
                "mov" => "MOV",
                "mkv" => "MKV",
                _ => "MP4",
            },
            symbol: "play.rectangle.fill",
            accent_rgb: 0x8b5cf6,
        },
        "mp3" | "wav" | "flac" | "aac" | "m4a" | "ogg" => FileTypeBadge {
            tag: match lower.as_str() {
                "wav" => "WAV",
                "flac" => "FLC",
                "m4a" => "M4A",
                _ => "MP3",
            },
            symbol: "waveform",
            accent_rgb: 0xf43f5e,
        },

        // 压缩包与安装包/镜像
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "7z" | "rar" => FileTypeBadge {
            tag: match lower.as_str() {
                "7z" => "7Z",
                "rar" => "RAR",
                "tar" | "tgz" => "TAR",
                _ => "ZIP",
            },
            symbol: "doc.zipper",
            accent_rgb: 0xd97706,
        },
        "dmg" | "iso" | "pkg" => FileTypeBadge {
            tag: match lower.as_str() {
                "dmg" => "DMG",
                "iso" => "ISO",
                _ => "PKG",
            },
            symbol: "opticaldiscdrive.fill",
            accent_rgb: 0x0284c7,
        },

        // 字体与二进制
        "ttf" | "otf" | "woff" | "woff2" => FileTypeBadge {
            tag: "FNT",
            symbol: "textformat",
            accent_rgb: 0xa855f7,
        },
        "wasm" | "dylib" | "so" | "a" | "bin" => FileTypeBadge {
            tag: if lower == "wasm" { "WSM" } else { "BIN" },
            symbol: "cpu.fill",
            accent_rgb: 0x475569,
        },
        _ => return None,
    };
    Some(badge)
}

type SymbolKey = (String, u32, u32);
type CachedImage = Option<Arc<RenderImage>>;

/// macOS 原生文件图标、SF Symbols 与图片缩略图多级缓存
#[derive(Default)]
pub struct IconCache {
    icons: Mutex<HashMap<String, CachedImage>>,
    inflight_icons: Mutex<HashSet<String>>,
    symbols: Mutex<HashMap<SymbolKey, CachedImage>>,
    thumbnails: Mutex<HashMap<PathBuf, CachedImage>>,
    inflight_thumbs: Mutex<HashSet<PathBuf>>,
}

impl IconCache {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn is_app_bundle(path: &Path, is_dir: bool) -> bool {
        is_dir && path.extension().and_then(|e| e.to_str()) == Some("app")
    }

    /// 渲染并缓存 macOS 原生 SF Symbol（Retina 2x 采样 + 等比居中 + 目标色染色）
    pub fn sf_symbol(
        &self,
        symbol_name: &str,
        tint_rgb: u32,
        size_px: u32,
    ) -> Option<Arc<RenderImage>> {
        let key = (symbol_name.to_string(), tint_rgb, size_px);
        if let Some(cached) = self.symbols.lock().get(&key).cloned() {
            return cached;
        }
        let img = load_sf_symbol_render_image(symbol_name, tint_rgb, size_px).map(Arc::new);
        let mut guard = self.symbols.lock();
        if guard.len() > 512 {
            guard.clear();
        }
        guard.insert(key, img.clone());
        img
    }

    /// 返回 `Some(Some(img))` 表示命中有效图标，`Some(None)` 表示已记录失败负缓存，`None` 表示未加载
    pub fn lookup_icon(
        &self,
        path: &Path,
        is_dir: bool,
        size: IconSize,
    ) -> Option<Option<Arc<RenderImage>>> {
        let key = icon_cache_key(path, is_dir, size);
        self.icons.lock().get(&key).cloned()
    }

    /// 原子登记后台图标加载任务，避免连续渲染帧内重复派发同一 `.app` 的加载任务
    pub fn begin_icon_load(&self, path: &Path, is_dir: bool, size: IconSize) -> bool {
        let key = icon_cache_key(path, is_dir, size);
        if self.icons.lock().contains_key(&key) {
            return false;
        }
        self.inflight_icons.lock().insert(key)
    }

    pub fn finish_icon_load(&self, path: &Path, is_dir: bool, size: IconSize) -> bool {
        let key = icon_cache_key(path, is_dir, size);
        let result = load_macos_icon_render_image(path, size.pixels()).map(Arc::new);
        let loaded = result.is_some();
        {
            let mut guard = self.icons.lock();
            if guard.len() > 512 {
                guard.clear();
            }
            guard.insert(key.clone(), result);
        }
        self.inflight_icons.lock().remove(&key);
        loaded
    }

    pub fn icon_for_path_sync(
        &self,
        path: &Path,
        is_dir: bool,
        size: IconSize,
    ) -> Option<Arc<RenderImage>> {
        if let Some(cached) = self.lookup_icon(path, is_dir, size) {
            return cached;
        }
        let result = load_macos_icon_render_image(path, size.pixels()).map(Arc::new);
        let mut guard = self.icons.lock();
        if guard.len() > 512 {
            guard.clear();
        }
        guard.insert(icon_cache_key(path, is_dir, size), result.clone());
        result
    }

    /// 返回 `Some(Some(img))` 命中有效缩略图，`Some(None)` 命中失败负缓存，`None` 未加载
    pub fn lookup_thumbnail(&self, path: &Path) -> Option<Option<Arc<RenderImage>>> {
        self.thumbnails.lock().get(path).cloned()
    }

    /// 原子登记后台缩略图解码任务，避免多次重绘重复派发同一图片的解码任务
    pub fn begin_thumbnail_load(&self, path: &Path) -> bool {
        if self.thumbnails.lock().contains_key(path) {
            return false;
        }
        self.inflight_thumbs.lock().insert(path.to_path_buf())
    }

    pub fn finish_thumbnail_load(&self, path: &Path) -> bool {
        let result = decode_thumbnail(path, 192).map(Arc::new);
        let loaded = result.is_some();
        {
            let mut guard = self.thumbnails.lock();
            if guard.len() > 256 {
                guard.clear();
            }
            guard.insert(path.to_path_buf(), result);
        }
        self.inflight_thumbs.lock().remove(path);
        loaded
    }
}

/// 判断目录是否具备 macOS 系统专属徽章图标（如 Desktop/Downloads/Documents/Applications/主目录/卷宗）
fn is_special_system_dir(path: &Path) -> bool {
    if path == Path::new("/") || path == Path::new("/Applications") || path == Path::new("/System")
    {
        return true;
    }
    if path.parent() == Some(Path::new("/Volumes")) {
        return true;
    }
    if let Some(home) = dirs::home_dir() {
        if path == home {
            return true;
        }
        if path.parent() == Some(home.as_path())
            && let Some(name) = path.file_name().and_then(|n| n.to_str())
        {
            return matches!(
                name,
                "Desktop"
                    | "Documents"
                    | "Downloads"
                    | "Pictures"
                    | "Music"
                    | "Movies"
                    | "Library"
                    | "Public"
                    | "Applications"
                    | "Sites"
                    | ".Trash"
            );
        }
    }
    false
}

fn icon_cache_key(path: &Path, is_dir: bool, size: IconSize) -> String {
    let sz = size.tag();
    if is_dir {
        if path.extension().and_then(|e| e.to_str()) == Some("app") {
            return format!("{sz}:app:{}", path.display());
        }
        if is_special_system_dir(path) {
            return format!("{sz}:sdir:{}", path.display());
        }
        return format!("{sz}:dir");
    }
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) if !ext.is_empty() => format!("{sz}:ext:{}", ext.to_lowercase()),
        _ => format!("{sz}:file:generic"),
    }
}

fn rgba_to_gpui_render_image(mut rgba: RgbaImage) -> RenderImage {
    // GPUI Metal 纹理使用 BGRA 字节序，构建 RenderImage 前交换 R 与 B 通道
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    RenderImage::new(smallvec![Frame::new(rgba)])
}

fn decode_thumbnail(path: &Path, max_dim: u32) -> Option<RenderImage> {
    // 超过 25 MB 的超大图片直接回退到类型图标，避免网格视图并发解码引发内存峰值
    if std::fs::metadata(path).ok()?.len() > 25 * 1024 * 1024 {
        return None;
    }
    let mut reader = image::ImageReader::open(path).ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let dyn_img = reader.decode().ok()?;
    let thumb = dyn_img.thumbnail(max_dim, max_dim).to_rgba8();
    Some(rgba_to_gpui_render_image(thumb))
}

#[cfg(target_os = "macos")]
fn load_macos_icon_render_image(path: &Path, size_px: u32) -> Option<RenderImage> {
    use objc2::AnyThread;
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::{
        NSBitmapImageRep, NSCalibratedRGBColorSpace, NSCompositingOperation, NSGraphicsContext,
        NSWorkspace,
    };
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

    // 包裹 autoreleasepool 并直接渲染到目标尺寸的 NSBitmapImageRep，
    // 彻底避免 TIFFRepresentation() 序列化 ~24MB 多分辨率 TIFF 与 CPU 缩放
    autoreleasepool(|_| {
        let path_str = path.to_str()?;
        let ns_path = NSString::from_str(path_str);
        let workspace = NSWorkspace::sharedWorkspace();
        let image = workspace.iconForFile(&ns_path);
        let dim = size_px as usize;
        let row_bytes = dim * 4;

        let rep = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(),
                std::ptr::null_mut(),
                dim as isize,
                dim as isize,
                8,
                4,
                true,
                false,
                NSCalibratedRGBColorSpace,
                row_bytes as isize,
                32,
            )
        }?;

        let ctx = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
        NSGraphicsContext::saveGraphicsState_class();
        NSGraphicsContext::setCurrentContext(Some(&ctx));
        let dst = NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(size_px as f64, size_px as f64),
        );
        let zero = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
        image.drawInRect_fromRect_operation_fraction(dst, zero, NSCompositingOperation::Copy, 1.0);
        ctx.flushGraphics();
        NSGraphicsContext::restoreGraphicsState_class();

        let ptr = rep.bitmapData();
        if ptr.is_null() {
            return None;
        }
        let mut bgra = unsafe { std::slice::from_raw_parts(ptr, row_bytes * dim) }.to_vec();
        // NSBitmapImageRep 默认存储预乘 alpha 的 RGBA，用 GPUI 内置函数反预乘并转为 BGRA
        for px in bgra.as_chunks_mut::<4>().0 {
            gpui::swap_rgba_pa_to_bgra(px);
        }
        let buf = RgbaImage::from_raw(size_px, size_px, bgra)?;
        Some(RenderImage::new(smallvec![Frame::new(buf)]))
    })
}

#[cfg(target_os = "macos")]
fn load_sf_symbol_render_image(
    symbol_name: &str,
    tint_rgb: u32,
    size_px: u32,
) -> Option<RenderImage> {
    use objc2::AnyThread;
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::{
        NSBitmapImageRep, NSCalibratedRGBColorSpace, NSCompositingOperation, NSGraphicsContext,
        NSImage,
    };
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

    autoreleasepool(|_| {
        let name = NSString::from_str(symbol_name);
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&name, None)?;
        // Retina 2x 采样确保在 HiDPI 屏下边缘极其锐利
        let px_dim = (size_px.saturating_mul(2)).clamp(16, 128);
        let dim = px_dim as usize;
        let row_bytes = dim * 4;

        let rep = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(),
                std::ptr::null_mut(),
                dim as isize,
                dim as isize,
                8,
                4,
                true,
                false,
                NSCalibratedRGBColorSpace,
                row_bytes as isize,
                32,
            )
        }?;

        let ctx = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
        NSGraphicsContext::saveGraphicsState_class();
        NSGraphicsContext::setCurrentContext(Some(&ctx));

        // 保持 SF Symbol 原始宽高比居中绘制，避免非正方形图标被拉伸
        let src_sz = image.size();
        let canvas = px_dim as f64;
        let inset = canvas * 0.08;
        let avail = (canvas - inset * 2.0).max(1.0);
        let (draw_w, draw_h) = if src_sz.width > 0.0 && src_sz.height > 0.0 {
            let scale = (avail / src_sz.width).min(avail / src_sz.height);
            (src_sz.width * scale, src_sz.height * scale)
        } else {
            (avail, avail)
        };
        let dst = NSRect::new(
            NSPoint::new((canvas - draw_w) * 0.5, (canvas - draw_h) * 0.5),
            NSSize::new(draw_w, draw_h),
        );
        let zero = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
        image.drawInRect_fromRect_operation_fraction(
            dst,
            zero,
            NSCompositingOperation::SourceOver,
            1.0,
        );
        ctx.flushGraphics();
        NSGraphicsContext::restoreGraphicsState_class();

        let ptr = rep.bitmapData();
        if ptr.is_null() {
            return None;
        }
        let mut bgra = unsafe { std::slice::from_raw_parts(ptr, row_bytes * dim) }.to_vec();
        let r = ((tint_rgb >> 16) & 0xff) as u8;
        let g = ((tint_rgb >> 8) & 0xff) as u8;
        let b = (tint_rgb & 0xff) as u8;
        // 模板 SF Symbol 仅保留抗锯齿 alpha 通道，直接填充目标 BGRA 颜色（GPUI 期望直通 BGRA）
        for px in bgra.as_chunks_mut::<4>().0 {
            let a = px[3];
            if a == 0 {
                px[0] = 0;
                px[1] = 0;
                px[2] = 0;
            } else {
                px[0] = b;
                px[1] = g;
                px[2] = r;
            }
        }
        let buf = RgbaImage::from_raw(px_dim, px_dim, bgra)?;
        Some(RenderImage::new(smallvec![Frame::new(buf)]))
    })
}

#[cfg(not(target_os = "macos"))]
fn load_macos_icon_render_image(_path: &Path, _size_px: u32) -> Option<RenderImage> {
    None
}

#[cfg(not(target_os = "macos"))]
fn load_sf_symbol_render_image(
    _symbol_name: &str,
    _tint_rgb: u32,
    _size_px: u32,
) -> Option<RenderImage> {
    None
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn load_native_macos_icon_thumbnail_and_negative_cache() {
        let dir = tempdir().unwrap();
        let cache = IconCache::new();
        let dir_small = cache.icon_for_path_sync(dir.path(), true, IconSize::Small);
        let dir_large = cache.icon_for_path_sync(dir.path(), true, IconSize::Large);
        assert!(
            dir_small.is_some() && dir_large.is_some(),
            "应能分别按 48px / 128px 提取 macOS 原生目录图标"
        );

        let sym = cache.sf_symbol("folder.fill", 0x3b82f6, 18);
        assert!(sym.is_some(), "应能原生渲染 macOS SF Symbol 图标");

        // 系统特殊目录应使用独立缓存键，不与普通目录混用
        if let Some(home) = dirs::home_dir() {
            let desktop = home.join("Desktop");
            assert_ne!(
                icon_cache_key(&desktop, true, IconSize::Small),
                icon_cache_key(dir.path(), true, IconSize::Small)
            );
        }

        // 文件类型徽章分类应覆盖常见开发/办公/媒体/压缩类型且大小写不敏感
        assert_eq!(classify_file_badge("RS").map(|b| b.tag), Some("RS"));
        assert_eq!(classify_file_badge("pdf").map(|b| b.tag), Some("PDF"));
        assert_eq!(classify_file_badge("zip").map(|b| b.tag), Some("ZIP"));
        assert_eq!(classify_file_badge("unknown_proprietary_xyz"), None);

        let img_path = dir.path().join("sample.png");
        let img = image::RgbaImage::from_pixel(32, 32, image::Rgba([255, 0, 0, 255]));
        img.save(&img_path).unwrap();
        assert!(cache.begin_thumbnail_load(&img_path));
        assert!(
            !cache.begin_thumbnail_load(&img_path),
            "进行中的任务不得重复派发"
        );
        assert!(cache.finish_thumbnail_load(&img_path));
        assert!(matches!(cache.lookup_thumbnail(&img_path), Some(Some(_))));

        // 损坏图片应写入失败负缓存，后续不再重复读盘解码
        let bad_img = dir.path().join("corrupt.png");
        std::fs::write(&bad_img, b"not-a-png").unwrap();
        assert!(cache.begin_thumbnail_load(&bad_img));
        assert!(!cache.finish_thumbnail_load(&bad_img));
        assert!(matches!(cache.lookup_thumbnail(&bad_img), Some(None)));
        assert!(!cache.begin_thumbnail_load(&bad_img));
    }
}
