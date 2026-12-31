use super::{SqliteCatalog, repository::persistence};
use bindiggity_contracts::{ContentType, ContractError};
use rusqlite::Connection;
use std::{collections::HashMap, sync::RwLock};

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
    if let Some((first, rest)) = s.split_once('&') {
        // Only original ampersands start entities, just as in format.ts.
        let mut out = String::with_capacity(s.len());
        out.push_str(first);
        for part in rest.split('&') {
            let (ch, tail) = match part.split_once(';') {
                Some(("nbsp", tail)) => (' ', tail),
                Some(("lt" | "#60" | "#x3c", tail)) => ('<', tail),
                Some(("gt" | "#62" | "#x3e", tail)) => ('>', tail),
                Some(("quot" | "#34" | "#x22", tail)) => ('"', tail),
                Some(("apos" | "#39" | "#x27", tail)) => ('\'', tail),
                Some(("amp" | "#38" | "#x26", tail)) => ('&', tail),
                _ => ('&', part),
            };
            out.push(ch);
            out.push_str(tail);
        }
        s = out;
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

// Balanced punctuation inside a phrase, as in "Alice (NYC)", belongs to the name.
fn trim_name(name: &str) -> &str {
    let edge = |c: char| c.is_whitespace() || "\"'\x60()[]{}<>«»“”‘’*~|_-".contains(c);
    let original = name;
    let name = name.trim_start_matches(edge);
    let trimmed = name.trim_end_matches(|c| {
        edge(c)
            && !(is_close(c) && name.chars().any(|open| bracket_close(open) == Some(c)))
            && !(c == '"' && name.matches('"').count() >= 2)
    });
    if trimmed.is_empty() {
        original
    } else {
        trimmed
    }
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
        let joined = phrases.join(" ");
        let name = trim_name(&joined);
        if name.is_empty() || name == addr {
            return (addr, None);
        }
        let label = if needs_quoting(name, true) {
            format!("\"{}\" <{addr}>", escape_quoted(name))
        } else {
            format!("{name} <{addr}>")
        };
        (label.clone(), Some(label))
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
        // Each additional group is part of the handle, so punctuation between
        // groups (for instance the ampersand in "a& (b)") is significant.
        if let [group] = groups.as_mut_slice() {
            let trimmed = trim_name(group);
            if !trimmed.is_empty() && trimmed.len() != group.len() {
                *group = trimmed.to_owned();
            }
        }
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

fn encode_q_word(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2 + 12);
    out.push_str("=?utf-8?q?");
    for b in s.bytes() {
        match b {
            b' ' => out.push('_'),
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' => out.push(b as char),
            _ => out.push_str(&format!("={b:02X}")),
        }
    }
    out.push_str("?=");
    out
}

/// Returns a verified spelling whose single-pass `key()` reproduces `canonical`.
pub(crate) fn predicate_spelling(canonical: &str) -> Option<String> {
    if key(canonical) == canonical {
        return Some(canonical.to_owned());
    }
    let amp = canonical.replace('&', "&amp;");
    let doubled = format!("{amp} {amp}");
    let q_amp = encode_q_word(&amp);
    let q_doubled = encode_q_word(&doubled);
    [amp, doubled, q_amp, q_doubled]
        .into_iter()
        .find(|cand| key(cand) == canonical)
}

/// Prefers an observed raw spelling when it round-trips to `canonical`.
pub(crate) fn predicate_spelling_with(
    canonical: &str,
    observed_raw: Option<&str>,
) -> Option<String> {
    if key(canonical) == canonical {
        return Some(canonical.to_owned());
    }
    if let Some(raw) = observed_raw
        && key(raw) == canonical
    {
        return Some(raw.to_owned());
    }
    predicate_spelling(canonical)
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
    raws: HashMap<String, String>,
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
            let best_raw = self
                .raws
                .entry(key.clone())
                .or_insert_with(|| raw.to_owned());
            if raw < best_raw.as_str() {
                *best_raw = raw.to_owned();
            }
            self.keys.insert(raw.to_owned(), key);
        }
        &self.keys[raw]
    }
    pub fn merge(
        &mut self,
        other: Self,
        check: &mut dyn FnMut() -> Result<(), ContractError>,
    ) -> Result<(), ContractError> {
        for (i, (raw, key)) in other.keys.into_iter().enumerate() {
            if i > 0 && i.is_multiple_of(4096) {
                check()?;
            }
            self.keys.insert(raw, key);
        }
        for (i, (key, label)) in other.labels.into_iter().enumerate() {
            if i > 0 && i.is_multiple_of(4096) {
                check()?;
            }
            let best = self.labels.entry(key).or_insert_with(|| label.clone());
            if label < *best {
                *best = label;
            }
        }
        for (i, (key, raw)) in other.raws.into_iter().enumerate() {
            if i > 0 && i.is_multiple_of(4096) {
                check()?;
            }
            let best = self.raws.entry(key).or_insert_with(|| raw.clone());
            if raw < *best {
                *best = raw;
            }
        }
        Ok(())
    }

    pub fn raw_spelling(&self, key: &str) -> Option<&str> {
        self.raws.get(key).map(String::as_str)
    }

    pub fn label<'a>(&'a self, key: &'a str) -> &'a str {
        self.labels.get(key).map_or(key, String::as_str)
    }
}

