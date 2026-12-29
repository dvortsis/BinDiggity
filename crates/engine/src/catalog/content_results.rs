//! Gives files the type and the name that a look into them has brought to light.
//!
//! The name in the subject is kept (`content_checks.posted_name`), because later parts of the file
//! and copies in other newsgroups still come under it, and because the user may want to see it.

use super::auto_grouping::Retyping;
use super::content_checks::{MISSING, UNREADABLE, count_check, is_find, leave_queue};
use super::crawl_ingest::extension_of;
use super::read::content_type;
use super::repository::{persistence, publication};
use super::{SqliteCatalog, content_type_name};
use crate::unscramble::contents::{Contents, Format};
use crate::unscramble::names::{
    Clues, NameSource, better_name, clean_name, is_scrambled, random_stem, stem,
};
use bindiggity_contracts::{ContentType, ContractError, FileId};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Serialize;
use std::collections::BTreeMap;
use std::time::Instant;

/// Files with one random name that are read at a time.
const SIBLINGS: i64 = 5_000;
/// With this many files under its random name, the list of a repair set names them all by it.
const ENOUGH_SIBLINGS: usize = 2;

#[derive(Clone, Debug)]
pub enum Outcome {
    /// `in_post` is the name that the article itself gives the file.
    Read {
        contents: Box<Contents>,
        in_post: Option<String>,
    },
    /// No provider has the article any more.
    Missing,
    /// The article is damaged.
    Unreadable,
    /// The user has blocked the file since.
    Blocked,
}

#[derive(Clone, Debug)]
pub struct Checked {
    pub file: FileId,
    pub outcome: Outcome,
}

/// A file about which something was found out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Find {
    pub file_id: FileId,
    pub found: String,
    pub content_type: ContentType,
    pub name: Option<String>,
    pub posted_name: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ContentChanges {
    /// Files whose type or name is another one now.
    pub changed: usize,
    pub nzb: usize,
    pub archives: usize,
    pub named: usize,
    /// The user keeps these in a set of their own, so they stay what they were.
    pub kept: usize,
    pub finds: Vec<Find>,
}

/// What is known about one file from a look into it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ContentFacts {
    pub found: Option<String>,
    pub renamed: bool,
    pub posted_name: Option<String>,
    pub source: Option<String>,
    pub details: Option<serde_json::Value>,
    pub checked_at_utc: i64,
}

/// What the checks did on one day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct DayCounts {
    pub checked: u64,
    pub nzb: u64,
    pub archives: u64,
    pub named: u64,
    pub bytes: u64,
}

struct Stored {
    kind: ContentType,
    name: Option<String>,
    bytes: Option<i64>,
}

impl Stored {
    fn needs_name(&self) -> bool {
        self.name.as_deref().is_none_or(is_scrambled)
    }

    fn size_matches(&self, desc_bytes: Option<i64>) -> bool {
        match (self.bytes, desc_bytes) {
            (Some(known), Some(desc)) if desc > 0 => known == desc,
            _ => true,
        }
    }

    fn repaired_kind(&self, name: &str) -> ContentType {
        if self.kind == ContentType::Unidentified {
            crate::jobs::crawl::classify_extension(Some(name))
        } else {
            self.kind
        }
    }
}

fn format_agrees(format: Format, name: &str) -> bool {
    let Some(expected) = format.content_type().or(match format {
        Format::Photo => Some(ContentType::Photos),
        Format::Video => Some(ContentType::Videos),
        _ => None,
    }) else {
        return true;
    };
    crate::jobs::crawl::classify_extension(Some(name)) == expected
}

type Proven = (String, i64);

// Look up any matching FileDesc in the same read as the current file.
fn stored(
    tx: &Connection,
    file: i64,
    head: Option<&[u8]>,
) -> rusqlite::Result<Option<(Stored, Option<Proven>)>> {
    tx.prepare_cached(
        "SELECT f.content_type,f.display_filename,f.known_bytes,n.name,n.bytes
         FROM files f LEFT JOIN content_names n ON n.head_md5=?2
         WHERE f.file_id=?1",
    )?
    .query_row(params![file, head], |r| {
        let proven = match (r.get::<_, Option<String>>(3)?, r.get::<_, Option<i64>>(4)?) {
            (Some(name), Some(bytes)) => Some((name, bytes)),
            _ => None,
        };
        Ok((
            Stored {
                kind: content_type(r)?,
                name: r.get(1)?,
                bytes: r.get(2)?,
            },
            proven,
        ))
    })
    .optional()
}

