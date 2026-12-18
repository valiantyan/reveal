use crate::model::FileEntry;
use crate::search::index::{SearchHit, SearchResultSet};
use crate::search::query::SearchQuery;
use jwalk::WalkDir;
use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// 指定文件夹多线程实时搜索（不受全局排除列表限制，支持输入防抖取消）
pub fn search_folder(
    root: &Path,
    query: &SearchQuery,
    limit: usize,
    cancel: &AtomicBool,
) -> SearchResultSet {
    let started = Instant::now();
    if query.is_empty() || !root.exists() {
        return SearchResultSet {
            hits: Vec::new(),
            total_matched: 0,
            elapsed_ms: 0.0,
        };
    }

    let pattern = if query.terms.is_empty() {
        None
    } else {
        Some(Pattern::new(
            &query.terms,
            CaseMatching::Smart,
            Normalization::Smart,
            AtomKind::Fuzzy,
        ))
    };
    let match_full_path = query.terms.contains('/');

    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let mut utf32_buf = Vec::with_capacity(256);
    let mut hits: Vec<SearchHit> = Vec::with_capacity(limit.min(256));
    let mut total_matched = 0usize;

    let walker = WalkDir::new(root).skip_hidden(false).follow_links(false);

    for entry_res in walker {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(entry) = entry_res else {
            continue;
        };
        let path = entry.path();
        if path == root {
            continue;
        }

        let is_dir = entry.file_type().is_dir();
        let is_symlink = entry.file_type().is_symlink();
        let name = entry.file_name().to_string_lossy().into_owned();
        let ext = if is_dir {
            None
        } else {
            path.extension()
                .map(|e| e.to_string_lossy().to_lowercase())
        };
        let (size, modified) = match entry.metadata() {
            Ok(m) => (if is_dir { 0 } else { m.len() }, m.modified().ok()),
            Err(_) => (0, None),
        };

        if !query.matches_filters(is_dir, ext.as_deref(), size) {
            continue;
        }

        let matched = if let Some(pat) = &pattern {
            utf32_buf.clear();
            let hay = Utf32Str::new(&name, &mut utf32_buf);
            if !match_full_path
                && let Some(score) = pat.score(hay, &mut matcher)
            {
                Some(score.saturating_add(100))
            } else {
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy();
                utf32_buf.clear();
                let rel_hay = Utf32Str::new(&rel, &mut utf32_buf);
                pat.score(rel_hay, &mut matcher)
            }
        } else {
            Some(1)
        };

        if let Some(score) = matched {
            total_matched += 1;
            let file_entry = FileEntry {
                path,
                is_hidden: name.starts_with('.'),
                name,
                is_dir,
                is_symlink,
                size,
                modified,
                extension: ext,
            };
            hits.push(SearchHit {
                entry: file_entry,
                score,
            });
            if hits.len() > limit * 4 {
                hits.sort_by_key(|a| std::cmp::Reverse(a.score));
                hits.truncate(limit * 2);
            }
        }
    }

    hits.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.entry.is_dir.cmp(&a.entry.is_dir))
            .then_with(|| a.entry.name.len().cmp(&b.entry.name.len()))
    });
    hits.truncate(limit);

    SearchResultSet {
        hits,
        total_matched,
        elapsed_ms: started.elapsed().as_secs_f32() * 1000.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn scoped_folder_search_finds_inside_excluded_dirs() {
        let dir = tempdir().unwrap();
        let nm = dir.path().join("node_modules/demo");
        std::fs::create_dir_all(&nm).unwrap();
        std::fs::write(nm.join("index.ts"), "export {}").unwrap();

        let cancel = AtomicBool::new(false);
        let res = search_folder(
            &dir.path().join("node_modules"),
            &SearchQuery::parse("index ext:ts"),
            50,
            &cancel,
        );
        assert_eq!(res.hits.len(), 1);
        assert_eq!(res.hits[0].entry.name, "index.ts");
    }
}
