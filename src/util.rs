/// Quote a string for safe use inside `sh -c`.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:@%+,".contains(c))
    {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Turn a branch name into something usable as a directory or tmux session name.
/// `feat/login.page` -> `feat-login-page`.
pub fn sanitize(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() { "wt".to_string() } else { trimmed.to_string() }
}

/// Truncate to `max` chars, adding an ellipsis when cut.
pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// A name typed by the user, made safe for a tmux pane option: one line, no trailing `;`
/// (tmux would take it as a command separator), at most 40 chars.
pub fn clean_name(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let s: String = s.trim().chars().take(40).collect();
    s.trim_end_matches(|c: char| c == ';' || c.is_whitespace()).to_string()
}

/// Compact elapsed time: `12s`, `3m`, `2h`, `4d`.
pub fn ago(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86400),
    }
}

/// Truncate to `max` chars cutting the middle, so names that share a long prefix stay
/// distinguishable: `feat/checkout-retry-jitter` -> `feat/check…ry-jitter`.
pub fn truncate_middle(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    if max < 3 {
        return truncate(s, max);
    }
    let tail = max / 2;
    let head = max - 1 - tail;
    let mut out: String = s.chars().take(head).collect();
    out.push('…');
    out.extend(s.chars().skip(n - tail));
    out
}

/// Word-wrap to `width` chars; words longer than a line are split.
pub fn wrap(s: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in s.split_whitespace() {
        let mut word: Vec<char> = word.chars().collect();
        let cur_len = cur.chars().count();
        if cur_len > 0 && cur_len + 1 + word.len() > width {
            lines.push(std::mem::take(&mut cur));
        }
        while word.len() > width {
            lines.push(word.drain(..width).collect());
        }
        if word.is_empty() {
            continue;
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.extend(word);
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_only_when_needed() {
        assert_eq!(shell_quote("/a/b-c"), "/a/b-c");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn sanitizes_names() {
        assert_eq!(sanitize("feat/login.page"), "feat-login-page");
        assert_eq!(sanitize("ml-learning"), "ml-learning");
        assert_eq!(sanitize("..."), "wt");
    }

    #[test]
    fn formats_ago() {
        assert_eq!(ago(5), "5s");
        assert_eq!(ago(59), "59s");
        assert_eq!(ago(60), "1m");
        assert_eq!(ago(7200), "2h");
        assert_eq!(ago(90000), "1d");
    }

    #[test]
    fn truncates() {
        assert_eq!(truncate("abc", 5), "abc");
        assert_eq!(truncate("abcdef", 4), "abc…");
    }

    #[test]
    fn middle_truncation_keeps_siblings_distinct() {
        let a = truncate_middle("feat/checkout-payment-retry-backoff", 24);
        let b = truncate_middle("feat/checkout-payment-retry-jitter", 24);
        assert_ne!(a, b);
        assert_eq!(a.chars().count(), 24);
        assert!(a.starts_with("feat/") && a.ends_with("backoff"));
        assert_eq!(truncate_middle("abc", 3), "abc");
        assert_eq!(truncate_middle("abcdef", 0), "");
    }

    #[test]
    fn wraps_words_and_splits_long_ones() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("a abcdefgh", 4), ["a", "abcd", "efgh"]);
        assert!(wrap("", 5).is_empty());
    }
}
