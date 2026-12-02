//! Hyperlinks in terminal output.
//!
//! Two kinds of link are recognised:
//!
//! 1. **OSC 8 hyperlinks** — the shell (or a TUI) marked the cells with a URI.
//!    These are read straight off the cell (`GridRef::hyperlink_uri`), so the
//!    displayed text may be anything ("click here").
//! 2. **Plain-text URLs** — a URL printed as ordinary text (`https://…`,
//!    `www.…`, `mailto:`). There is no engine metadata for these, so the row is
//!    scanned and the span is mapped back to terminal columns.
//!
//! Only schemes that a desktop can actually open are accepted; this also keeps
//! a hostile program from making a click launch an arbitrary protocol handler.

/// A clickable link found on one terminal row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkSpan {
    /// Target the browser (or mail client) is asked to open.
    pub url: String,
    /// First terminal column covered by the link.
    pub start_col: usize,
    /// Last terminal column covered by the link (inclusive).
    pub end_col: usize,
}

/// Length a URL may occupy on one row; rows are short, this is only a guard.
const MAX_URL_BYTES: usize = 2048;

/// Prefixes that count as a URL when they appear as plain text.
const TEXT_SCHEMES: [&str; 7] = [
    "http://",
    "https://",
    "ftp://",
    "ftps://",
    "mailto:",
    "file://",
    "www.",
];

