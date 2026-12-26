//! Policy-enforced download orchestration: verified retrieval + atomic no-clobber publication.

mod folders;

pub use folders::subject_folders;

use crate::catalog::{LocalCopyRow, SqliteCatalog};
use crate::nntp::Pool;
use crate::retrieval::{DownloadProgress, retrieve_to_stage};
use crate::storage::{
    DestinationRoot, FilesystemIntentManager, PrivateRootManager, open_managed_file,
};
use bindiggity_contracts::{ContractError, FileId};
use std::fs::File;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Types that a program only shows or plays. Downloads come from strangers, so everything else,
/// such as programs, scripts, shortcuts, web pages, disk images and documents that can hold
/// macros, is only shown in its folder. This list says what is safe, not what is dangerous: a
/// type that nobody thought of stays closed.
const OPENS_DIRECTLY: [&str; 4] = [
    // Not svg, which opens in a browser and can hold scripts.
    "jpg jpeg jpe jfif png gif bmp webp tif tiff avif heic heif jxl",
    // Not playlists, which can point anywhere.
    "mp4 m4v mkv webm avi mov mpg mpeg m2ts mts ts vob ogv flv 3gp divx wmv",
    "mp3 m4a m4b aac flac ogg oga opus wav wma",
    // An archive lists what is inside before anything is unpacked.
    "txt pdf zip rar 7z",
];

/// Whether a downloaded file may be opened with the program for its type. Only the last extension
/// counts, as in Windows, so `film.mp4.exe` is a program.
pub fn opens_directly(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        OPENS_DIRECTLY
            .iter()
            .flat_map(|types| types.split(' '))
            .any(|known| known.eq_ignore_ascii_case(extension))
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadOutcome {
    /// The publication. `None` when the finished file was there already, so nothing was fetched.
    pub op_id: Option<String>,
    pub managed_rel_path: String,
    pub blake3_hex: String,
    pub byte_size: u64,
}

/// How the owner of a running download stops and observes it.
pub struct DownloadControl<'a> {
    /// Once set, the download records its finished parts and returns an error.
    pub cancel: &'a AtomicBool,
    pub report: &'a mut (dyn FnMut(DownloadProgress) + Send),
}

/// What is recorded about the finished copy of `file_id` at this path.
fn recorded_copy(
    catalog: &SqliteCatalog,
    file_id: FileId,
    managed_rel_path: &str,
) -> Result<Option<LocalCopyRow>, ContractError> {
    let copies = catalog.local_copies_of(file_id)?;
    Ok(copies
        .into_iter()
        .find(|c| c.state == "finalized" && c.managed_rel_path == managed_rel_path))
}

/// Whether the file has its recorded size and was not written since it was verified.
pub(crate) fn is_untouched(file: &File, copy: &LocalCopyRow) -> bool {
    file.metadata().is_ok_and(|meta| {
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
        meta.is_file()
            && meta.len() == copy.byte_size
            && modified.is_some_and(|t| written_by(t, copy.verified_at_utc))
    })
}

/// Whether a file with this modification time was last written at or before `second`. Windows
/// rounds the time up to an even second on exFAT, which puts a new file up to two seconds ahead.
fn written_by(modified: Duration, second: i64) -> bool {
    let rounded = modified.subsec_nanos() == 0 && modified.as_secs().is_multiple_of(2);
    let ahead = if rounded { 2 } else { 0 };
    i64::try_from(modified.as_secs()).is_ok_and(|t| t <= second.saturating_add(ahead))
}

/// Whether `file_id` was downloaded to this path before and that copy is still there. Reads no
/// content, so a copy that was written since counts as not there and the download checks it.
pub fn already_downloaded(
    root: &PrivateRootManager,
    catalog: &SqliteCatalog,
    file_id: FileId,
    managed_rel_path: &str,
) -> Result<bool, ContractError> {
    let Some(copy) = recorded_copy(catalog, file_id, managed_rel_path)? else {
        return Ok(false);
    };
    // Any trouble with the path is reported by the download itself.
    let file = open_managed_file(root, managed_rel_path).ok().flatten();
    Ok(file.is_some_and(|file| is_untouched(&file, &copy)))
}

/// Looks at the destination before anything is fetched: the finished file may be there already,
/// and any other file there would only make the download fail at its end.
async fn check_destination(
    root: &PrivateRootManager,
    catalog: &SqliteCatalog,
    file_id: FileId,
    managed_rel_path: &str,
    dest_rel_path: &str,
) -> Result<Option<DownloadOutcome>, ContractError> {
    let Some(file) = open_managed_file(root, managed_rel_path)? else {
        return Ok(None);
    };
    let Some(copy) = recorded_copy(catalog, file_id, managed_rel_path)? else {
        return Err(ContractError::ExternalFileConflict(dest_rel_path.into()));
    };
    let same = is_untouched(&file, &copy) || {
        let (size, digest) = (copy.byte_size, copy.blake3_hex.clone());
        tokio::task::spawn_blocking(move || {
            let mut hasher = blake3::Hasher::new();
            file.metadata()
                .is_ok_and(|m| m.is_file() && m.len() == size)
                && hasher.update_reader(file).is_ok()
                && hasher.finalize().to_hex().as_str() == digest
        })
        .await
        .map_err(|e| ContractError::Persistence(format!("local copy check failed: {e}")))?
    };
    if !same {
        return Err(ContractError::ExternalFileConflict(dest_rel_path.into()));
    }
    Ok(Some(DownloadOutcome {
        op_id: None,
        managed_rel_path: copy.managed_rel_path,
        blake3_hex: copy.blake3_hex,
        byte_size: copy.byte_size,
    }))
}

