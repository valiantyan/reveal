use std::path::PathBuf;

/// 统一解析用户输入的路径：支持首尾引号、终端反斜杠转义、`~` 家目录展开与多余尾斜杠归一化
pub fn parse_user_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return PathBuf::new();
    }

    let cleaned = if (trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2)
        || (trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
    {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        let mut out = String::with_capacity(trimmed.len());
        let mut chars = trimmed.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\\'
                && let Some(&next) = chars.peek()
                && matches!(next, ' ' | '\'' | '"' | '\\')
            {
                out.push(next);
                chars.next();
            } else {
                out.push(c);
            }
        }
        out
    };

    let expanded = if let Some(rest) = cleaned.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        home.join(rest)
    } else if cleaned == "~"
        && let Some(home) = dirs::home_dir()
    {
        home
    } else {
        PathBuf::from(cleaned)
    };

    let s = expanded.to_string_lossy();
    if s.len() > 1 && s.ends_with('/') {
        let stripped = s.trim_end_matches('/');
        if stripped.is_empty() {
            PathBuf::from("/")
        } else {
            PathBuf::from(stripped)
        }
    } else {
        expanded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_user_path_handles_quotes_escapes_tilde_and_trailing_slash() {
        assert_eq!(parse_user_path("   "), PathBuf::new());
        assert_eq!(
            parse_user_path("  '/Users/test/My Folder/'  "),
            PathBuf::from("/Users/test/My Folder")
        );
        assert_eq!(
            parse_user_path(r#""/tmp/hello world""#),
            PathBuf::from("/tmp/hello world")
        );
        assert_eq!(
            parse_user_path(r"/Users/test/My\ Folder/sub/"),
            PathBuf::from("/Users/test/My Folder/sub")
        );
        assert_eq!(parse_user_path("/"), PathBuf::from("/"));
        assert_eq!(parse_user_path("///"), PathBuf::from("/"));
        if let Some(home) = dirs::home_dir() {
            assert_eq!(parse_user_path("~"), home);
            assert_eq!(parse_user_path("~/Desktop/"), home.join("Desktop"));
        }
    }
}
