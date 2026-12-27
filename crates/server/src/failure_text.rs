//! Turns failures into sentences that say what happened and what the user can do.
//! The technical detail belongs in the log, not here.

use bindiggity_contracts::{ContractError, FailureClass};
use bindiggity_engine::catalog::CATALOG_BUSY;
use bindiggity_engine::retrieval::DownloadProgress;

const CATALOG_BUSY_TEXT: &str = "The catalog is being compacted. Try again in a few minutes.";

/// For a job that waits in the queue until its provider answers again.
pub(crate) const GOES_ON: &str = "Your provider could not be reached or stopped answering. Finished work is kept, and this is tried again by itself.";

/// Repair writes its own readable sentence after one of these class tags.
const REPAIR_TAGS: [&str; 2] = ["SourceAbsent: ", "IntegrityOrSecurity: "];

/// Intact posts that do not yield the file, by the engine's wording.
const INTACT: [(&str, &str); 2] = [
    (
        "the post contains text and no file",
        "This post has no file in it. It only contains text, such as a reply that mentions the file.",
    ),
    (
        "the post contains several files and none matches the name",
        "This post holds several files, and it is not clear which of them is meant, so none was opened.",
    ),
];

fn intact(err: &ContractError) -> Option<String> {
    let ContractError::Persistence(m) = err else {
        return None;
    };
    INTACT
        .iter()
        .find(|(detail, _)| m.contains(detail))
        .map(|(_, text)| (*text).to_owned())
}

/// The engine's wording for a file that cannot be read at any place while it is not downloaded.
const DOWNLOAD_FIRST: &str = "download it to open it";
const DOWNLOAD_FIRST_TEXT: &str =
    "This file was posted in a way that can only be opened after a download. Download it first.";

/// The engine's wording for a file whose posted parts do not cover all of it.
const INCOMPLETE: [&str; 3] = [
    "extent map is incomplete",
    "missing segment in requested range",
    "incomplete requested range",
];

/// Stops that the user's own settings caused, by the engine's wording.
const LIMITS: [(&str, &str); 5] = [
    (
        "provider usage allowance reached",
        "The provider account has reached the data allowance you set. Finished work is kept. Raise or reset the allowance in Settings, or add another provider, then try again.",
    ),
    (
        "provider accounts are reserved for requested downloads",
        "Previews are off for the accounts that could supply this file. Download the file, or select \"Allow previews and prefetch on this account\" in Settings.",
    ),
    (
        "offline mode enabled",
        "Offline mode is on, so nothing was requested from your provider. Turn it off in Settings, then try again.",
    ),
    (
        "thumbnails of videos that are not downloaded are switched off",
        "Thumbnails are off for videos that you have not downloaded. Turn on \"Load video thumbnails while browsing\" in Settings, or download the video.",
    ),
    (
        "optional work is paused",
        "No new video thumbnails are loaded while work is paused or during quiet hours. You can still open the video.",
    ),
];

pub(crate) fn classify(err: &ContractError) -> FailureClass {
    match err {
        ContractError::InvalidQuery(m) | ContractError::Persistence(m)
            if m.contains("no segments") || m.contains("SourceAbsent") =>
        {
            FailureClass::SourceAbsent
        }
        ContractError::Persistence(m) if INCOMPLETE.iter().any(|text| m.contains(text)) => {
            FailureClass::SourceAbsent
        }
        ContractError::InvalidQuery(_)
        | ContractError::Unauthorized(_)
        | ContractError::UnsafePathRedirection(_)
        | ContractError::ExternalFileConflict(_) => FailureClass::UserOrConfigAction,
        ContractError::Persistence(m) if m.contains("ResourcePressure") => {
            FailureClass::ResourcePressure
        }
        ContractError::Persistence(m) if m.contains("IntegrityOrSecurity") => {
            FailureClass::IntegrityOrSecurity
        }
        ContractError::Persistence(m) if m.contains("UserOrConfigAction") => {
            FailureClass::UserOrConfigAction
        }
        ContractError::Persistence(m) if m.contains("(UnsupportedOrAmbiguous)") => {
            FailureClass::UnsupportedOrAmbiguous
        }
        ContractError::Persistence(m)
            if m.contains("NNTP")
                || m.contains("TransientRemote")
                || m.contains("unavailable")
                || m.contains("no crawl pools") =>
        {
            FailureClass::TransientRemote
        }
        _ => FailureClass::InternalPersistence,
    }
}