/// Changes files, and with them the sets that they are in.
struct Changes<'a> {
    tx: &'a Transaction<'a>,
    revision: i64,
    now: i64,
    sets: BTreeMap<(&'static str, &'static str), Retyping<'a>>,
    result: ContentChanges,
}

impl<'a> Changes<'a> {
    fn new(tx: &'a Transaction<'a>) -> Result<Self, ContractError> {
        let revision = publication(tx)
            .map_err(persistence)?
            .catalog_revision
            .checked_add(1)
            .ok_or_else(|| persistence("catalog revision overflow"))?;
        Ok(Self {
            tx,
            revision,
            now: jiff::Timestamp::now().as_second(),
            sets: BTreeMap::new(),
            result: ContentChanges::default(),
        })
    }

    /// Gives a file another type, another name or both. `false` if the user's own set keeps it.
    fn change(
        &mut self,
        file: i64,
        before: &Stored,
        kind: ContentType,
        name: Option<&str>,
        format: Option<Format>,
    ) -> Result<bool, ContractError> {
        let (old, new) = (content_type_name(before.kind), content_type_name(kind));
        if old != new
            && !Retyping::user_sets_of(self.tx, old, file)
                .map_err(persistence)?
                .is_empty()
        {
            return Ok(false);
        }
        let sets = match self.sets.entry((old, new)) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(Retyping::new(self.tx, self.revision, old, new)?)
            }
        };
        let run = |sql: &str, args: &[&dyn rusqlite::ToSql]| {
            (self.tx.prepare_cached(sql))
                .and_then(|mut q| q.execute(args))
                .map_err(persistence)
        };
        run(
            "INSERT INTO files_fts(files_fts,rowid,display_filename,normalized_subject,normalized_sender)
             SELECT 'delete',file_id,display_filename,normalized_subject,normalized_sender
             FROM files WHERE file_id=?1",
            &[&file],
        )?;
        sets.leave(file)?;
        // Without a name, the contents still say what it is.
        let extension = extension_of(name, kind).or_else(|| {
            let known = format?.extension()?.rsplit('.').next()?;
            name.is_none().then(|| known.to_owned())
        });
        run(
            "UPDATE files SET content_type=?2,display_filename=?3,extension=?4 WHERE file_id=?1",
            &[&file, &new, &name, &extension],
        )?;
        run(
            "INSERT INTO files_fts(rowid,display_filename,normalized_subject,normalized_sender)
             SELECT file_id,display_filename,normalized_subject,normalized_sender
             FROM files WHERE file_id=?1",
            &[&file],
        )?;
        sets.arrive(file)?;
        self.result.changed += 1;
        if name.is_some_and(|name| before.name.as_deref() != Some(name) && !is_scrambled(name)) {
            self.result.named += 1;
        }
        Ok(true)
    }

    /// Notes the new name of a file that was found through another one of its post.
    fn note_name(
        &self,
        file: i64,
        posted: Option<&str>,
        source: &str,
    ) -> Result<(), ContractError> {
        (self.tx)
            .prepare_cached(
                "INSERT INTO content_checks(file_id,renamed,posted_name,source,checked_at,posted_subject)
                 SELECT file_id,1,?2,?3,?4,CASE WHEN ?2 IS NULL AND single_part=0 THEN normalized_subject END
                 FROM files WHERE file_id=?1
                 ON CONFLICT(file_id) DO UPDATE SET source=excluded.source,
                    posted_name=CASE WHEN renamed THEN posted_name ELSE excluded.posted_name END,
                    posted_subject=coalesce(posted_subject,excluded.posted_subject),
                    renamed=1,head_md5=NULL",
            )
            .and_then(|mut q| q.execute(params![file, posted, source, self.now]))
            .map(drop)
            .map_err(persistence)
    }

    /// The other files that were posted under a random name, by the index of names.
    fn siblings(&self, posted: &str) -> rusqlite::Result<Vec<(i64, String)>> {
        // The dot after the name is followed by a slash in ASCII.
        let (from, to) = (format!("{posted}."), format!("{posted}/"));
        self.tx
            .prepare_cached(
                "SELECT file_id,display_filename FROM files
                 WHERE content_type='archives' AND content_type<>'unidentified'
                   AND display_filename>=?1 AND display_filename<?2 LIMIT ?3",
            )?
            .query_map(params![from, to, SIBLINGS], |r| Ok((r.get(0)?, r.get(1)?)))?
            .filter(|row| {
                (row.as_ref()).map_or(true, |(_, name): &(i64, String)| stem(name) == posted)
            })
            .collect()
    }

    /// The post has a title, which its other files can have too.
    fn learn_title(&self, posted: &str, title: &str, source: &str) -> Result<(), ContractError> {
        (self.tx)
            .prepare_cached(
                "INSERT INTO content_titles(posted_stem,title,source) VALUES(?1,?2,?3)
                 ON CONFLICT(posted_stem) DO UPDATE SET waiting=1",
            )
            .and_then(|mut q| q.execute([posted, title, source]))
            .map(drop)
            .map_err(persistence)
    }

    fn title_of(&self, posted: &str) -> rusqlite::Result<Option<String>> {
        self.tx
            .prepare_cached("SELECT title FROM content_titles WHERE posted_stem=?1")?
            .query_row([posted], |r| r.get(0))
            .optional()
    }

    /// Keeps the names of a repair set whose files were all posted under names of their own, and
    /// gives them to the files that have been looked into already.
    fn learn_names(
        &mut self,
        contents: &Contents,
        par2_enabled: bool,
    ) -> Result<(), ContractError> {
        use rusqlite::{params_from_iter, types::Value};
        // Bound both the number of parameters and the waiting rows held during a write.
        for chunk in contents.protects.chunks(32) {
            let files: Vec<_> = chunk.iter().filter(|f| !is_scrambled(&f.name)).collect();
            if files.is_empty() {
                continue;
            }
            let values = vec!["(?,?,?)"; files.len()].join(",");
            let args = files.iter().flat_map(|file| {
                [
                    Value::Blob(file.head_md5.to_vec()),
                    Value::Text(file.name.clone()),
                    Value::Integer(i64::try_from(file.bytes).unwrap_or(i64::MAX)),
                ]
            });
            self.tx
                .prepare_cached(&format!(
                    "INSERT OR REPLACE INTO content_names(head_md5,name,bytes) VALUES {values}"
                ))
                .and_then(|mut q| q.execute(params_from_iter(args)))
                .map_err(persistence)?;

            // Use the head index for at most 100 matches per descriptor. Read all
            // current names and types together before modifying the matching files.
            let heads = vec!["?"; files.len()].join(",");
            let sql = format!(
                "SELECT f.file_id,f.content_type,f.display_filename,f.known_bytes,n.name,n.bytes,c.found
                 FROM content_names n CROSS JOIN files f
                 JOIN content_checks c ON c.file_id=f.file_id
                 WHERE n.head_md5 IN ({heads}) AND f.file_id IN (
                    SELECT file_id FROM content_checks WHERE head_md5=n.head_md5 LIMIT 100)"
            );
            let waiting = self
                .tx
                .prepare_cached(&sql)
                .and_then(|mut q| {
                    q.query_map(
                        params_from_iter(files.iter().map(|f| &f.head_md5[..])),
                        |r| {
                            Ok((
                                r.get(0)?,
                                Stored {
                                    kind: content_type(r)?,
                                    name: r.get(2)?,
                                    bytes: r.get(3)?,
                                },
                                r.get::<_, String>(4)?,
                                r.get::<_, Option<i64>>(5)?,
                                r.get::<_, Option<String>>(6)?,
                            ))
                        },
                    )?
                    .collect::<rusqlite::Result<Vec<_>>>()
                })
                .map_err(persistence)?;
            for (id, before, name, desc_bytes, found) in waiting {
                if (!par2_enabled && before.kind != ContentType::Archives) || !before.needs_name() {
                    continue;
                }
                if !before.size_matches(desc_bytes) {
                    continue;
                }
                if let Some(format) = found.as_deref().and_then(Format::parse)
                    && !format_agrees(format, &name)
                {
                    continue;
                }
                if self.change(id, &before, before.repaired_kind(&name), Some(&name), None)? {
                    self.note_name(id, before.name.as_deref(), NameSource::Repair.as_str())?;
                }
            }
        }
        Ok(())
    }

    fn apply(
        &mut self,
        file: i64,
        contents: &Contents,
        in_post: Option<&str>,
        par2_enabled: bool,
    ) -> Result<(), ContractError> {
        let format = contents.format;
        let non_archive =
            par2_enabled && matches!(format, Format::Photo | Format::Video | Format::Other);
        let head = contents
            .head_md5
            .as_ref()
            .filter(|_| is_find(format) || non_archive);
        let Some((before, proven)) =
            stored(self.tx, file, head.map(|h| &h[..])).map_err(persistence)?
        else {
            return Ok(());
        };
        let proven = proven
            .filter(|(_, desc_bytes)| before.needs_name() && before.size_matches(Some(*desc_bytes)))
            .map(|(name, _)| name)
            .filter(|name| format_agrees(format, name));
        // A name that says something about its type is believed, whatever the start looks like.
        let mut kind = match format.content_type() {
            Some(kind) if [ContentType::Unidentified, kind].contains(&before.kind) => Some(kind),
            _ => None,
        };
        let posted_stem = before.name.as_deref().and_then(random_stem);
        let mut new_name = None;
        if non_archive {
            if let Some(name) = proven {
                kind = Some(before.repaired_kind(&name));
                new_name = Some((name, NameSource::Repair));
            }
        } else if let Some(kind) = kind {
            let known = match posted_stem.filter(|_| kind == ContentType::Archives) {
                Some(posted) => self.title_of(posted).map_err(persistence)?,
                None => None,
            };
            new_name = better_name(
                format,
                &Clues {
                    posted: before.name.as_deref(),
                    in_post,
                    title: known.as_deref().or(contents.title.as_deref()),
                    proven: proven.as_deref(),
                    volume: contents.volume,
                },
            );
        }
        let name =
            (new_name.as_ref().map(|(name, _)| name.clone())).or_else(|| before.name.clone());
        let mut renamed = false;
        let mut now = before.kind;
        if let Some(kind) = kind.filter(|&kind| kind != before.kind || new_name.is_some()) {
            if self.change(file, &before, kind, name.as_deref(), Some(format))? {
                renamed = new_name.is_some();
                now = kind;
            } else {
                self.result.kept += 1;
            }
        }
        let is_named = name.as_deref().is_some_and(|name| !is_scrambled(name));
        let details = (contents.nzb.as_ref())
            .map(serde_json::to_string)
            .transpose()
            .map_err(persistence)?;
        // Another file of the post may still tell its name.
        let head = contents
            .head_md5
            .filter(|_| (kind == Some(ContentType::Archives) || non_archive) && !is_named);
        (self.tx)
            .prepare_cached(
                "INSERT INTO content_checks(file_id,found,renamed,posted_name,source,head_md5,details,
                    checked_at,posted_subject)
                 SELECT file_id,?2,?3,?4,?5,?6,?7,?8,
                    CASE WHEN ?3 AND ?4 IS NULL AND single_part=0 THEN normalized_subject END
                 FROM files WHERE file_id=?1
                 ON CONFLICT(file_id) DO UPDATE SET found=excluded.found,
                    posted_subject=coalesce(posted_subject,excluded.posted_subject),
                    posted_name=CASE WHEN renamed THEN posted_name ELSE excluded.posted_name END,
                    renamed=max(renamed,excluded.renamed),source=coalesce(excluded.source,source),
                    head_md5=excluded.head_md5,details=excluded.details,checked_at=excluded.checked_at",
            )
            .and_then(|mut q| {
                q.execute(params![
                    file,
                    format.as_str(),
                    renamed,
                    before.name.as_deref().filter(|_| renamed),
                    new_name.as_ref().filter(|_| renamed).map(|(_, s)| s.as_str()),
                    head.as_ref().map(|head| &head[..]),
                    details,
                    self.now
                ])
            })
            .map_err(persistence)?;
        if kind.is_some() {
            match kind {
                Some(ContentType::Nzb) => self.result.nzb += 1,
                Some(ContentType::Archives) => self.result.archives += 1,
                _ => {}
            }
            self.result.finds.push(Find {
                file_id: FileId(file),
                found: format.as_str().to_owned(),
                content_type: now,
                name: name.clone().filter(|_| renamed).or(before.name.clone()),
                posted_name: before.name.clone(),
            });
        }
        if non_archive || kind != Some(ContentType::Archives) {
            return Ok(());
        }
        // A name that the post itself gives names only this file.
        let title = (new_name.as_ref())
            .filter(|(_, source)| matches!(source, NameSource::Contents | NameSource::Repair))
            .map(|(name, source)| (stem(name), source.as_str()))
            .filter(|(title, _)| !is_scrambled(title));
        let mut siblings = 0;
        if let (Some(posted), Some((title, source))) = (posted_stem, title) {
            let source = if format == Format::Par2 {
                NameSource::Repair.as_str()
            } else {
                source
            };
            self.learn_title(posted, title, source)?;
            let of_the_archive =
                |(_, name): &&(i64, String)| !name.to_lowercase().ends_with(".par2");
            let files = self.siblings(posted).map_err(persistence)?;
            siblings = files.iter().filter(of_the_archive).count();
        }
        if format == Format::Par2 && siblings < ENOUGH_SIBLINGS {
            self.learn_names(contents, par2_enabled)?;
        }
        Ok(())
    }

    fn finish(self) -> Result<ContentChanges, ContractError> {
        for (_, sets) in self.sets {
            sets.finish()?;
        }
        if self.result.changed > 0 {
            self.tx
                .execute(
                    "UPDATE catalog_meta SET catalog_revision=? WHERE id=1",
                    [self.revision],
                )
                .map_err(persistence)?;
        }
        Ok(self.result)
    }
}

