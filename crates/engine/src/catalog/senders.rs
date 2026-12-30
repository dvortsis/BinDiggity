use super::{SqliteCatalog, repository::persistence};
use bindiggity_contracts::{ContentType, ContractError};
use rusqlite::Connection;
use std::collections::HashMap;

#[derive(Debug, PartialEq, Eq)]
enum Segment {
    Plain(String),
    Wrapped(String),
}

fn bracket_close(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '<' => Some('>'),
        '[' => Some(']'),
        '{' => Some('}'),
        '“' => Some('”'),
        '«' => Some('»'),
        '（' => Some('）'),
        '＜' => Some('＞'),
        '［' => Some('］'),
        '【' => Some('】'),
        '｛' => Some('｝'),
        _ => None,
    }
}

fn is_close(c: char) -> bool {
    matches!(
        c,
        ')' | '>' | ']' | '}' | '”' | '»' | '）' | '＞' | '］' | '】' | '｝'
    )
}

fn is_delim(c: char) -> bool {
    c.is_whitespace() || bracket_close(c).is_some() || is_close(c) || matches!(c, '"' | ',' | ';')
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clean_raw(raw: &str) -> String {
    let decoded = if raw.contains("=?") {
        crate::jobs::header_text::decode_header_text(raw.as_bytes())
    } else {
        raw.to_owned()
    };
    let mut s = decoded.to_lowercase();
    if [
        "&amp;", "&lt;", "&gt;", "&quot;", "&apos;", "&#34;", "&#39;", "&#60;", "&#62;",
    ]
    .iter()
    .any(|entity| s.contains(entity))
    {
        s = s
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&#34;", "\"")
            .replace("&#39;", "'")
            .replace("&#60;", "<")
            .replace("&#62;", ">")
            // Decode ampersands last so &amp;lt; stays literal &lt;.
            .replace("&amp;", "&");
    }
    let cleaned: String = s
        .chars()
        .filter_map(|c| match c {
            '\u{00AD}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}' => None,
            c if c.is_control() && !c.is_whitespace() => Some(' '),
            c => Some(c),
        })
        .collect();
    collapse(&cleaned)
}

fn needs_quoting(s: &str, forbid_at: bool) -> bool {
    s.starts_with(['\'', '‘'])
        || s.ends_with(['\'', '’'])
        || s.chars().any(|c| {
            matches!(c, ',' | ';' | '"' | '\\')
                || bracket_close(c).is_some()
                || is_close(c)
                || (forbid_at && c == '@')
        })
}

fn escape_quoted(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn unescape_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Find the byte index immediately after the matching closing quote starting at byte 0 (`"`).
fn scan_double_quoted(s: &str) -> Option<usize> {
    let mut iter = s.char_indices();
    if iter.next()?.1 != '"' {
        return None;
    }
    let mut escaped = false;
    for (i, c) in iter {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '"' {
            return Some(i + c.len_utf8());
        }
    }
    None
}

/// Find the byte index immediately after the matching closing `\"` starting at byte 0 (`\"`).
fn scan_escaped_quoted(s: &str) -> Option<usize> {
    if !s.starts_with("\\\"") {
        return None;
    }
    let bytes = s.as_bytes();
    let mut i = 2;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'"' {
                return Some(i + 2);
            }
            if bytes[i + 1] == b'\\' {
                i += 2;
                continue;
            }
        }
        i += 1;
    }
    None
}

/// Find the byte index immediately after the matching closing bracket starting at byte 0.
fn scan_bracket(s: &str) -> Option<usize> {
    let mut iter = s.char_indices();
    let first = iter.next()?.1;
    let mut stack = vec![bracket_close(first)?];
    let mut in_quote = false;
    let mut escaped = false;
    for (i, c) in iter {
        if in_quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_quote = false;
            }
            continue;
        }
        if c == '"' {
            in_quote = true;
        } else if let Some(close) = bracket_close(c) {
            stack.push(close);
        } else if is_close(c) {
            if stack.pop() != Some(c) {
                return None;
            }
            if stack.is_empty() {
                return Some(i + c.len_utf8());
            }
        }
    }
    None
}

