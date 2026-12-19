use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub is_hidden: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub extension: Option<String>,
}

impl FileEntry {
    pub fn from_path(path: PathBuf) -> std::io::Result<Self> {
        let symlink_meta = std::fs::symlink_metadata(&path)?;
        let is_symlink = symlink_meta.file_type().is_symlink();
        let meta = if is_symlink {
            std::fs::metadata(&path).unwrap_or(symlink_meta)
        } else {
            symlink_meta
        };

        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let is_hidden = name.starts_with('.');
        let is_dir = meta.is_dir();
        let extension = if is_dir {
            None
        } else {
            path.extension()
                .map(|e| e.to_string_lossy().to_lowercase())
        };

        Ok(Self {
            path,
            name,
            is_dir,
            is_symlink,
            is_hidden,
            size: if is_dir { 0 } else { meta.len() },
            modified: meta.modified().ok(),
            extension,
        })
    }

    pub fn kind_label(&self) -> String {
        if self.is_dir {
            if self.name.ends_with(".app") {
                "应用程序".to_string()
            } else {
                "文件夹".to_string()
            }
        } else if let Some(ext) = &self.extension {
            format!("{} 文件", ext.to_uppercase())
        } else {
            "文稿".to_string()
        }
    }

    pub fn is_image(&self) -> bool {
        matches!(
            self.extension.as_deref(),
            Some("png" | "jpg" | "jpeg" | "webp" | "gif")
        )
    }

    /// 零 stat 系统调用判断是否为可进入浏览的目录（排除 macOS `.app` 应用包）
    pub fn is_browsable_dir(&self) -> bool {
        self.is_dir && !self.name.ends_with(".app")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SortColumn {
    #[default]
    Name,
    Size,
    Modified,
    Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SortOrder {
    #[default]
    Asc,
    Desc,
}

impl SortOrder {
    pub fn toggle(self) -> Self {
        match self {
            Self::Asc => Self::Desc,
            Self::Desc => Self::Asc,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SortSpec {
    pub column: SortColumn,
    pub order: SortOrder,
    pub dirs_first: bool,
}

impl Default for SortSpec {
    fn default() -> Self {
        Self {
            column: SortColumn::Name,
            order: SortOrder::Asc,
            dirs_first: true,
        }
    }
}

impl SortSpec {
    pub fn toggle_column(&mut self, column: SortColumn) {
        if self.column == column {
            self.order = self.order.toggle();
        } else {
            self.column = column;
            self.order = SortOrder::Asc;
        }
    }

    pub fn sort_entries(&self, entries: &mut [FileEntry]) {
        entries.sort_by(|a, b| self.compare(a, b));
    }

    pub fn compare(&self, a: &FileEntry, b: &FileEntry) -> Ordering {
        if self.dirs_first && a.is_dir != b.is_dir {
            return if a.is_dir {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }

        let primary = match self.column {
            SortColumn::Name => natural_cmp(&a.name, &b.name),
            SortColumn::Size => a.size.cmp(&b.size),
            SortColumn::Modified => a.modified.cmp(&b.modified),
            SortColumn::Kind => a
                .kind_label()
                .to_lowercase()
                .cmp(&b.kind_label().to_lowercase()),
        };

        let ordered = match self.order {
            SortOrder::Asc => primary,
            SortOrder::Desc => primary.reverse(),
        };

        ordered.then_with(|| natural_cmp(&a.name, &b.name))
    }
}

/// 大小写不敏感的自然排序（例如 file2 排在 file10 之前）
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();

    loop {
        match (ai.peek(), bi.peek()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(&ac), Some(&bc)) if ac.is_ascii_digit() && bc.is_ascii_digit() => {
                let an = take_number(&mut ai);
                let bn = take_number(&mut bi);
                match an.cmp(&bn) {
                    Ordering::Equal => continue,
                    non_eq => return non_eq,
                }
            }
            (Some(_), Some(_)) => {
                let ac = ai.next().unwrap().to_lowercase().next().unwrap_or_default();
                let bc = bi.next().unwrap().to_lowercase().next().unwrap_or_default();
                match ac.cmp(&bc) {
                    Ordering::Equal => continue,
                    non_eq => return non_eq,
                }
            }
        }
    }
}

fn take_number(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> u128 {
    let mut val: u128 = 0;
    while let Some(&c) = chars.peek() {
        if let Some(d) = c.to_digit(10) {
            val = val.saturating_mul(10).saturating_add(d as u128);
            chars.next();
        } else {
            break;
        }
    }
    val
}

pub fn format_size(bytes: u64, is_dir: bool) -> String {
    if is_dir {
        return "--".to_string();
    }
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} B", bytes)
    } else if value >= 100.0 {
        format!("{:.0} {}", value, UNITS[unit])
    } else {
        format!("{:.1} {}", value, UNITS[unit])
    }
}

pub fn format_time(time: Option<SystemTime>) -> String {
    let Some(t) = time else {
        return "--".to_string();
    };
    let dt: DateTime<Local> = t.into();
    let now = Local::now();
    if dt.date_naive() == now.date_naive() {
        format!("今天 {}", dt.format("%H:%M"))
    } else if dt.date_naive() == now.date_naive().pred_opt().unwrap_or(now.date_naive()) {
        format!("昨天 {}", dt.format("%H:%M"))
    } else if dt.format("%Y").to_string() == now.format("%Y").to_string() {
        dt.format("%m月%d日 %H:%M").to_string()
    } else {
        dt.format("%Y-%m-%d").to_string()
    }
}

pub fn display_dir_title(path: &Path) -> String {
    if let Some(home) = dirs::home_dir()
        && path == home
    {
        return "主目录".to_string();
    }
    if path == Path::new("/") {
        return "Macintosh HD".to_string();
    }
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mock_entry(name: &str, is_dir: bool, size: u64) -> FileEntry {
        FileEntry {
            path: PathBuf::from(format!("/tmp/{name}")),
            name: name.to_string(),
            is_dir,
            is_symlink: false,
            is_hidden: name.starts_with('.'),
            size,
            modified: None,
            extension: if is_dir {
                None
            } else {
                Path::new(name)
                    .extension()
                    .map(|s| s.to_string_lossy().to_lowercase())
            },
        }
    }

    #[test]
    fn sort_dirs_first_and_natural_order() {
        let mut entries = vec![
            mock_entry("file10.txt", false, 100),
            mock_entry("file2.txt", false, 200),
            mock_entry("zeta", true, 0),
            mock_entry("Alpha", true, 0),
        ];

        SortSpec::default().sort_entries(&mut entries);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "zeta", "file2.txt", "file10.txt"]);
    }

    #[test]
    fn sort_by_size_descending() {
        let mut entries = vec![
            mock_entry("small.bin", false, 10),
            mock_entry("big.bin", false, 10_000),
            mock_entry("folder", true, 0),
        ];
        let spec = SortSpec {
            column: SortColumn::Size,
            order: SortOrder::Desc,
            dirs_first: true,
        };
        spec.sort_entries(&mut entries);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["folder", "big.bin", "small.bin"]);
    }

    #[test]
    fn format_size_readable() {
        assert_eq!(format_size(0, true), "--");
        assert_eq!(format_size(512, false), "512 B");
        assert_eq!(format_size(2048, false), "2.0 KB");
        assert_eq!(format_size(5 * 1024 * 1024, false), "5.0 MB");
    }
}