/// Literal `VALUES` seeds for loose skip-scans over `idx_files_browse_sender`.
/// `None` when `content_type` is `Unidentified` (excluded from the partial index).
pub(super) fn indexed_sender_cte(content_type: Option<ContentType>) -> Option<&'static str> {
    match content_type {
        Some(ContentType::Unidentified) => None,
        Some(ContentType::Photos) => Some("VALUES ('photos','')"),
        Some(ContentType::Videos) => Some("VALUES ('videos','')"),
        Some(ContentType::Archives) => Some("VALUES ('archives','')"),
        Some(ContentType::Nzb) => Some("VALUES ('nzb','')"),
        None => Some("VALUES ('photos',''),('videos',''),('archives',''),('nzb','')"),
    }
}

#[derive(Default)]
pub(crate) struct SenderDictionary {
    state: RwLock<Option<SenderDictState>>,
    #[cfg(test)]
    rebuilds: std::sync::atomic::AtomicU64,
}

struct SenderDictState {
    catalog_revision: i64,
    by_key: HashMap<String, Vec<String>>,
    all_spellings: Vec<String>,
    // Only spellings absent from senders need an origin check for autocomplete.
    file_only: HashMap<String, u8>,
}

impl SenderDictState {
    fn read(db: &Connection, catalog_revision: i64) -> Result<Self, ContractError> {
        let seed = indexed_sender_cte(None).expect("all indexed kinds");
        let sql = format!(
            "WITH RECURSIVE names(kind, name) AS (
                {seed}
                UNION ALL
                SELECT kind, (
                    SELECT normalized_sender FROM files INDEXED BY idx_files_browse_sender
                    WHERE content_type <> 'unidentified' AND content_type = names.kind
                      AND normalized_sender > names.name
                    ORDER BY normalized_sender LIMIT 1
                )
                FROM names WHERE name IS NOT NULL
            )
            SELECT name,kind FROM names WHERE name IS NOT NULL AND name <> ''
            UNION SELECT normalized_sender,'sender' FROM senders
            UNION SELECT f.normalized_sender,'nzb_only' FROM nzb_file_groups n CROSS JOIN files f USING(file_id)
              WHERE f.normalized_sender IS NOT NULL
            ORDER BY 1"
        );
        let mut state = Self {
            catalog_revision,
            by_key: HashMap::new(),
            all_spellings: Vec::new(),
            file_only: HashMap::new(),
        };
        let mut q = db.prepare_cached(&sql).map_err(persistence)?;
        let mut rows = q.query([]).map_err(persistence)?;
        let mut from_senders = false;
        while let Some(row) = rows.next().map_err(persistence)? {
            let name: String = row.get(0).map_err(persistence)?;
            let source: String = row.get(1).map_err(persistence)?;
            if state.all_spellings.last() != Some(&name) {
                state
                    .by_key
                    .entry(key(&name))
                    .or_default()
                    .push(name.clone());
                state.all_spellings.push(name.clone());
                from_senders = false;
            }
            if source == "sender" {
                state.file_only.remove(&name);
                from_senders = true;
            } else if !from_senders {
                *state.file_only.entry(name).or_default() |= match source.as_str() {
                    "photos" => 1,
                    "videos" => 2,
                    "archives" => 4,
                    "nzb" => 8,
                    _ => 0,
                };
            }
        }
        Ok(state)
    }
}