fn count_day(
    tx: &Connection,
    day: i64,
    checked: usize,
    changes: &ContentChanges,
    bytes: u64,
) -> rusqlite::Result<()> {
    let count = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
    tx.prepare_cached(
        "INSERT INTO content_days(day,checked,nzb,archives,named,bytes) VALUES(?1,?2,?3,?4,?5,?6)
         ON CONFLICT(day) DO UPDATE SET checked=checked+?2,nzb=nzb+?3,archives=archives+?4,
            named=named+?5,bytes=bytes+?6",
    )?
    .execute(params![
        day,
        count(checked),
        count(changes.nzb),
        count(changes.archives),
        count(changes.named),
        i64::try_from(bytes).unwrap_or(i64::MAX)
    ])
    .map(drop)
}

impl SqliteCatalog {
    /// Stores what a look into some files has brought, in one transaction, and gives the files
    /// that were recognised their type and name. `day` is the user's date as one number, and
    /// `bytes` is what was fetched for it.
    pub fn record_content_checks(
        &self,
        checks: &[Checked],
        day: i64,
        bytes: u64,
    ) -> Result<ContentChanges, ContractError> {
        self.record_content_checks_with_par2(
            checks,
            day,
            bytes,
            crate::qol::par2_deobfuscation_enabled(),
        )
    }

