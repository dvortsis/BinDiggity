//! Which downloads go into a folder of their own: files whose subjects have a title in common
//! are kept together in a folder with that title.

use crate::catalog::{FileEvidence, SqliteCatalog, file_evidence, likely_companions};
use crate::grouping::{normalized, shared_names};
use crate::jobs::parse_binary_subject;
use crate::passwords::first_subject;
use crate::presets::safe_name;
use bindiggity_contracts::{ContractError, FileId};
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Leaves room for the filename in the 260 characters that many Windows programs can open.
const MAX_FOLDER_CHARS: usize = 100;

fn persistence(err: impl std::fmt::Display) -> ContractError {
    ContractError::Persistence(err.to_string())
}

fn names((_, kind, evidence): &FileEvidence) -> Vec<String> {
    shared_names(
        evidence.subject.as_deref(),
        evidence.filename.as_deref(),
        kind == "photos" || kind == "videos",
    )
}

/// A second post of the same file is no companion, so files are told apart by name.
fn identity((id, _, evidence): &FileEvidence) -> String {
    evidence
        .filename
        .as_ref()
        .map_or_else(|| id.to_string(), |name| name.to_lowercase())
}

/// The title as the poster wrote it. The catalog keeps subjects in lower case.
fn as_written(
    db: &Connection,
    file: &FileEvidence,
    key: &str,
    title: &str,
) -> Result<String, ContractError> {
    let (id, kind, evidence) = file;
    let subject = first_subject(db, *id)?.map(|raw| parse_binary_subject(&raw).base_subject);
    let is_media = kind == "photos" || kind == "videos";
    let written = shared_names(subject.as_deref(), evidence.filename.as_deref(), is_media)
        .into_iter()
        .find(|name| normalized(name) == key);
    Ok(written.unwrap_or_else(|| title.to_owned()))
}

/// The folders that downloads already use, by their normalized name, so that another spelling
/// of a title doesn't start a second folder.
fn known_folders(
    db: &Connection,
    downloads: Option<&Path>,
) -> Result<HashMap<String, String>, ContractError> {
    let mut known = HashMap::new();
    let mut queued = db
        .prepare(
            "SELECT payload_json->>'dest_rel_path' FROM durable_jobs
             WHERE kind='file_download' AND state IN ('queued','running','paused')
               AND payload_json->>'dest_rel_path' LIKE '%/%'",
        )
        .map_err(persistence)?;
    let paths = queued
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(persistence)?;
    for path in paths {
        if let Some((folder, _)) = path.map_err(persistence)?.split_once('/') {
            known.insert(normalized(folder), folder.to_owned());
        }
    }
    // A missing or unreadable folder is reported by the download itself.
    for entry in downloads
        .and_then(|d| d.read_dir().ok())
        .into_iter()
        .flatten()
    {
        if let Ok(entry) = entry
            && entry.file_type().is_ok_and(|t| t.is_dir())
            && let Ok(name) = entry.file_name().into_string()
            // Only names that the app would choose itself.
            && safe_name(&name).as_deref() == Some(name.as_str())
        {
            known.insert(normalized(&name), name);
        }
    }
    Ok(known)
}