impl SenderDictionary {
    pub fn clear(&self) {
        *self.state.write().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub fn note_added(&self, new_revision: i64, senders: impl IntoIterator<Item = String>) {
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        let Some(state) = guard
            .as_mut()
            .filter(|s| s.catalog_revision.checked_add(1) == Some(new_revision))
        else {
            return;
        };
        let mut added = false;
        for name in senders {
            if name.is_empty() {
                continue;
            }
            state.file_only.remove(&name);
            let variants = state.by_key.entry(key(&name)).or_default();
            if let Err(pos) = variants.binary_search(&name) {
                variants.insert(pos, name.clone());
                state.all_spellings.push(name);
                added = true;
            }
        }
        if added {
            state.all_spellings.sort_unstable();
        }
        state.catalog_revision = new_revision;
    }

    #[cfg(test)]
    pub fn rebuild_count(&self) -> u64 {
        self.rebuilds.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn with_state<T>(
        &self,
        db: &Connection,
        f: impl FnOnce(&SenderDictState) -> T,
    ) -> Result<T, ContractError> {
        let rev = super::repository::publication(db)
            .map_err(persistence)?
            .catalog_revision;
        {
            let guard = self.state.read().unwrap_or_else(|e| e.into_inner());
            if let Some(state) = guard.as_ref().filter(|s| s.catalog_revision == rev) {
                return Ok(f(state));
            }
        }
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        if let Some(state) = guard.as_ref().filter(|s| s.catalog_revision == rev) {
            return Ok(f(state));
        }
        let state = SenderDictState::read(db, rev)?;
        #[cfg(test)]
        self.rebuilds
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(f(guard.insert(state)))
    }

    pub(super) fn has_canonical_key(
        &self,
        db: &Connection,
        canonical: &str,
    ) -> Result<bool, ContractError> {
        self.with_state(db, |state| state.by_key.contains_key(canonical))
    }

    pub fn variants_for(
        &self,
        db: &Connection,
        raws: &[&str],
        _content_type: Option<ContentType>,
    ) -> Result<Vec<String>, ContractError> {
        let keys: Vec<_> = raws.iter().map(|raw| key(raw)).collect();
        let mut out = self.variants_for_canonical(db, &keys)?;
        out.extend(raws.iter().map(|raw| raw.to_string()));
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }

    /// Branch keys have already been decoded. They need not be spellings of themselves.
    pub(super) fn variants_for_canonical(
        &self,
        db: &Connection,
        keys: &[String],
    ) -> Result<Vec<String>, ContractError> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        self.with_state(db, |state| {
            let mut out = Vec::new();
            for canonical in keys {
                if let Some(variants) = state.by_key.get(canonical) {
                    out.extend_from_slice(variants);
                }
                // The skip-scan starts strictly after the empty spelling.
                if canonical.is_empty() {
                    out.push(String::new());
                }
            }
            out.sort_unstable();
            out.dedup();
            out
        })
    }

    pub(super) fn matching(
        &self,
        db: &Connection,
        pattern: &str,
        limit: usize,
    ) -> Result<Option<Vec<String>>, ContractError> {
        let pattern = crate::query::pattern::Pattern::parse(pattern)?;
        self.with_state(db, |state| {
            let found: Vec<_> = state
                .all_spellings
                .iter()
                .filter(|s| pattern.matches(s))
                .take(limit + 1)
                .cloned()
                .collect();
            (found.len() <= limit).then_some(found)
        })
    }

    fn candidates(
        &self,
        db: &Connection,
        text: &str,
        kind: Option<ContentType>,
    ) -> Result<Vec<String>, ContractError> {
        let mask = match kind {
            None => 15,
            Some(ContentType::Photos) => 1,
            Some(ContentType::Videos) => 2,
            Some(ContentType::Archives) => 4,
            Some(ContentType::Nzb) => 8,
            Some(ContentType::Unidentified) => 0,
        };
        self.with_state(db, |state| {
            let (mut prefix, mut other) = (Vec::new(), Vec::new());
            for name in &state.all_spellings {
                // SQLite lower() folds ASCII only. Traverse in binary order within each class.
                let Some(pos) = name.to_ascii_lowercase().find(text) else {
                    continue;
                };
                if state
                    .file_only
                    .get(name)
                    .is_some_and(|bits| bits & mask == 0)
                {
                    continue;
                }
                if pos == 0 {
                    prefix.push(name);
                    if prefix.len() == CANDIDATES {
                        break;
                    }
                } else if other.len() < CANDIDATES {
                    other.push(name);
                }
            }
            prefix
                .into_iter()
                .chain(other)
                .take(CANDIDATES)
                .cloned()
                .collect()
        })
    }
}

/// Exact candidate spellings for indexed file lookups, covering `files` via
/// `idx_files_browse_sender` skip-scan as well as `senders` and NZB-only posters.
pub(super) fn variants_for(
    db: &Connection,
    raws: &[&str],
    content_type: Option<ContentType>,
) -> Result<Vec<String>, ContractError> {
    if raws.is_empty() {
        return Ok(Vec::new());
    }
    let mut keys: Vec<String> = raws.iter().map(|r| key(r)).collect();
    keys.sort();
    keys.dedup();
    let mut out = variants_for_canonical(db, &keys, content_type)?;
    out.extend(raws.iter().map(|raw| raw.to_string()));
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

pub(super) fn variants_for_canonical(
    db: &Connection,
    keys: &[String],
    content_type: Option<ContentType>,
) -> Result<Vec<String>, ContractError> {
    let keys_json = serde_json::to_string(keys).map_err(persistence)?;
    let sql = match indexed_sender_cte(content_type) {
        Some(seed) => format!(
            "WITH RECURSIVE names(kind, name) AS (
                {seed}
                UNION ALL
                SELECT kind, (
                    SELECT normalized_sender FROM files INDEXED BY idx_files_browse_sender
                    WHERE content_type <> 'unidentified' AND content_type = names.kind
                      AND normalized_sender > names.name
                    ORDER BY normalized_sender LIMIT 1
                )
                FROM names WHERE name IS NOT NULL
            )
            SELECT DISTINCT name FROM names
              WHERE name IS NOT NULL
                AND sender_key(name) IN (SELECT value FROM json_each(?1))
            UNION SELECT normalized_sender FROM senders
              WHERE sender_key(normalized_sender) IN (SELECT value FROM json_each(?1))
            UNION SELECT f.normalized_sender FROM nzb_file_groups n CROSS JOIN files f USING(file_id)
              WHERE f.normalized_sender IS NOT NULL
                AND sender_key(f.normalized_sender) IN (SELECT value FROM json_each(?1))"
        ),
        None => "SELECT normalized_sender FROM senders
              WHERE sender_key(normalized_sender) IN (SELECT value FROM json_each(?1))
            UNION SELECT f.normalized_sender FROM nzb_file_groups n CROSS JOIN files f USING(file_id)
              WHERE f.normalized_sender IS NOT NULL
                AND sender_key(f.normalized_sender) IN (SELECT value FROM json_each(?1))"
            .to_owned(),
    };
    db.prepare_cached(&sql)
        .and_then(|mut q| q.query_map([&keys_json], |r| r.get(0))?.collect())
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
        let text = text.trim().to_lowercase();
        if text.is_empty() {
            return Ok(Vec::new());
        }
        let db = self.checkout_reader()?;
        let tx = db.unchecked_transaction().map_err(persistence)?;
        let names = self.sender_dict.candidates(&tx, &text, content_type)?;
        find(&tx, names, content_type, limit.min(MAX_SENDERS)).map_err(persistence)
    }
}