/// Find the byte index immediately after a single-quoted segment starting at byte 0 (`open`),
/// only if the closing `close` is followed by end-of-string, whitespace, or a delimiter.
fn scan_single_quoted(s: &str, open: char, close: char) -> Option<usize> {
    let mut iter = s.char_indices().peekable();
    if iter.next()?.1 != open {
        return None;
    }
    while let Some((i, c)) = iter.next() {
        if c == close {
            let next_ok = iter.peek().is_none_or(|&(_, next)| is_delim(next));
            return next_ok.then_some(i + c.len_utf8());
        }
    }
    None
}

/// Recursively peel balanced outer wrappers only when the leading opener matches the trailing closer.
fn peel_wrappers(mut s: String) -> String {
    loop {
        let trimmed = s.trim();
        if trimmed.len() != s.len() {
            s = trimmed.to_owned();
        }
        if s.starts_with("\\\"")
            && let Some(end) = scan_escaped_quoted(&s)
            && end == s.len()
        {
            s = unescape_quoted(&s[2..end - 2]);
            continue;
        }
        if s.starts_with('"')
            && let Some(end) = scan_double_quoted(&s)
            && end == s.len()
        {
            s = unescape_quoted(&s[1..end - 1]);
            continue;
        }
        if s.starts_with('\'')
            && let Some(end) = scan_single_quoted(&s, '\'', '\'')
            && end == s.len()
        {
            s = s[1..end - 1].to_owned();
            continue;
        }
        if s.starts_with('‘')
            && let Some(end) = scan_single_quoted(&s, '‘', '’')
            && end == s.len()
        {
            s = s['‘'.len_utf8()..end - '’'.len_utf8()].to_owned();
            continue;
        }
        if let Some(first) = s.chars().next()
            && bracket_close(first).is_some()
            && let Some(end) = scan_bracket(&s)
            && end == s.len()
        {
            let close_len = bracket_close(first).map_or(1, char::len_utf8);
            s = s[first.len_utf8()..end - close_len].to_owned();
            continue;
        }
        return collapse(&s);
    }
}

fn parse_segments(s: &str) -> Option<Vec<Segment>> {
    let mut segments = Vec::new();
    let mut plain = String::new();
    let flush = |plain: &mut String, segments: &mut Vec<Segment>| {
        if !plain.is_empty() {
            segments.push(Segment::Plain(std::mem::take(plain)));
        }
    };
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        let c = rest.chars().next()?;
        if c.is_whitespace() {
            flush(&mut plain, &mut segments);
            i += c.len_utf8();
        } else if matches!(c, ',' | ';') || is_close(c) {
            return None;
        } else if let Some(close) = bracket_close(c) {
            flush(&mut plain, &mut segments);
            let end = scan_bracket(rest)?;
            let inner = peel_wrappers(rest[c.len_utf8()..end - close.len_utf8()].to_owned());
            if !inner.is_empty() {
                segments.push(Segment::Wrapped(inner));
            }
            i += end;
        } else if c == '"' {
            let was_empty = plain.is_empty();
            flush(&mut plain, &mut segments);
            let end = scan_double_quoted(rest)?;
            if was_empty && rest[end..].starts_with('@') {
                let local = unescape_quoted(&rest[1..end - 1]);
                let after_at = &rest[end..];
                let dom_len = after_at.find(is_delim).unwrap_or(after_at.len());
                segments.push(Segment::Plain(format!("{local}{}", &after_at[..dom_len])));
                i += end + dom_len;
                continue;
            }
            let inner = peel_wrappers(unescape_quoted(&rest[1..end - 1]));
            if !inner.is_empty() {
                segments.push(Segment::Wrapped(inner));
            }
            i += end;
        } else if rest.starts_with("\\\"")
            && let Some(end) = scan_escaped_quoted(rest)
        {
            flush(&mut plain, &mut segments);
            let inner = peel_wrappers(unescape_quoted(&rest[2..end - 2]));
            if !inner.is_empty() {
                segments.push(Segment::Wrapped(inner));
            }
            i += end;
        } else if (c == '\'' || c == '‘')
            && plain.is_empty()
            && let Some(end) = scan_single_quoted(rest, c, if c == '\'' { '\'' } else { '’' })
        {
            let close_len = if c == '\'' { 1 } else { '’'.len_utf8() };
            let inner = peel_wrappers(rest[c.len_utf8()..end - close_len].to_owned());
            if !inner.is_empty() {
                segments.push(Segment::Wrapped(inner));
            }
            i += end;
        } else {
            plain.push(c);
            i += c.len_utf8();
        }
    }
    flush(&mut plain, &mut segments);
    Some(segments)
}

