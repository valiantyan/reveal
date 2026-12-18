use gpui::RenderImage;
use image::{Frame, RgbaImage};
use parking_lot::Mutex;
use smallvec::smallvec;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// macOS 原生文件图标与图片缩略图双级缓存
#[derive(Default)]
pub struct IconCache {
    icons: Mutex<HashMap<String, Arc<RenderImage>>>,
    thumbnails: Mutex<HashMap<PathBuf, Arc<RenderImage>>>,
    inflight_thumbs: Mutex<HashSet<PathBuf>>,
}

impl IconCache {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// 同步获取（并按扩展名或路径缓存）macOS 原生文件/目录图标
    pub fn icon_for_path(&self, path: &Path, is_dir: bool) -> Option<Arc<RenderImage>> {
        let key = icon_cache_key(path, is_dir);
        if let Some(cached) = self.icons.lock().get(&key) {
            return Some(Arc::clone(cached));
        }

        let img = load_macos_icon_render_image(path, 32)?;
        let arc = Arc::new(img);
        let mut guard = self.icons.lock();
        if guard.len() > 512 {
            guard.clear();
        }
        guard.insert(key, Arc::clone(&arc));
        Some(arc)
    }

    pub fn get_thumbnail(&self, path: &Path) -> Option<Arc<RenderImage>> {
        self.thumbnails.lock().get(path).cloned()
    }

    /// 标记缩略图请求并同步解码（供 GPUI background_executor 调用）
    pub fn load_thumbnail_if_needed(&self, path: &Path) -> bool {
        if self.thumbnails.lock().contains_key(path) {
            return false;
        }
        {
            let mut inflight = self.inflight_thumbs.lock();
            if !inflight.insert(path.to_path_buf()) {
                return false;
            }
        }
        let loaded = if let Some(img) = decode_thumbnail(path, 160) {
            let mut guard = self.thumbnails.lock();
            if guard.len() > 256 {
                guard.clear();
            }
            guard.insert(path.to_path_buf(), Arc::new(img));
            true
        } else {
            false
        };
        self.inflight_thumbs.lock().remove(path);
        loaded
    }

    pub fn is_thumbnail_inflight(&self, path: &Path) -> bool {
        self.inflight_thumbs.lock().contains(path)
    }
}

fn icon_cache_key(path: &Path, is_dir: bool) -> String {
    if is_dir {
        if path.extension().and_then(|e| e.to_str()) == Some("app") {
            return format!("app:{}", path.display());
        }
        return "dir".to_string();
    }
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) if !ext.is_empty() => format!("ext:{}", ext.to_lowercase()),
        _ => "file:generic".to_string(),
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
    let reader = image::ImageReader::open(path).ok()?;
    let dyn_img = reader.decode().ok()?;
    let thumb = dyn_img.thumbnail(max_dim, max_dim).to_rgba8();
    Some(rgba_to_gpui_render_image(thumb))
}

#[cfg(target_os = "macos")]
fn load_macos_icon_render_image(path: &Path, size_px: u32) -> Option<RenderImage> {
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSWorkspace};
    use objc2_foundation::{NSDictionary, NSSize, NSString};

    let path_str = path.to_str()?;
    let ns_path = NSString::from_str(path_str);
    let workspace = NSWorkspace::sharedWorkspace();
    let image = workspace.iconForFile(&ns_path);
    image.setSize(NSSize::new(size_px as f64, size_px as f64));

    let tiff_data = image.TIFFRepresentation()?;
    let rep = NSBitmapImageRep::imageRepWithData(&tiff_data)?;
    let props = NSDictionary::new();
    let png_data = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props)
    }?;
    let bytes = unsafe { png_data.as_bytes_unchecked() };
    let decoded = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).ok()?;
    let resized = decoded
        .resize_exact(size_px, size_px, image::imageops::FilterType::Triangle)
        .to_rgba8();
    Some(rgba_to_gpui_render_image(resized))
}

#[cfg(not(target_os = "macos"))]
fn load_macos_icon_render_image(_path: &Path, _size_px: u32) -> Option<RenderImage> {
    None
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn load_native_macos_icon_and_thumbnail() {
        let dir = tempdir().unwrap();
        let cache = IconCache::new();
        let dir_icon = cache.icon_for_path(dir.path(), true);
        assert!(dir_icon.is_some(), "应能通过 NSWorkspace 获取 macOS 原生目录图标");

        // 创建一张最小合法 PNG 并验证异步缩略图解码
        let img_path = dir.path().join("sample.png");
        let img = image::RgbaImage::from_pixel(32, 32, image::Rgba([255, 0, 0, 255]));
        img.save(&img_path).unwrap();
        assert!(cache.load_thumbnail_if_needed(&img_path));
        assert!(cache.get_thumbnail(&img_path).is_some());
    }
}
