//! Named download destinations with typed folder tokens (CFW-017).
//!
//! A preset can only place files below the managed downloads folder. Folder names come from post
//! metadata, which strangers write, so every token becomes one safe folder name.

use crate::catalog::SqliteCatalog;
use bindiggity_contracts::{ContractError, FileId};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;

pub const MAX_PRESETS: i64 = 100;
pub const MAX_PREVIEW_FILES: usize = 1000;
const MAX_FOLDERS: usize = 10;
const MAX_NAME_BYTES: usize = 255;
/// Leaves room for the downloads root under the usual 4096-byte path limit.
const MAX_PATH_BYTES: usize = 2000;
const MAX_RENAMES: usize = 1000;

pub const TOKENS: [&str; 7] = ["group", "set", "type", "date", "year", "month", "sender"];

fn persistence(err: impl std::fmt::Display) -> ContractError {
    ContractError::Persistence(err.to_string())
}

fn invalid(message: impl Into<String>) -> ContractError {
    ContractError::InvalidQuery(message.into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Collision {
    /// Leave the file out when its destination is taken.
    Reject,
    /// Add a number to the filename.
    Rename,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetInput {
    pub name: String,
    /// Folders below the downloads folder, such as `{group}/{year}-{month}`. Can be empty.
    pub path_template: String,
    pub collision: Collision,
    /// -1 for low, 0 for normal, 1 for high.
    pub priority: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PresetRow {
    pub preset_id: i64,
    #[serde(flatten)]
    pub preset: PresetInput,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanState {
    Ready,
    /// Ready under another name, because the first choice was taken.
    Renamed,
    /// A managed file, a queued download or an unmanaged file already has this path.
    Conflict,
    /// The path is too long.
    Rejected,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PlannedDownload {
    pub file_id: FileId,
    pub dest_rel_path: String,
    pub state: PlanState,
    pub reason: Option<String>,
}

fn is_reserved(stem: &str) -> bool {
    let stem = stem.trim_end_matches(' ').to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"]
        .iter()
        .filter_map(|p| stem.strip_prefix(p))
        .any(|s| {
            s.chars().count() == 1 && s.chars().all(|c| c.is_ascii_digit() || "¹²³".contains(c))
        })
}

/// Cuts `text` to `max` bytes without splitting a character.
fn cut(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Turns untrusted text into exactly one file or folder name that Linux and Windows accept.
pub fn safe_name(text: &str) -> Option<String> {
    let replaced: String = text
        .chars()
        .map(|c| {
            if c.is_control() || r#"\/:*?"<>|"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trim = |s: &str| s.trim_start().trim_end_matches(['.', ' ']).to_owned();
    let whole = trim(&replaced);
    // The extension of a name that is too long tells what is in the file.
    let ending = match whole.rfind('.') {
        Some(at) if whole.len() >= MAX_NAME_BYTES && whole.len() - at <= 16 => &whole[at..],
        _ => "",
    };
    let stem = &whole[..whole.len() - ending.len()];
    let mut name = trim(cut(stem, MAX_NAME_BYTES - 1 - ending.len())) + ending;
    if name.chars().all(|c| c == '.' || c == '_') {
        return None;
    }
    if is_reserved(name.split('.').next().unwrap_or("")) || name.eq_ignore_ascii_case(".inflight") {
        name.insert(0, '_');
    }
    Some(name)
}

enum Piece<'a> {
    Text(&'a str),
    Token(&'a str),
}

/// Splits one folder of a template, such as `{year}-{month}`, into its pieces.
fn pieces(folder: &str) -> Result<Vec<Piece<'_>>, ContractError> {
    let mut found = Vec::new();
    let mut rest = folder;
    while let Some(open) = rest.find('{') {
        let close = rest[open..]
            .find('}')
            .map(|n| open + n)
            .ok_or_else(|| invalid("a token needs a closing brace"))?;
        let token = &rest[open + 1..close];
        if !TOKENS.contains(&token) {
            return Err(invalid(format!(
                "unknown token {{{token}}}. The tokens are {}",
                TOKENS.map(|t| format!("{{{t}}}")).join(", ")
            )));
        }
        if open > 0 {
            found.push(Piece::Text(&rest[..open]));
        }
        found.push(Piece::Token(token));
        rest = &rest[close + 1..];
    }
    if !rest.is_empty() {
        found.push(Piece::Text(rest));
    }
    Ok(found)
}

fn validate_template(template: &str) -> Result<(), ContractError> {
    if template.is_empty() {
        return Ok(());
    }
    if template.len() > 500 {
        return Err(invalid("the folder template is too long"));
    }
    if template.starts_with(['/', '~']) || template.contains(['\\', ':']) {
        return Err(invalid(
            "the folder is relative to the downloads folder, with / between folders",
        ));
    }
    let folders: Vec<_> = template.split('/').collect();
    if folders.len() > MAX_FOLDERS {
        return Err(invalid(format!(
            "at most {MAX_FOLDERS} folders are allowed"
        )));
    }
    for folder in folders {
        let mut plain = String::new();
        for piece in pieces(folder)? {
            match piece {
                Piece::Text(text) if text.contains('}') => {
                    return Err(invalid("a token needs an opening brace"));
                }
                Piece::Text(text) => plain.push_str(text),
                Piece::Token(_) => plain.push('x'),
            }
        }
        if safe_name(&plain).as_deref() != Some(plain.as_str()) {
            return Err(invalid(format!("{folder:?} is not a usable folder name")));
        }
    }
    Ok(())
}

pub(crate) fn validate(input: &PresetInput) -> Result<(), ContractError> {
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(invalid("a preset name needs 1 to 100 characters"));
    }
    if !(-1..=1).contains(&input.priority) {
        return Err(invalid("the priority must be -1, 0 or 1"));
    }
    validate_template(&input.path_template)
}

struct FileInfo {
    name: String,
    content_type: String,
    post_date_utc: Option<i64>,
    sender: Option<String>,
    group: Option<String>,
    set: Option<String>,
}

fn file_info(db: &Connection, id: FileId) -> Result<FileInfo, ContractError> {
    db.prepare_cached(
        "SELECT f.display_filename,f.content_type,f.post_date_utc,f.normalized_sender,
            coalesce((SELECT min(ng.group_name) FROM file_segments s
             JOIN article_locations l ON l.article_id=s.article_id
             JOIN numbering_epochs e ON e.epoch_id=l.epoch_id
             JOIN newsgroups ng ON ng.group_id=e.group_id
             WHERE s.file_id=f.file_id AND s.part_number=
                (SELECT min(part_number) FROM file_segments WHERE file_id=f.file_id)),
             (SELECT min(group_name) FROM nzb_file_groups WHERE file_id=f.file_id)),
            (SELECT coalesce(s.title,'Set '||s.set_id) FROM set_members m JOIN sets s USING(set_id)
             WHERE m.file_id=f.file_id ORDER BY m.set_id LIMIT 1)
         FROM files f WHERE f.file_id=?",
    )
    .and_then(|mut q| {
        q.query_row([id.get()], |r| {
            Ok(FileInfo {
                name: r
                    .get::<_, Option<String>>(0)?
                    .and_then(|name| safe_name(&name))
                    .unwrap_or_else(|| format!("file_{id}.bin")),
                content_type: r.get(1)?,
                post_date_utc: r.get(2)?,
                sender: r.get(3)?,
                group: r.get(4)?,
                set: r.get(5)?,
            })
        })
        .optional()
    })
    .map_err(persistence)?
    .ok_or_else(|| invalid(format!("unknown file_id {id}")))
}

/// UTC calendar date. `None` outside the years a folder name can show.
fn date(timestamp: Option<i64>) -> Option<(i64, i64, i64)> {
    let days = timestamp?.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = era * 400 + year_of_era + i64::from(month <= 2);
    (0..=9999)
        .contains(&year)
        .then_some((year, month, day_of_year - (153 * shifted + 2) / 5 + 1))
}

fn token_value(token: &str, file: &FileInfo) -> String {
    let date = date(file.post_date_utc);
    let value = match token {
        "group" => file.group.clone(),
        "set" => file.set.clone(),
        "type" => Some(file.content_type.clone()),
        "sender" => file.sender.clone(),
        "date" => date.map(|(y, m, d)| format!("{y:04}-{m:02}-{d:02}")),
        "year" => date.map(|(y, ..)| format!("{y:04}")),
        "month" => date.map(|(_, m, _)| format!("{m:02}")),
        _ => None,
    };
    value
        .and_then(|v| safe_name(&v))
        .unwrap_or_else(|| format!("no {token}"))
}

fn folder_path(template: &str, file: &FileInfo) -> Result<String, ContractError> {
    if template.is_empty() {
        return Ok(String::new());
    }
    let mut path = String::new();
    for folder in template.split('/') {
        let mut name = String::new();
        for piece in pieces(folder)? {
            match piece {
                Piece::Text(text) => name.push_str(text),
                Piece::Token(token) => name.push_str(&token_value(token, file)),
            }
        }
        let name = safe_name(&name).unwrap_or_else(|| "unnamed".into());
        path.push_str(&name);
        path.push('/');
    }
    Ok(path)
}

fn numbered(name: &str, n: usize) -> String {
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.len() <= 16 => (stem, format!(".{ext}")),
        _ => (name, String::new()),
    };
    let suffix = format!(" ({n}){extension}");
    format!("{}{suffix}", cut(stem, MAX_NAME_BYTES - suffix.len()))
}

/// Paths are compared without case, because Windows and macOS disks ignore it.
fn taken_by(
    db: &Connection,
    downloads: Option<&Path>,
    path: &str,
    batch: &HashSet<String>,
    queued: &HashSet<String>,
) -> Result<Option<&'static str>, ContractError> {
    let key = path.to_lowercase();
    if batch.contains(&key) {
        return Ok(Some("Another file in this selection has the same path."));
    }
    if queued.contains(&key) {
        return Ok(Some("A queued download has the same path."));
    }
    let managed: bool = db
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM local_copies WHERE managed_rel_path=?)")
        .and_then(|mut q| q.query_row([format!("downloads/{path}")], |r| r.get(0)))
        .map_err(persistence)?;
    let on_disk = downloads.is_some_and(|dir| std::fs::symlink_metadata(dir.join(path)).is_ok());
    Ok((managed || on_disk).then_some("A file already has this path."))
}

fn preset_row(r: &Row<'_>) -> rusqlite::Result<PresetRow> {
    Ok(PresetRow {
        preset_id: r.get(0)?,
        preset: PresetInput {
            name: r.get(1)?,
            path_template: r.get(2)?,
            collision: if r.get::<_, String>(3)? == "rename" {
                Collision::Rename
            } else {
                Collision::Reject
            },
            priority: r.get(4)?,
        },
    })
}

pub struct Presets<'a>(pub &'a SqliteCatalog);

impl Presets<'_> {
    pub fn list(&self) -> Result<Vec<PresetRow>, ContractError> {
        self.0.with_reader(|db| {
            db.prepare(
                "SELECT preset_id,name,path_template,collision,priority
                 FROM destination_presets ORDER BY name",
            )
            .and_then(|mut q| q.query_map([], preset_row)?.collect())
            .map_err(persistence)
        })
    }

    pub fn get(&self, preset_id: i64) -> Result<Option<PresetRow>, ContractError> {
        Ok(self.list()?.into_iter().find(|p| p.preset_id == preset_id))
    }

    pub fn save(&self, preset_id: Option<i64>, input: &PresetInput) -> Result<i64, ContractError> {
        validate(input)?;
        let name = input.name.trim();
        let others = self.list()?;
        if others
            .iter()
            .any(|p| p.preset.name == name && Some(p.preset_id) != preset_id)
        {
            return Err(invalid(format!("a preset named {name} already exists")));
        }
        if preset_id.is_none() && others.len() as i64 >= MAX_PRESETS {
            return Err(invalid(format!("at most {MAX_PRESETS} presets can exist")));
        }
        let collision = match input.collision {
            Collision::Reject => "reject",
            Collision::Rename => "rename",
        };
        let handle = self.0.lock()?;
        let saved = handle.conn.query_row(
            "INSERT INTO destination_presets(preset_id,name,path_template,collision,priority,
                created_at_utc,updated_at_utc)
             SELECT ?1,?2,?3,?4,?5,unixepoch(),unixepoch()
             WHERE ?1 IS NULL OR EXISTS(SELECT 1 FROM destination_presets WHERE preset_id=?1)
             ON CONFLICT(preset_id) DO UPDATE SET name=excluded.name,
                path_template=excluded.path_template,collision=excluded.collision,
                priority=excluded.priority,updated_at_utc=excluded.updated_at_utc
             RETURNING preset_id",
            params![
                preset_id,
                name,
                input.path_template,
                collision,
                input.priority
            ],
            |r| r.get(0),
        );
        saved
            .optional()
            .map_err(persistence)?
            .ok_or_else(|| invalid("unknown preset"))
    }

    pub fn delete(&self, preset_id: i64) -> Result<bool, ContractError> {
        self.0
            .lock()?
            .conn
            .execute(
                "DELETE FROM destination_presets WHERE preset_id=?",
                [preset_id],
            )
            .map(|n| n > 0)
            .map_err(persistence)
    }

    /// Works out where each file would go. Nothing is reserved, so the same call is made again
    /// when the user confirms and the result must still be the same.
    pub fn plan(
        &self,
        downloads: Option<&Path>,
        preset: &PresetInput,
        file_ids: &[FileId],
    ) -> Result<Vec<PlannedDownload>, ContractError> {
        validate_template(&preset.path_template)?;
        if file_ids.len() > MAX_PREVIEW_FILES {
            return Err(invalid(format!(
                "at most {MAX_PREVIEW_FILES} files can use a preset at once"
            )));
        }
        self.0.with_reader(|db| {
            let queued: HashSet<String> = db
                .prepare(
                    "SELECT payload_json->>'dest_rel_path' FROM durable_jobs
                     WHERE kind='file_download' AND state IN ('queued','running','paused')
                       AND payload_json->>'dest_rel_path' IS NOT NULL",
                )
                .and_then(|mut q| {
                    q.query_map([], |r| r.get::<_, String>(0).map(|p| p.to_lowercase()))?
                        .collect()
                })
                .map_err(persistence)?;
            let queued_files: HashSet<String> = db
                .prepare(
                    "SELECT dedupe_key FROM durable_jobs WHERE kind='file_download'
                     AND state IN ('queued','running','paused') AND dedupe_key IS NOT NULL",
                )
                .and_then(|mut q| q.query_map([], |r| r.get(0))?.collect())
                .map_err(persistence)?;
            let mut batch = HashSet::new();
            let mut seen = HashSet::new();
            let mut plan = Vec::with_capacity(file_ids.len());
            for &file_id in file_ids.iter().filter(|id| seen.insert(id.get())) {
                let file = file_info(db, file_id)?;
                let folder = folder_path(&preset.path_template, &file)?;
                let mut path = format!("{folder}{}", file.name);
                if queued_files.contains(&format!("dl:{file_id}")) {
                    plan.push(PlannedDownload {
                        file_id,
                        dest_rel_path: path,
                        state: PlanState::Conflict,
                        reason: Some("This file is in the download queue already.".into()),
                    });
                    continue;
                }
                let mut state = PlanState::Ready;
                let mut reason = taken_by(db, downloads, &path, &batch, &queued)?;
                if reason.is_some() && preset.collision == Collision::Rename {
                    for n in 2..=MAX_RENAMES {
                        path = format!("{folder}{}", numbered(&file.name, n));
                        reason = taken_by(db, downloads, &path, &batch, &queued)?;
                        if reason.is_none() {
                            state = PlanState::Renamed;
                            break;
                        }
                    }
                }
                if reason.is_some() {
                    state = PlanState::Conflict;
                } else if path.len() > MAX_PATH_BYTES {
                    state = PlanState::Rejected;
                    reason = Some("The path is too long.");
                } else {
                    batch.insert(path.to_lowercase());
                }
                plan.push(PlannedDownload {
                    file_id,
                    dest_rel_path: path,
                    state,
                    reason: reason.map(Into::into),
                });
            }
            Ok(plan)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::test_support::{add_file, seed_epoch, unique_temp_dir};

    fn preset(template: &str, collision: Collision) -> PresetInput {
        PresetInput {
            name: "Photos".into(),
            path_template: template.into(),
            collision,
            priority: 0,
        }
    }

    fn catalog(label: &str) -> SqliteCatalog {
        let catalog = SqliteCatalog::open(&unique_temp_dir(label).join("catalog")).unwrap();
        seed_epoch(&catalog);
        catalog
    }

    #[test]
    fn templates_reject_paths_outside_the_downloads_folder() {
        for bad in [
            "/etc", "../up", "a/../b", "a//b", "a/", "C:/x", "a\\b", "~/x", "{nope}", "{group",
            "group}", "NUL", "com1.txt", "a./b", " ", ".",
        ] {
            assert!(validate_template(bad).is_err(), "{bad:?}");
        }
        for good in ["", "photos", "{group}/{year}-{month}", "by {sender}/{set}"] {
            validate_template(good).unwrap();
        }
    }

    #[test]
    fn hostile_metadata_becomes_one_safe_name() {
        for (raw, safe) in [
            ("../../etc/passwd", Some(".._.._etc_passwd")),
            ("a/b\\c:d", Some("a_b_c_d")),
            ("nul.jpg", Some("_nul.jpg")),
            ("trailing. . ", Some("trailing")),
            ("line\nbreak", Some("line_break")),
            ("..", None),
            ("", None),
            ("//", None),
        ] {
            assert_eq!(safe_name(raw).as_deref(), safe, "{raw:?}");
        }
        assert!(safe_name(&"é".repeat(400)).unwrap().len() <= MAX_NAME_BYTES);
        let long = safe_name(&format!("{}.part01.rar", "é".repeat(400))).unwrap();
        assert!(
            long.len() <= MAX_NAME_BYTES && long.ends_with("é.rar"),
            "{long}"
        );
    }

    #[test]
    fn plans_fill_tokens_and_report_every_conflict() {
        let c = catalog("preset_plan");
        let root = unique_temp_dir("preset_plan_root");
        let folder = root.join("downloads/alt.binaries.test/2023-11-14");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("disk.jpg"), b"mine").unwrap();
        for (id, name) in [
            (1, "one.jpg"),
            (2, "two.jpg"),
            (3, "TWO.jpg"),
            (4, "One.jpg"),
            (5, "disk.jpg"),
        ] {
            add_file(&c, id, "photos", name);
        }
        let ids: Vec<_> = (1..=5).map(FileId).collect();
        let template = "{group}/{date}";
        let plan = |collision| {
            Presets(&c)
                .plan(
                    Some(&root.join("downloads")),
                    &preset(template, collision),
                    &ids,
                )
                .unwrap()
        };
        let strict = plan(Collision::Reject);
        assert_eq!(
            strict[1].dest_rel_path,
            "alt.binaries.test/2023-11-14/two.jpg"
        );
        assert_eq!(strict[0].state, PlanState::Ready);
        assert_eq!(strict[1].state, PlanState::Ready);
        for taken in &strict[2..] {
            assert_eq!(taken.state, PlanState::Conflict, "{}", taken.dest_rel_path);
        }

        let renamed = plan(Collision::Rename);
        assert_eq!(renamed[2].state, PlanState::Renamed);
        assert!(renamed[2].dest_rel_path.ends_with("/TWO (2).jpg"));
        assert!(renamed[3].dest_rel_path.ends_with("/One (2).jpg"));
        assert!(renamed[4].dest_rel_path.ends_with("/disk (2).jpg"));
        // The same plan comes back when the user confirms.
        assert_eq!(plan(Collision::Rename), renamed);
    }

    #[test]
    fn missing_metadata_gets_a_named_folder() {
        let c = catalog("preset_missing");
        add_file(&c, 1, "photos", "one.jpg");
        let sql = "UPDATE files SET post_date_utc=NULL";
        c.lock().unwrap().conn.execute(sql, []).unwrap();
        let input = preset("{set}/{year}", Collision::Reject);
        let plan = Presets(&c).plan(None, &input, &[FileId(1)]).unwrap();
        assert_eq!(plan[0].dest_rel_path, "no set/no year/one.jpg");

        // A file known only from an NZB has the groups the NZB names.
        let sql = "DELETE FROM article_locations;
            INSERT INTO nzb_file_groups(file_id,group_name) VALUES(1,'alt.binaries.example')";
        c.lock().unwrap().conn.execute_batch(sql).unwrap();
        let input = preset("{group}", Collision::Reject);
        let plan = Presets(&c).plan(None, &input, &[FileId(1)]).unwrap();
        assert_eq!(plan[0].dest_rel_path, "alt.binaries.example/one.jpg");
    }

    #[test]
    fn presets_save_edit_and_keep_unique_names() {
        let c = catalog("preset_store");
        let presets = Presets(&c);
        let input = preset("{group}", Collision::Reject);
        let id = presets.save(None, &input).unwrap();
        assert!(presets.save(None, &input).is_err());
        let edited = PresetInput {
            priority: 1,
            ..input.clone()
        };
        assert_eq!(presets.save(Some(id), &edited).unwrap(), id);
        assert_eq!(presets.get(id).unwrap().unwrap().preset, edited);
        let renamed = preset("", Collision::Reject);
        let other = PresetInput {
            name: "Other".into(),
            ..renamed
        };
        assert!(presets.save(Some(id + 1), &other).is_err());
        assert!(presets.delete(id).unwrap());
        assert!(!presets.delete(id).unwrap());
    }
}