fn is_valid_address(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && !s.chars().any(|c| {
            c.is_whitespace()
                || matches!(
                    c,
                    '<' | '>'
                        | '('
                        | ')'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '"'
                        | '\''
                        | ','
                        | ';'
                        | ':'
                        | '\\'
                )
        })
}

fn push_phrase(phrases: &mut Vec<String>, phrase: String) {
    if !phrase.is_empty() && phrases.last().is_none_or(|last| last != &phrase) {
        phrases.push(phrase);
    }
}

fn normalize_address(s: &str) -> Option<&str> {
    let stripped = s.strip_prefix("mailto:").unwrap_or(s);
    is_valid_address(stripped).then_some(stripped)
}

/// A single mailbox or handle, never an address guessed from a list or a malformed header.
pub(super) fn identity(raw: &str) -> (String, Option<String>) {
    let normalized = clean_raw(raw);
    let fallback = || (normalized.clone(), None);
    let unwrapped = peel_wrappers(normalized.clone());
    let Some(segments) = parse_segments(&unwrapped) else {
        return fallback();
    };
    if unwrapped.contains('@') {
        let mut addr: Option<String> = None;
        let mut phrases = Vec::new();
        let mut pending_plain = Vec::new();
        let flush_plain = |pending: &mut Vec<String>, phrases: &mut Vec<String>| {
            if !pending.is_empty() {
                push_phrase(phrases, pending.join(" "));
                pending.clear();
            }
        };
        for seg in segments {
            let (is_plain, text) = match seg {
                Segment::Plain(t) => (true, t),
                Segment::Wrapped(t) => (false, t),
            };
            if text.contains('@') {
                let Some(address) = normalize_address(&text) else {
                    return fallback();
                };
                if let Some(existing) = &addr {
                    if existing != address {
                        return fallback();
                    }
                } else {
                    addr = Some(address.to_owned());
                }
                flush_plain(&mut pending_plain, &mut phrases);
            } else if is_plain {
                pending_plain.push(text);
            } else {
                flush_plain(&mut pending_plain, &mut phrases);
                push_phrase(&mut phrases, text);
            }
        }
        flush_plain(&mut pending_plain, &mut phrases);
        let Some(addr) = addr else {
            return fallback();
        };
        let name = phrases.join(" ");
        if name.is_empty() || name == addr {
            return (addr, None);
        }
        let label = if needs_quoting(&name, true) {
            format!("\"{}\" <{addr}>", escape_quoted(&name))
        } else {
            format!("{name} <{addr}>")
        };
        (addr, Some(label))
    } else {
        let mut groups = Vec::new();
        let mut pending_plain = Vec::new();
        let flush_plain = |pending: &mut Vec<String>, groups: &mut Vec<String>| {
            if !pending.is_empty() {
                push_phrase(groups, pending.join(" "));
                pending.clear();
            }
        };
        for seg in segments {
            match seg {
                Segment::Plain(t) => pending_plain.push(t),
                Segment::Wrapped(t) => {
                    flush_plain(&mut pending_plain, &mut groups);
                    push_phrase(&mut groups, t);
                }
            }
        }
        flush_plain(&mut pending_plain, &mut groups);
        if groups.is_empty() {
            return fallback();
        }
        let mut key = if needs_quoting(&groups[0], false) {
            format!("\"{}\"", escape_quoted(&groups[0]))
        } else {
            groups[0].clone()
        };
        for group in &groups[1..] {
            key.push(' ');
            if needs_quoting(group, false) {
                key.push_str(&format!("(\"{}\")", escape_quoted(group)));
            } else {
                key.push_str(&format!("({group})"));
            }
        }
        (key, None)
    }
}

pub(crate) fn key(raw: &str) -> String {
    identity(raw).0
}

pub(crate) fn register(db: &Connection) -> rusqlite::Result<()> {
    use rusqlite::functions::FunctionFlags;
    db.create_scalar_function(
        "sender_key",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| Ok(ctx.get_raw(0).as_str_or_null()?.map(key)),
    )
}

