//! The providers' lists of newsgroups, held in memory for searching.
//!
//! A provider lists more than 100,000 newsgroups, and a search looks inside every name and
//! description. Read from the catalog, that takes longer than typing the next letter, above all
//! while a crawl keeps the drive busy.
use super::SqliteCatalog;
use super::directory::{DirectorySearchQuery, DirectorySort};
use super::repository::persistence;
use bindiggity_contracts::ContractError;
use memchr::memmem::Finder;
use rusqlite::Connection;
use std::{
    cmp::Reverse,
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

/// What one provider says about a newsgroup.
struct Offer {
    endpoint: i64,
    low_water: i64,
    high_water: i64,
    estimated_articles: i64,
    synced_at_utc: i64,
    description: Option<Box<str>>,
    /// Position in `DirectoryList::statuses`. Nearly all newsgroups have one of a few.
    status: u32,
}

struct Listed {
    name: Box<str>,
    /// Where its offers end. They start where those of the newsgroup before it end.
    offers_end: usize,
}

/// Every listed newsgroup, by name.
#[derive(Default)]
pub(super) struct DirectoryList {
    groups: Vec<Listed>,
    offers: Vec<Offer>,
    statuses: Vec<Box<str>>,
}

/// What the catalog knows about a newsgroup that the user added.
#[derive(Clone, Copy, Default)]
pub(super) struct Added {
    pub group_id: i64,
    pub followed: bool,
    pub crawled: bool,
    pub files: i64,
}

/// The offers for one newsgroup, put together.
pub(super) struct Found<'a> {
    pub name: &'a str,
    pub endpoints: Vec<i64>,
    pub low_water: i64,
    pub high_water: i64,
    pub estimated_articles: i64,
    pub synced_at_utc: i64,
    pub posting_status: &'a str,
    pub description: Option<&'a str>,
}

impl DirectoryList {
    fn load(db: &Connection) -> rusqlite::Result<Self> {
        let mut rows: Vec<(Box<str>, Offer)> = Vec::new();
        let mut statuses: Vec<Box<str>> = Vec::new();
        let mut known: HashMap<Box<str>, u32> = HashMap::new();
        let mut stmt = db.prepare(
            "SELECT group_name,endpoint_id,low_water,high_water,estimated_articles,synced_at_utc,
                    description,posting_status FROM newsgroup_directory",
        )?;
        let mut found = stmt.query([])?;
        while let Some(row) = found.next()? {
            let status = row.get_ref(7)?.as_str()?;
            let status = match known.get(status) {
                Some(&status) => status,
                None => {
                    let next = statuses.len() as u32;
                    statuses.push(status.into());
                    known.insert(status.into(), next);
                    next
                }
            };
            let offer = Offer {
                endpoint: row.get(1)?,
                low_water: row.get(2)?,
                high_water: row.get(3)?,
                estimated_articles: row.get(4)?,
                synced_at_utc: row.get(5)?,
                description: row.get_ref(6)?.as_str_or_null()?.map(Into::into),
                status,
            };
            rows.push((row.get_ref(0)?.as_str()?.into(), offer));
        }
        rows.sort_unstable_by(|(a, x), (b, y)| (a, x.endpoint).cmp(&(b, y.endpoint)));
        let mut list = Self {
            groups: Vec::new(),
            offers: Vec::with_capacity(rows.len()),
            statuses,
        };
        for (name, offer) in rows {
            list.offers.push(offer);
            let offers_end = list.offers.len();
            match list.groups.last_mut() {
                Some(last) if last.name == name => last.offers_end = offers_end,
                _ => list.groups.push(Listed { name, offers_end }),
            }
        }
        list.groups.shrink_to_fit();
        Ok(list)
    }