/// The error for the log. What a provider or the user's settings did is no trouble with the
/// catalog, although the engine passes both on as the same kind of error.
pub(crate) fn for_log(err: &ContractError) -> String {
    match err {
        ContractError::Persistence(m) if classify(err) != FailureClass::InternalPersistence => {
            m.clone()
        }
        err => err.to_string(),
    }
}

fn sentence(text: &str) -> String {
    let mut chars = text.trim_end_matches('.').chars();
    chars
        .next()
        .map(|first| format!("{}{}.", first.to_uppercase(), chars.as_str()))
        .unwrap_or_default()
}

/// Explains why a download failed. `progress` is where it stopped.
pub(crate) fn download(err: &ContractError, progress: &DownloadProgress) -> String {
    const ADVICE: &str = "Open this job's details to try PAR2 repair or to add another NZB. You can also add another provider and select Retry.";
    if let Some(text) = intact(err) {
        return text;
    }
    let (missing, total) = (progress.parts_missing, progress.parts_total);
    match (classify(err), err) {
        (FailureClass::SourceAbsent | FailureClass::IntegrityOrSecurity, _) if missing > 0 => {
            let are = if missing == 1 { "is" } else { "are" };
            format!(
                "{missing} of {total} parts {are} missing or damaged at your providers. The finished parts are kept. {ADVICE}"
            )
        }
        (FailureClass::SourceAbsent, _) => {
            format!("Parts of this file are missing at your providers. {ADVICE}")
        }
        (FailureClass::IntegrityOrSecurity, _) => format!(
            "The downloaded data is damaged or does not match the file's checksum, so the file was not saved. {ADVICE}"
        ),
        _ => common(err),
    }
}

/// Explains why a PAR2 repair failed.
pub(crate) fn repair(err: &ContractError) -> String {
    match err {
        ContractError::InvalidQuery(m) => sentence(m),
        ContractError::Persistence(m) => REPAIR_TAGS
            .iter()
            .find_map(|tag| m.strip_prefix(tag))
            .map_or_else(|| common(err), sentence),
        _ => common(err),
    }
}

/// Whether a write was refused because the catalog is being compacted.
pub(crate) fn is_catalog_busy(err: &ContractError) -> bool {
    matches!(err, ContractError::Persistence(m) if m.contains(CATALOG_BUSY))
}

/// The message of an API error. Internal detail goes to the log.
pub(crate) fn response(err: &ContractError) -> String {
    match err {
        ContractError::InvalidQuery(m) => m.clone(),
        _ if is_catalog_busy(err) => CATALOG_BUSY_TEXT.to_owned(),
        ContractError::Persistence(_) => {
            tracing::warn!(error = %err, "request failed");
            common(err)
        }
        _ => err.to_string(),
    }
}

/// The message when a list that is kept in the catalog could not be read. No provider had a part
/// in it, although the text of the error can hold the same words: a job on record that failed at
/// its provider, for example.
pub(crate) fn unreadable(err: &ContractError, what: &str) -> String {
    if is_catalog_busy(err) {
        return CATALOG_BUSY_TEXT.to_owned();
    }
    tracing::warn!(error = %err, what, "the catalog could not be read");
    format!(
        "{what} could not be read from the catalog. Try again. If it keeps failing, the application log has the details."
    )
}

/// Names the user's own setting that caused this stop, when one did.
pub(crate) fn own_setting(err: &ContractError) -> Option<&'static str> {
    let ContractError::Persistence(m) = err else {
        return None;
    };
    let (_, text) = LIMITS.iter().find(|(detail, _)| m.contains(detail))?;
    Some(text)
}