/// Parse once per distinct spelling. Prefer a named mailbox, then the
/// lexicographically first normalized label, independent of traversal order.
#[derive(Default)]
pub(super) struct Names {
    keys: HashMap<String, String>,
    labels: HashMap<String, String>,
}
impl Names {
    pub fn observe(&mut self, raw: &str) -> &str {
        if !self.keys.contains_key(raw) {
            let (key, label) = identity(raw);
            if let Some(label) = label {
                let best = self
                    .labels
                    .entry(key.clone())
                    .or_insert_with(|| label.clone());
                if label < *best {
                    *best = label;
                }
            }
            self.keys.insert(raw.to_owned(), key);
        }
        &self.keys[raw]
    }
    pub fn label<'a>(&'a self, key: &'a str) -> &'a str {
        self.labels.get(key).map_or(key, String::as_str)
    }
}

/// Exact candidate spellings for indexed file lookups, including NZB-only posters.
pub(super) fn variants(db: &Connection, raw: &str) -> Result<Vec<String>, ContractError> {
    db.prepare_cached(
        "SELECT normalized_sender FROM senders WHERE sender_key(normalized_sender)=?1
        UNION SELECT f.normalized_sender FROM nzb_file_groups n CROSS JOIN files f USING(file_id)
        WHERE sender_key(f.normalized_sender)=?1 UNION SELECT ?2 UNION SELECT ?1",
    )
    .and_then(|mut q| q.query_map((key(raw), raw), |r| r.get(0))?.collect())
    .map_err(persistence)
}

/// The most senders that one answer names.
pub const MAX_SENDERS: usize = 50;
/// Names that are looked at for one answer. Each needs a lookup for its files.
const CANDIDATES: usize = 2_000;

impl SqliteCatalog {
    /// Senders whose name or address contains `text`, in any case, for someone who is typing it.
    /// Those that begin with it come first. With a content type, only senders of such files:
    /// posts also name senders whose files are gone, or are of another type.
    pub fn senders_containing(
        &self,
        text: &str,
        content_type: Option<ContentType>,
        limit: usize,
    ) -> Result<Vec<String>, ContractError> {
        let db = self.checkout_reader()?;
        find(&db, text, content_type, limit.min(MAX_SENDERS)).map_err(persistence)
    }
}