/// The folder below the downloads folder for each file, in the same order. `None` for a file
/// that has its subject to itself. Files belong together if they are downloaded together, or
/// if the catalog has another file with the same title that was posted with this one.
pub fn subject_folders(
    catalog: &SqliteCatalog,
    downloads: Option<&Path>,
    files: &[FileId],
) -> Result<Vec<Option<String>>, ContractError> {
    catalog.with_reader(|db| {
        let mut found = Vec::with_capacity(files.len());
        // The files of this batch that have a title, up to two.
        let mut batch: HashMap<String, HashSet<String>> = HashMap::new();
        for &id in files {
            let file = file_evidence(db, id)?;
            let titles: Vec<(String, String)> = file
                .iter()
                .flat_map(names)
                .map(|title| (normalized(&title), title))
                .collect();
            if let Some(file) = &file {
                for (key, _) in &titles {
                    let members = batch.entry(key.clone()).or_default();
                    if members.len() < 2 {
                        members.insert(identity(file));
                    }
                }
            }
            found.push((file, titles));
        }
        let mut known = None;
        let mut chosen: HashMap<String, Option<String>> = HashMap::new();
        let mut folders = Vec::with_capacity(files.len());
        for (file, titles) in &found {
            let Some(file) = file.as_ref().filter(|_| !titles.is_empty()) else {
                folders.push(None);
                continue;
            };
            let mut companions: Option<HashSet<String>> = None;
            let mut folder = None;
            for (key, title) in titles {
                let mut shared = chosen.contains_key(key) || batch[key].len() > 1;
                if !shared {
                    if companions.is_none() {
                        let own = identity(file);
                        companions = Some(
                            likely_companions(db, file)?
                                .iter()
                                .filter(|other| identity(other) != own)
                                .flat_map(names)
                                .map(|title| normalized(&title))
                                .collect(),
                        );
                    }
                    shared = companions.as_ref().is_some_and(|c| c.contains(key));
                }
                if !shared {
                    continue;
                }
                if !chosen.contains_key(key) {
                    if known.is_none() {
                        known = Some(known_folders(db, downloads)?);
                    }
                    let title = as_written(db, file, key, title)?;
                    let short: String = title.chars().take(MAX_FOLDER_CHARS).collect();
                    let name = safe_name(&short).map(|name| {
                        let known = known.as_ref().and_then(|k| k.get(&normalized(&name)));
                        known.cloned().unwrap_or(name)
                    });
                    // Something else than a folder can have the name already.
                    let usable = name.filter(|name| {
                        downloads.is_none_or(|d| {
                            std::fs::symlink_metadata(d.join(name)).map_or(true, |m| m.is_dir())
                        })
                    });
                    chosen.insert(key.clone(), usable);
                }
                folder = chosen[key].clone();
                break;
            }
            folders.push(folder);
        }
        Ok(folders)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::test_support::{add_file, seed_epoch, unique_temp_dir};

    struct Post<'a>(i64, &'a str, &'a str, &'a str);

    fn catalog(label: &str, posts: &[Post<'_>]) -> SqliteCatalog {
        let catalog = SqliteCatalog::open(&unique_temp_dir(label).join("catalog")).unwrap();
        seed_epoch(&catalog);
        for Post(id, sender, subject, name) in posts {
            let kind = match name.rsplit_once('.').unwrap().1 {
                "jpg" => "photos",
                "rar" => "archives",
                _ => "unidentified",
            };
            add_file(&catalog, *id, kind, name);
            let handle = catalog.lock().unwrap();
            handle
                .conn
                .execute(
                    "UPDATE articles SET raw_subject=?2 WHERE article_id=?1",
                    (id, subject),
                )
                .unwrap();
            let base = parse_binary_subject(subject).base_subject.to_lowercase();
            handle
                .conn
                .execute(
                    "UPDATE files SET normalized_subject=?2,normalized_sender=?3 WHERE file_id=?1",
                    (id, base, sender),
                )
                .unwrap();
        }
        catalog
    }

    fn folders(catalog: &SqliteCatalog, root: Option<&Path>, ids: &[i64]) -> Vec<Option<String>> {
        let ids: Vec<_> = ids.iter().copied().map(FileId).collect();
        subject_folders(catalog, root, &ids).unwrap()
    }

    fn some(name: &str) -> Option<String> {
        Some(name.to_owned())
    }

    #[test]
    fn files_with_one_title_share_a_folder() {
        let c = catalog(
            "folders_title",
            &[
                Post(
                    1,
                    "ann",
                    r#"Trip to Rome [1/3] - "a.jpg" yEnc (1/1)"#,
                    "a.jpg",
                ),
                Post(
                    2,
                    "ann",
                    r#"trip to rome [2/3] - "b.jpg" yEnc (1/1)"#,
                    "b.jpg",
                ),
                Post(3, "ann", r#"A lonely cat "cat.jpg" yEnc (1/1)"#, "cat.jpg"),
                // The same file posted twice.
                Post(4, "ann", r#"Great dog "dog.jpg" yEnc (1/1)"#, "dog.jpg"),
                Post(5, "ann", r#"Great dog "dog.jpg" yEnc (1/1)"#, "dog.jpg"),
                Post(6, "ann", r#"Garden 01 "x.jpg" yEnc (1/1)"#, "x.jpg"),
                Post(7, "ann", r#"Garden 02 "y.jpg" yEnc (1/1)"#, "y.jpg"),
                Post(8, "ann", r#""IMG_1.jpg" yEnc (1/1)"#, "IMG_1.jpg"),
                Post(9, "ann", r#""IMG_2.jpg" yEnc (1/1)"#, "IMG_2.jpg"),
            ],
        );
        let rome = some("Trip to Rome");
        let garden = some("Garden");
        assert_eq!(
            folders(&c, None, &[1, 2, 3, 4, 5, 6, 7, 8, 9]),
            [
                rome.clone(),
                rome.clone(),
                None,
                None,
                None,
                garden.clone(),
                garden.clone(),
                None,
                None
            ]
        );
        // One file alone goes to the same place, because the catalog has the others.
        assert_eq!(folders(&c, None, &[1]), [rome]);
        assert_eq!(folders(&c, None, &[7]), [garden]);
        assert_eq!(folders(&c, None, &[99]), [None]);
    }

    #[test]
    fn companions_far_away_are_found_by_their_grouping_key() {
        let c = catalog(
            "folders_far",
            &[
                Post(
                    1,
                    "ann",
                    r#"Trip to Rome [1/2] - "a.jpg" yEnc (1/1)"#,
                    "a.jpg",
                ),
                Post(
                    5_000,
                    "ann",
                    r#"Trip to Rome [2/2] - "b.jpg" yEnc (1/1)"#,
                    "b.jpg",
                ),
            ],
        );
        assert_eq!(folders(&c, None, &[1]), [None]);
        while !c.grouping_step(100).unwrap().finished {}
        assert_eq!(folders(&c, None, &[1]), [some("Trip to Rome")]);
    }

    #[test]
    fn another_sender_counts_only_when_downloaded_together() {
        let c = catalog(
            "folders_sender",
            &[
                Post(1, "ann", r#"Old trains "a.jpg" yEnc (1/1)"#, "a.jpg"),
                Post(2, "bob", r#"Old trains "b.jpg" yEnc (1/1)"#, "b.jpg"),
            ],
        );
        assert_eq!(folders(&c, None, &[1]), [None]);
        let trains = some("Old trains");
        assert_eq!(folders(&c, None, &[1, 2]), [trains.clone(), trains]);
    }

    #[test]
    fn an_archive_and_its_companions_stay_together() {
        let c = catalog(
            "folders_archive",
            &[
                Post(
                    1,
                    "ann",
                    r#""Holiday.part01.rar" yEnc (1/9)"#,
                    "Holiday.part01.rar",
                ),
                Post(
                    2,
                    "ann",
                    r#""Holiday.part02.rar" yEnc (1/9)"#,
                    "Holiday.part02.rar",
                ),
                Post(
                    3,
                    "ann",
                    r#""Holiday.vol00+1.par2" yEnc (1/9)"#,
                    "Holiday.vol00+1.par2",
                ),
                Post(4, "ann", r#""Holiday.nfo" yEnc (1/1)"#, "Holiday.nfo"),
            ],
        );
        for id in 1..=4 {
            assert_eq!(folders(&c, None, &[id]), [some("Holiday")], "{id}");
        }
    }

    #[test]
    fn folder_names_are_safe_and_reuse_a_folder_that_exists() {
        let long = "long ".repeat(60);
        let c = catalog(
            "folders_names",
            &[
                Post(1, "ann", r#"../Rome: a/b? "a.jpg" yEnc (1/1)"#, "a.jpg"),
                Post(2, "ann", r#"../Rome: a/b? "b.jpg" yEnc (1/1)"#, "b.jpg"),
                Post(3, "ann", &format!(r#"{long} "c.jpg" yEnc (1/1)"#), "c.jpg"),
                Post(4, "ann", &format!(r#"{long} "d.jpg" yEnc (1/1)"#), "d.jpg"),
                Post(5, "ann", r#"Old Trains "e.jpg" yEnc (1/1)"#, "e.jpg"),
                Post(6, "ann", r#"Old Trains "f.jpg" yEnc (1/1)"#, "f.jpg"),
                Post(7, "ann", r#"Taken "g.jpg" yEnc (1/1)"#, "g.jpg"),
                Post(8, "ann", r#"Taken "h.jpg" yEnc (1/1)"#, "h.jpg"),
            ],
        );
        let root = unique_temp_dir("folders_names_root");
        std::fs::create_dir(root.join("old trains")).unwrap();
        std::fs::write(root.join("Taken"), b"a file").unwrap();
        let found = folders(&c, Some(&root), &[1, 3, 5, 7]);
        assert_eq!(found[0], some("Rome_ a_b_"));
        let cut = found[1].as_deref().unwrap();
        assert!(
            cut.len() <= MAX_FOLDER_CHARS && !cut.ends_with(' '),
            "{cut:?}"
        );
        assert_eq!(found[2], some("old trains"));
        assert_eq!(found[3], None);
    }
}
