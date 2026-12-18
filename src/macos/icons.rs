use gpui::RenderImage;
use image::{Frame, RgbaImage};
use parking_lot::Mutex;
use smallvec::smallvec;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// macOS 原生文件图标与图片缩略图双级缓存（支持失败负缓存与 `.app` 异步加载）
#[derive(Default)]
pub struct IconCache {
    icons: Mutex<HashMap<String, Option<Arc<RenderImage>>>>,
    inflight_icons: Mutex<HashSet<String>>,
    thumbnails: Mutex<HashMap<PathBuf, Option<Arc<RenderImage>>>>,
    inflight_thumbs: Mutex<HashSet<PathBuf>>,
}

impl IconCache {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn is_app_bundle(path: &Path, is_dir: bool) -> bool {
        is_dir && path.extension().and_then(|e| e.to_str()) == Some("app")
    }

    /// 返回 `Some(Some(img))` 表示命中有效图标，`Some(None)` 表示已记录失败负缓存，`None` 表示未加载
    pub fn lookup_icon(&self, path: &Path, is_dir: bool) -> Option<Option<Arc<RenderImage>>> {
        let key = icon_cache_key(path, is_dir);
        self.icons.lock().get(&key).cloned()
    }

    pub fn is_icon_inflight(&self, path: &Path, is_dir: bool) -> bool {
        let key = icon_cache_key(path, is_dir);
        self.inflight_icons.lock().contains(&key)
    }

    pub fn load_icon_if_needed(&self, path: &Path, is_dir: bool) -> bool {
        let key = icon_cache_key(path, is_dir);
        if self.icons.lock().contains_key(&key) {
            return false;
        }
        {
            let mut inflight = self.inflight_icons.lock();
            if !inflight.insert(key.clone()) {
                return false;
            }
        }
        let result = load_macos_icon_render_image(path, 32).map(Arc::new);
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

    pub fn icon_for_path_sync(&self, path: &Path, is_dir: bool) -> Option<Arc<RenderImage>> {
        if let Some(cached) = self.lookup_icon(path, is_dir) {
            return cached;
        }
        let result = load_macos_icon_render_image(path, 32).map(Arc::new);
        let mut guard = self.icons.lock();
        if guard.len() > 512 {
            guard.clear();
        }
        guard.insert(icon_cache_key(path, is_dir), result.clone());
        result
    }

    /// 返回 `Some(Some(img))` 命中有效缩略图，`Some(None)` 命中失败负缓存，`None` 未加载
    pub fn lookup_thumbnail(&self, path: &Path) -> Option<Option<Arc<RenderImage>>> {
        self.thumbnails.lock().get(path).cloned()
    }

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
        let result = decode_thumbnail(path, 160).map(Arc::new);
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
    use objc2_app_kit::{NSBitmapImageRep, NSWorkspace};
    use objc2_foundation::{NSSize, NSString};

    let path_str = path.to_str()?;
    let ns_path = NSString::from_str(path_str);
    let workspace = NSWorkspace::sharedWorkspace();
    let image = workspace.iconForFile(&ns_path);
    image.setSize(NSSize::new(size_px as f64, size_px as f64));

    let tiff_data = image.TIFFRepresentation()?;
    let rep = NSBitmapImageRep::imageRepWithData(&tiff_data)?;

    // 直接从 NSBitmapImageRep 读取原始交错像素缓冲，免去无意义的 PNG 压缩/解压往返
    if rep.isPlanar() {
        return None;
    }
    let w = rep.pixelsWide();
    let h = rep.pixelsHigh();
    let spp = rep.samplesPerPixel();
    let bpp = rep.bitsPerSample();
    let row_bytes = rep.bytesPerRow();
    let ptr = rep.bitmapData();

    if w > 0 && h > 0 && bpp == 8 && (spp == 4 || spp == 3) && !ptr.is_null() {
        let w = w as usize;
        let h = h as usize;
        let spp = spp as usize;
        let row_bytes = row_bytes as usize;
        let min_row_bytes = w.checked_mul(spp)?;
        let total_bytes = row_bytes.checked_mul(h)?;
        if row_bytes < min_row_bytes {
            return None;
        }
        let raw = unsafe { std::slice::from_raw_parts(ptr, total_bytes) };
        let mut rgba = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            let row = &raw[y * row_bytes..y * row_bytes + w * spp];
            if spp == 4 {
                rgba.extend_from_slice(row);
            } else {
                for rgb in row.as_chunks::<3>().0 {
                    rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
                }
            }
        }
        if let Some(buf) = RgbaImage::from_raw(w as u32, h as u32, rgba) {
            let resized = if buf.width() == size_px && buf.height() == size_px {
                buf
            } else {
                image::imageops::resize(
                    &buf,
                    size_px,
                    size_px,
                    image::imageops::FilterType::Triangle,
                )
            };
            return Some(rgba_to_gpui_render_image(resized));
        }
    }

    None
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
    fn load_native_macos_icon_thumbnail_and_negative_cache() {
        let dir = tempdir().unwrap();
        let cache = IconCache::new();
        let dir_icon = cache.icon_for_path_sync(dir.path(), true);
        assert!(
            dir_icon.is_some(),
            "应能直接从 NSBitmapImageRep 像素缓冲提取 macOS 原生目录图标"
        );

        let img_path = dir.path().join("sample.png");
        let img = image::RgbaImage::from_pixel(32, 32, image::Rgba([255, 0, 0, 255]));
        img.save(&img_path).unwrap();
        assert!(cache.load_thumbnail_if_needed(&img_path));
        assert!(matches!(cache.lookup_thumbnail(&img_path), Some(Some(_))));

        // 损坏图片应写入失败负缓存，后续不再重复读盘解码
        let bad_img = dir.path().join("corrupt.png");
        std::fs::write(&bad_img, b"not-a-png").unwrap();
        assert!(!cache.load_thumbnail_if_needed(&bad_img));
        assert!(matches!(cache.lookup_thumbnail(&bad_img), Some(None)));
    }
}
