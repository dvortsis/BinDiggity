use super::{SqliteCatalog, repository::persistence};
use bindiggity_contracts::{ContentType, ContractError};
use rusqlite::Connection;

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
        "SELECT normalized_sender FROM senders WHERE instr(normalized_sender,?1)>0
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
    for name in names {
        if found.len() >= limit {
            break;
        }
        let name = name?;
        let wanted = match indexed {
            Some(ty) => posted.query_row((super::content_type_name(ty), &name), |r| r.get(0))?,
            None => true,
        };
        if wanted {
            found.push(name);
        }
    }
    Ok(found)
}