fn find(
    db: &Connection,
    text: &str,
    content_type: Option<ContentType>,
    limit: usize,
) -> rusqlite::Result<Vec<String>> {
    let text = text.trim().to_lowercase();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    // One small row for each sender, read from the index of the names.
    let mut named = db.prepare_cached(
        "SELECT normalized_sender FROM senders WHERE instr(lower(normalized_sender),?1)>0
         ORDER BY instr(normalized_sender,?1)>1,normalized_sender LIMIT ?2",
    )?;
    let names = named.query_map((&text, CANDIDATES as i64), |r| r.get::<_, String>(0))?;
    // The index leaves out unidentified files, so nothing says quickly who posted those.
    let indexed = content_type.filter(|ty| *ty != ContentType::Unidentified);
    let mut posted = db.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM files INDEXED BY idx_files_browse_sender
           WHERE content_type=?1 AND content_type<>'unidentified' AND normalized_sender=?2)",
    )?;
    let mut found = Vec::new();
    let mut display = Names::default();
    let mut unique = std::collections::HashSet::new();
    for name in names {
        let name = name?;
        let wanted = match indexed {
            Some(ty) => posted.query_row((super::content_type_name(ty), &name), |r| r.get(0))?,
            None => true,
        };
        if wanted {
            let key = display.observe(&name);
            if found.len() < limit && unique.insert(key.to_owned()) {
                found.push(key.to_owned());
            }
        }
    }
    Ok(found
        .iter()
        .map(|key| display.label(key).to_owned())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_round_trip(raw: &str) {
        let (k, lbl) = identity(raw);
        assert_eq!(key(&k), k, "key not idempotent for {raw:?} -> {k:?}");
        if let Some(label) = &lbl {
            assert_eq!(
                key(label),
                k,
                "label {label:?} did not round-trip to key {k:?} for {raw:?}"
            );
        }
    }

    #[test]
    fn labels_are_stable_and_ambiguous_addresses_stay_distinct() {
        let variants = [
            "Zed <alice@example.com>",
            "Alice  Smith <ALICE@example.com>",
            "alice@example.com (Alice Smith)",
            "<alice@example.com>",
        ];
        for order in [variants, {
            let mut reversed = variants;
            reversed.reverse();
            reversed
        }] {
            let mut names = Names::default();
            for raw in order {
                assert_round_trip(raw);
                assert_eq!(names.observe(raw), "alice@example.com");
            }
            assert_eq!(
                names.label("alice@example.com"),
                "alice smith <alice@example.com>"
            );
        }
        assert_eq!(key(" Anon   POSTER "), "anon poster");
        assert_round_trip(" Anon   POSTER ");
        for raw in [
            "bob@x <alice@example.com>",
            "alice@example.com (other@x)",
            "alice@example.com>",
            "alice@example.com, bob",
            "alice@example.com (bad",
            "alice <example.com>",
        ] {
            assert_round_trip(raw);
            assert_ne!(key(raw), "alice@example.com", "{raw:?}");
        }
    }

    #[test]
    fn wrappers_orders_quotes_and_repeated_addresses_merge() {
        let alice_variants = [
            "Alice <alice@example.com>",
            "Alice (alice@example.com)",
            "alice@example.com <Alice>",
            "alice@example.com (Alice)",
            "<alice@example.com> (Alice)",
            "(Alice) <alice@example.com>",
            "(Alice) alice@example.com",
            "Alice [alice@example.com]",
            "alice@example.com [Alice]",
            "Alice {alice@example.com}",
            "Alice<alice@example.com>",
            "Alice(alice@example.com)",
            "alice@example.com(Alice)",
            "alice@example.com<Alice>",
            "Alice < alice@example.com >",
            "Alice ( alice@example.com )",
            "'Alice' <alice@example.com>",
            "\\\"Alice\\\" <alice@example.com>",
            "\"Alice\" <alice@example.com>",
            "Alice <alice@example.com> (Alice)",
            "Alice (alice) <alice@example.com>",
            "alice@example.com (Alice) (Alice)",
            "Alice ( ) <alice@example.com>",
            "alice@example.com (alice@example.com)",
            "alice@example.com <alice@example.com>",
            "\"alice@example.com\" <alice@example.com>",
            "<alice@example.com> (alice@example.com)",
        ];
        for raw in alice_variants {
            assert_round_trip(raw);
            assert_eq!(key(raw), "alice@example.com", "{raw:?}");
        }
        assert_eq!(
            identity("Alice <alice@example.com> (Alice)").1.as_deref(),
            Some("alice <alice@example.com>")
        );
        assert_eq!(identity("alice@example.com (alice@example.com)").1, None);
        assert_eq!(identity("alice@example.com <alice@example.com>").1, None);

        // Quotes, commas, nested brackets, apostrophes, and comments.
        for (raw, expected_key, expected_label) in [
            (
                "\"Smith, Alice\" <alice@example.com>",
                "alice@example.com",
                Some("\"smith, alice\" <alice@example.com>"),
            ),
            (
                "\"Alice (NYC)\" <alice@example.com>",
                "alice@example.com",
                Some("\"alice (nyc)\" <alice@example.com>"),
            ),
            (
                "Alice <alice@example.com> (via news)",
                "alice@example.com",
                Some("alice via news <alice@example.com>"),
            ),
            (
                "Alice (via news) <alice@example.com>",
                "alice@example.com",
                Some("alice via news <alice@example.com>"),
            ),
            (
                "Alice <alice@example.com> (nested (ok))",
                "alice@example.com",
                Some("\"alice nested (ok)\" <alice@example.com>"),
            ),
            (
                "O'Brien <obrien@example.com>",
                "obrien@example.com",
                Some("o'brien <obrien@example.com>"),
            ),
            (
                "Bob's Photos (bob@example.com)",
                "bob@example.com",
                Some("bob's photos <bob@example.com>"),
            ),
            (
                "\"a \\\"b\\\" c\" <x@y>",
                "x@y",
                Some("\"a \\\"b\\\" c\" <x@y>"),
            ),
        ] {
            assert_round_trip(raw);
            let (k, lbl) = identity(raw);
            assert_eq!(k, expected_key, "{raw:?}");
            assert_eq!(lbl.as_deref(), expected_label, "{raw:?}");
        }
        // Unquoted apostrophe inside name stays distinct from unrelated wrappers,
        // and double-quote variants still match.
        assert_eq!(key("'Alice' (alice@example.com)"), "alice@example.com");
        assert_eq!(
            identity("\"Smith, Alice\" (alice@example.com)"),
            identity("\"Smith, Alice\" <alice@example.com>")
        );
    }

    #[test]
    fn non_email_handles_merge_across_wrappers() {
        for raw in [
            "Alice",
            "(Alice)",
            "<Alice>",
            "[Alice]",
            "{Alice}",
            "\"Alice\"",
            "'Alice'",
            "Alice (Alice)",
            "Alice <Alice>",
            "Alice ()",
        ] {
            assert_round_trip(raw);
            assert_eq!(identity(raw), ("alice".into(), None), "{raw:?}");
        }
        for raw in [
            "Alice (example.com)",
            "Alice <example.com>",
            "Alice [example.com]",
            "(Alice) <example.com>",
            "\"Alice\" (example.com)",
        ] {
            assert_round_trip(raw);
            assert_eq!(
                identity(raw),
                ("alice (example.com)".into(), None),
                "{raw:?}"
            );
        }
        assert_ne!(key("alice (example.com)"), key("alice@example.com"));
        for raw in ["\"smith, alice\" (example.com)", "alice (a) b)"] {
            assert_round_trip(raw);
        }
        assert_round_trip("alice (a) (b)");
        assert_ne!(key("alice (a) (b)"), key("alice (a)"));
    }

    #[test]
    fn sender_entities_decode_once_with_or_without_encoded_delimiters() {
        let raw = "Tom &amp; Jerry <hello@email.com>";
        // Catalog labels use the same lowercase normalization as sender keys.
        assert_eq!(
            identity(raw),
            (
                "hello@email.com".into(),
                Some("tom & jerry <hello@email.com>".into())
            )
        );
        assert_eq!(identity(raw), identity("Tom & Jerry <hello@email.com>"));
        assert_eq!(
            identity(raw),
            identity("&quot;Tom &amp; Jerry&quot; &lt;hello@email.com&gt;")
        );
        assert_eq!(
            clean_raw("O&#39;Neil &amp; O&apos;Brien"),
            "o'neil & o'brien"
        );
        assert_eq!(clean_raw("&amp;lt;hello&amp;gt;"), "&lt;hello&gt;");
        assert_round_trip(raw);
    }

    #[test]
    fn real_world_usenet_variants_merge_cleanly() {
        for raw in [
            "hello@email.com (hello)",
            "hello@email.com <hello>",
            "hello@email.com  (hello)",
            "hello <hello@email.com>",
            "hello (hello@email.com)",
            "<hello@email.com> (hello)",
            "hello@email.com\u{200B} (hello)",
            "hello@email.com\u{00A0} (hello)",
            "\"hello <hello@email.com>\"",
            "\"hello@email.com (hello)\"",
            "(=?UTF-8?Q?hello?=) <hello@email.com>",
            "=?UTF-8?Q?Hello?= <hello@email.com>",
            "=?UTF-8?B?SGVsbG8=?= (hello@email.com)",
            "hello &lt;hello@email.com&gt;",
            "&quot;hello&quot; &lt;hello@email.com&gt;",
            "\"hello\"@email.com",
            "Hello <mailto:hello@email.com>",
            "“Hello” <hello@email.com>",
            "Hello（hello@email.com）",
        ] {
            assert_round_trip(raw);
            assert_eq!(key(raw), "hello@email.com", "{raw:?}");
        }
        assert_round_trip("'<hello@email.com>'");
        assert_eq!(
            identity("'<hello@email.com>'"),
            ("hello@email.com".into(), None)
        );
        assert_round_trip("\"hello\"@email.com");
        assert_eq!(
            identity("\"hello\"@email.com"),
            ("hello@email.com".into(), None)
        );
        assert_round_trip("O’Brien <obrien@example.com>");
        assert_eq!(
            identity("O’Brien <obrien@example.com>"),
            (
                "obrien@example.com".into(),
                Some("o’brien <obrien@example.com>".into())
            )
        );
        assert_round_trip("hello@email.com, bob");
        assert_ne!(key("hello@email.com, bob"), "hello@email.com");
        assert_round_trip("\"Smith, Alice\"");
        assert_eq!(
            identity("\"Smith, Alice\""),
            ("\"smith, alice\"".into(), None)
        );
        assert_round_trip("Alice <bad:alice@example.com>");
        assert_ne!(key("Alice <bad:alice@example.com>"), "alice@example.com");
    }
}
