#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKindFilter {
    Dir,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SearchQuery {
    pub raw: String,
    pub terms: String,
    pub ext: Option<String>,
    pub kind: Option<EntryKindFilter>,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
}

impl SearchQuery {
    pub fn parse(raw: &str) -> Self {
        let mut ext = None;
        let mut kind = None;
        let mut min_size = None;
        let mut max_size = None;
        let mut free_terms = Vec::new();

        for token in raw.split_whitespace() {
            let lower = token.to_lowercase();
            if let Some(rest) = lower.strip_prefix("ext:") {
                let cleaned = rest.trim_start_matches('.');
                if !cleaned.is_empty() {
                    ext = Some(cleaned.to_string());
                }
            } else if lower == "is:dir" || lower == "is:folder" {
                kind = Some(EntryKindFilter::Dir);
            } else if lower == "is:file" {
                kind = Some(EntryKindFilter::File);
            } else if let Some(rest) = lower.strip_prefix("size:>") {
                if let Some(bytes) = parse_size_spec(rest) {
                    min_size = Some(bytes);
                }
            } else if let Some(rest) = lower.strip_prefix("size:<") {
                if let Some(bytes) = parse_size_spec(rest) {
                    max_size = Some(bytes);
                }
            } else {
                free_terms.push(token);
            }
        }

        Self {
            raw: raw.to_string(),
            terms: free_terms.join(" "),
            ext,
            kind,
            min_size,
            max_size,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
            && self.ext.is_none()
            && self.kind.is_none()
            && self.min_size.is_none()
            && self.max_size.is_none()
    }

    pub fn matches_filters(&self, is_dir: bool, ext: Option<&str>, size: u64) -> bool {
        if let Some(k) = self.kind {
            match k {
                EntryKindFilter::Dir if !is_dir => return false,
                EntryKindFilter::File if is_dir => return false,
                _ => {}
            }
        }
        if let Some(expected_ext) = &self.ext {
            if is_dir {
                return false;
            }
            match ext {
                Some(e) if e.eq_ignore_ascii_case(expected_ext) => {}
                _ => return false,
            }
        }
        if let Some(min) = self.min_size
            && (is_dir || size < min)
        {
            return false;
        }
        if let Some(max) = self.max_size
            && (is_dir || size > max)
        {
            return false;
        }
        true
    }
}

fn parse_size_spec(s: &str) -> Option<u64> {
    let s = s.trim();
    let split_at = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let num: u64 = s[..split_at].parse().ok()?;
    let unit = s[split_at..].trim();
    let mult = match unit {
        "" | "b" => 1u64,
        "k" | "kb" => 1024,
        "m" | "mb" => 1024 * 1024,
        "g" | "gb" => 1024 * 1024 * 1024,
        _ => return None,
    };
    num.checked_mul(mult)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_mixed_query_tokens() {
        let q = SearchQuery::parse("search ext:.RS is:file size:>10kb");
        assert_eq!(q.terms, "search");
        assert_eq!(q.ext.as_deref(), Some("rs"));
        assert_eq!(q.kind, Some(EntryKindFilter::File));
        assert_eq!(q.min_size, Some(10 * 1024));
        assert!(q.matches_filters(false, Some("rs"), 20 * 1024));
        assert!(!q.matches_filters(false, Some("rs"), 5 * 1024));
        assert!(!q.matches_filters(true, None, 20 * 1024));
    }

    #[test]
    fn empty_query_detected() {
        assert!(SearchQuery::parse("   ").is_empty());
        assert!(!SearchQuery::parse("is:dir").is_empty());
    }
}