    /// The newsgroup at a position, as far as the chosen provider lists it.
    fn group(&self, position: usize, endpoint: Option<i64>) -> Option<Found<'_>> {
        let start = position
            .checked_sub(1)
            .map_or(0, |before| self.groups[before].offers_end);
        let group = &self.groups[position];
        let mut found: Option<Found<'_>> = None;
        for offer in &self.offers[start..group.offers_end] {
            if endpoint.is_some_and(|wanted| wanted != offer.endpoint) {
                continue;
            }
            let status = &*self.statuses[offer.status as usize];
            let description = offer.description.as_deref();
            match &mut found {
                None => {
                    found = Some(Found {
                        name: &group.name,
                        endpoints: vec![offer.endpoint],
                        low_water: offer.low_water,
                        high_water: offer.high_water,
                        estimated_articles: offer.estimated_articles,
                        synced_at_utc: offer.synced_at_utc,
                        posting_status: status,
                        description,
                    });
                }
                Some(found) => {
                    found.endpoints.push(offer.endpoint);
                    found.low_water = found.low_water.min(offer.low_water);
                    found.high_water = found.high_water.max(offer.high_water);
                    found.estimated_articles =
                        found.estimated_articles.max(offer.estimated_articles);
                    found.synced_at_utc = found.synced_at_utc.max(offer.synced_at_utc);
                    found.posting_status = found.posting_status.min(status);
                    found.description = found.description.or(description);
                }
            }
        }
        found
    }

    /// One page of the newsgroups that match, how many match, and when the newest of them was listed.
    pub(super) fn search(
        &self,
        query: &DirectorySearchQuery,
        added: &HashMap<String, Added>,
    ) -> (Vec<Found<'_>>, u64, Option<i64>) {
        let endpoint = query.endpoint_id.map(|id| id.get());
        let words: Vec<String> = query
            .q
            .iter()
            .flat_map(|q| q.split_whitespace())
            .map(str::to_ascii_lowercase)
            .collect();
        let words: Vec<Finder<'_>> = words.iter().map(|w| Finder::new(w.as_bytes())).collect();
        let (mut name, mut description) = (Vec::new(), Vec::new());
        let mut last_synced = None;
        let mut matches: Vec<((Closeness, i64), usize)> = Vec::new();
        for position in 0..self.groups.len() {
            let Some(group) = self.group(position, endpoint) else {
                continue;
            };
            let known = added.get(group.name);
            if query.followed_only && !known.is_some_and(|g| g.followed)
                || query.crawled_only && !known.is_some_and(|g| g.crawled)
                || query
                    .min_articles
                    .is_some_and(|least| (group.estimated_articles as u64) < least)
            {
                continue;
            }
            if !words.is_empty() {
                lowercase_into(&mut name, group.name);
                lowercase_into(&mut description, group.description.unwrap_or_default());
                if !(words.iter())
                    .all(|w| w.find(&name).is_some() || w.find(&description).is_some())
                {
                    continue;
                }
            }
            last_synced = last_synced.max(Some(group.synced_at_utc));
            let any = Closeness::Description;
            let rank = match query.sort {
                DirectorySort::NameAsc => (any, 0),
                DirectorySort::EstimatedArticlesDesc => (any, group.estimated_articles),
                DirectorySort::IndexedFilesDesc => (any, known.map_or(0, |g| g.files)),
                DirectorySort::BestMatch => {
                    let least_close = words.iter().map(|word| closeness(word, &name)).min();
                    (least_close.unwrap_or(any), group.estimated_articles)
                }
            };
            matches.push((rank, position));
        }
        // Positions are in the order of the names, which also decides between equals.
        if !matches!(query.sort, DirectorySort::NameAsc) {
            matches.sort_unstable_by_key(|&(rank, position)| (Reverse(rank), position));
        }
        let page = matches
            .iter()
            .skip(query.offset)
            .take(query.limit)
            .filter_map(|&(_, position)| self.group(position, endpoint))
            .collect();
        (page, matches.len() as u64, last_synced)
    }
}

/// How well a typed word fits a name, from worst to best.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Closeness {
    /// Only the description has it.
    Description,
    Inside,
    /// At the start of a part, as `trains` in `alt.binaries.trains`.
    StartsPart,
    StartsName,
    WholeName,
}

fn closeness(word: &Finder<'_>, name: &[u8]) -> Closeness {
    let mut best = Closeness::Description;
    for at in word.find_iter(name) {
        best = best.max(match at {
            0 if word.needle().len() == name.len() => Closeness::WholeName,
            0 => Closeness::StartsName,
            _ if matches!(name[at - 1], b'.' | b'-' | b'_') => Closeness::StartsPart,
            _ => Closeness::Inside,
        });
    }
    best
}

fn lowercase_into(buffer: &mut Vec<u8>, text: &str) {
    buffer.clear();
    buffer.extend_from_slice(text.as_bytes());
    buffer.make_ascii_lowercase();
}

/// The list as last read, and whether that is still the current one.
#[derive(Default)]
pub(super) struct DirectoryCache {
    /// Counts the changes to `newsgroup_directory`.
    changes: AtomicU64,
    list: Mutex<Option<(u64, Arc<DirectoryList>)>>,
}

impl DirectoryCache {
    /// Call after each commit that changed `newsgroup_directory`.
    pub(super) fn changed(&self) {
        self.changes.fetch_add(1, Ordering::SeqCst);
    }

    /// The current list. Whoever comes first reads it, and the others wait for that.
    pub(super) fn current(
        &self,
        catalog: &SqliteCatalog,
    ) -> Result<Arc<DirectoryList>, ContractError> {
        let mut held = self.list.lock().unwrap_or_else(|e| e.into_inner());
        // Counted before reading, so a change during the read makes the next caller read again.
        let changes = self.changes.load(Ordering::SeqCst);
        if let Some((at, list)) = &*held
            && *at == changes
        {
            return Ok(list.clone());
        }
        // Not both lists at once.
        *held = None;
        let list =
            Arc::new(catalog.with_reader(|db| DirectoryList::load(db).map_err(persistence))?);
        *held = Some((changes, list.clone()));
        Ok(list)
    }
}