/// Schemes amux is willing to hand to the desktop.
///
/// Anything else (`javascript:`, `data:`, `ms-msdt:`, …) is ignored: a terminal
/// program must not be able to launch an arbitrary protocol handler with a
/// single Ctrl+click.
pub fn is_openable(url: &str) -> bool {
    let url = url.trim();
    if url.is_empty()
        || url.len() > MAX_URL_BYTES
        || url.chars().any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return false;
    }
    let lower = url.to_ascii_lowercase();
    ["http://", "https://", "ftp://", "ftps://", "mailto:", "file://"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

/// Find the URL that covers terminal column `col`.
///
/// `text` is the row's visible text; `char_cols[i]` is the terminal column of
/// `text`'s i-th character (a grapheme cluster may span several chars but only
/// the first cell). `None` means the pointer is not over a URL.
pub fn find_url_in(text: &str, char_cols: &[usize], col: usize) -> Option<LinkSpan> {
    if text.is_empty() || char_cols.is_empty() {
        return None;
    }
    let mut best: Option<LinkSpan> = None;
    for scheme in TEXT_SCHEMES {
        let mut search = 0;
        while let Some(rel) = text[search..].find(scheme) {
            let start = search + rel;
            search = start + scheme.len();

            // `www.` inside another scheme (`http://www.example`) is already
            // covered by that scheme; don't report it as a second link.
            if scheme == "www." && start > 0 {
                if let Some(prev) = text[..start].chars().next_back() {
                    if prev.is_ascii_alphanumeric() || matches!(prev, '-' | '_' | '.') {
                        continue;
                    }
                }
            }

            let end = url_end(text, start);
            if end <= start + scheme.len() {
                continue;
            }
            let Some((start_col, end_col)) = columns_for(text, char_cols, start, end) else {
                continue;
            };
            if col < start_col || col > end_col {
                continue;
            }
            let mut url = text[start..end].to_string();
            if url.starts_with("www.") {
                url.insert_str(0, "https://");
            }
            if !is_openable(&url) {
                continue;
            }
            let span = LinkSpan {
                url,
                start_col,
                end_col,
            };
            if best
                .as_ref()
                .map_or(true, |current| span.start_col < current.start_col)
            {
                best = Some(span);
            }
            break;
        }
    }
    best
}

/// End of the URL that starts at `start`, with sentence punctuation trimmed.
fn url_end(text: &str, start: usize) -> usize {
    let mut end = start;
    for (offset, ch) in text[start..].char_indices() {
        if offset > MAX_URL_BYTES {
            break;
        }
        // Whitespace and quoting/control characters terminate the URL. `)` and
        // friends are allowed here and trimmed below only when unbalanced.
        if ch.is_whitespace()
            || ch.is_control()
            || matches!(ch, '<' | '>' | '"' | '\'' | '`' | '|' | '\\' | '^')
        {
            break;
        }
        end = start + offset + ch.len_utf8();
    }
    trim_trailing(&text[start..end]) + start
}

/// Drop punctuation that a sentence put directly after a URL.
fn trim_trailing(url: &str) -> usize {
    let mut end = url.len();
    loop {
        let Some(last) = url[..end].chars().next_back() else {
            return 0;
        };
        let keep = match last {
            '.' | ',' | ';' | ':' | '!' | '?' => false,
            ')' => balanced(&url[..end], '(', ')'),
            ']' => balanced(&url[..end], '[', ']'),
            '}' => balanced(&url[..end], '{', '}'),
            _ => true,
        };
        if keep {
            return end;
        }
        end -= last.len_utf8();
    }
}

/// Whether a closing bracket has a matching opening bracket in the URL.
fn balanced(url: &str, open: char, close: char) -> bool {
    url.chars().filter(|&ch| ch == open).count()
        >= url.chars().filter(|&ch| ch == close).count()
}

/// Map a byte range in `text` to the terminal columns it covers.
fn columns_for(
    text: &str,
    char_cols: &[usize],
    start: usize,
    end: usize,
) -> Option<(usize, usize)> {
    let first = text[..start].chars().count();
    let last = text[..end].chars().count().checked_sub(1)?;
    let start_col = *char_cols.get(first)?;
    let end_col = *char_cols.get(last)?;
    Some((start_col, end_col))
}

#[cfg(test)]
mod tests {
    use super::{find_url_in, is_openable, LinkSpan};

    /// One column per char, for a row that has no wide graphemes.
    fn cols(text: &str) -> Vec<usize> {
        (0..text.chars().count()).collect()
    }

    fn find(text: &str, col: usize) -> Option<LinkSpan> {
        find_url_in(text, &cols(text), col)
    }

    #[test]
    fn finds_http_url_under_the_pointer() {
        let text = "see https://example.com/path?q=1 now";
        assert_eq!(
            find(text, 10),
            Some(LinkSpan {
                url: "https://example.com/path?q=1".to_string(),
                start_col: 4,
                end_col: 31,
            })
        );
        // Off the URL.
        assert_eq!(find(text, 0), None);
        assert_eq!(find(text, 35), None);
    }

    #[test]
    fn trims_sentence_punctuation_but_keeps_balanced_brackets() {
        let text = "(see https://example.com/a).";
        let span = find(text, 10).expect("url");
        assert_eq!(span.url, "https://example.com/a");

        let wiki = "https://en.wikipedia.org/wiki/Rust_(programming_language)";
        assert_eq!(
            find(wiki, 3).map(|span| span.url),
            Some(wiki.to_string())
        );
    }

    #[test]
    fn bare_www_is_opened_as_https() {
        let text = "visit www.example.org/docs today";
        assert_eq!(
            find(text, 8).map(|span| span.url),
            Some("https://www.example.org/docs".to_string())
        );
    }

    #[test]
    fn mailto_and_file_links_are_recognised() {
        assert!(find("mailto:someone@example.com", 3).is_some());
        assert!(find("file:///C:/tmp/a.txt", 3).is_some());
    }

    #[test]
    fn only_browser_schemes_are_openable() {
        assert!(is_openable("https://example.com"));
        assert!(is_openable("HTTP://EXAMPLE.COM"));
        assert!(is_openable("mailto:a@b.c"));
        assert!(!is_openable("javascript:alert(1)"));
        assert!(!is_openable("data:text/html,hi"));
        assert!(!is_openable("ms-msdt:/id PCWDiagnostic"));
        assert!(!is_openable("https://example.com/\ncalc"));
    }

    #[test]
    fn empty_and_out_of_span_rows_are_safe() {
        assert_eq!(find("", 0), None);
        assert_eq!(find("plain text", 4), None);
        assert_eq!(find_url_in("x", &[], 0), None);
    }
}