pub async fn download_and_publish(
    root: &PrivateRootManager,
    catalog: &SqliteCatalog,
    pools: &[&Pool],
    file_id: FileId,
    dest_root: DestinationRoot,
    dest_rel_path: &str,
) -> Result<DownloadOutcome, ContractError> {
    download_and_publish_cancellable(
        root,
        catalog,
        pools,
        file_id,
        dest_root,
        dest_rel_path,
        DownloadControl {
            cancel: &AtomicBool::new(false),
            report: &mut |_| {},
        },
    )
    .await
}

pub async fn download_and_publish_cancellable(
    root: &PrivateRootManager,
    catalog: &SqliteCatalog,
    pools: &[&Pool],
    file_id: FileId,
    dest_root: DestinationRoot,
    dest_rel_path: &str,
    control: DownloadControl<'_>,
) -> Result<DownloadOutcome, ContractError> {
    if !crate::policies::PolicyEngine(catalog)
        .evaluate_file_permissions(file_id)?
        .retrievable
    {
        return Err(ContractError::Unauthorized(format!(
            "file {} is personally blocked",
            file_id.get()
        )));
    }
    let DownloadControl { cancel, report } = control;
    if cancel.load(Ordering::Acquire) {
        return Err(ContractError::Persistence("cancelled by user".into()));
    }
    let expected_rel_path = format!("{}/{dest_rel_path}", dest_root.name());
    let intents = FilesystemIntentManager::new(root, catalog);
    // Reads the whole file when there is one.
    match crate::blocking::waiting(|| intents.finish_interrupted(file_id, dest_root, dest_rel_path))
    {
        Ok(true) => tracing::info!(file_id = %file_id, "finished an interrupted publication"),
        Ok(false) => {}
        // What is wrong with the destination comes up again below.
        Err(err) => {
            tracing::warn!(file_id = %file_id, error = %err, "unable to finish a publication");
        }
    }
    if let Some(copy) =
        check_destination(root, catalog, file_id, &expected_rel_path, dest_rel_path).await?
    {
        return Ok(copy);
    }
    let mut stage = intents.open_stage(file_id, dest_root, dest_rel_path)?;
    // On failure the stage is only dropped, not discarded: verified parts stay on
    // disk and the next attempt continues from them.
    let digest =
        retrieve_to_stage(root, catalog, pools, file_id, &mut stage, cancel, report).await?;
    // Re-check right before publishing in case a personal block landed during NNTP retrieval.
    if !crate::policies::PolicyEngine(catalog)
        .evaluate_file_permissions(file_id)?
        .retrievable
    {
        intents.discard_stage(stage)?;
        return Err(ContractError::Unauthorized(format!(
            "file {} is personally blocked",
            file_id.get()
        )));
    }
    if cancel.load(Ordering::Acquire) {
        return Err(ContractError::Persistence("cancelled by user".into()));
    }
    catalog.mark_file_reconstructed(
        file_id,
        &digest.blake3_hex,
        digest.size,
        "structurally_complete",
        "available",
    )?;
    let op_id = intents.publish_stage(stage, &digest)?;
    let managed_rel_path = catalog
        .get_local_copy_for_path(file_id, &expected_rel_path)?
        .ok_or_else(|| {
            ContractError::Persistence(format!(
                "missing finalized local copy for file {} at {}",
                file_id.get(),
                expected_rel_path
            ))
        })?;
    Ok(DownloadOutcome {
        op_id: Some(op_id),
        managed_rel_path,
        blake3_hex: digest.blake3_hex,
        byte_size: digest.size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_types_that_run_nothing_open_directly() {
        for name in ["downloads/a/Film.MKV", "photo.jpg", "x.exe.png", "set.7z"] {
            assert!(opens_directly(name), "{name}");
        }
        for name in [
            "film.mp4.exe",
            "photo.jpg.lnk",
            "a.scr",
            "a.bat",
            "a.cmd",
            "a.com",
            "a.ps1",
            "a.vbs",
            "a.js",
            "a.hta",
            "a.msi",
            "a.reg",
            "a.url",
            "a.html",
            "a.svg",
            "a.iso",
            "a.docm",
            "a.nfo",
            "a.m3u",
            "a.jpg ",
            "a.jpg.",
            "a.exe:b.jpg/c",
            "jpg",
            "folder.jpg/file",
            "",
        ] {
            assert!(!opens_directly(name), "{name}");
        }
    }

    #[test]
    fn a_time_that_exfat_rounded_up_counts_as_written_before() {
        let at = |seconds, nanos| Duration::new(seconds, nanos);
        // Written at 48.34 and verified in second 48: NTFS keeps the time, exFAT says 50.
        assert!(written_by(at(48, 340_000_000), 48));
        assert!(written_by(at(50, 0), 48));
        assert!(!written_by(at(52, 0), 48));
        assert!(!written_by(at(49, 0), 48));
        assert!(!written_by(at(49, 1), 48));
        assert!(!written_by(at(50, 1), 48));
    }
}