    fn record_content_checks_with_par2(
        &self,
        checks: &[Checked],
        day: i64,
        bytes: u64,
        par2_enabled: bool,
    ) -> Result<ContentChanges, ContractError> {
        let mut handle = self.lock_after_others()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let mut changes = Changes::new(&tx)?;
        for check in checks {
            let file = check.file.get();
            let place = leave_queue(&tx, file).map_err(persistence)?;
            let mut is_found = false;
            match &check.outcome {
                Outcome::Read { contents, in_post } => {
                    changes.apply(file, contents, in_post.as_deref(), par2_enabled)?;
                    is_found = is_find(contents.format);
                }
                // It comes back when the user takes the block away and asks for it.
                Outcome::Blocked => continue,
                outcome => {
                    let found = match outcome {
                        Outcome::Missing => MISSING,
                        _ => UNREADABLE,
                    };
                    tx.prepare_cached(
                        "INSERT INTO content_checks(file_id,found,checked_at)
                         SELECT ?1,?2,?3 WHERE EXISTS (SELECT 1 FROM files WHERE file_id=?1)
                         ON CONFLICT(file_id) DO UPDATE SET found=coalesce(found,excluded.found),
                            checked_at=excluded.checked_at",
                    )
                    .and_then(|mut q| q.execute(params![file, found, changes.now]))
                    .map_err(persistence)?;
                }
            }
            if let Some(place) = place {
                count_check(&tx, place, is_found).map_err(persistence)?;
            }
        }
        let changes = changes.finish()?;
        count_day(&tx, day, checks.len(), &changes, bytes).map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok(changes)
    }