/// Explains a failure without knowing which work it stopped.
pub(crate) fn common(err: &ContractError) -> String {
    if let Some(text) = intact(err) {
        return text;
    }
    if let ContractError::Persistence(m) = err
        && m.contains(DOWNLOAD_FIRST)
    {
        return DOWNLOAD_FIRST_TEXT.to_owned();
    }
    if let Some(text) = own_setting(err) {
        return text.to_owned();
    }
    match (classify(err), err) {
        (FailureClass::SourceAbsent, _) => {
            "Your providers no longer have all the articles this needs. Another provider may still have them."
        }
        (FailureClass::IntegrityOrSecurity, _) => {
            "The data from your provider is damaged and could not be used. Another provider may have a good copy."
        }
        (FailureClass::TransientRemote, _) => {
            "Your provider could not be reached or stopped answering. Finished work is kept. If this keeps happening, check the provider in Settings."
        }
        (FailureClass::UnsupportedOrAmbiguous, _) => {
            "Your provider does not support a request that this needs, or its answer made no sense. Finished work is kept. Another provider may work."
        }
        (FailureClass::ResourcePressure, _) => {
            "There is not enough free disk space, or the disk could not be written. Free some space, then try again."
        }
        (_, ContractError::ExternalFileConflict(_)) => {
            "A different file with this name is already in the destination folder. Move or rename it, then try again."
        }
        (_, ContractError::UnsafePathRedirection(_)) => {
            "The destination folder was replaced or contains a link to another place, so nothing was saved there. Check the folder, then try again."
        }
        (_, ContractError::Unauthorized(_)) => {
            "One of your rules blocks this file. Change the rule, then try again."
        }
        (FailureClass::UserOrConfigAction, ContractError::InvalidQuery(m)) => return sentence(m),
        (FailureClass::UserOrConfigAction, _) => {
            "Your provider refused the request, or a setting is missing. Check the provider's sign-in details in Settings, then try again."
        }
        _ => {
            "The application could not finish this because of an internal problem. Try again. If it keeps failing, the application log has the details."
        }
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(detail: &str) -> ContractError {
        ContractError::Persistence(detail.into())
    }

    #[test]
    fn the_log_blames_the_catalog_only_for_its_own_trouble() {
        let log = |text: &str| for_log(&ContractError::Persistence(text.into()));
        for text in [
            "NNTP crawl error (TransientRemote): connection interrupted",
            "NNTP crawl error (UserOrConfigAction): NNTP status 480",
            "NNTP crawl error (UserOrConfigAction): NNTP status 481",
        ] {
            assert_eq!(log(text), text);
        }
        assert_eq!(
            log("disk I/O error"),
            "internal persistence error: disk I/O error"
        );
    }

    #[test]
    fn a_list_that_cannot_be_read_is_not_blamed_on_the_provider() {
        for detail in [
            "unknown failure_class TransientRemote",
            "database unavailable",
            "disk I/O error",
        ] {
            let text = unreadable(&failed(detail), "The list of downloads");
            assert!(text.starts_with("The list of downloads could not be read"));
            assert!(
                !text.contains("provider") && !text.contains(detail),
                "{text}"
            );
        }
        assert_eq!(
            unreadable(&failed(CATALOG_BUSY), "The list of jobs"),
            CATALOG_BUSY_TEXT
        );
    }

    #[test]
    fn only_a_passing_problem_at_the_provider_is_tried_again() {
        let class = |detail: &str| classify(&failed(&format!("NNTP crawl error {detail}")));
        assert_eq!(
            class("(TransientRemote): connection interrupted"),
            FailureClass::TransientRemote
        );
        let unsupported = "(UnsupportedOrAmbiguous): NNTP status 503";
        assert_eq!(class(unsupported), FailureClass::UnsupportedOrAmbiguous);
        assert!(common(&failed(unsupported)).contains("does not support"));
    }

    #[test]
    fn download_failures_say_what_happened_and_what_to_do() {
        let stopped = DownloadProgress {
            parts_done: 145,
            parts_total: 149,
            parts_missing: 4,
            ..DownloadProgress::default()
        };
        let text = download(
            &failed("incomplete after 145 of 149 parts: 4 missing (SourceAbsent)"),
            &stopped,
        );
        assert!(
            text.starts_with("4 of 149 parts are missing or damaged"),
            "{text}"
        );
        assert!(text.contains("PAR2 repair"), "{text}");
        let none = DownloadProgress::default();
        for detail in [
            "segment decode failed (IntegrityOrSecurity): malformed or incomplete encoding",
            "NNTP retrieval error (TransientRemote): timed out",
            "NNTP retrieval error (UserOrConfigAction): 481 rejected",
            "cannot write the download: os error 28 (ResourcePressure)",
            "database is locked",
        ] {
            let text = download(&failed(detail), &none);
            for internal in [
                "persistence",
                "segment",
                "NNTP",
                "(",
                "os error",
                "database",
            ] {
                assert!(!text.contains(internal), "{detail}: {text}");
            }
        }
    }

    #[test]
    fn stops_from_the_users_own_limits_name_the_setting() {
        use bindiggity_engine::nntp::Error;
        let allowance = format!(
            "NNTP retrieval error (UserOrConfigAction): {}",
            Error::AllowanceExhausted
        );
        let text = download(&failed(&allowance), &DownloadProgress::default());
        assert!(text.contains("data allowance you set"), "{text}");
        assert!(!text.contains("sign-in"), "{text}");
        let text = response(&failed("offline mode enabled; network retrieval disabled"));
        assert!(text.starts_with("Offline mode is on"), "{text}");
        let text = response(&failed(
            "provider accounts are reserved for requested downloads",
        ));
        assert!(text.contains("Allow previews and prefetch"), "{text}");
        let text = response(&failed(
            "thumbnails of videos that are not downloaded are switched off",
        ));
        assert!(
            text.contains("Load video thumbnails while browsing"),
            "{text}"
        );
        let text = response(&failed("optional work is paused"));
        assert!(text.contains("quiet hours"), "{text}");
    }

    #[test]
    fn a_text_post_is_not_called_damaged() {
        use bindiggity_engine::reconstruction::DecodeError;
        let error =
            |e: DecodeError| failed(&format!("segment decode failed (IntegrityOrSecurity): {e}"));
        let none = DownloadProgress::default();
        let text = error(DecodeError::NoFile);
        assert!(response(&text).starts_with("This post has no file in it"));
        assert!(download(&text, &none).starts_with("This post has no file in it"));
        let several = error(DecodeError::SeveralFiles);
        assert!(response(&several).starts_with("This post holds several files"));
        assert!(download(&several, &none).starts_with("This post holds several files"));
        let damaged = error(DecodeError::Checksum);
        assert!(response(&damaged).contains("is damaged"));
        assert!(download(&damaged, &none).contains("is damaged"));
    }

    #[test]
    fn a_post_without_all_its_parts_is_called_incomplete() {
        for detail in [
            "reconstructed extent map is incomplete or ambiguous across variants",
            "missing segment in requested range",
            "incomplete requested range",
        ] {
            let text = response(&failed(detail));
            assert!(text.contains("no longer have all the articles"), "{text}");
            let text = download(&failed(detail), &DownloadProgress::default());
            assert!(text.starts_with("Parts of this file are missing"), "{text}");
        }
    }

    #[test]
    fn a_file_that_must_be_downloaded_first_says_so() {
        for detail in [
            "a uuencoded file has no offsets; download it to open it (UserOrConfigAction)",
            "this file has no regular part layout; download it to open it",
        ] {
            let text = response(&failed(detail));
            assert!(text.ends_with("Download it first."), "{text}");
        }
    }

    #[test]
    fn repair_failures_keep_their_own_advice() {
        assert_eq!(
            repair(&failed(
                "SourceAbsent: 4 blocks are missing and only 1 recovery blocks were found. Download the other files of the set first: a.rar"
            )),
            "4 blocks are missing and only 1 recovery blocks were found. Download the other files of the set first: a.rar."
        );
        assert_eq!(
            repair(&ContractError::InvalidQuery(
                "no PAR2 recovery files for this file are catalogued".into()
            )),
            "No PAR2 recovery files for this file are catalogued."
        );
        assert!(!repair(&failed("segment decode failed (IntegrityOrSecurity): x")).contains('('));
    }
}
