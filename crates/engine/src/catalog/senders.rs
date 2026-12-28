use super::{SqliteCatalog, repository::persistence};
use bindiggity_contracts::{ContentType, ContractError};
use rusqlite::Connection;
use std::collections::HashMap;

/// A single mailbox, never an address guessed from a list or a malformed header.
pub(super) fn identity(raw: &str) -> (String, Option<String>) {
    let normalized = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let fallback = || (normalized.clone(), None);
    if normalized.matches('@').count() != 1 {
        return fallback();
    }
    let (address, name) = if let Some(prefix) = normalized.strip_suffix('>') {
        let Some((name, address)) = prefix.split_once('<') else {
            return fallback();
        };
        (address.trim(), name.trim())
    } else if let Some(prefix) = normalized.strip_suffix(')') {
        let Some((address, name)) = prefix.split_once('(') else {
            return fallback();
        };
        (address.trim(), name.trim())
    } else {
        (normalized.as_str(), "")
    };
    let Some((local, domain)) = address.split_once('@') else {
        return fallback();
    };
    if local.is_empty()
        || domain.is_empty()
        || address.contains([' ', '<', '>', '(', ')', '"', ',', ';', ':'])
        || name.contains(['<', '>', '(', ')'])
    {
        return fallback();
    }
    let name = name
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(name)
        .trim();
    if name.contains('"') {
        return fallback();
    }
    (
        address.to_owned(),
        (!name.is_empty()).then(|| format!("{name} <{address}>")),
    )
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
                assert_eq!(names.observe(raw), "alice@example.com");
            }
            assert_eq!(
                names.label("alice@example.com"),
                "alice smith <alice@example.com>"
            );
        }
        assert_eq!(key(" Anon   POSTER "), "anon poster");
        for raw in [
            "bob@x <alice@example.com>",
            "alice@example.com (other@x)",
            "alice@example.com>",
            "alice@example.com, bob",
            "alice@example.com (bad",
            "alice <example.com>",
        ] {
            assert_ne!(key(raw), "alice@example.com");
        }
    }
}