    /// Gives the other files of a post whose real title is known by now their names, some at a
    /// time. `None` when no post is left.
    pub fn content_titles_step(&self, day: i64) -> Result<Option<ContentChanges>, ContractError> {
        let next = self.with_reader(|db| {
            db.query_row(
                "SELECT posted_stem,title,source FROM content_titles WHERE waiting=1 LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(persistence)
        })?;
        let Some((posted, title, source)): Option<(String, String, String)> = next else {
            return Ok(None);
        };
        let mut handle = self.lock_after_others()?;
        let began = Instant::now();
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let mut changes = Changes::new(&tx)?;
        let mut siblings = changes.siblings(&posted).map_err(persistence)?;
        let limit = self.content_pace.next();
        if siblings.len() <= limit {
            tx.execute(
                "UPDATE content_titles SET waiting=0 WHERE posted_stem=?1",
                [&posted],
            )
            .map_err(persistence)?;
        }
        siblings.truncate(limit);
        for (file, name) in &siblings {
            let before = Stored {
                kind: ContentType::Archives,
                name: Some(name.clone()),
                bytes: None,
            };
            let Some(new) = clean_name(&format!("{title}{}", &name[posted.len()..])) else {
                continue;
            };
            leave_queue(&tx, *file).map_err(persistence)?;
            changes.change(*file, &before, ContentType::Archives, Some(&new), None)?;
            changes.note_name(*file, Some(name), &source)?;
        }
        let changes = changes.finish()?;
        count_day(&tx, day, 0, &changes, 0).map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        self.content_pace.took(siblings.len(), began.elapsed());
        Ok(Some(changes))
    }

    /// What a look into this file has brought, if there was one.
    pub fn content_facts(&self, file: FileId) -> Result<Option<ContentFacts>, ContractError> {
        self.with_reader(|db| {
            db.query_row(
                "SELECT found,renamed,posted_name,source,details,checked_at FROM content_checks
                 WHERE file_id=?1",
                [file.get()],
                |r| {
                    Ok(ContentFacts {
                        found: r.get(0)?,
                        renamed: r.get(1)?,
                        posted_name: r.get(2)?,
                        source: r.get(3)?,
                        details: r
                            .get::<_, Option<String>>(4)?
                            .and_then(|json| serde_json::from_str(&json).ok()),
                        checked_at_utc: r.get(5)?,
                    })
                },
            )
            .optional()
            .map_err(persistence)
        })
    }

    pub fn content_day(&self, day: i64) -> Result<DayCounts, ContractError> {
        self.content_counts("day=?1", day)
    }

    /// Since the first check.
    pub fn content_total(&self) -> Result<DayCounts, ContractError> {
        self.content_counts("day>=?1", 0)
    }

    fn content_counts(&self, days: &str, day: i64) -> Result<DayCounts, ContractError> {
        self.with_reader(|db| {
            db.query_row(
                &format!(
                    "SELECT coalesce(sum(checked),0),coalesce(sum(nzb),0),coalesce(sum(archives),0),
                            coalesce(sum(named),0),coalesce(sum(bytes),0) FROM content_days WHERE {days}"
                ),
                [day],
                |r| {
                    let count = |at| r.get::<_, i64>(at).map(i64::unsigned_abs);
                    Ok(DayCounts {
                        checked: count(0)?,
                        nzb: count(1)?,
                        archives: count(2)?,
                        named: count(3)?,
                        bytes: count(4)?,
                    })
                },
            )
            .map_err(persistence)
        })
    }

    /// The last files that were recognised, newest first.
    pub fn recent_content_finds(&self, limit: usize) -> Result<Vec<Find>, ContractError> {
        self.with_reader(|db| {
            let mut finds = db
                .prepare(
                    "SELECT f.file_id,f.content_type,f.display_filename,c.found,c.renamed,c.posted_name
                     FROM content_checks c CROSS JOIN files f ON f.file_id=c.file_id
                     WHERE c.found IN ('nzb', 'rar', 'zip', '7z', '7z.001', 'gz', 'tar', 'par2')
                     ORDER BY c.checked_at DESC LIMIT ?1",
                )
                .map_err(persistence)?;
            finds
                .query_map([limit as i64], |r| {
                    let name: Option<String> = r.get(2)?;
                    let renamed: bool = r.get(4)?;
                    Ok(Find {
                        file_id: FileId(r.get(0)?),
                        found: r.get(3)?,
                        content_type: content_type(r)?,
                        posted_name: if renamed { r.get(5)? } else { name.clone() },
                        name,
                    })
                })
                .and_then(Iterator::collect)
                .map_err(persistence)
        })
    }
}

#[cfg(test)]
#[path = "content_results_tests.rs"]
mod tests;