fn find(
    db: &Connection,
    names: Vec<String>,
    content_type: Option<ContentType>,
    limit: usize,
) -> rusqlite::Result<Vec<String>> {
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
                assert_eq!(names.observe(raw), key(raw));
            }
            assert_eq!(
                names.label("alice smith <alice@example.com>"),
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
        ];
        for raw in alice_variants {
            assert_round_trip(raw);
            assert_eq!(key(raw), "alice <alice@example.com>", "{raw:?}");
        }
        let alice_variants = [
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
        for (raw, expected_key) in [
            (
                "\"Smith, Alice\" <alice@example.com>",
                "\"smith, alice\" <alice@example.com>",
            ),
            (
                "\"Alice (NYC)\" <alice@example.com>",
                "\"alice (nyc)\" <alice@example.com>",
            ),
            (
                "Alice <alice@example.com> (via news)",
                "alice via news <alice@example.com>",
            ),
            (
                "Alice (via news) <alice@example.com>",
                "alice via news <alice@example.com>",
            ),
            (
                "Alice <alice@example.com> (nested (ok))",
                "\"alice nested (ok)\" <alice@example.com>",
            ),
            (
                "O'Brien <obrien@example.com>",
                "o'brien <obrien@example.com>",
            ),
            (
                "Bob's Photos (bob@example.com)",
                "bob's photos <bob@example.com>",
            ),
            ("\"a \\\"b\\\" c\" <x@y>", "\"a \\\"b\\\" c\" <x@y>"),
        ] {
            assert_round_trip(raw);
            let (k, lbl) = identity(raw);
            assert_eq!(k, expected_key, "{raw:?}");
            assert_eq!(lbl.as_deref(), Some(expected_key), "{raw:?}");
        }
        // Unquoted apostrophe inside name stays distinct from unrelated wrappers,
        // and double-quote variants still match.
        assert_eq!(
            key("'Alice' (alice@example.com)"),
            "alice <alice@example.com>"
        );
        assert_eq!(
            identity("\"Smith, Alice\" (alice@example.com)"),
            identity("\"Smith, Alice\" <alice@example.com>")
        );
    }

    #[test]
    fn named_senders_require_both_name_and_address() {
        let alice = key("Alice <shared@email.com>");
        assert_ne!(alice, key("Bob <shared@email.com>"));
        assert_ne!(alice, key("shared@email.com"));
        assert_ne!(key("Alice <alice@a.com>"), key("Alice <alice@b.com>"));
        assert_eq!(
            identity("alice@email.com (alice@email.com)"),
            ("alice@email.com".into(), None)
        );
        assert_eq!(
            key("~|-_:..Al-ice   O'Brien..:_-|~ <shared@email.com>"),
            ":..al-ice o'brien..: <shared@email.com>"
        );
        assert_eq!(key("alice@x <bob@y>"), "alice@x <bob@y>");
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
            "~~*Alice*~~",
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
                "tom & jerry <hello@email.com>".into(),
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
        assert_eq!(clean_raw("&amp;#38;"), "&#38;");
        assert_eq!(clean_raw("&#38;#x26;"), "&#x26;");
        assert_eq!(clean_raw("&amp;lt;"), "&lt;");
        assert_eq!(clean_raw("&#x3C;"), "<");
        assert_eq!(
            identity("&#x22;Tom&nbsp;&#x26;&nbsp;Jerry&#x22; &#x3c;hello@email.com&#x3e;"),
            (
                "tom & jerry <hello@email.com>".into(),
                Some("tom & jerry <hello@email.com>".into())
            )
        );
        assert_eq!(
            identity("O&#x27;Brien &#38; Co &#x3c;hello@email.com&#x3e;"),
            (
                "o'brien & co <hello@email.com>".into(),
                Some("o'brien & co <hello@email.com>".into())
            )
        );
        assert_eq!(clean_raw("&amp;#x3c;hello&amp;#x3e;"), "&#x3c;hello&#x3e;");
        assert_round_trip("&#x22;Tom&nbsp;&#x26;&nbsp;Jerry&#x22; &#x3c;hello@email.com&#x3e;");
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
            "hello@email.com  (  Hello  )",
            "\"Hello\" <HELLO@EMAIL.COM>",
            "[Hello] <hello@email.com>",
            "**Hello** <hello@email.com>",
            "Hello <mailto:hello@email.com>",
            "“Hello” <hello@email.com>",
            "Hello（hello@email.com）",
        ] {
            assert_round_trip(raw);
            assert_eq!(key(raw), "hello <hello@email.com>", "{raw:?}");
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
        assert_ne!(
            key("C++ <shared@example.com>"),
            key("C <shared@example.com>")
        );
        assert_eq!(key("*** <shared@example.com>"), "*** <shared@example.com>");
        assert_ne!(key("*** <shared@example.com>"), key("shared@example.com"));
        assert_round_trip("O’Brien <obrien@example.com>");
        assert_eq!(
            identity("O’Brien <obrien@example.com>"),
            (
                "o’brien <obrien@example.com>".into(),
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

    #[test]
    fn predicate_spelling_round_trips_non_idempotent_sender_keys() {
        for raw in [
            "a&amp;#38;",
            "a&#38;",
            "(a&amp;[b]) (a&amp;[b])",
            "(a[b]) (a[b])",
            "=?utf-8?q?=3D=3Futf-8=3Fq=3Fbob=3F=3D?=",
            "(=?utf-8?q?=3D=3Futf-8=3Fq=3F[b]=3F=3D?=) (=?utf-8?q?=3D=3Futf-8=3Fq=3F[b]=3F=3D?=)",
        ] {
            let canonical = key(raw);
            let spelling = predicate_spelling(&canonical)
                .unwrap_or_else(|| panic!("no spelling for raw={raw:?} canonical={canonical:?}"));
            assert_eq!(
                key(&spelling),
                canonical,
                "raw={raw:?} spelling={spelling:?}"
            );
            let from_raw = predicate_spelling_with(&canonical, Some(raw)).unwrap();
            assert_eq!(
                key(&from_raw),
                canonical,
                "raw={raw:?} from_raw={from_raw:?}"
            );
        }
    }
}
